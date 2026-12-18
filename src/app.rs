use crate::config::{AppConfig, SortBy};
use crate::fs::{apply_git_status, find_git_root, get_git_status, read_dir, sort_entries};
use crate::keys::{Action, KeyMapper};
use crate::preview::generate_preview;
use crate::state::{QueueItem, QueueStatus, load_queue, save_queue};

use crate::types::{AppMode, ClipboardOp, FileEntry, PreviewContent, PreviewType};
use crate::ui::file_list::{go_to_bottom, go_to_top, next, page_down, page_up, previous};
use crate::ui::help::render as render_help;
use anyhow::Result;
use crossterm::event::{DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::{Terminal, backend::CrosstermBackend};
use ratatui_image::{
    picker::{Picker, ProtocolType},
    protocol::StatefulProtocol,
};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::interval;

/// How many folders the history keeps.
///
/// The list is long enough for a whole working day and short enough that it
/// does not fill the session file.
const MAX_HISTORY: usize = 100;

/// Progress messages sent from the background queue worker back to the UI.
#[derive(Debug)]
enum QueueEvent {
    /// The task id (not the index) and the outcome of the work.
    Finished {
        id: u64,
        result: std::result::Result<(), String>,
        /// What the copy looked like when it was made.
        ///
        /// It is only there for a copy that worked. The undo needs it to
        /// know that the copy was not changed after it was made.
        mark: Option<crate::undo::Mark>,
    },
    /// How much of a task is done.
    Progress {
        id: u64,
        done: u64,
        total: u64,
    },
    AllDone,
}

/// Results produced by the background directory loader. Every result carries
/// the generation it was requested with, so a slow scan of an old directory can
/// never overwrite a newer one.
#[derive(Debug)]
enum LoadResult {
    Entries {
        generation: u64,
        path: PathBuf,
        entries: Vec<FileEntry>,
        parent_entries: Vec<FileEntry>,
        /// When the folder was changed the last time. The next reading of
        /// the folder tells if something happened on the disk.
        mtime: Option<std::time::SystemTime>,
    },
    Git {
        generation: u64,
        path: PathBuf,
        root: PathBuf,
        statuses: Vec<(PathBuf, crate::types::GitStatus)>,
    },
    Preview {
        generation: u64,
        path: PathBuf,
        content: PreviewContent,
        /// The picture, already cut down to the size of the window.
        image: Option<image::DynamicImage>,
    },
    /// The places where the text was found inside the files.
    Search {
        generation: u64,
        results: crate::content_search::Results,
    },
    Error {
        generation: u64,
        path: PathBuf,
        message: String,
    },
}

/// What woke the event loop.
enum InputEvent {
    Term(Event),
    Queue(QueueEvent),
    Load(LoadResult),
    Plugin(crate::plugin::Message),
}

/// Build an image picker without poking at stdio. `Picker::from_query_stdio`
/// spawns a thread that can disable raw mode behind our back when the terminal
/// does not answer its queries, which breaks all keyboard input.
pub fn create_picker(config: &AppConfig) -> Picker {
    let protocol = match config.preview.image_backend {
        crate::config::ImageBackend::Kitty => ProtocolType::Kitty,
        crate::config::ImageBackend::Iterm => ProtocolType::Iterm2,
        crate::config::ImageBackend::Sixel => ProtocolType::Sixel,
        crate::config::ImageBackend::Chafa => ProtocolType::Halfblocks,
        crate::config::ImageBackend::Auto => detect_protocol(),
    };

    let mut picker = Picker::from_fontsize((10, 20));
    picker.set_protocol_type(protocol);
    picker
}

fn detect_protocol() -> ProtocolType {
    let term = std::env::var("TERM").unwrap_or_default().to_lowercase();
    let term_program = std::env::var("TERM_PROGRAM").unwrap_or_default();

    if std::env::var_os("KITTY_WINDOW_ID").is_some()
        || term.contains("kitty")
        || term.contains("ghostty")
        || term_program == "WezTerm"
    {
        ProtocolType::Kitty
    } else if term_program == "iTerm.app" {
        ProtocolType::Iterm2
    } else if term.contains("sixel") || term.contains("foot") || term.contains("mlterm") {
        ProtocolType::Sixel
    } else {
        ProtocolType::Halfblocks
    }
}

#[derive(Clone)]
struct TabState {
    current_path: PathBuf,
    entries: Vec<FileEntry>,
    /// The files that are on the screen, as places in `entries`.
    display: Vec<usize>,
    parent_entries: Vec<FileEntry>,
    list_state: ratatui::widgets::ListState,
    search_query: String,
    preview_scroll: usize,
    preview_zoom: f32,
}

pub struct App {
    config: AppConfig,
    key_mapper: KeyMapper,
    picker: Picker,

    current_path: PathBuf,
    entries: Vec<FileEntry>,
    /// The files that are on the screen, as places in `entries`.
    ///
    /// The files are not copied, so a search in a folder with many files
    /// does not have to make thousands of copies.
    display: Vec<usize>,
    parent_entries: Vec<FileEntry>,
    list_state: ratatui::widgets::ListState,
    list_inner: ratatui::layout::Rect,
    /// The place inside the parent column where the files are shown.
    parent_inner: ratatui::layout::Rect,
    /// The first file of the parent column that is on the screen.
    ///
    /// The parent column is a window of its own, so a click has to be
    /// counted from the place where the window starts.
    parent_offset: usize,
    /// The place inside the preview where the text is shown.
    preview_inner: ratatui::layout::Rect,
    /// The row of the last click, the folder it was in and the time of it.
    ///
    /// Two clicks on the same row in the same folder in a short time are a
    /// double click. The folder is part of it, so a click in one folder and
    /// a click in another one are never a double click.
    last_click: Option<(PathBuf, usize, std::time::Instant)>,
    tabs: Vec<TabState>,
    active_tab: usize,
    bookmarks: Vec<PathBuf>,
    /// The folders the user was in, oldest first.
    history: Vec<PathBuf>,
    /// The place in the history the user is at.
    ///
    /// The folders after this place are the way forward. They are dropped
    /// when the user goes to a new folder.
    history_index: usize,
    trash_entries: Vec<FileEntry>,
    /// The real trash items, in the same order as `trash_entries`.
    trash_items: Vec<trash::TrashItem>,
    trash_list_state: ratatui::widgets::ListState,
    /// The drives of the machine, when the drives box is open.
    devices: Vec<crate::devices::Device>,
    devices_state: ratatui::widgets::ListState,
    open_with_buffer: String,
    /// The command that is being typed for the shell.
    shell_buffer: String,
    /// The commands that were run before, newest first.
    shell_history: Vec<String>,
    /// The place in the history that is looked at right now.
    shell_history_index: usize,

    preview_content: PreviewContent,
    preview_protocol: Option<StatefulProtocol>,
    preview_scroll: usize,
    preview_zoom: f32,
    /// Counts the previews, so the result of an old one is thrown away.
    preview_generation: u64,
    /// When the file that is shown was changed the last time.
    preview_mtime: Option<std::time::SystemTime>,
    /// The file that is shown in the preview.
    preview_path: Option<PathBuf>,
    /// The file the information window is about.
    info_entry: Option<FileEntry>,

    git_statuses: Vec<(PathBuf, crate::types::GitStatus)>,
    git_root: Option<PathBuf>,

    mode: AppMode,
    /// The mode the user was in before a question was asked.
    ///
    /// A question that is answered with "no" puts the user back where they
    /// came from, so a cancel in the visual mode does not take the marks
    /// away.
    confirm_return_mode: AppMode,
    overwrite_count: usize,
    theme_index: usize,
    /// The first theme of the list that is on the screen.
    theme_scroll: usize,
    bookmark_state: ratatui::widgets::ListState,
    search_query: String,
    /// The places where the text was found, when a search inside the files
    /// was made.
    content_search: Option<crate::content_search::Results>,
    /// The text that is being typed for a search inside the files.
    find_buffer: String,
    /// Counts the searches, so the result of an old one is thrown away.
    search_generation: u64,
    /// The line of the file that should be the first one in the preview.
    preview_line: Option<usize>,
    rename_buffer: String,
    new_name_buffer: String,
    /// The path that is being typed to go to.
    goto_path_buffer: String,
    /// The permissions that are being typed.
    chmod_buffer: String,
    /// The name of the link that is being made.
    symlink_buffer: String,

    clipboard: ClipboardOp,
    clipboard_paths: Vec<PathBuf>,
    /// The things that can be taken back, newest last.
    undo_stack: Vec<crate::undo::Entry>,
    /// The user wants to take something back, but the work is not done yet.
    ///
    /// A copy or a move is only written down when it is really finished, so
    /// an undo that comes while the work is still going would find an empty
    /// stack. The request waits for the queue instead.
    undo_after_queue: bool,
    queue: Vec<QueueItem>,
    /// Counter for the stable task ids.
    next_queue_id: u64,
    queue_state: ratatui::widgets::ListState,
    queue_rx: Option<mpsc::UnboundedReceiver<QueueEvent>>,
    queue_running: bool,
    marked: HashSet<PathBuf>,

    show_hidden: bool,
    show_preview: bool,
    show_git: bool,
    sort_by: SortBy,
    reverse_sort: bool,
    /// Are the folders before the other files?
    ///
    /// Every folder has its own answer, like the sort order and the hidden
    /// files.
    dirs_first: bool,
    /// The settings of every folder the user changed.
    ///
    /// The settings above belong to the folder that is open. The settings of
    /// the other folders are kept here, so every folder has its own sort
    /// order and its own answer about the hidden files.
    folder_settings: HashMap<PathBuf, crate::state::FolderSettings>,

    // Background directory loading
    load_generation: u64,
    load_tx: Option<mpsc::UnboundedSender<LoadResult>>,
    load_rx: Option<mpsc::UnboundedReceiver<LoadResult>>,
    loading: bool,
    git_loading: bool,
    /// When the folder on the screen was changed the last time. The next
    /// reading of the folder tells if something happened on the disk.
    dir_mtime: Option<std::time::SystemTime>,
    /// The name of the file that was on the screen, so a new listing can
    /// put the cursor back on it.
    keep_selection: Option<String>,

    help_visible: bool,
    help_scroll: usize,
    help_max_scroll: usize,
    notice: Option<String>,
    pending_bulk_rename: bool,
    /// The file that is opened in this terminal, when the program the user
    /// chose needs the terminal.
    pending_open: Option<PathBuf>,
    /// The folder the terminal was told about last.
    ///
    /// The terminal is only told when the folder changes, so the code is
    /// not sent again and again.
    reported_path: Option<PathBuf>,

    /// The programs that are told what happens and can answer.
    plugins: crate::plugin::Plugins,
    plugin_rx: Option<mpsc::UnboundedReceiver<crate::plugin::Message>>,
    /// A program a plugin asked for. It is run after the event loop has the
    /// terminal in its hands, like a file that is opened in this terminal.
    pending_plugin_run: Option<(String, Vec<String>)>,
    /// The folder the plugins were told about last.
    plugin_folder: Option<PathBuf>,
    /// The file the plugins were told was on the screen last.
    plugin_selection: Option<String>,

    /// The matches of the search that is being typed, kept so adding a
    /// character only has to look at the names that still match.
    search_cache_query: String,
    search_cache_matches: Vec<usize>,
    search_cache_generation: u64,
    /// Counts the listings. The search cache is thrown away when it changes.
    entries_generation: u64,

    should_quit: bool,
    last_tick: std::time::Instant,
}

impl App {
    pub async fn new(
        config: AppConfig,
        start_path: std::path::PathBuf,
        picker: Picker,
        restore_tabs: bool,
    ) -> Result<Self> {
        let current_path = if start_path.is_absolute() {
            start_path
        } else {
            std::env::current_dir()?.join(start_path)
        };
        let show_hidden = config.ui.show_hidden;
        let show_preview = config.preview.enabled;
        let show_git = config.git.enabled && config.ui.show_git_status;
        let sort_by = config.behavior.sort_by;
        let reverse_sort = config.behavior.reverse_sort;
        let dirs_first = config.behavior.sort_dirs_first;

        let key_mapper = KeyMapper::new(&config.keys);
        let (load_tx, load_rx) = mpsc::unbounded_channel();
        let (plugins, plugin_rx) = crate::plugin::Plugins::start(&config.plugins);

        let mut app = Self {
            config,
            key_mapper,
            picker,
            current_path,
            entries: Vec::new(),
            display: Vec::new(),
            parent_entries: Vec::new(),
            list_state: ratatui::widgets::ListState::default(),
            list_inner: ratatui::layout::Rect::default(),
            parent_inner: ratatui::layout::Rect::default(),
            parent_offset: 0,
            preview_inner: ratatui::layout::Rect::default(),
            last_click: None,
            tabs: Vec::new(),
            active_tab: 0,
            bookmarks: Vec::new(),
            history: Vec::new(),
            history_index: 0,
            trash_entries: Vec::new(),
            trash_items: Vec::new(),
            trash_list_state: ratatui::widgets::ListState::default(),
            devices: Vec::new(),
            devices_state: ratatui::widgets::ListState::default(),
            open_with_buffer: String::new(),
            shell_buffer: String::new(),
            shell_history: Vec::new(),
            shell_history_index: 0,
            preview_content: PreviewContent::none(),
            preview_protocol: None,
            preview_scroll: 0,
            preview_zoom: 1.0,
            preview_generation: 0,
            preview_mtime: None,
            preview_path: None,
            info_entry: None,
            git_statuses: Vec::new(),
            git_root: None,
            mode: AppMode::Normal,
            confirm_return_mode: AppMode::Normal,
            overwrite_count: 0,
            theme_index: 0,
            theme_scroll: 0,
            bookmark_state: ratatui::widgets::ListState::default(),
            search_query: String::new(),
            content_search: None,
            find_buffer: String::new(),
            search_generation: 0,
            preview_line: None,
            rename_buffer: String::new(),
            new_name_buffer: String::new(),
            goto_path_buffer: String::new(),
            chmod_buffer: String::new(),
            symlink_buffer: String::new(),
            clipboard: ClipboardOp::None,
            clipboard_paths: Vec::new(),
            undo_stack: Vec::new(),
            undo_after_queue: false,
            queue: load_queue(),
            next_queue_id: 0,
            queue_state: ratatui::widgets::ListState::default(),
            queue_rx: None,
            queue_running: false,
            marked: HashSet::new(),
            show_hidden,
            show_preview,
            show_git,
            sort_by,
            reverse_sort,
            dirs_first,
            folder_settings: HashMap::new(),
            load_generation: 0,
            load_tx: Some(load_tx),
            load_rx: Some(load_rx),
            loading: false,
            git_loading: false,
            dir_mtime: None,
            keep_selection: None,
            help_visible: false,
            help_scroll: 0,
            help_max_scroll: 0,
            notice: None,
            pending_bulk_rename: false,
            pending_open: None,
            reported_path: None,
            plugins,
            plugin_rx: Some(plugin_rx),
            pending_plugin_run: None,
            plugin_folder: None,
            plugin_selection: None,
            search_cache_query: String::new(),
            search_cache_matches: Vec::new(),
            search_cache_generation: 0,
            entries_generation: 0,
            should_quit: false,
            last_tick: std::time::Instant::now(),
        };

        // Restored tasks need fresh ids, they are unique per session.
        for item in app.queue.iter_mut() {
            item.id = app.next_queue_id;
            app.next_queue_id += 1;
        }

        // The settings of the folders are known before the first folder is
        // read, so every folder looks the way the user left it.
        let mut saved = crate::state::load(dirs_first);
        if let Some(saved) = saved.as_mut() {
            app.folder_settings = std::mem::take(&mut saved.settings);
            // The history is the list of the folders the user was in.
            app.history = std::mem::take(&mut saved.history);
        }

        // The folder that is open now is the place the user stands on. It
        // is put in the history even when there is no session file yet,
        // so `[` and `]` always have somewhere to go back to.
        app.history_index = match app
            .history
            .iter()
            .position(|path| path == &app.current_path)
        {
            Some(index) => index,
            None => {
                app.history.push(app.current_path.clone());
                app.history.len() - 1
            }
        };

        // The first listing is asked for in the background. The window is
        // drawn right away and the files arrive a moment later, so a big
        // folder does not leave the user staring at a black screen.
        app.refresh();
        app.tabs.push(app.snapshot());

        if restore_tabs && let Some(saved) = saved {
            let mut restored = Vec::new();
            for path in &saved.tabs {
                if path.is_dir() {
                    // The folder of a tab is read when the tab is
                    // opened, so the window shows up right away instead
                    // of after every folder has been read.
                    restored.push(app.tab_for(path.clone()));
                }
            }
            if !restored.is_empty() {
                app.tabs = restored;
                app.active_tab = saved.active.min(app.tabs.len() - 1);
                app.restore_active_tab();
                app.refresh();
            }
            app.bookmarks = saved.bookmarks;
        }

        // The plugins are told where rfn starts. The file on the screen is
        // told with a `select` event once the folder is read, so a plugin
        // that needs it does not have to wait for the user to move.
        app.plugins.emit(
            "startup",
            serde_json::json!({"cwd": app.current_path.display().to_string()}),
        );
        app.plugin_folder = Some(app.current_path.clone());

        Ok(app)
    }

    /// A tab that points at a folder. The folder is read when the tab is
    /// opened.
    fn tab_for(&self, path: PathBuf) -> TabState {
        TabState {
            current_path: path,
            entries: Vec::new(),
            display: Vec::new(),
            parent_entries: Vec::new(),
            list_state: ratatui::widgets::ListState::default(),
            search_query: String::new(),
            preview_scroll: 0,
            preview_zoom: 1.0,
        }
    }

    pub async fn run(
        &mut self,
        terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    ) -> Result<()> {
        let mut tick_interval = interval(Duration::from_secs(2));

        terminal.draw(|f| self.render(f))?;
        self.report_path();

        loop {
            tokio::select! {
                _ = tick_interval.tick() => {
                    if self.tick().await? {
                        terminal.draw(|f| self.render(f))?;
                    }
                }
                event = self.read_event() => {
                    if let Some(event) = event? {
                        match event {
                            InputEvent::Term(event) => {
                                self.handle_event(event).await?;
                                if self.pending_bulk_rename {
                                    self.pending_bulk_rename = false;
                                    self.bulk_rename(terminal).await?;
                                }
                            }
                            InputEvent::Queue(event) => {
                                self.handle_queue_event(event).await?;
                            }
                            InputEvent::Load(result) => {
                                self.apply_load_result(result).await;
                            }
                            InputEvent::Plugin(message) => {
                                self.handle_plugin(message).await?;
                            }
                        }
                        if let Some(path) = self.pending_open.take() {
                            self.open_in_terminal(terminal, &path).await?;
                        }
                        if let Some((program, args)) = self.pending_plugin_run.take() {
                            let args: Vec<std::ffi::OsString> =
                                args.into_iter().map(std::ffi::OsString::from).collect();
                            self.run_in_terminal(
                                terminal,
                                std::ffi::OsStr::new(&program),
                                &args,
                            )
                            .await?;
                        }
                        terminal.draw(|f| self.render(f))?;
                        self.report_path();
                        self.report_plugins();
                    }
                }
            }

            if self.should_quit {
                break;
            }
        }

        let paths: Vec<PathBuf> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                if index == self.active_tab {
                    self.current_path.clone()
                } else {
                    tab.current_path.clone()
                }
            })
            .collect();
        let paths: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
        crate::state::save(
            &paths,
            self.active_tab,
            &self.bookmarks,
            &self.history,
            &self.folder_settings,
        );
        save_queue(&self.queue);

        // The plugins are told that the window is closing, and are given a
        // moment to close themselves.
        self.plugins.shutdown().await;

        Ok(())
    }

    async fn read_event(&mut self) -> Result<Option<InputEvent>> {
        loop {
            // Drain queue progress before waiting on the terminal so a busy
            // copy does not make the interface feel frozen.
            if let Some(rx) = self.queue_rx.as_mut() {
                match rx.try_recv() {
                    Ok(event) => return Ok(Some(InputEvent::Queue(event))),
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        self.queue_rx = None;
                        self.queue_running = false;
                        // The worker is gone without saying that it is done.
                        // A request that was waiting for it is dropped, so it
                        // does not fire when the next queue is finished.
                        self.undo_after_queue = false;
                    }
                    Err(mpsc::error::TryRecvError::Empty) => {}
                }
            }

            // Directory listings arrive in the background; apply them as soon
            // as they show up so the window never feels stuck.
            if let Some(rx) = self.load_rx.as_mut() {
                match rx.try_recv() {
                    Ok(result) => return Ok(Some(InputEvent::Load(result))),
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        self.load_rx = None;
                        self.loading = false;
                    }
                    Err(mpsc::error::TryRecvError::Empty) => {}
                }
            }

            // What a plugin said is used at once, so a notice does not wait
            // for the next key.
            if let Some(rx) = self.plugin_rx.as_mut() {
                match rx.try_recv() {
                    Ok(message) => return Ok(Some(InputEvent::Plugin(message))),
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        self.plugin_rx = None;
                    }
                    Err(mpsc::error::TryRecvError::Empty) => {}
                }
            }

            // While something is on its way, the waiting is short, so the
            // result is used at once and not up to 50 ms later.
            let wait = if self.loading {
                Duration::from_millis(2)
            } else if self.queue_running {
                Duration::from_millis(5)
            } else {
                Duration::from_millis(50)
            };

            if !crossterm::event::poll(wait)? {
                return Ok(None);
            }
            let event = crossterm::event::read()?;
            // Mouse-move tracking is on so clicks work, but moves should not
            // force a full redraw (and an image retransmit).
            if matches!(
                event,
                Event::Mouse(mouse)
                    if mouse.kind == crossterm::event::MouseEventKind::Moved
            ) {
                continue;
            }
            return Ok(Some(InputEvent::Term(event)));
        }
    }

    async fn tick(&mut self) -> Result<bool> {
        if self.last_tick.elapsed() < Duration::from_secs(2) {
            return Ok(false);
        }
        self.last_tick = std::time::Instant::now();

        // Git status is re-read in the background; the result is applied when
        // it arrives, so the interface never blocks on a big repository.
        if self.show_git {
            self.request_git_refresh();
        }

        // A file that appears or disappears on the disk shows up without
        // the user having to press R. Only when nothing is being typed,
        // so the listing does not move under the cursor of the user.
        if self.mode == AppMode::Normal && !self.loading {
            self.refresh_if_changed();
            self.refresh_preview_if_changed();
        }

        Ok(false)
    }

    /// Look at the folder on the screen. If it was changed since the last
    /// time, the listing is read again.
    fn refresh_if_changed(&mut self) {
        let Ok(data) = std::fs::metadata(&self.current_path) else {
            return;
        };
        let Ok(mtime) = data.modified() else {
            return;
        };
        if self.dir_mtime == Some(mtime) {
            return;
        }
        self.refresh();
    }

    /// Look at the file that is shown. If it was changed on the disk, the
    /// preview is made again, so a file that is edited in another program
    /// shows its new content.
    fn refresh_preview_if_changed(&mut self) {
        let Some(entry) = self.selected_entry().cloned() else {
            return;
        };
        let Some(mtime) = file_mtime(&entry.path) else {
            return;
        };

        // The time alone does not tell the files apart. Two files may
        // have the same time, so the name of the file is looked at too.
        if self.preview_path.as_deref() == Some(entry.path.as_path())
            && self.preview_mtime == Some(mtime)
        {
            return;
        }
        self.request_preview();
    }

    /// Put the cursor back on the file that was on the screen.
    ///
    /// A new listing can have the files in another order, so the cursor is
    /// looked up by name and not by the place it had.
    fn restore_selection(&mut self) {
        let Some(name) = self.keep_selection.take() else {
            return;
        };
        if let Some(index) = self
            .display
            .iter()
            .position(|place| self.entries[*place].name == name)
        {
            self.list_state.select(Some(index));
        }
    }

    /// The settings of a folder: the ones that were kept for it, or the
    /// ones from the config file when the folder has none.
    fn settings_for(&self, path: &Path) -> crate::state::FolderSettings {
        self.folder_settings
            .get(path)
            .copied()
            .unwrap_or_else(|| self.default_settings())
    }

    /// The settings a folder has when the user never touched it.
    fn default_settings(&self) -> crate::state::FolderSettings {
        crate::state::FolderSettings {
            sort_by: self.config.behavior.sort_by,
            reverse: self.config.behavior.reverse_sort,
            show_hidden: self.config.ui.show_hidden,
            dirs_first: self.config.behavior.sort_dirs_first,
        }
    }

    /// Put the settings of the folder that is open on the screen.
    ///
    /// This is called when a folder is read, so every folder shows itself
    /// the way the user left it.
    fn apply_settings(&mut self) {
        let settings = self.settings_for(&self.current_path);
        self.sort_by = settings.sort_by;
        self.reverse_sort = settings.reverse;
        self.show_hidden = settings.show_hidden;
        self.dirs_first = settings.dirs_first;
    }

    /// Keep the settings of the folder that is open, so they are the same
    /// when the user comes back to it.
    fn keep_settings(&mut self) {
        self.folder_settings.insert(
            self.current_path.clone(),
            crate::state::FolderSettings {
                sort_by: self.sort_by,
                reverse: self.reverse_sort,
                show_hidden: self.show_hidden,
                dirs_first: self.dirs_first,
            },
        );
    }

    /// Sort the files that are on the screen again.
    ///
    /// The files are sorted where they are, so the answer is seen right
    /// away and the disk does not have to be read again.
    fn sort_entries_now(&mut self) {
        // The cursor stays on the file it was on.
        let keep = self.selected_entry().map(|entry| entry.name.clone());
        sort_entries(
            &mut self.entries,
            self.sort_by,
            self.dirs_first,
            self.reverse_sort,
        );
        self.rebuild_display();
        if let Some(name) = keep
            && let Some(index) = self
                .display
                .iter()
                .position(|place| self.entries[*place].name == name)
        {
            self.list_state.select(Some(index));
        }
    }

    /// Ask for a background loader for a fresh listing of the current directory.
    /// The UI stays responsive: the result is applied when it arrives, and
    /// results from an older generation are dropped.
    fn refresh(&mut self) {
        if self.mode == AppMode::TrashBrowser {
            // The trash browser has its own listing; it is loaded when the
            // mode is opened and when an item is restored.
            return;
        }

        // The folder that is open has its own settings, so they are put on
        // the screen before the folder is read.
        self.apply_settings();

        // The cursor goes back to the file that is on the screen now. When
        // a file was already chosen, that one is kept: the user wants to
        // see that file and not the first one of the folder.
        if self.keep_selection.is_none() {
            self.keep_selection = self.selected_entry().map(|entry| entry.name.clone());
        }

        self.load_generation = self.load_generation.wrapping_add(1);
        let generation = self.load_generation;

        let path = self.current_path.clone();
        let show_hidden = self.show_hidden;
        let sort_by = self.sort_by;
        let reverse_sort = self.reverse_sort;
        let dirs_first = self.dirs_first;
        let git_enabled = self.show_git;

        // The column on the left shows the folder above, so it uses the
        // settings of that folder and not the ones of this one.
        let parent_settings = path
            .parent()
            .map(|parent| self.settings_for(parent))
            .unwrap_or_else(|| self.default_settings());

        // One channel for every background result. Results are told apart by
        // their generation, so a slow scan of an old directory can never
        // overwrite a newer one and nothing is ever lost to a dropped
        // receiver.
        let Some(tx) = self.load_tx.clone() else {
            return;
        };
        self.loading = true;

        tokio::spawn(async move {
            let mut entries = match read_dir(&path, show_hidden).await {
                Ok(entries) => entries,
                Err(error) => {
                    let _ = tx.send(LoadResult::Error {
                        generation,
                        path: path.clone(),
                        message: format!("Cannot read {}: {error}", path.display()),
                    });
                    return;
                }
            };
            sort_entries(&mut entries, sort_by, dirs_first, reverse_sort);

            let parent_entries = match path.parent() {
                Some(parent) => {
                    let mut entries = read_dir(parent, parent_settings.show_hidden)
                        .await
                        .unwrap_or_default();
                    sort_entries(
                        &mut entries,
                        parent_settings.sort_by,
                        parent_settings.dirs_first,
                        parent_settings.reverse,
                    );
                    entries
                }
                None => Vec::new(),
            };

            // The time of the folder is read after the list, so a change
            // that happens while the folder is read is noticed the next
            // time.
            let mtime = std::fs::metadata(&path)
                .and_then(|data| data.modified())
                .ok();

            if tx
                .send(LoadResult::Entries {
                    generation,
                    path: path.clone(),
                    entries,
                    parent_entries,
                    mtime,
                })
                .is_err()
            {
                return;
            }

            if git_enabled && let Some(root) = find_git_root(&path) {
                let statuses = get_git_status(&root).await.unwrap_or_default();
                let _ = tx.send(LoadResult::Git {
                    generation,
                    path,
                    root,
                    statuses,
                });
            }
        });
    }

    /// Apply a background result, ignoring anything that is out of date.
    async fn apply_load_result(&mut self, result: LoadResult) {
        match result {
            LoadResult::Entries {
                generation,
                path,
                entries,
                parent_entries,
                mtime,
            } => {
                if generation != self.load_generation || path != self.current_path {
                    return;
                }
                // The places in the search cache point into the old list.
                self.entries_generation = self.entries_generation.wrapping_add(1);
                self.entries = entries;
                self.parent_entries = parent_entries;
                self.dir_mtime = mtime;
                self.loading = false;
                self.rebuild_display();
                self.restore_selection();
                self.request_preview();
            }
            LoadResult::Preview {
                generation,
                path,
                content,
                image,
            } => {
                // A preview that belongs to a file that is not on the
                // screen any more is thrown away.
                if generation != self.preview_generation {
                    return;
                }
                self.preview_content = content;
                self.preview_protocol =
                    image.map(|picture| self.picker.new_resize_protocol(picture));
                let _ = path;
            }
            LoadResult::Search {
                generation,
                results,
            } => {
                // A search that was started before another one is not put
                // on the screen, the newer one is the answer.
                if generation != self.search_generation {
                    return;
                }
                let error = results.error.clone();
                let found = results.matches.len();
                self.content_search = Some(results);
                if let Some(error) = error {
                    self.notice = Some(error);
                } else if found == 0 {
                    self.notice = Some("Nothing found".to_string());
                }
            }
            LoadResult::Git {
                generation,
                path,
                root,
                statuses,
            } => {
                // Always clear the in-flight flag, even for a stale result,
                // otherwise git polling would stop for good.
                self.git_loading = false;
                if generation != self.load_generation || path != self.current_path {
                    return;
                }
                self.git_root = Some(root);
                self.git_statuses = statuses;
                apply_git_status(&mut self.entries, &self.git_statuses);
                self.rebuild_display();
            }
            LoadResult::Error {
                generation,
                path,
                message,
            } => {
                if generation != self.load_generation || path != self.current_path {
                    return;
                }
                self.loading = false;
                // The places in the search cache point into the old list.
                self.entries_generation = self.entries_generation.wrapping_add(1);
                self.entries.clear();
                self.parent_entries.clear();
                self.rebuild_display();
                self.notice = Some(message);
            }
        }
    }

    /// Re-read the git status of the current repository without blocking the
    /// interface. Used by the periodic tick so changes show up live.
    fn request_git_refresh(&mut self) {
        if !self.show_git || self.git_loading {
            return;
        }
        let Some(tx) = self.load_tx.clone() else {
            return;
        };
        let Some(root) = find_git_root(&self.current_path) else {
            self.git_root = None;
            self.git_statuses.clear();
            for entry in &mut self.entries {
                entry.git_status = Default::default();
            }
            return;
        };

        let generation = self.load_generation;
        let path = self.current_path.clone();
        self.git_loading = true;

        tokio::spawn(async move {
            let statuses = get_git_status(&root).await.unwrap_or_default();
            let _ = tx.send(LoadResult::Git {
                generation,
                path,
                root,
                statuses,
            });
        });
    }

    async fn refresh_trash(&mut self) -> Result<()> {
        use crate::trash_os::{list, metadata};

        self.trash_entries.clear();
        self.trash_items.clear();

        let items = match list() {
            Ok(items) => items,
            Err(error) => {
                self.notice = Some(format!("Cannot read the trash: {error}"));
                return Ok(());
            }
        };

        // The trash item keeps the pointer to the real trashed file, the
        // FileEntry is what gets drawn. They are built together so both
        // lists always describe the same item at the same index.
        let mut rows: Vec<(trash::TrashItem, FileEntry)> = Vec::new();

        for item in items {
            let original_path = item.original_path();
            let name = item
                .name
                .to_str()
                .map(str::to_string)
                .unwrap_or_else(|| original_path.display().to_string());

            let (size, is_dir) = match metadata(&item) {
                Ok(info) => {
                    let is_dir = matches!(info.size, trash::TrashItemSize::Entries(_));
                    (info.size.size().unwrap_or(0), is_dir)
                }
                Err(_) => (0, false),
            };

            let modified = if item.time_deleted >= 0 {
                std::time::SystemTime::UNIX_EPOCH
                    + std::time::Duration::from_secs(item.time_deleted as u64)
            } else {
                std::time::SystemTime::UNIX_EPOCH
            };

            rows.push((
                item,
                FileEntry {
                    path: original_path,
                    name,
                    file_type: if is_dir {
                        crate::types::FileType::Directory
                    } else {
                        crate::types::FileType::File
                    },
                    size,
                    modified,
                    permissions: 0,
                    git_status: crate::types::GitStatus::Unmodified,
                    mime_type: None,
                    is_hidden: false,
                },
            ));
        }

        // Newest first.
        rows.sort_by_key(|(item, _)| std::cmp::Reverse(item.time_deleted));

        for (item, entry) in rows {
            self.trash_items.push(item);
            self.trash_entries.push(entry);
        }

        if self.trash_entries.is_empty() {
            self.trash_list_state.select(None);
            *self.trash_list_state.offset_mut() = 0;
        } else {
            self.trash_list_state.select(Some(0));
        }
        Ok(())
    }

    /// The trash item that is currently highlighted.
    fn selected_trash_item(&self) -> Option<&trash::TrashItem> {
        self.trash_list_state
            .selected()
            .and_then(|index| self.trash_items.get(index))
    }

    /// Put the files on the screen.
    ///
    /// Without a search every file is shown in the order the user chose.
    /// With a search only the files whose name has the letters of the query
    /// in the same order are shown, the best match first.
    ///
    /// The list holds places in `entries`, so no file is copied.
    fn rebuild_display(&mut self) {
        let query = self.search_query.trim().to_string();

        if query.is_empty() {
            self.display = (0..self.entries.len()).collect();
            self.search_cache_query.clear();
            self.search_cache_matches.clear();
        } else {
            // When the user adds a letter, a name that does not match the
            // longer query cannot match the shorter one either. Only the
            // names that matched before have to be looked at, so the work
            // gets smaller as the query gets narrower.
            let reuse = self.search_cache_generation == self.entries_generation
                && !self.search_cache_query.is_empty()
                && query.starts_with(&self.search_cache_query);

            // The names that still have to be looked at.
            let candidates: Vec<usize> = if reuse {
                std::mem::take(&mut self.search_cache_matches)
            } else {
                (0..self.entries.len()).collect()
            };

            // Looking at the names is the slow part of a keystroke in a big
            // folder. The work is split over the cores, because a modern
            // computer has more than one and the program would otherwise
            // wait for a single one.
            let matches = self.score_in_parallel(&query, &candidates);

            // The best match first. Files that match just as well keep the
            // order the user chose.
            //
            // The score and the place are packed into one number, so the
            // names can be put in order with a plain number sort, which is
            // quicker than a sort that has to call a function for every
            // pair. The big half holds the score with its sign turned
            // around, so that the best score comes first, and the small
            // half holds the place, so that files that match just as well
            // keep the order the user chose.
            let matches: Vec<usize> = if self.entries.len() > u32::MAX as usize {
                // A folder with more than four billion files cannot happen
                // in practice, but the place would not fit in the small
                // half of the number, so the slow way is used.
                let mut ordered = matches;
                ordered
                    .sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
                ordered.into_iter().map(|(_, index)| index).collect()
            } else {
                let mut keys: Vec<u64> = matches
                    .iter()
                    .map(|&(score, index)| {
                        // The sign bit of a number decides whether it is
                        // bigger or smaller than the other numbers. Turning
                        // it around makes the numbers sort the right way.
                        let flipped = !((score as u32) ^ 0x8000_0000);
                        (u64::from(flipped) << 32) | index as u64
                    })
                    .collect();
                keys.sort_unstable();
                keys.iter()
                    .map(|key| (*key & 0xffff_ffff) as usize)
                    .collect()
            };
            self.display = matches.clone();
            self.search_cache_query = query;
            self.search_cache_matches = matches;
            self.search_cache_generation = self.entries_generation;
        }

        if self.display.is_empty() {
            self.list_state.select(None);
            *self.list_state.offset_mut() = 0;
        } else {
            let selected = self
                .list_state
                .selected()
                .unwrap_or(0)
                .min(self.display.len() - 1);
            self.list_state.select(Some(selected));
            let offset = self.list_state.offset().min(self.display.len() - 1);
            *self.list_state.offset_mut() = offset;
        }
    }

    /// Give the names of the given places in the list their score for the
    /// query.
    ///
    /// Looking at 50 000 names takes a while, and the work is the same for
    /// every name, so it is split over the cores of the computer. The result
    /// is the same list in the same order, only quicker.
    fn score_in_parallel(&self, query: &str, candidates: &[usize]) -> Vec<(i32, usize)> {
        let threads = std::thread::available_parallelism()
            .map(|number| number.get())
            .unwrap_or(1)
            .min(4)
            .min(candidates.len().max(1));

        // A small list is quicker on one core than with the work of handing
        // it to other cores.
        if threads <= 1 || candidates.len() < 4_000 {
            return self.score_all(query, candidates);
        }

        // The names are shared between the threads. They are only read, so
        // that is safe.
        let entries = &self.entries;
        let per_thread = candidates.len().div_ceil(threads);
        let mut matches = Vec::with_capacity(candidates.len());

        // The threads borrow the names and stop when they are done, so no
        // name can be forgotten and freed while it is being read.
        std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(threads);
            for part in candidates.chunks(per_thread) {
                handles.push(scope.spawn(move || {
                    let mut search = crate::search::Search::new(query);
                    let mut matches = Vec::with_capacity(part.len());
                    for &index in part {
                        if let Some(score) = search.score(&entries[index].name) {
                            matches.push((score, index));
                        }
                    }
                    matches
                }));
            }

            for (handle, part) in handles.into_iter().zip(candidates.chunks(per_thread)) {
                match handle.join() {
                    Ok(scored) => matches.extend(scored),
                    // A thread that panics must not take the whole program
                    // with it, and its names must not be lost either. The
                    // main thread does that piece of the work instead.
                    Err(_) => matches.extend(self.score_all(query, part)),
                }
            }
        });

        matches
    }

    /// Give the names their score, one after the other.
    fn score_all(&self, query: &str, candidates: &[usize]) -> Vec<(i32, usize)> {
        let mut search = crate::search::Search::new(query);
        let mut matches = Vec::with_capacity(candidates.len());
        for &index in candidates {
            if let Some(score) = search.score(&self.entries[index].name) {
                matches.push((score, index));
            }
        }
        matches
    }

    /// Ask for a new preview of the file that is on the screen.
    ///
    /// The preview is made in the background. Moving through the files
    /// stays quick even when a picture or a video has to be read, and the
    /// result of an old preview is thrown away instead of showing up late.
    fn request_preview(&mut self) {
        self.preview_protocol = None;

        if !self.show_preview {
            self.preview_content = PreviewContent::none();
            self.preview_mtime = None;
            self.preview_path = None;
            return;
        }

        let entry = match self.selected_entry().cloned() {
            Some(entry) => entry,
            None => {
                self.preview_content = PreviewContent::none();
                self.preview_mtime = None;
                self.preview_path = None;
                return;
            }
        };

        // Every file starts at the top, a scroll from the file before it
        // would hide the first lines of this one.
        self.preview_scroll = 0;
        // Sometimes the file has to start at a certain line, when the user
        // comes from a search and wants to see where the text was found.
        let start_line = self.preview_line.take().unwrap_or(0);
        // The file and the time it was changed. They are used to notice
        // later that the file was changed and the preview has to be made
        // again.
        self.preview_path = Some(entry.path.clone());
        self.preview_mtime = file_mtime(&entry.path);

        self.preview_generation = self.preview_generation.wrapping_add(1);
        let generation = self.preview_generation;

        let max_size = self.config.preview.max_size;
        let show_images = self.config.preview.show_images;
        let show_icons = self.config.ui.show_icons;
        let zoom = self.preview_zoom.clamp(0.25, 4.0);
        let path = entry.path.clone();

        let Some(tx) = self.load_tx.clone() else {
            return;
        };

        tokio::spawn(async move {
            let mut content =
                match generate_preview(&entry, max_size, show_images, show_icons, start_line).await
                {
                    Ok(content) => content,
                    Err(_) => PreviewContent::none(),
                };

            // A picture is cut down to the size of the window. That is work
            // for the processor, so it does not happen on the thread that
            // draws the window.
            let mut picture: Option<image::DynamicImage> = None;
            if content.preview_type == PreviewType::Image
                && let Some(image_path) = content.image_path.clone()
            {
                let decoded = tokio::task::spawn_blocking(move || {
                    let reader = image::ImageReader::open(&image_path)?.with_guessed_format()?;
                    let picture = reader.decode()?;
                    Ok::<_, anyhow::Error>(zoom_image(picture, zoom))
                })
                .await;

                match decoded {
                    Ok(Ok(decoded_picture)) => picture = Some(decoded_picture),
                    Ok(Err(error)) => {
                        content = PreviewContent::text(format!("Cannot decode image\n\n{error}"));
                    }
                    Err(error) => {
                        content = PreviewContent::text(format!("Cannot decode image\n\n{error}"));
                    }
                }
            }

            let _ = tx.send(LoadResult::Preview {
                generation,
                path,
                content,
                image: picture,
            });
        });
    }

    /// Tell the terminal which folder the user is in.
    ///
    /// The terminal can show it in the prompt, so the shell knows where the
    /// user came from. The code is only sent when the folder changes.
    fn report_path(&mut self) {
        if self.reported_path.as_deref() == Some(self.current_path.as_path()) {
            return;
        }
        self.reported_path = Some(self.current_path.clone());
        crate::terminal::report_path(&self.current_path);
    }

    /// Tell the plugins where rfn is and what is on the screen.
    ///
    /// Only changes are sent, so a plugin is not woken up for nothing on
    /// every redraw.
    fn report_plugins(&mut self) {
        if self.plugins.is_empty() {
            return;
        }

        if self.plugin_folder.as_deref() != Some(self.current_path.as_path()) {
            let previous = self.plugin_folder.take();
            self.plugins.emit(
                "folder-change",
                serde_json::json!({
                    "cwd": self.current_path.display().to_string(),
                    "previous": previous.map(|path| path.display().to_string()),
                }),
            );
            self.plugin_folder = Some(self.current_path.clone());
        }

        let entry = self.selected_entry();
        let name = entry.map(|entry| entry.name.clone());
        if name != self.plugin_selection {
            if let Some(entry) = entry {
                self.plugins.emit(
                    "select",
                    serde_json::json!({
                        "cwd": self.current_path.display().to_string(),
                        "name": entry.name,
                        "path": entry.path.display().to_string(),
                    }),
                );
            }
            self.plugin_selection = name;
        }
    }

    /// A key that a plugin took. The plugin is told about it and the key is
    /// not used for anything else.
    fn send_plugin_key(&mut self, index: usize, key: char) {
        let mut fields = serde_json::json!({
            "cwd": self.current_path.display().to_string(),
            "key": key.to_string(),
        });
        if let Some(entry) = self.selected_entry() {
            fields["name"] = serde_json::Value::String(entry.name.clone());
            fields["path"] = serde_json::Value::String(entry.path.display().to_string());
        }
        if !self.marked.is_empty() {
            let marked: Vec<&str> = self
                .entries
                .iter()
                .filter(|entry| self.marked.contains(&entry.path))
                .map(|entry| entry.name.as_str())
                .collect();
            fields["marked"] = serde_json::json!(marked);
        }
        self.plugins.send_to(index, "key", fields);
    }

    /// Do what a plugin asked for.
    async fn handle_plugin(&mut self, message: crate::plugin::Message) -> Result<()> {
        use crate::plugin::{Action, Message};

        match message {
            Message::Action { index, action } => match action {
                Action::Notify { text } => {
                    self.notice = Some(text);
                }
                Action::Cd { path } => {
                    let path = if path.is_absolute() {
                        path
                    } else {
                        self.current_path.join(path)
                    };
                    if path.is_dir() {
                        self.go_to_folder(path);
                    } else {
                        self.notice = Some(format!("Plugin: {} is not a folder", path.display()));
                    }
                }
                Action::Refresh => self.refresh(),
                Action::Select { name } => {
                    if let Some(index) = self
                        .display
                        .iter()
                        .position(|place| self.entries[*place].name == name)
                    {
                        self.list_state.select(Some(index));
                        self.request_preview();
                    } else {
                        self.notice = Some(format!("Plugin: there is no {name} here"));
                    }
                }
                Action::Run { command, args } => {
                    if command.trim().is_empty() {
                        self.notice = Some("Plugin: the command is empty".to_string());
                    } else {
                        self.pending_plugin_run = Some((command, args));
                    }
                }
                Action::Bind { key } => {
                    let mut characters = key.chars();
                    match (characters.next(), characters.next()) {
                        (Some(key), None) => {
                            if let Some(previous) = self.plugins.bind(index, key)
                                && previous != index
                            {
                                self.notice = Some(format!(
                                    "Plugin: the key {key} was taken from another plugin"
                                ));
                            }
                        }
                        _ => {
                            self.notice = Some("Plugin: a key has to be one character".to_string());
                        }
                    }
                }
            },
            Message::Problem { plugin, text } => {
                let text: String = text.chars().take(120).collect();
                self.notice = Some(format!("Plugin {plugin}: {text}"));
            }
            Message::Exited { plugin, code } => {
                self.notice = Some(match code {
                    Some(code) if code != 0 => format!("Plugin {plugin} stopped with code {code}"),
                    _ => format!("Plugin {plugin} stopped"),
                });
            }
        }
        Ok(())
    }

    /// The path that is printed when rfn is closed and `--print-path` was
    /// given.
    ///
    /// It is the file that was on the screen. When there was no file, it is
    /// the folder itself.
    pub fn exit_path(&self) -> PathBuf {
        self.selected_entry()
            .map(|entry| entry.path.clone())
            .unwrap_or_else(|| self.current_path.clone())
    }

    fn snapshot(&self) -> TabState {
        TabState {
            current_path: self.current_path.clone(),
            entries: self.entries.clone(),
            display: self.display.clone(),
            parent_entries: self.parent_entries.clone(),
            list_state: self.list_state.clone(),
            search_query: self.search_query.clone(),
            preview_scroll: self.preview_scroll,
            preview_zoom: self.preview_zoom,
        }
    }

    fn save_active_tab(&mut self) {
        let snapshot = self.snapshot();
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            *tab = snapshot;
        }
    }

    fn restore_active_tab(&mut self) {
        if let Some(tab) = self.tabs.get(self.active_tab).cloned() {
            self.current_path = tab.current_path;
            // The places in the search cache point into the old list.
            self.entries_generation = self.entries_generation.wrapping_add(1);
            self.entries = tab.entries;
            self.display = tab.display;
            self.parent_entries = tab.parent_entries;
            self.list_state = tab.list_state;
            self.search_query = tab.search_query;
            self.preview_scroll = tab.preview_scroll;
            self.preview_zoom = tab.preview_zoom;
        }
    }

    async fn switch_tab(&mut self, index: usize) -> Result<()> {
        if index >= self.tabs.len() || index == self.active_tab {
            return Ok(());
        }
        self.save_active_tab();
        self.marked.clear();
        self.mode = AppMode::Normal;
        self.active_tab = index;
        self.restore_active_tab();
        self.refresh();
        Ok(())
    }

    async fn new_tab(&mut self) {
        self.save_active_tab();
        let snapshot = self.snapshot();
        self.tabs.push(snapshot);
        self.active_tab = self.tabs.len() - 1;
    }

    async fn close_tab(&mut self) -> Result<()> {
        if self.tabs.len() <= 1 {
            self.notice = Some("Cannot close the last tab".to_string());
            return Ok(());
        }

        self.marked.clear();
        self.mode = AppMode::Normal;
        self.tabs.remove(self.active_tab);
        if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        self.restore_active_tab();
        self.refresh();
        Ok(())
    }

    fn target_paths(&self) -> Vec<PathBuf> {
        if self.marked.is_empty() {
            return self
                .selected_entry()
                .map(|entry| vec![entry.path.clone()])
                .unwrap_or_default();
        }

        self.entries
            .iter()
            .filter(|entry| self.marked.contains(&entry.path))
            .map(|entry| entry.path.clone())
            .collect()
    }

    fn mark_current(&mut self) {
        if let Some(path) = self.selected_entry().map(|entry| entry.path.clone()) {
            self.marked.insert(path);
        }
    }

    fn toggle_mark(&mut self) {
        if let Some(path) = self.selected_entry().map(|entry| entry.path.clone())
            && !self.marked.insert(path.clone())
        {
            self.marked.remove(&path);
        }
    }

    fn clear_marks(&mut self) {
        self.marked.clear();
        if self.mode == AppMode::Visual {
            self.mode = AppMode::Normal;
        }
    }

    fn selected_entry(&self) -> Option<&FileEntry> {
        self.list_state
            .selected()
            .and_then(|index| self.display.get(index))
            .and_then(|place| self.entries.get(*place))
    }

    fn render(&mut self, frame: &mut ratatui::Frame) {
        let area = frame.area();
        let colors = self.config.ui.active_colors();

        frame.render_widget(
            ratatui::widgets::Block::default()
                .style(ratatui::style::Style::default().bg(crate::ui::parse_color(&colors.bg))),
            area,
        );

        if self.help_visible {
            let mut scroll = self.help_scroll;
            render_help(
                frame,
                area,
                &self.config.keys,
                colors,
                scroll,
                |value, max| {
                    scroll = value;
                    self.help_scroll = value;
                    self.help_max_scroll = max;
                },
            );
            return;
        }

        let show_tabs = self.tabs.len() > 1;
        let in_trash = self.mode == AppMode::TrashBrowser;
        // The places where the text was found are shown in the preview pane.
        // When the preview is off, it is turned on for as long as the
        // results are on the screen, so they can be seen at all.
        let show_preview = self.show_preview || self.content_search.is_some();
        let areas = crate::ui::layout(
            area,
            show_preview,
            self.config.ui.show_parent && !in_trash,
            show_tabs,
        );

        let current_title = if in_trash {
            "Trash".to_string()
        } else {
            dir_title(&self.current_path)
        };

        // Tab bar (only when there is more than one tab)
        if let Some(tabs_area) = areas.tabs {
            let tabs: Vec<(String, bool)> = self
                .tabs
                .iter()
                .enumerate()
                .map(|(index, tab)| {
                    let path = if index == self.active_tab {
                        &self.current_path
                    } else {
                        &tab.current_path
                    };
                    (dir_title(path), index == self.active_tab)
                })
                .collect();
            crate::ui::top_bar::render_tabs(frame, tabs_area, &tabs, colors);
        }

        // Breadcrumb bar
        crate::ui::top_bar::render(
            frame,
            areas.top,
            &self.current_path,
            if in_trash {
                self.trash_entries.len()
            } else {
                self.display.len()
            },
            colors,
            if in_trash { Some("Trash") } else { None },
        );

        // Parent column (Miller style)
        // The place of the column is forgotten first: when the window
        // becomes too narrow the column is not drawn, and a click must not
        // land on a column that is not there.
        self.parent_inner = ratatui::layout::Rect::default();
        self.parent_offset = 0;
        if let Some(parent_area) = areas.parent {
            let current_name = self
                .current_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            let parent_title = self
                .current_path
                .parent()
                .map(dir_title)
                .unwrap_or_else(|| "/".to_string());
            let (inner, offset) = crate::ui::file_list::render_parent(
                frame,
                parent_area,
                &self.parent_entries,
                current_name,
                colors,
                self.config.ui.show_icons,
                &parent_title,
            );
            self.parent_inner = inner;
            self.parent_offset = offset;
        }

        // File list
        if in_trash {
            self.list_inner = crate::ui::file_list::render(
                frame,
                areas.current,
                &self.trash_entries,
                None,
                &mut self.trash_list_state,
                colors,
                self.config.ui.show_icons,
                false,
                &self.marked,
                &current_title,
                false,
            );
        } else {
            self.list_inner = crate::ui::file_list::render(
                frame,
                areas.current,
                &self.entries,
                Some(&self.display),
                &mut self.list_state,
                colors,
                self.config.ui.show_icons,
                self.show_git,
                &self.marked,
                &current_title,
                self.loading,
            );
        }

        // Preview
        self.preview_inner = ratatui::layout::Rect::default();
        if let Some(preview_area) = areas.preview {
            // The places where the text was found take the place of the
            // preview, so the preview is not drawn at all.
            if self.content_search.is_some() {
                // Nothing to do here, the results are drawn below.
            } else {
                // In the trash the file itself is gone, so show where it came from.
                let trash_preview = if in_trash {
                    self.trash_list_state
                    .selected()
                    .and_then(|index| self.trash_entries.get(index))
                    .map(|entry| {
                        PreviewContent::text(format!(
                            "Deleted item\n\nName: {}\nOriginal path: {}\n\nPress r to restore it,\nd to delete it forever,\nE to empty the whole trash.",
                            entry.name,
                            entry.path.display()
                        ))
                    })
                } else {
                    None
                };

                let content = trash_preview.as_ref().unwrap_or(&self.preview_content);
                let protocol = if in_trash {
                    None
                } else {
                    self.preview_protocol.as_mut()
                };

                self.preview_inner = crate::ui::preview::render(
                    frame,
                    preview_area,
                    content,
                    protocol,
                    colors,
                    self.preview_scroll,
                    self.preview_zoom,
                );
            }
        }

        // The places where the text was found take the place of the
        // preview, so the list of files stays where it is.
        if let Some(results) = self.content_search.as_ref() {
            let area = areas.preview.unwrap_or(areas.current);
            self.preview_inner = crate::ui::content_search::render(frame, area, results, colors);
        }

        // Transient error notice above the status bar.
        if let Some(notice) = self.notice.clone() {
            let notice_area = ratatui::layout::Rect::new(
                area.x,
                area.y + area.height.saturating_sub(2),
                area.width,
                1,
            );
            frame.render_widget(ratatui::widgets::Clear, notice_area);
            frame.render_widget(
                ratatui::widgets::Paragraph::new(ratatui::text::Line::from(
                    ratatui::text::Span::styled(
                        format!(" {notice} "),
                        ratatui::style::Style::default()
                            .bg(ratatui::style::Color::Rgb(247, 118, 142))
                            .fg(ratatui::style::Color::Rgb(26, 27, 38))
                            .add_modifier(ratatui::style::Modifier::BOLD),
                    ),
                ))
                .style(
                    ratatui::style::Style::default().bg(ratatui::style::Color::Rgb(247, 118, 142)),
                ),
                notice_area,
            );
        }

        // Status bar
        let status_area = areas.status;
        let selected_entry = match self.mode {
            AppMode::TrashBrowser => self
                .trash_list_state
                .selected()
                .and_then(|i| self.trash_entries.get(i)),
            _ => self.selected_entry(),
        };
        crate::ui::status_bar::render(
            frame,
            status_area,
            self.mode,
            selected_entry,
            self.clipboard,
            self.clipboard_paths.len(),
            self.marked.len(),
            self.show_hidden,
            self.show_preview,
            self.show_git,
            self.config.ui.show_parent && areas.parent.is_some(),
            self.sort_by,
            self.reverse_sort,
            self.dirs_first,
            &self.search_query,
            self.content_search.as_ref(),
            &self.config.ui.theme,
            colors,
            &self.current_path,
        );

        // Typing prompt replaces the status bar; confirmations float on top.
        match self.mode {
            AppMode::Search => crate::ui::prompt::render_input(
                frame,
                status_area,
                self.mode,
                &self.search_query,
                self.config.ui.active_colors(),
            ),
            AppMode::FindInFiles => crate::ui::prompt::render_input(
                frame,
                status_area,
                self.mode,
                &self.find_buffer,
                self.config.ui.active_colors(),
            ),
            AppMode::Rename => crate::ui::prompt::render_input(
                frame,
                status_area,
                self.mode,
                &self.rename_buffer,
                self.config.ui.active_colors(),
            ),
            AppMode::NewFile | AppMode::NewDir => crate::ui::prompt::render_input(
                frame,
                status_area,
                self.mode,
                &self.new_name_buffer,
                self.config.ui.active_colors(),
            ),
            AppMode::Shell => crate::ui::prompt::render_input(
                frame,
                status_area,
                self.mode,
                &self.shell_buffer,
                self.config.ui.active_colors(),
            ),
            AppMode::GotoPath => crate::ui::prompt::render_input(
                frame,
                status_area,
                self.mode,
                &self.goto_path_buffer,
                self.config.ui.active_colors(),
            ),
            AppMode::Chmod => {
                // The rights of the file are shown in words, so the number
                // that is typed says the same thing.
                let label = self
                    .selected_entry()
                    .map(|entry| {
                        format!(
                            "Permissions ({})",
                            crate::ui::format::format_permissions(entry.permissions)
                        )
                    })
                    .unwrap_or_else(|| "Permissions".to_string());
                crate::ui::prompt::render_input_labeled(
                    frame,
                    status_area,
                    &label,
                    ratatui::style::Color::Yellow,
                    &self.chmod_buffer,
                    self.config.ui.active_colors(),
                );
            }
            AppMode::Symlink => {
                // The prompt names the file the link points at, so the user
                // knows what is being linked.
                let label = self
                    .selected_entry()
                    .map(|entry| format!("Link to {}", entry.name))
                    .unwrap_or_else(|| "Link".to_string());
                crate::ui::prompt::render_input_labeled(
                    frame,
                    status_area,
                    &label,
                    ratatui::style::Color::Cyan,
                    &self.symlink_buffer,
                    self.config.ui.active_colors(),
                );
            }
            AppMode::FileInfo => {
                if let Some(entry) = self.info_entry.as_ref() {
                    crate::ui::info::render(frame, area, entry, self.config.ui.active_colors());
                }
            }
            AppMode::ConfirmDelete => {
                let paths = self.target_paths();
                let (title, message) = if self.config.behavior.use_trash {
                    ("Trash", delete_message(&paths, true))
                } else {
                    ("Delete", delete_message(&paths, false))
                };
                crate::ui::prompt::render_confirm(
                    frame,
                    area,
                    title,
                    &message,
                    self.config.ui.active_colors(),
                    crate::ui::dialog::Kind::Danger,
                );
            }
            AppMode::ConfirmQuit => {
                crate::ui::prompt::render_confirm(
                    frame,
                    area,
                    "Quit",
                    "Quit rfn?",
                    self.config.ui.active_colors(),
                    crate::ui::dialog::Kind::Plain,
                );
            }
            AppMode::ConfirmOverwrite => {
                let message = format!(
                    "{} existing item{} will be replaced. Continue?",
                    self.overwrite_count,
                    if self.overwrite_count == 1 { "" } else { "s" }
                );
                crate::ui::prompt::render_confirm(
                    frame,
                    area,
                    "Overwrite",
                    &message,
                    self.config.ui.active_colors(),
                    crate::ui::dialog::Kind::Danger,
                );
            }
            AppMode::ConfirmPurge => {
                let name = self
                    .trash_list_state
                    .selected()
                    .and_then(|index| self.trash_entries.get(index))
                    .map(|entry| entry.name.clone())
                    .unwrap_or_default();
                crate::ui::prompt::render_confirm(
                    frame,
                    area,
                    "Delete forever",
                    &format!("Delete \"{name}\" permanently? This cannot be undone."),
                    self.config.ui.active_colors(),
                    crate::ui::dialog::Kind::Danger,
                );
            }
            AppMode::ConfirmEmptyTrash => {
                // The number is the number of items that are really there,
                // so the question and the work agree.
                let count = self.trash_entries.len();
                let message = match count {
                    0 => "The trash is already empty.".to_string(),
                    1 => "Delete 1 item permanently? This cannot be undone.".to_string(),
                    count => {
                        format!("Delete {count} items permanently? This cannot be undone.")
                    }
                };
                crate::ui::prompt::render_confirm(
                    frame,
                    area,
                    "Empty trash",
                    &message,
                    self.config.ui.active_colors(),
                    crate::ui::dialog::Kind::Danger,
                );
            }
            AppMode::QueueManager => {
                crate::ui::queue::render(
                    frame,
                    area,
                    &self.queue,
                    &mut self.queue_state,
                    self.queue_running,
                    self.notice.as_deref(),
                    self.config.ui.active_colors(),
                );
            }
            AppMode::ThemePicker => {
                crate::ui::theme_picker::render(
                    frame,
                    areas.current,
                    self.theme_index,
                    &mut self.theme_scroll,
                    &self.config.ui.theme,
                    self.config.ui.active_colors(),
                    &self.config.ui.colors,
                );
            }
            AppMode::BookmarkPicker => {
                crate::ui::bookmarks::render(
                    frame,
                    area,
                    &self.bookmarks,
                    &mut self.bookmark_state,
                    self.config.ui.active_colors(),
                );
            }
            AppMode::Drives => {
                crate::ui::devices::render(
                    frame,
                    area,
                    &self.devices,
                    &mut self.devices_state,
                    self.config.ui.active_colors(),
                );
            }
            _ => {}
        }
    }

    async fn handle_event(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Key(key) => {
                if key.kind != KeyEventKind::Press {
                    return Ok(());
                }

                self.notice = None;

                // A key that a plugin took is given to the plugin before the
                // keys of the user are looked at, so the plugin can use a key
                // that rfn would otherwise use.
                if self.mode == AppMode::Normal
                    && !self.help_visible
                    && let crossterm::event::KeyCode::Char(character) = key.code
                {
                    let plain = key.modifiers.is_empty()
                        || key.modifiers == crossterm::event::KeyModifiers::SHIFT;
                    if plain && let Some(index) = self.plugins.key_owner(character) {
                        self.send_plugin_key(index, character);
                        return Ok(());
                    }
                }

                if self.help_visible {
                    self.handle_help(key).await?;
                    return Ok(());
                }

                match self.mode {
                    AppMode::Normal => self.handle_normal(key).await?,
                    AppMode::Search => self.handle_search(key).await?,
                    AppMode::FindInFiles => self.handle_find_in_files(key).await?,
                    AppMode::SearchResults => self.handle_search_results(key).await?,
                    AppMode::Rename => self.handle_rename(key).await?,
                    AppMode::NewFile => self.handle_new_file(key).await?,
                    AppMode::NewDir => self.handle_new_dir(key).await?,
                    AppMode::ConfirmDelete => self.handle_confirm_delete(key).await?,
                    AppMode::ConfirmQuit => self.handle_confirm_quit(key).await?,
                    AppMode::ConfirmOverwrite => self.handle_confirm_overwrite(key).await?,
                    AppMode::ConfirmPurge => self.handle_confirm_purge(key).await?,
                    AppMode::Visual => self.handle_normal(key).await?,
                    AppMode::TrashBrowser => self.handle_trash(key).await?,
                    AppMode::OpenWith => self.handle_open_with(key).await?,
                    AppMode::Shell => self.handle_shell(key).await?,
                    AppMode::FileInfo => {
                        // Any key closes the window.
                        self.mode = AppMode::Normal;
                        self.info_entry = None;
                    }
                    AppMode::QueueManager => self.handle_queue(key).await?,
                    AppMode::ThemePicker => self.handle_theme_picker(key),
                    AppMode::BookmarkPicker => self.handle_bookmark_picker(key).await?,
                    AppMode::GotoPath => self.handle_goto_path(key).await?,
                    AppMode::Chmod => self.handle_chmod(key).await?,
                    AppMode::Symlink => self.handle_symlink(key).await?,
                    AppMode::Drives => self.handle_drives(key).await?,
                    AppMode::ConfirmEmptyTrash => self.handle_confirm_empty_trash(key).await?,
                }
            }
            Event::Mouse(mouse) => {
                self.handle_mouse(mouse).await?;
            }
            _ => {}
        }
        Ok(())
    }

    async fn handle_mouse(&mut self, mouse: crossterm::event::MouseEvent) -> Result<()> {
        use crossterm::event::{MouseButton, MouseEventKind};

        // The trash browser has its own list, so clicks and scrolling have to
        // work on that list instead of the current directory.
        if self.mode == AppMode::TrashBrowser {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    let inner = self.list_inner;
                    if mouse.row >= inner.y
                        && mouse.row < inner.y + inner.height
                        && mouse.column >= inner.x
                        && mouse.column < inner.x + inner.width
                    {
                        let index = self.trash_list_state.offset() + (mouse.row - inner.y) as usize;
                        if index < self.trash_entries.len() {
                            self.trash_list_state.select(Some(index));
                        }
                    }
                }
                MouseEventKind::ScrollUp => {
                    previous(&mut self.trash_list_state, self.trash_entries.len());
                }
                MouseEventKind::ScrollDown => {
                    next(&mut self.trash_list_state, self.trash_entries.len());
                }
                _ => {}
            }
            return Ok(());
        }

        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                // The parent column on the left holds the folders that are
                // next to the one that is open. A click on a folder there
                // goes to that folder.
                if inside(self.parent_inner, mouse.row, mouse.column) {
                    self.click_parent(mouse.row);
                    return Ok(());
                }

                let inner = self.list_inner;
                if inside(inner, mouse.row, mouse.column) {
                    let index = self.list_state.offset() + (mouse.row - inner.y) as usize;
                    if index < self.display.len() {
                        // Two clicks on the same row in a short time are a
                        // double click. It opens the file or goes into the
                        // folder, the same way the key does.
                        let now = std::time::Instant::now();
                        let double = is_double_click(
                            self.last_click.as_ref(),
                            &self.current_path,
                            index,
                            now,
                        );
                        self.last_click = Some((self.current_path.clone(), index, now));

                        self.list_state.select(Some(index));
                        if self.mode == AppMode::Visual {
                            self.mark_current();
                        }
                        self.request_preview();

                        if double {
                            // The same door as the key: the program of the
                            // user opens the file, not the desktop.
                            self.enter().await?;
                        }
                    }
                }
            }
            MouseEventKind::ScrollUp => {
                self.scroll_with_wheel(mouse.row, mouse.column, -1);
            }
            MouseEventKind::ScrollDown => {
                self.scroll_with_wheel(mouse.row, mouse.column, 1);
            }
            _ => {}
        }
        Ok(())
    }

    /// Go to the folder that was clicked in the parent column.
    ///
    /// The parent column is a window of its own, so the row has to be
    /// counted from the place where the window starts.
    fn click_parent(&mut self, row: u16) {
        let index = self.parent_offset + (row - self.parent_inner.y) as usize;
        let Some(entry) = self.parent_entries.get(index) else {
            return;
        };
        // Only a folder can be entered. A file in the parent column has
        // nothing to go to.
        if !entry.is_dir() {
            return;
        }
        let path = entry.path.clone();
        self.go_to_folder(path);
    }

    /// Scroll with the wheel.
    ///
    /// Over the preview the wheel scrolls the preview, the same way `J`
    /// and `K` do. Over the list of places that were found it moves
    /// through them. Everywhere else it scrolls the list of files.
    fn scroll_with_wheel(&mut self, row: u16, column: u16, direction: i8) {
        if !inside(self.preview_inner, row, column) {
            if direction < 0 {
                previous(&mut self.list_state, self.display.len());
            } else {
                next(&mut self.list_state, self.display.len());
            }
            self.request_preview();
            return;
        }

        // The places that were found have the place of the preview, so the
        // wheel moves through them.
        if self.content_search.is_some() {
            if let Some(results) = self.content_search.as_mut() {
                results.move_by(direction as isize);
            }
            return;
        }

        if direction < 0 {
            self.preview_scroll = self.preview_scroll.saturating_sub(5);
        } else {
            self.preview_scroll += 5;
        }
    }

    async fn handle_normal(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        use crossterm::event::{KeyCode, KeyModifiers};

        if key.code == KeyCode::Esc {
            if self.mode == AppMode::Visual || !self.marked.is_empty() {
                self.clear_marks();
                return Ok(());
            }
            if !self.search_query.is_empty() {
                self.search_query.clear();
                self.rebuild_display();
                self.request_preview();
                return Ok(());
            }
        }

        // Vim-style jump keys that do not need a config entry.
        let page = page_size();
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('u') {
            page_up(&mut self.list_state, self.display.len(), page);
            if self.mode == AppMode::Visual {
                self.mark_current();
            }
            self.request_preview();
            return Ok(());
        }
        match key.code {
            KeyCode::PageDown => {
                page_down(&mut self.list_state, self.display.len(), page);
                if self.mode == AppMode::Visual {
                    self.mark_current();
                }
                self.request_preview();
                return Ok(());
            }
            KeyCode::PageUp => {
                page_up(&mut self.list_state, self.display.len(), page);
                if self.mode == AppMode::Visual {
                    self.mark_current();
                }
                self.request_preview();
                return Ok(());
            }
            KeyCode::Home => {
                go_to_top(&mut self.list_state, self.display.len());
                if self.mode == AppMode::Visual {
                    self.mark_current();
                }
                self.request_preview();
                return Ok(());
            }
            KeyCode::End | KeyCode::Char('G') => {
                go_to_bottom(&mut self.list_state, self.display.len());
                if self.mode == AppMode::Visual {
                    self.mark_current();
                }
                self.request_preview();
                return Ok(());
            }
            KeyCode::Char(c @ '1'..='9') => {
                let index = (c as u8 - b'1') as usize;
                if index < self.tabs.len() {
                    self.switch_tab(index).await?;
                    return Ok(());
                }
            }
            _ => {}
        }

        if let Some(action) = self.key_mapper.get_action(key) {
            match action {
                Action::Quit => {
                    if self.config.behavior.confirm_quit {
                        self.mode = AppMode::ConfirmQuit;
                    } else {
                        self.should_quit = true;
                    }
                }
                Action::Up => {
                    previous(&mut self.list_state, self.display.len());
                    if self.mode == AppMode::Visual {
                        self.mark_current();
                    }
                    self.request_preview();
                }
                Action::Down => {
                    next(&mut self.list_state, self.display.len());
                    if self.mode == AppMode::Visual {
                        self.mark_current();
                    }
                    self.request_preview();
                }
                Action::Left => self.go_parent().await?,
                Action::Right | Action::Enter => self.enter().await?,
                Action::Backspace => self.go_parent().await?,
                Action::Delete => {
                    if self.config.behavior.confirm_delete {
                        // The user comes back to the mode they came from, so
                        // a cancel in the visual mode does not take the
                        // marks away.
                        self.confirm_return_mode = self.mode;
                        self.mode = AppMode::ConfirmDelete;
                    } else {
                        self.delete_selected().await?;
                    }
                }
                Action::Rename => self.start_rename(),
                Action::NewFile => self.mode = AppMode::NewFile,
                Action::NewDir => self.mode = AppMode::NewDir,
                Action::Copy => self.copy_selected(),
                Action::Cut => self.cut_selected(),
                Action::Paste => self.start_paste().await?,
                Action::Search => {
                    self.marked.clear();
                    self.search_query.clear();
                    self.rebuild_display();
                    self.mode = AppMode::Search;
                }
                Action::FindInFiles => {
                    self.find_buffer.clear();
                    self.mode = AppMode::FindInFiles;
                }
                Action::ToggleHidden => {
                    self.show_hidden = !self.show_hidden;
                    self.keep_settings();
                    self.refresh();
                }
                Action::TogglePreview => {
                    self.show_preview = !self.show_preview;
                    self.request_preview();
                }
                Action::ToggleGit => {
                    self.show_git = !self.show_git;
                    if self.show_git {
                        self.request_git_refresh();
                    } else {
                        self.git_root = None;
                        self.git_statuses.clear();
                        for entry in &mut self.entries {
                            entry.git_status = Default::default();
                        }
                        self.rebuild_display();
                    }
                }
                Action::Help => {
                    self.help_visible = !self.help_visible;
                    self.help_scroll = 0;
                }
                Action::Refresh => self.refresh(),
                Action::GotoParent => self.go_parent().await?,
                Action::GotoHome => self.go_home().await?,
                Action::SortCycle => {
                    self.sort_by = self.sort_by.next();
                    self.keep_settings();
                    self.refresh();
                }
                Action::ReverseSort => {
                    self.reverse_sort = !self.reverse_sort;
                    self.keep_settings();
                    self.refresh();
                }
                Action::NewTab => self.new_tab().await,
                Action::CloseTab => self.close_tab().await?,
                Action::NextTab => {
                    if self.tabs.len() > 1 {
                        let next = (self.active_tab + 1) % self.tabs.len();
                        self.switch_tab(next).await?;
                    }
                }
                Action::PrevTab => {
                    if self.tabs.len() > 1 {
                        let prev = if self.active_tab == 0 {
                            self.tabs.len() - 1
                        } else {
                            self.active_tab - 1
                        };
                        self.switch_tab(prev).await?;
                    }
                }
                Action::ToggleVisual => {
                    if self.mode == AppMode::Visual {
                        self.mode = AppMode::Normal;
                    } else {
                        self.mode = AppMode::Visual;
                        self.mark_current();
                    }
                }
                Action::ToggleMark => self.toggle_mark(),
                Action::BulkRename => self.pending_bulk_rename = true,
                Action::PreviewScrollUp => {
                    if self.preview_scroll > 0 {
                        self.preview_scroll = self.preview_scroll.saturating_sub(5);
                    }
                }
                Action::PreviewScrollDown => {
                    self.preview_scroll += 5;
                }
                Action::PreviewZoomIn => {
                    self.preview_zoom = (self.preview_zoom * 1.25).min(4.0);
                    self.request_preview();
                }
                Action::PreviewZoomOut => {
                    self.preview_zoom = (self.preview_zoom / 1.25).max(0.25);
                    self.request_preview();
                }
                Action::PreviewReset => {
                    self.preview_scroll = 0;
                    self.preview_zoom = 1.0;
                    self.request_preview();
                }
                Action::BookmarkAdd => {
                    if !self.bookmarks.contains(&self.current_path) {
                        self.bookmarks.push(self.current_path.clone());
                        self.notice = Some("Bookmark added".to_string());
                    }
                }
                Action::BookmarkJump => {
                    self.mode = AppMode::BookmarkPicker;
                    if self.bookmarks.is_empty() {
                        self.bookmark_state.select(None);
                    } else {
                        self.bookmark_state.select(Some(0));
                    }
                }
                Action::OpenTrash => {
                    self.mode = AppMode::TrashBrowser;
                    self.refresh_trash().await?;
                }
                Action::OpenWith => self.mode = AppMode::OpenWith,
                Action::Shell => {
                    self.mode = AppMode::Shell;
                    self.shell_buffer.clear();
                    self.shell_history_index = 0;
                }
                Action::CopyPath => self.copy_path_to_clipboard().await,
                Action::SelectAll => self.select_all(),
                Action::InvertSelection => self.invert_selection(),
                Action::FileInfo => {
                    self.info_entry = self.selected_entry().cloned();
                    if self.info_entry.is_some() {
                        self.mode = AppMode::FileInfo;
                    }
                }
                Action::QueueManager => {
                    self.mode = AppMode::QueueManager;
                    if self.queue.is_empty() {
                        self.queue_state.select(None);
                    } else {
                        self.queue_state.select(Some(0));
                    }
                }
                Action::ThemePicker => {
                    self.theme_index = crate::config::ColorConfig::picker_list()
                        .iter()
                        .position(|name| *name == self.config.ui.theme)
                        .unwrap_or(0);
                    self.mode = AppMode::ThemePicker;
                }
                Action::GotoPath => {
                    self.goto_path_buffer.clear();
                    self.mode = AppMode::GotoPath;
                }
                Action::Chmod => self.start_chmod(),
                Action::Extract => self.extract_selected().await?,
                Action::ToggleDirsFirst => {
                    // The folders are put first or last right away, so the
                    // user sees the answer without waiting for the disk.
                    self.dirs_first = !self.dirs_first;
                    self.keep_settings();
                    self.sort_entries_now();
                    self.request_preview();
                }
                Action::ToggleParent => {
                    self.config.ui.show_parent = !self.config.ui.show_parent;
                }
                Action::Undo => self.handle_undo().await?,
                Action::HistoryBack => self.history_back(),
                Action::HistoryForward => self.history_forward(),
                Action::Symlink => self.start_symlink(),
                Action::Drives => {
                    self.devices = crate::devices::list().await;
                    self.fix_devices_selection();
                    self.mode = AppMode::Drives;
                }
            }
        }
        Ok(())
    }

    async fn handle_search(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        match key.code {
            crossterm::event::KeyCode::Esc => {
                self.mode = AppMode::Normal;
                self.search_query.clear();
                self.rebuild_display();
                self.request_preview();
            }
            crossterm::event::KeyCode::Enter => {
                self.mode = AppMode::Normal;
            }
            crossterm::event::KeyCode::Backspace => {
                self.search_query.pop();
                self.rebuild_display();
                self.request_preview();
            }
            crossterm::event::KeyCode::Up => {
                previous(&mut self.list_state, self.display.len());
                self.request_preview();
            }
            crossterm::event::KeyCode::Down => {
                next(&mut self.list_state, self.display.len());
                self.request_preview();
            }
            crossterm::event::KeyCode::Char(c) => {
                self.search_query.push(c);
                self.rebuild_display();
                self.request_preview();
            }
            _ => {}
        }
        Ok(())
    }

    /// The text of a search inside the files is being typed.
    async fn handle_find_in_files(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        match key.code {
            crossterm::event::KeyCode::Esc => {
                self.mode = AppMode::Normal;
                self.find_buffer.clear();
            }
            crossterm::event::KeyCode::Enter => {
                let query = self.find_buffer.trim().to_string();
                self.mode = AppMode::Normal;
                self.find_buffer.clear();
                if !query.is_empty() {
                    self.start_content_search(query);
                }
            }
            crossterm::event::KeyCode::Backspace => {
                self.find_buffer.pop();
            }
            crossterm::event::KeyCode::Char(c) => {
                self.find_buffer.push(c);
            }
            _ => {}
        }
        Ok(())
    }

    /// The places where the text was found are on the screen.
    ///
    /// The cursor moves through the places that were found. Every other key
    /// does what it does in the normal mode, so `q` still quits.
    async fn handle_search_results(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        // The cursor moves through the places that were found. The keys are
        // the ones the user configured, so `j` and `k` work as well as the
        // arrow keys.
        if let Some(Action::Up) = self.key_mapper.get_action(key) {
            if let Some(results) = self.content_search.as_mut() {
                results.move_by(-1);
            }
            return Ok(());
        }
        if let Some(Action::Down) = self.key_mapper.get_action(key) {
            if let Some(results) = self.content_search.as_mut() {
                results.move_by(1);
            }
            return Ok(());
        }

        match key.code {
            crossterm::event::KeyCode::Esc => {
                self.close_content_search();
            }
            crossterm::event::KeyCode::Enter => {
                self.open_search_match().await?;
            }
            _ => {
                let mode = self.mode;
                self.mode = AppMode::Normal;
                self.handle_normal(key).await?;
                // The search is still open when the key did not change the
                // mode, so the places that were found stay on the screen.
                if self.mode == AppMode::Normal && mode == AppMode::SearchResults {
                    self.mode = AppMode::SearchResults;
                }
            }
        }
        Ok(())
    }

    /// Close the list of places that were found.
    fn close_content_search(&mut self) {
        self.content_search = None;
        self.mode = AppMode::Normal;
        self.request_preview();
    }

    /// Look for the text in the files of the current folder.
    ///
    /// The work is done in the background, so a big folder does not freeze
    /// the window.
    fn start_content_search(&mut self, query: String) {
        let root = self.current_path.clone();
        let show_hidden = self.show_hidden;

        self.search_generation = self.search_generation.wrapping_add(1);
        let generation = self.search_generation;

        self.content_search = Some(crate::content_search::Results {
            root: root.clone(),
            query: query.clone(),
            running: true,
            ..Default::default()
        });
        self.mode = AppMode::SearchResults;

        let Some(tx) = self.load_tx.clone() else {
            return;
        };

        tokio::spawn(async move {
            let results = crate::content_search::search(&root, &query, show_hidden).await;
            let _ = tx.send(LoadResult::Search {
                generation,
                results,
            });
        });
    }

    /// Go to the file of the place that is on the screen and show the line
    /// where the text was found.
    async fn open_search_match(&mut self) -> Result<()> {
        let Some(results) = self.content_search.as_ref() else {
            return Ok(());
        };
        let Some(found) = results.current().cloned() else {
            return Ok(());
        };

        let full = results.root.join(&found.path);
        let folder = full
            .parent()
            .map(|path| path.to_path_buf())
            .unwrap_or_else(|| results.root.clone());
        let name = full
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();

        // The preview starts at the line where the text was found.
        self.preview_line = Some(found.line.saturating_sub(1));
        self.content_search = None;
        self.mode = AppMode::Normal;

        if folder == self.current_path {
            // The file is in the folder that is on the screen, so only the
            // cursor has to move.
            if let Some(index) = self
                .display
                .iter()
                .position(|place| self.entries[*place].name == name)
            {
                self.list_state.select(Some(index));
            }
            self.request_preview();
            return Ok(());
        }

        // The file is in another folder, so that folder has to be read.
        self.current_path = folder;
        self.keep_selection = Some(name);
        self.search_query.clear();
        self.rebuild_display();
        self.refresh();
        Ok(())
    }

    async fn handle_rename(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        match key.code {
            crossterm::event::KeyCode::Esc => {
                self.mode = AppMode::Normal;
                self.rename_buffer.clear();
            }
            crossterm::event::KeyCode::Enter => {
                if !self.rename_buffer.is_empty() {
                    self.rename_selected(&self.rename_buffer.clone()).await?;
                }
                self.mode = AppMode::Normal;
                self.rename_buffer.clear();
            }
            crossterm::event::KeyCode::Backspace => {
                self.rename_buffer.pop();
            }
            crossterm::event::KeyCode::Char(c) => {
                self.rename_buffer.push(c);
            }
            _ => {}
        }
        Ok(())
    }

    async fn handle_new_file(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        match key.code {
            crossterm::event::KeyCode::Esc => {
                self.mode = AppMode::Normal;
                self.new_name_buffer.clear();
            }
            crossterm::event::KeyCode::Enter => {
                if !self.new_name_buffer.is_empty() {
                    self.create_file(&self.new_name_buffer.clone()).await?;
                }
                self.mode = AppMode::Normal;
                self.new_name_buffer.clear();
            }
            crossterm::event::KeyCode::Backspace => {
                self.new_name_buffer.pop();
            }
            crossterm::event::KeyCode::Char(c) => {
                self.new_name_buffer.push(c);
            }
            _ => {}
        }
        Ok(())
    }

    async fn handle_new_dir(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        match key.code {
            crossterm::event::KeyCode::Esc => {
                self.mode = AppMode::Normal;
                self.new_name_buffer.clear();
            }
            crossterm::event::KeyCode::Enter => {
                if !self.new_name_buffer.is_empty() {
                    self.create_dir(&self.new_name_buffer.clone()).await?;
                }
                self.mode = AppMode::Normal;
                self.new_name_buffer.clear();
            }
            crossterm::event::KeyCode::Backspace => {
                self.new_name_buffer.pop();
            }
            crossterm::event::KeyCode::Char(c) => {
                self.new_name_buffer.push(c);
            }
            _ => {}
        }
        Ok(())
    }

    async fn handle_confirm_delete(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        match key.code {
            crossterm::event::KeyCode::Char('y') | crossterm::event::KeyCode::Char('Y') => {
                self.delete_selected().await?;
                // The marks are gone, so there is nothing left to select.
                self.mode = AppMode::Normal;
            }
            _ => {
                // Nothing was deleted, so the user stays where they were.
                self.mode = self.confirm_return_mode;
            }
        }
        Ok(())
    }

    async fn handle_confirm_quit(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        match key.code {
            crossterm::event::KeyCode::Char('y') | crossterm::event::KeyCode::Char('Y') => {
                self.should_quit = true;
            }
            _ => {
                self.mode = AppMode::Normal;
            }
        }
        Ok(())
    }

    async fn handle_confirm_overwrite(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        match key.code {
            crossterm::event::KeyCode::Char('y') | crossterm::event::KeyCode::Char('Y') => {
                self.mode = AppMode::Normal;
                self.paste(true).await?;
            }
            _ => {
                self.mode = AppMode::Normal;
            }
        }
        Ok(())
    }

    async fn handle_help(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        match key.code {
            crossterm::event::KeyCode::Char('?') | crossterm::event::KeyCode::Esc => {
                self.help_visible = false;
                self.help_scroll = 0;
            }
            crossterm::event::KeyCode::Char('q') => {
                self.should_quit = true;
            }
            crossterm::event::KeyCode::Down | crossterm::event::KeyCode::Char('j') => {
                self.help_scroll = self.help_scroll.saturating_add(1);
            }
            crossterm::event::KeyCode::Up | crossterm::event::KeyCode::Char('k') => {
                self.help_scroll = self.help_scroll.saturating_sub(1);
            }
            crossterm::event::KeyCode::PageDown => {
                self.help_scroll = self.help_scroll.saturating_add(10);
            }
            crossterm::event::KeyCode::PageUp => {
                self.help_scroll = self.help_scroll.saturating_sub(10);
            }
            crossterm::event::KeyCode::Home => {
                self.help_scroll = 0;
            }
            crossterm::event::KeyCode::End => {
                self.help_scroll = self.help_max_scroll;
            }
            _ => {}
        }
        Ok(())
    }

    /// Drop the current listing while a new directory is being read, so the
    /// old files are never shown under the new path.
    fn clear_listing(&mut self) {
        self.entries_generation = self.entries_generation.wrapping_add(1);
        self.entries.clear();
        self.display.clear();
        self.parent_entries.clear();
        self.list_state.select(None);
        *self.list_state.offset_mut() = 0;
        self.preview_content = PreviewContent::none();
        self.preview_protocol = None;
    }

    /// The prompt that asks for a path to go to.
    ///
    /// A folder is opened. A file brings the folder that holds it, with the
    /// file under the cursor. A path that is not there keeps the prompt
    /// open, so the user can change the answer.
    async fn handle_goto_path(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        use crossterm::event::KeyCode;

        match key.code {
            KeyCode::Esc => {
                self.mode = AppMode::Normal;
                self.goto_path_buffer.clear();
            }
            KeyCode::Enter => {
                let text = self.goto_path_buffer.trim().to_string();
                if text.is_empty() {
                    self.mode = AppMode::Normal;
                    self.goto_path_buffer.clear();
                    return Ok(());
                }

                let path = self.resolve_path(&text);

                if path.is_dir() {
                    self.goto_path_buffer.clear();
                    self.mode = AppMode::Normal;
                    self.go_to_folder(path);
                    return Ok(());
                }

                if path.exists() {
                    // A file: the folder that holds it is opened and the
                    // file is put under the cursor.
                    let name = path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("")
                        .to_string();
                    if let Some(parent) = path.parent() {
                        self.goto_path_buffer.clear();
                        self.mode = AppMode::Normal;
                        self.keep_selection = Some(name);
                        self.go_to_folder(parent.to_path_buf());
                    }
                    return Ok(());
                }

                // The path is not there. The prompt stays open, so the
                // answer can be changed.
                self.notice = Some(format!("There is no \"{text}\""));
            }
            KeyCode::Backspace => {
                self.goto_path_buffer.pop();
            }
            KeyCode::Char(character) => {
                self.goto_path_buffer.push(character);
            }
            _ => {}
        }
        Ok(())
    }

    /// The path the user typed, as a path on the disk.
    ///
    /// A `~` is the home folder of the user. A path that is not absolute
    /// is looked for in the folder that is on the screen.
    fn resolve_path(&self, text: &str) -> PathBuf {
        let expanded = if text == "~" {
            dirs::home_dir().unwrap_or_else(|| PathBuf::from(text))
        } else if let Some(rest) = text.strip_prefix("~/") {
            match dirs::home_dir() {
                Some(home) => home.join(rest),
                None => PathBuf::from(text),
            }
        } else {
            PathBuf::from(text)
        };

        if expanded.is_absolute() {
            expanded
        } else {
            self.current_path.join(expanded)
        }
    }

    /// Ask for the name of a link to the file on the screen.
    ///
    /// The name of the file is the start of the answer, so the user only
    /// has to change the part that is different.
    fn start_symlink(&mut self) {
        let Some(entry) = self.selected_entry().cloned() else {
            self.notice = Some("There is no file on the screen".to_string());
            return;
        };
        self.symlink_buffer = format!("{}-link", entry.name);
        self.mode = AppMode::Symlink;
    }

    /// The prompt that asks for the name of a link.
    async fn handle_symlink(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        use crossterm::event::KeyCode;

        match key.code {
            KeyCode::Esc => {
                self.mode = AppMode::Normal;
                self.symlink_buffer.clear();
            }
            KeyCode::Enter => {
                let name = self.symlink_buffer.trim().to_string();
                if name.is_empty() || name.contains('/') {
                    self.notice = Some("That is not a valid name".to_string());
                    return Ok(());
                }
                self.make_symlink(&name);
            }
            KeyCode::Backspace => {
                self.symlink_buffer.pop();
            }
            KeyCode::Char(character) => {
                self.symlink_buffer.push(character);
            }
            _ => {}
        }
        Ok(())
    }

    /// Make a link to the file on the screen.
    ///
    /// The link points at the file with the full path, unless the file is
    /// in the same folder: then the name of the file is enough, and the
    /// link still works when the folder is moved.
    fn make_symlink(&mut self, name: &str) {
        let Some(entry) = self.selected_entry().cloned() else {
            self.mode = AppMode::Normal;
            self.symlink_buffer.clear();
            return;
        };
        let link = self.current_path.join(name);
        if link == entry.path {
            self.mode = AppMode::Normal;
            self.symlink_buffer.clear();
            self.notice = Some("A file cannot be a link to itself".to_string());
            return;
        }
        // A link over an existing file would throw it away, so it is
        // refused instead.
        if link.exists() || std::fs::symlink_metadata(&link).is_ok() {
            self.mode = AppMode::Normal;
            self.symlink_buffer.clear();
            self.notice = Some(format!("\"{name}\" already exists"));
            return;
        }

        let target = if entry.path.parent() == Some(self.current_path.as_path()) {
            PathBuf::from(&entry.name)
        } else {
            entry.path.clone()
        };

        match std::os::unix::fs::symlink(&target, &link) {
            Ok(()) => {
                self.mode = AppMode::Normal;
                self.symlink_buffer.clear();
                self.notice = Some(format!("\"{name}\" now points at {}", entry.name));
                // The link can be taken back, so it is remembered.
                self.push_undo(crate::undo::Entry {
                    step: crate::undo::Step::Symlink {
                        path: link,
                        target: entry.path.clone(),
                    },
                });
                self.refresh();
            }
            Err(error) => {
                self.notice = Some(format!("Could not make the link: {error}"));
            }
        }
    }

    /// Ask for new permissions for the file on the screen.
    ///
    /// The permissions of the file are the start of the answer, so one
    /// digit can be changed and the rest left alone.
    fn start_chmod(&mut self) {
        let Some(entry) = self.selected_entry() else {
            self.notice = Some("There is no file on the screen".to_string());
            return;
        };
        self.chmod_buffer = format!("{:03o}", entry.permissions & 0o777);
        self.mode = AppMode::Chmod;
    }

    /// The prompt that asks for the permissions of a file.
    async fn handle_chmod(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        use crossterm::event::KeyCode;

        match key.code {
            KeyCode::Esc => {
                self.mode = AppMode::Normal;
                self.chmod_buffer.clear();
            }
            KeyCode::Enter => {
                let text = self.chmod_buffer.trim().to_string();
                let Some(mode) = parse_mode(&text) else {
                    self.notice = Some(format!(
                        "\"{text}\" is not a mode — use three or four digits, like 755"
                    ));
                    return Ok(());
                };

                let Some(entry) = self.selected_entry().cloned() else {
                    self.mode = AppMode::Normal;
                    self.chmod_buffer.clear();
                    return Ok(());
                };

                match set_permissions(&entry.path, mode) {
                    Ok(()) => {
                        self.mode = AppMode::Normal;
                        self.chmod_buffer.clear();
                        self.notice = Some(format!(
                            "{} is now {} ({:o})",
                            entry.name,
                            crate::ui::format::format_permissions(mode),
                            mode
                        ));
                        self.refresh();
                    }
                    Err(error) => {
                        self.notice = Some(format!("Could not change the permissions: {error}"));
                    }
                }
            }
            KeyCode::Backspace => {
                self.chmod_buffer.pop();
            }
            KeyCode::Char(character) if character.is_ascii_digit() => {
                // A mode has three digits, or four with the bit of the
                // set-user-id in front.
                if self.chmod_buffer.len() < 4 {
                    self.chmod_buffer.push(character);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Unpack the archive that is on the screen.
    ///
    /// The content goes into a new folder next to the archive. Nothing that
    /// is already there is touched.
    async fn extract_selected(&mut self) -> Result<()> {
        let Some(entry) = self.selected_entry().cloned() else {
            self.notice = Some("There is no file on the screen".to_string());
            return Ok(());
        };

        if crate::extract::kind_of(&entry.path).is_none() {
            self.notice = Some(format!(
                "{} is not an archive that can be unpacked",
                entry.name
            ));
            return Ok(());
        }

        let path = entry.path.clone();
        let name = entry.name.clone();
        // The work is done in the background, so a big archive does not
        // freeze the window.
        let result = tokio::task::spawn_blocking(move || crate::extract::extract(&path)).await;

        match result {
            Ok(Ok(target)) => {
                self.notice = Some(format!("{name} was unpacked into {}", target.display()));
                self.refresh();
            }
            Ok(Err(error)) => {
                self.notice = Some(format!("Could not unpack {name}: {error}"));
            }
            Err(_) => {
                self.notice = Some(format!("Could not unpack {name}"));
            }
        }
        Ok(())
    }

    async fn enter(&mut self) -> Result<()> {
        if let Some(entry) = self.selected_entry().cloned() {
            // Follow symlinks to directories when entering.
            if entry.path.is_dir() {
                self.go_to_folder(entry.path);
            } else if let Err(error) = self.open_file(&entry).await {
                self.notice = Some(format!("Could not open file: {error}"));
            }
        }
        Ok(())
    }

    /// Open a file.
    ///
    /// Without a program of the user, the desktop of the system opens the
    /// file. With one, that program opens the text files and the desktop
    /// opens the rest: a picture is better shown by the program that knows
    /// how to show it.
    async fn open_file(&mut self, entry: &FileEntry) -> Result<()> {
        self.plugins.emit(
            "open",
            serde_json::json!({
                "cwd": self.current_path.display().to_string(),
                "name": entry.name,
                "path": entry.path.display().to_string(),
            }),
        );

        let command = self.config.behavior.open_command.trim();

        // The desktop opens the file when the user did not choose a program.
        if command.is_empty() || !is_text_file(entry) {
            opener::open(&entry.path)?;
            return Ok(());
        }

        if self.config.behavior.open_in_terminal {
            // The program needs this terminal, so it is run when the event
            // loop has the terminal in its hands.
            self.pending_open = Some(entry.path.clone());
            return Ok(());
        }

        // The program is started in the background, so a program with a
        // window of its own does not freeze rfn.
        let mut words = command.split_whitespace();
        let program = words.next().unwrap_or("true");
        let mut child = tokio::process::Command::new(program);
        for word in words {
            child.arg(word);
        }
        child.arg(&entry.path);
        child.spawn()?;
        Ok(())
    }

    /// The program that opens a file in this terminal.
    ///
    /// When the user did not choose one, `$VISUAL` and `$EDITOR` are used.
    fn terminal_open_command(&self) -> String {
        let command = self.config.behavior.open_command.trim();
        if !command.is_empty() {
            return command.to_string();
        }
        std::env::var("VISUAL")
            .or_else(|_| std::env::var("EDITOR"))
            .unwrap_or_else(|_| "vi".to_string())
    }

    /// Run a program in this terminal and wait until it is closed.
    ///
    /// The terminal is given to the program and taken back afterwards, so
    /// an editor like nvim can work in it.
    async fn open_in_terminal(
        &mut self,
        terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
        path: &Path,
    ) -> Result<()> {
        let command = self.terminal_open_command();
        let mut words = command.split_whitespace();
        let program = words.next().unwrap_or("vi").to_string();
        let mut args: Vec<std::ffi::OsString> = words.map(std::ffi::OsString::from).collect();
        args.push(path.as_os_str().to_os_string());
        self.run_in_terminal(terminal, std::ffi::OsStr::new(&program), &args)
            .await
    }

    /// Run a program in this terminal and wait until it is closed.
    ///
    /// The terminal is given to the program and taken back afterwards, so
    /// an editor like nvim can work in it.
    async fn run_in_terminal(
        &mut self,
        terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
        program: &std::ffi::OsStr,
        args: &[std::ffi::OsString],
    ) -> Result<()> {
        disable_raw_mode()?;
        execute!(
            terminal.backend_mut(),
            LeaveAlternateScreen,
            DisableMouseCapture
        )?;
        terminal.show_cursor()?;

        let mut child = tokio::process::Command::new(program);
        for arg in args {
            child.arg(arg);
        }
        let status = child.status().await;

        enable_raw_mode()?;
        execute!(
            terminal.backend_mut(),
            EnterAlternateScreen,
            EnableMouseCapture
        )?;
        terminal.clear()?;

        match status {
            Ok(status) if !status.success() => {
                self.notice = Some(format!(
                    "The program stopped with {}",
                    status.code().unwrap_or(-1)
                ));
            }
            Ok(_) => {}
            Err(error) => {
                self.notice = Some(format!("The program did not start: {error}"));
            }
        }
        Ok(())
    }

    async fn go_parent(&mut self) -> Result<()> {
        if let Some(parent) = self.current_path.parent().map(Path::to_path_buf) {
            self.go_to_folder(parent);
        }
        Ok(())
    }

    async fn go_home(&mut self) -> Result<()> {
        if let Some(home) = dirs::home_dir() {
            self.go_to_folder(home);
        }
        Ok(())
    }

    /// Open another folder.
    ///
    /// The folder is written down in the history, so `[` and `]` can walk
    /// through the folders the user was in.
    fn go_to_folder(&mut self, path: PathBuf) {
        self.clear_marks();
        self.current_path = path;
        self.search_query.clear();
        self.clear_listing();
        self.remember_folder();
        self.refresh();
    }

    /// Write the folder that is open now into the history.
    ///
    /// The same folder twice in a row is not written down twice, and the way
    /// forward is dropped when the user goes to a new folder.
    fn remember_folder(&mut self) {
        // The folder is already the last one and the user is standing at
        // the end of the list: there is nothing to write down.
        if self.history_index + 1 == self.history.len()
            && self.history.last() == Some(&self.current_path)
        {
            return;
        }
        // The user went back and then to a folder of their own: the way
        // forward is gone, exactly like in a browser.
        self.history.truncate(self.history_index + 1);
        self.history.push(self.current_path.clone());
        self.history_index = self.history.len() - 1;
        // The list does not grow forever.
        while self.history.len() > MAX_HISTORY {
            self.history.remove(0);
            self.history_index -= 1;
        }
    }

    /// Go back to the folder before this one.
    fn history_back(&mut self) {
        if self.history_index == 0 {
            self.notice = Some("There is no folder before this one".to_string());
            return;
        }
        self.history_index -= 1;
        let path = self.history[self.history_index].clone();
        self.open_history_folder(path);
    }

    /// Go forward to the folder after this one.
    fn history_forward(&mut self) {
        if self.history_index + 1 >= self.history.len() {
            self.notice = Some("There is no folder after this one".to_string());
            return;
        }
        self.history_index += 1;
        let path = self.history[self.history_index].clone();
        self.open_history_folder(path);
    }

    /// Open a folder from the history.
    ///
    /// The folder is not written into the history again: the user is already
    /// standing on that place of the list.
    fn open_history_folder(&mut self, path: PathBuf) {
        self.clear_marks();
        self.current_path = path;
        self.search_query.clear();
        self.clear_listing();
        self.refresh();
    }

    fn start_rename(&mut self) {
        let entry = self.selected_entry().cloned();
        if let Some(entry) = entry {
            self.rename_buffer = entry.name.clone();
            self.mode = AppMode::Rename;
        }
    }

    async fn rename_selected(&mut self, new_name: &str) -> Result<()> {
        if let Some(entry) = self.selected_entry().cloned() {
            if new_name.is_empty() || new_name.contains('/') {
                self.notice = Some("That is not a valid name".to_string());
                return Ok(());
            }
            let new_path = entry.path.with_file_name(new_name);
            // Renaming over an existing file would throw its content away,
            // so it is refused instead.
            if new_path != entry.path && new_path.exists() {
                self.notice = Some(format!("\"{new_name}\" already exists"));
                return Ok(());
            }
            if let Err(error) = tokio::fs::rename(&entry.path, &new_path).await {
                self.notice = Some(format!("Rename failed: {error}"));
                return Ok(());
            }
            // The rename can be taken back, so it is remembered.
            self.push_undo(crate::undo::Entry {
                step: crate::undo::Step::Rename {
                    from: entry.path.clone(),
                    to: new_path,
                },
            });
            self.refresh();
        }
        Ok(())
    }

    async fn create_file(&mut self, name: &str) -> Result<()> {
        let path = self.current_path.join(name);
        // create_new never truncates an existing file.
        match tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await
        {
            Ok(_) => {}
            Err(error) => {
                self.notice = Some(if error.kind() == std::io::ErrorKind::AlreadyExists {
                    format!("\"{name}\" already exists")
                } else {
                    format!("Could not create file: {error}")
                });
                return Ok(());
            }
        }
        // The new file is empty, so it can be taken back as long as nobody
        // has put something into it.
        self.push_undo(crate::undo::Entry {
            step: crate::undo::Step::NewFile { path: path.clone() },
        });
        self.refresh();
        Ok(())
    }

    async fn create_dir(&mut self, name: &str) -> Result<()> {
        let path = self.current_path.join(name);
        if let Err(error) = tokio::fs::create_dir(&path).await {
            self.notice = Some(format!("Could not create directory: {error}"));
            return Ok(());
        }
        // The new folder can be taken back as long as it is still empty.
        self.push_undo(crate::undo::Entry {
            step: crate::undo::Step::NewFolder { path: path.clone() },
        });
        self.refresh();
        Ok(())
    }

    fn copy_selected(&mut self) {
        let paths = self.target_paths();
        if paths.is_empty() {
            return;
        }
        self.clipboard = ClipboardOp::Copy;
        self.clipboard_paths = paths;
        self.notice = Some(format!(
            "Yanked {} item(s) — p to paste, Q to view the queue",
            self.clipboard_paths.len()
        ));
        self.clear_marks();
    }

    fn cut_selected(&mut self) {
        let paths = self.target_paths();
        if paths.is_empty() {
            return;
        }
        self.clipboard = ClipboardOp::Cut;
        self.clipboard_paths = paths;
        self.notice = Some(format!(
            "Cut {} item(s) — p to move, Q to view the queue",
            self.clipboard_paths.len()
        ));
        self.clear_marks();
    }

    async fn start_paste(&mut self) -> Result<()> {
        if self.clipboard == ClipboardOp::None || self.clipboard_paths.is_empty() {
            self.notice = Some("Nothing to paste — yank with y or x first".to_string());
            return Ok(());
        }

        let mut conflicts = 0;
        for src in &self.clipboard_paths {
            let Some(file_name) = src.file_name() else {
                continue;
            };
            let dst = self.current_path.join(file_name);
            if dst == *src {
                self.notice = Some("Source and destination are the same file".to_string());
                return Ok(());
            }
            if dst.exists() {
                conflicts += 1;
            }
        }

        if conflicts > 0 {
            self.overwrite_count = conflicts;
            self.mode = AppMode::ConfirmOverwrite;
        } else {
            self.paste(false).await?;
        }
        Ok(())
    }

    /// Turn the clipboard into real transfer tasks. The tasks are queued and a
    /// worker starts immediately, so pasting a huge directory no longer freezes
    /// the interface. `Q` shows live progress.
    async fn paste(&mut self, overwrite: bool) -> Result<()> {
        let op = match self.clipboard {
            ClipboardOp::Copy => "copy",
            ClipboardOp::Cut => "move",
            ClipboardOp::None => return Ok(()),
        };

        let mut added = 0usize;
        for src in &self.clipboard_paths {
            let Some(file_name) = src.file_name() else {
                continue;
            };
            let dst = self.current_path.join(file_name);
            if dst == *src {
                self.notice = Some("Source and destination are the same file".to_string());
                continue;
            }
            self.queue.push(QueueItem {
                id: self.next_queue_id,
                op: op.to_string(),
                src: src.clone(),
                dst,
                status: QueueStatus::Pending,
                overwrite,
                error: None,
                bytes_done: 0,
                bytes_total: 0,
            });
            self.next_queue_id += 1;
            added += 1;
        }

        if added > 0 {
            self.notice = Some(format!(
                "Queued {added} {} task(s) — Q to watch progress",
                if op == "copy" { "copy" } else { "move" }
            ));
            self.clipboard = ClipboardOp::None;
            self.clipboard_paths.clear();
            self.marked.clear();
            // The tasks are written down before the worker starts, so a
            // task that is running is not lost if rfn stops.
            save_queue(&self.queue);
            self.start_queue();
        } else {
            save_queue(&self.queue);
        }
        Ok(())
    }

    /// Spawn the background worker for every pending or failed task.
    fn start_queue(&mut self) {
        if self.queue_running {
            return;
        }

        let tasks: Vec<(u64, QueueItem)> = self
            .queue
            .iter()
            .filter(|item| matches!(item.status, QueueStatus::Pending | QueueStatus::Failed))
            .map(|item| (item.id, item.clone()))
            .collect();
        if tasks.is_empty() {
            return;
        }

        for (id, _) in &tasks {
            if let Some(item) = self.queue.iter_mut().find(|item| item.id == *id) {
                item.status = QueueStatus::Running;
                item.error = None;
            }
        }

        let (tx, rx) = mpsc::unbounded_channel();
        self.queue_rx = Some(rx);
        self.queue_running = true;

        tokio::spawn(async move {
            for (id, item) in tasks {
                // The progress is told to the interface as the work goes,
                // so a big copy is not the same as a small one.
                let progress_tx = tx.clone();
                let mut last_sent = 0u64;
                let mut report = move |done: u64, total: u64| {
                    // Only a message every few hundred kilobytes, so a
                    // folder with many small files does not drown the
                    // interface in messages.
                    if done == 0 || done == total || done.saturating_sub(last_sent) >= 256 * 1024 {
                        last_sent = done;
                        let _ = progress_tx.send(QueueEvent::Progress { id, done, total });
                    }
                };
                let result = execute_queue_item(&item, &mut report).await;
                // What the copy looks like is written down here, in the
                // worker, so a big tree does not freeze the screen. The undo
                // needs it to know that the copy was not changed later.
                let mark = match (&result, item.op.as_str()) {
                    (Ok(()), "copy") => Some(crate::undo::Mark::of(&item.dst)),
                    _ => None,
                };
                let _ = tx.send(QueueEvent::Finished { id, result, mark });
            }
            let _ = tx.send(QueueEvent::AllDone);
        });
    }

    async fn handle_queue_event(&mut self, event: QueueEvent) -> Result<()> {
        match event {
            QueueEvent::Finished { id, result, mark } => {
                // Look the task up by id: the list may have been reordered or
                // shortened while the worker was busy.
                let mut finished: Option<(String, PathBuf, PathBuf)> = None;
                if let Some(item) = self.queue.iter_mut().find(|item| item.id == id) {
                    match result {
                        Ok(()) => {
                            item.status = QueueStatus::Done;
                            item.error = None;
                            item.bytes_done = item.bytes_total;
                            finished = Some((item.op.clone(), item.src.clone(), item.dst.clone()));
                        }
                        Err(error) => {
                            item.status = QueueStatus::Failed;
                            item.error = Some(error);
                        }
                    }
                }

                // A copy or a move can be taken back, so it goes on the
                // undo stack now that the work is really done. A task that
                // never ran is never remembered.
                if let Some((op, src, dst)) = finished {
                    if op == "copy" {
                        let mark = mark.unwrap_or_else(|| crate::undo::Mark::of(&dst));
                        self.push_undo(crate::undo::Entry {
                            step: crate::undo::Step::Copied { dst, mark },
                        });
                    } else if op == "move" {
                        self.push_undo(crate::undo::Entry {
                            step: crate::undo::Step::Moved { from: src, to: dst },
                        });
                    }
                }
            }
            QueueEvent::Progress { id, done, total } => {
                // The task may have been taken out of the list while the
                // worker was busy, so it is looked up by id.
                if let Some(item) = self.queue.iter_mut().find(|item| item.id == id) {
                    item.bytes_done = done;
                    item.bytes_total = total;
                }
            }
            QueueEvent::AllDone => {
                self.queue_running = false;
                self.queue_rx = None;
                let done = self
                    .queue
                    .iter()
                    .filter(|item| item.status == QueueStatus::Done)
                    .count();
                let failed = self
                    .queue
                    .iter()
                    .filter(|item| item.status == QueueStatus::Failed)
                    .count();
                self.notice = Some(if failed == 0 {
                    format!("Queue finished: {done} task(s) completed")
                } else {
                    format!("Queue finished: {done} done, {failed} failed — Q to inspect")
                });
                save_queue(&self.queue);
                self.refresh();

                // The user asked to take something back while the work was
                // still going. Now the work is done, so the step is on the
                // stack and the request can be done.
                if self.undo_after_queue {
                    self.undo_after_queue = false;
                    // Only the work itself is taken back. If the work failed
                    // there is no step for it, and something else the user
                    // did in the meantime is not thrown away.
                    let work = self.undo_stack.iter().rposition(|entry| {
                        matches!(
                            entry.step,
                            crate::undo::Step::Copied { .. } | crate::undo::Step::Moved { .. }
                        )
                    });
                    match work {
                        Some(position) => self.undo_at(position).await?,
                        None => {
                            self.notice = Some(
                                "The work did not finish, so there is nothing to take back"
                                    .to_string(),
                            );
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Hand every marked file name to $EDITOR, then apply the edited lines as
    /// renames. The terminal is restored to the shell while the editor runs.
    async fn bulk_rename(
        &mut self,
        terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    ) -> Result<()> {
        let paths = self.target_paths();
        if paths.is_empty() {
            return Ok(());
        }

        let mut names = Vec::with_capacity(paths.len());
        for path in &paths {
            match path.file_name().and_then(|name| name.to_str()) {
                Some(name) if !name.contains('\n') => names.push(name.to_string()),
                _ => {
                    self.notice = Some("Bulk rename: unsupported file name".to_string());
                    return Ok(());
                }
            }
        }

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0);
        let temp_path =
            std::env::temp_dir().join(format!("rfn-rename-{}-{stamp}.txt", std::process::id()));

        if let Err(error) = tokio::fs::write(&temp_path, format!("{}\n", names.join("\n"))).await {
            self.notice = Some(format!("Bulk rename: {error}"));
            return Ok(());
        }

        disable_raw_mode()?;
        execute!(
            terminal.backend_mut(),
            LeaveAlternateScreen,
            DisableMouseCapture
        )?;
        terminal.show_cursor()?;

        let editor = std::env::var("VISUAL")
            .or_else(|_| std::env::var("EDITOR"))
            .unwrap_or_else(|_| "vi".to_string());
        let status = tokio::process::Command::new("sh")
            .arg("-c")
            .arg(format!("exec {editor} \"$1\""))
            .arg("sh")
            .arg(&temp_path)
            .status()
            .await;

        enable_raw_mode()?;
        execute!(
            terminal.backend_mut(),
            EnterAlternateScreen,
            EnableMouseCapture
        )?;
        terminal.clear()?;

        let status = match status {
            Ok(status) => status,
            Err(error) => {
                let _ = tokio::fs::remove_file(&temp_path).await;
                self.notice = Some(format!("Bulk rename: could not start editor: {error}"));
                return Ok(());
            }
        };

        if !status.success() {
            let _ = tokio::fs::remove_file(&temp_path).await;
            self.notice = Some(format!("Bulk rename: editor exited with {status}"));
            return Ok(());
        }

        let edited = match tokio::fs::read_to_string(&temp_path).await {
            Ok(text) => text,
            Err(error) => {
                self.notice = Some(format!("Bulk rename: {error}"));
                return Ok(());
            }
        };
        let _ = tokio::fs::remove_file(&temp_path).await;

        let new_names: Vec<&str> = edited.lines().collect();
        if new_names.len() != paths.len() {
            self.notice = Some(format!(
                "Bulk rename: expected {} lines, got {}",
                paths.len(),
                new_names.len()
            ));
            return Ok(());
        }

        for name in &new_names {
            if name.is_empty() || *name == "." || *name == ".." || name.contains('/') {
                self.notice = Some(format!("Bulk rename: invalid name \"{name}\""));
                return Ok(());
            }
        }

        let mut finals = HashSet::new();
        for name in &new_names {
            if !finals.insert(*name) {
                self.notice = Some(format!("Bulk rename: duplicate name \"{name}\""));
                return Ok(());
            }
        }

        let sources: HashSet<&Path> = paths.iter().map(PathBuf::as_path).collect();
        let mut changes: Vec<(PathBuf, PathBuf)> = Vec::new();
        for (source, new_name) in paths.iter().zip(&new_names) {
            let current_name = source.file_name().and_then(|name| name.to_str());
            if current_name == Some(*new_name) {
                continue;
            }
            let destination = source.with_file_name(new_name);
            if destination.exists() && !sources.contains(destination.as_path()) {
                self.notice = Some(format!("Bulk rename: \"{new_name}\" already exists"));
                return Ok(());
            }
            changes.push((source.clone(), destination));
        }

        if changes.is_empty() {
            self.notice = Some("Bulk rename: no names changed".to_string());
            return Ok(());
        }

        // Stage every source under a temporary name first so swaps and
        // rotations (a -> b, b -> a) do not collide.
        let mut staged: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::new();
        for (index, (source, destination)) in changes.iter().enumerate() {
            let temporary =
                source.with_file_name(format!(".rfn-rename-{}-{index}", std::process::id()));
            if let Err(error) = tokio::fs::rename(source, &temporary).await {
                for (temporary, source, _) in staged.iter().rev() {
                    let _ = tokio::fs::rename(temporary, source).await;
                }
                self.notice = Some(format!("Bulk rename failed: {error}"));
                self.refresh();
                return Ok(());
            }
            staged.push((temporary, source.clone(), destination.clone()));
        }

        let mut failure = None;
        for (index, (temporary, source, destination)) in staged.iter().enumerate() {
            if let Err(error) = tokio::fs::rename(temporary, destination).await {
                let _ = tokio::fs::rename(temporary, source).await;
                for (other_index, (temporary, source, destination)) in
                    staged.iter().enumerate().rev()
                {
                    if other_index < index {
                        let _ = tokio::fs::rename(destination, source).await;
                    } else if other_index > index {
                        let _ = tokio::fs::rename(temporary, source).await;
                    }
                }
                failure = Some(error);
                break;
            }
        }

        if let Some(error) = failure {
            self.notice = Some(format!("Bulk rename failed: {error}"));
        }

        self.clear_marks();
        self.refresh();
        Ok(())
    }

    async fn handle_trash(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        use crossterm::event::KeyCode;

        if key.code == KeyCode::Esc {
            self.mode = AppMode::Normal;
            self.trash_entries.clear();
            self.trash_items.clear();
            return Ok(());
        }

        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                previous(&mut self.trash_list_state, self.trash_entries.len());
            }
            KeyCode::Down | KeyCode::Char('j') => {
                next(&mut self.trash_list_state, self.trash_entries.len());
            }
            KeyCode::Home => {
                self.trash_list_state.select(Some(0));
                *self.trash_list_state.offset_mut() = 0;
            }
            KeyCode::End => {
                if !self.trash_entries.is_empty() {
                    self.trash_list_state
                        .select(Some(self.trash_entries.len() - 1));
                }
            }
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => {
                // Jump to the folder the file was deleted from.
                if let Some(entry) = self
                    .trash_list_state
                    .selected()
                    .and_then(|index| self.trash_entries.get(index))
                {
                    let original = entry.path.clone();
                    match original.parent() {
                        Some(parent) if parent.is_dir() => {
                            self.mode = AppMode::Normal;
                            self.trash_entries.clear();
                            self.trash_items.clear();
                            self.go_to_folder(parent.to_path_buf());
                            return Ok(());
                        }
                        _ => {
                            self.notice = Some(format!(
                                "Deleted from {} (the folder is gone)",
                                original.display()
                            ));
                        }
                    }
                }
            }
            KeyCode::Char('r') => {
                let Some(item) = self.selected_trash_item().cloned() else {
                    return Ok(());
                };
                use crate::trash_os::restore_all;
                match restore_all(std::iter::once(item)) {
                    Ok(()) => {
                        self.notice = Some("Restored".to_string());
                        self.refresh_trash().await?;
                    }
                    Err(error) => {
                        self.notice = Some(format!("Restore failed: {error}"));
                    }
                }
            }
            KeyCode::Delete | KeyCode::Char('d') if self.selected_trash_item().is_some() => {
                self.mode = AppMode::ConfirmPurge;
            }
            KeyCode::Char('E') => {
                if self.trash_entries.is_empty() {
                    self.notice = Some("The trash is already empty".to_string());
                } else {
                    self.mode = AppMode::ConfirmEmptyTrash;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Delete everything in the trash. This cannot be undone, so it asks
    /// first.
    async fn handle_confirm_empty_trash(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        use crate::trash_os::purge_all;
        use crossterm::event::KeyCode;

        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.mode = AppMode::TrashBrowser;

                // The items of the list are the ones that are deleted, so
                // the number in the question is the number that is done.
                let items = std::mem::take(&mut self.trash_items);
                let count = items.len();
                if count == 0 {
                    self.notice = Some("The trash is already empty".to_string());
                    return Ok(());
                }

                match purge_all(items) {
                    Ok(()) => {
                        self.notice = Some(format!(
                            "Deleted {} item{} from the trash",
                            count,
                            if count == 1 { "" } else { "s" }
                        ));
                    }
                    Err(error) => {
                        self.notice = Some(format!("Could not empty the trash: {error}"));
                    }
                }
                self.refresh_trash().await?;
            }
            _ => {
                self.mode = AppMode::TrashBrowser;
            }
        }
        Ok(())
    }

    /// Permanent deletion of a trash item. This cannot be undone, so it asks
    /// first.
    async fn handle_confirm_purge(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        use crate::trash_os::purge_all;
        use crossterm::event::KeyCode;

        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.mode = AppMode::TrashBrowser;
                if let Some(item) = self.selected_trash_item().cloned() {
                    match purge_all(std::iter::once(item)) {
                        Ok(()) => {
                            self.notice = Some("Deleted permanently".to_string());
                        }
                        Err(error) => {
                            self.notice = Some(format!("Could not delete: {error}"));
                        }
                    }
                    self.refresh_trash().await?;
                }
            }
            _ => {
                self.mode = AppMode::TrashBrowser;
            }
        }
        Ok(())
    }

    async fn handle_open_with(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        use crossterm::event::KeyCode;

        if key.code == KeyCode::Esc {
            self.mode = AppMode::Normal;
            self.open_with_buffer.clear();
            return Ok(());
        }

        match key.code {
            KeyCode::Char(c) => {
                self.open_with_buffer.push(c);
            }
            KeyCode::Backspace => {
                self.open_with_buffer.pop();
            }
            KeyCode::Enter => {
                let entry = self.selected_entry().cloned();
                if let Some(entry) = entry {
                    let cmd = self.open_with_buffer.clone();
                    self.open_with_buffer.clear();
                    self.mode = AppMode::Normal;
                    disable_raw_mode()?;
                    execute!(std::io::stdout(), LeaveAlternateScreen, DisableMouseCapture)?;
                    // The name of the file is handed over as an argument
                    // and not as part of the command. A file called
                    // `$(rm -rf ~)` is then just a name and not a command.
                    let status = tokio::process::Command::new("sh")
                        .arg("-c")
                        .arg(format!("exec {} \"$1\"", cmd))
                        .arg("rfn-open-with")
                        .arg(entry.path.as_os_str())
                        .status()
                        .await;
                    enable_raw_mode()?;
                    execute!(std::io::stdout(), EnterAlternateScreen, EnableMouseCapture)?;
                    if let Err(e) = status {
                        self.notice = Some(format!("Open with failed: {e}"));
                    }
                } else {
                    self.open_with_buffer.clear();
                    self.mode = AppMode::Normal;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The shell prompt. The command runs in the folder that is on the
    /// screen.
    async fn handle_shell(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        use crossterm::event::KeyCode;

        match key.code {
            KeyCode::Esc => {
                self.mode = AppMode::Normal;
                self.shell_buffer.clear();
            }
            KeyCode::Enter => {
                let command = self.shell_buffer.trim().to_string();
                self.shell_buffer.clear();
                self.mode = AppMode::Normal;

                if command.is_empty() {
                    return Ok(());
                }

                // The command is remembered, so it can be called again.
                self.shell_history.retain(|old| old != &command);
                self.shell_history.insert(0, command.clone());
                self.shell_history_index = 0;

                self.run_in_shell(&command).await?;
            }
            KeyCode::Backspace => {
                self.shell_buffer.pop();
            }
            KeyCode::Up => {
                self.show_older_command();
            }
            KeyCode::Down => {
                self.show_newer_command();
            }
            KeyCode::Char(character) => {
                self.shell_buffer.push(character);
            }
            _ => {}
        }
        Ok(())
    }

    /// Show the command that was run before.
    fn show_older_command(&mut self) {
        if self.shell_history.is_empty() {
            return;
        }
        if self.shell_history_index + 1 < self.shell_history.len() {
            self.shell_history_index += 1;
        }
        self.shell_buffer = self.shell_history[self.shell_history_index].clone();
    }

    /// Show the command that was run after the one on the screen.
    fn show_newer_command(&mut self) {
        if self.shell_history.is_empty() || self.shell_history_index == 0 {
            self.shell_history_index = 0;
            self.shell_buffer.clear();
            return;
        }
        self.shell_history_index -= 1;
        if self.shell_history_index == 0 {
            self.shell_buffer.clear();
        } else {
            self.shell_buffer = self.shell_history[self.shell_history_index].clone();
        }
    }

    /// Run a command in the folder that is on the screen.
    ///
    /// The screen is given to the command, so the user sees what the
    /// command prints.
    async fn run_in_shell(&mut self, command: &str) -> Result<()> {
        let folder = self.current_path.clone();

        disable_raw_mode()?;
        execute!(std::io::stdout(), LeaveAlternateScreen, DisableMouseCapture)?;

        let status = tokio::process::Command::new("sh")
            .arg("-c")
            .arg(command)
            .current_dir(&folder)
            .status()
            .await;

        enable_raw_mode()?;
        execute!(std::io::stdout(), EnterAlternateScreen, EnableMouseCapture)?;

        match status {
            Ok(status) if !status.success() => {
                self.notice = Some(format!(
                    "The command stopped with {}",
                    status.code().unwrap_or(-1)
                ));
            }
            Ok(_) => {}
            Err(error) => {
                self.notice = Some(format!("The command did not run: {error}"));
            }
        }

        // The folder may have changed while the command was running.
        self.refresh();
        Ok(())
    }

    /// Mark every file of the folder.
    fn select_all(&mut self) {
        for entry in &self.entries {
            self.marked.insert(entry.path.clone());
        }
        if self.marked.is_empty() {
            self.notice = Some("There is no file in this folder".to_string());
        }
    }

    /// Mark the files that are not marked and unmark the ones that are.
    fn invert_selection(&mut self) {
        let paths: Vec<PathBuf> = self
            .entries
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        for path in paths {
            if !self.marked.remove(&path) {
                self.marked.insert(path);
            }
        }
    }

    /// Put the path of the files that are marked on the clipboard. When
    /// nothing is marked, the file on the screen is used.
    async fn copy_path_to_clipboard(&mut self) {
        let paths = self.target_paths();
        if paths.is_empty() {
            self.notice = Some("There is no file to copy".to_string());
            return;
        }

        let text = paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect::<Vec<String>>()
            .join("\n");

        let method = crate::clipboard::copy(&text).await;
        self.notice = Some(match method {
            crate::clipboard::Method::Program(program) => {
                format!("Path copied with {program}")
            }
            other => other.describe().to_string(),
        });
    }

    async fn handle_queue(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        use crossterm::event::KeyCode;

        let len = self.queue.len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.mode = AppMode::Normal,
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    let next = self
                        .queue_state
                        .selected()
                        .map(|index| (index + 1).min(len - 1))
                        .unwrap_or(0);
                    self.queue_state.select(Some(next));
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if len > 0 {
                    let previous = self
                        .queue_state
                        .selected()
                        .map(|index| index.saturating_sub(1))
                        .unwrap_or(0);
                    self.queue_state.select(Some(previous));
                }
            }
            KeyCode::Char('g') => {
                if len > 0 {
                    self.queue_state.select(Some(0));
                }
            }
            KeyCode::Char('G') => {
                if len > 0 {
                    self.queue_state.select(Some(len - 1));
                }
            }
            KeyCode::Char('r') => {
                if self.queue_running {
                    self.notice = Some("Queue is already running".to_string());
                } else if self
                    .queue
                    .iter()
                    .any(|item| matches!(item.status, QueueStatus::Pending | QueueStatus::Failed))
                {
                    self.start_queue();
                    self.notice = Some("Queue started".to_string());
                } else {
                    self.notice = Some("No pending tasks".to_string());
                }
            }
            KeyCode::Char('c') => {
                let before = self.queue.len();
                self.queue.retain(|item| item.status != QueueStatus::Done);
                self.notice = Some(format!(
                    "Cleared {} finished task(s)",
                    before - self.queue.len()
                ));
                self.fix_queue_selection();
                save_queue(&self.queue);
            }
            KeyCode::Char('d') => {
                if let Some(index) = self.queue_state.selected() {
                    match self.queue.get(index) {
                        Some(item) if item.status == QueueStatus::Running => {
                            self.notice = Some("Cannot remove a running task".to_string());
                        }
                        Some(_) => {
                            self.queue.remove(index);
                            self.fix_queue_selection();
                            save_queue(&self.queue);
                        }
                        None => {}
                    }
                }
            }
            KeyCode::Char('u') => {
                if let Some(index) = self.queue_state.selected()
                    && index > 0
                    && index < self.queue.len()
                {
                    self.queue.swap(index, index - 1);
                    self.queue_state.select(Some(index - 1));
                    save_queue(&self.queue);
                }
            }
            KeyCode::Char('o') => {
                if let Some(index) = self.queue_state.selected()
                    && index + 1 < self.queue.len()
                {
                    self.queue.swap(index, index + 1);
                    self.queue_state.select(Some(index + 1));
                    save_queue(&self.queue);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn fix_queue_selection(&mut self) {
        if self.queue.is_empty() {
            self.queue_state.select(None);
            *self.queue_state.offset_mut() = 0;
        } else {
            let selected = self
                .queue_state
                .selected()
                .unwrap_or(0)
                .min(self.queue.len() - 1);
            self.queue_state.select(Some(selected));
        }
    }

    /// The box with the drives of the machine.
    ///
    /// The drives are asked for when the box opens, so a drive that was
    /// plugged in after that is found the next time the box opens.
    async fn handle_drives(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        use crossterm::event::KeyCode;

        match key.code {
            KeyCode::Esc => {
                self.mode = AppMode::Normal;
                self.devices.clear();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                previous(&mut self.devices_state, self.devices.len());
            }
            KeyCode::Down | KeyCode::Char('j') => {
                next(&mut self.devices_state, self.devices.len());
            }
            KeyCode::Home => {
                self.devices_state.select(Some(0));
                *self.devices_state.offset_mut() = 0;
            }
            KeyCode::End => {
                if !self.devices.is_empty() {
                    self.devices_state.select(Some(self.devices.len() - 1));
                }
            }
            KeyCode::Enter => self.open_selected_device().await,
            KeyCode::Char('m') => self.mount_selected_device().await,
            KeyCode::Char('u') => self.unmount_selected_device().await,
            _ => {}
        }
        Ok(())
    }

    /// The drive the cursor is on.
    fn selected_device(&self) -> Option<&crate::devices::Device> {
        self.devices_state
            .selected()
            .and_then(|index| self.devices.get(index))
    }

    /// Go to the place where the drive is mounted.
    async fn open_selected_device(&mut self) {
        let Some(device) = self.selected_device().cloned() else {
            return;
        };
        let Some(place) = device.mount.clone() else {
            self.notice = Some(format!(
                "{} is not mounted — press m to mount it",
                device.name
            ));
            return;
        };
        if !place.is_dir() {
            self.notice = Some(format!("{} is not mounted any more", device.name));
            self.devices = crate::devices::list().await;
            self.fix_devices_selection();
            return;
        }
        self.mode = AppMode::Normal;
        self.devices.clear();
        self.go_to_folder(place);
    }

    /// Ask the system to mount the drive.
    async fn mount_selected_device(&mut self) {
        let Some(device) = self.selected_device().cloned() else {
            return;
        };
        if device.is_mounted() {
            self.notice = Some(format!("{} is already mounted", device.name));
            return;
        }

        match crate::devices::mount(&device).await {
            Ok(place) => {
                // The system may have put it somewhere else, so the drives
                // are asked again instead of trusting the words.
                self.devices = crate::devices::list().await;
                self.fix_devices_selection();
                let place = self
                    .devices
                    .iter()
                    .find(|other| other.path == device.path)
                    .and_then(|other| other.mount.clone())
                    .or(place);
                self.notice = Some(match place {
                    Some(place) => format!("{} is mounted at {}", device.name, place.display()),
                    None => format!("{} was mounted", device.name),
                });
            }
            Err(error) => self.notice = Some(error),
        }
    }

    /// Ask the system to unmount the drive.
    async fn unmount_selected_device(&mut self) {
        let Some(device) = self.selected_device().cloned() else {
            return;
        };
        if !device.is_mounted() {
            self.notice = Some(format!("{} is not mounted", device.name));
            return;
        }

        match crate::devices::unmount(&device).await {
            Ok(()) => {
                self.devices = crate::devices::list().await;
                self.fix_devices_selection();
                self.notice = Some(format!("{} is unmounted", device.name));
            }
            Err(error) => self.notice = Some(error),
        }
    }

    /// Keep the cursor on a drive that is still there.
    fn fix_devices_selection(&mut self) {
        if self.devices.is_empty() {
            self.devices_state.select(None);
            return;
        }
        let index = self.devices_state.selected().unwrap_or(0);
        self.devices_state
            .select(Some(index.min(self.devices.len() - 1)));
    }

    /// Bookmark picker: j/k to move, Enter to jump, a to add, d to remove.
    async fn handle_bookmark_picker(&mut self, key: crossterm::event::KeyEvent) -> Result<()> {
        use crossterm::event::KeyCode;

        let len = self.bookmarks.len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.mode = AppMode::Normal,
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    let next = self
                        .bookmark_state
                        .selected()
                        .map(|index| (index + 1).min(len - 1))
                        .unwrap_or(0);
                    self.bookmark_state.select(Some(next));
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if len > 0 {
                    let previous = self
                        .bookmark_state
                        .selected()
                        .map(|index| index.saturating_sub(1))
                        .unwrap_or(0);
                    self.bookmark_state.select(Some(previous));
                }
            }
            KeyCode::Home => {
                if len > 0 {
                    self.bookmark_state.select(Some(0));
                }
            }
            KeyCode::End => {
                if len > 0 {
                    self.bookmark_state.select(Some(len - 1));
                }
            }
            KeyCode::Char('a') => {
                if !self.bookmarks.contains(&self.current_path) {
                    self.bookmarks.push(self.current_path.clone());
                    self.notice = Some("Bookmark added".to_string());
                } else {
                    self.notice = Some("Already bookmarked".to_string());
                }
                self.fix_bookmark_selection();
            }
            KeyCode::Char('d') => {
                if let Some(index) = self.bookmark_state.selected()
                    && index < self.bookmarks.len()
                {
                    self.bookmarks.remove(index);
                    self.notice = Some("Bookmark removed".to_string());
                }
                self.fix_bookmark_selection();
            }
            KeyCode::Enter => {
                if let Some(index) = self.bookmark_state.selected()
                    && let Some(path) = self.bookmarks.get(index).cloned()
                {
                    self.mode = AppMode::Normal;
                    self.go_to_folder(path);
                    return Ok(());
                }
                self.mode = AppMode::Normal;
            }
            _ => {}
        }
        Ok(())
    }

    fn fix_bookmark_selection(&mut self) {
        if self.bookmarks.is_empty() {
            self.bookmark_state.select(None);
            *self.bookmark_state.offset_mut() = 0;
        } else {
            let selected = self
                .bookmark_state
                .selected()
                .unwrap_or(0)
                .min(self.bookmarks.len() - 1);
            self.bookmark_state.select(Some(selected));
        }
    }

    /// Theme picker: j/k to move, Enter to apply, Esc to cancel.
    fn handle_theme_picker(&mut self, key: crossterm::event::KeyEvent) {
        use crossterm::event::KeyCode;

        let count = crate::config::ColorConfig::picker_list().len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.mode = AppMode::Normal,
            KeyCode::Up | KeyCode::Char('k') => {
                self.theme_index = self.theme_index.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.theme_index = (self.theme_index + 1).min(count.saturating_sub(1));
            }
            KeyCode::Home => self.theme_index = 0,
            KeyCode::End => self.theme_index = count.saturating_sub(1),
            KeyCode::Enter => {
                if let Some(name) = crate::config::ColorConfig::picker_list().get(self.theme_index)
                {
                    self.apply_theme(name);
                }
                self.mode = AppMode::Normal;
            }
            _ => {}
        }
    }

    /// Switch theme immediately and remember the choice for next launch.
    fn apply_theme(&mut self, name: &str) {
        if name == crate::config::ColorConfig::CUSTOM {
            // The colors of the user stay as they are.
            self.config.ui.theme_colors = None;
        } else {
            let Some(colors) = crate::config::ColorConfig::preset(name) else {
                return;
            };
            self.config.ui.theme_colors = Some(colors);
        }
        self.config.ui.theme = name.to_string();

        match crate::config::AppConfig::save_theme(name) {
            Ok(path) => self.notice = Some(format!("Theme: {name} (saved to {})", path.display())),
            Err(error) => self.notice = Some(format!("Theme: {name} (not saved: {error})")),
        }
    }

    async fn delete_selected(&mut self) -> Result<()> {
        let paths = self.target_paths();
        if paths.is_empty() {
            return Ok(());
        }

        // Every failure is remembered with its name and its reason, so
        // the user knows which file could not be deleted and why.
        let mut failures: Vec<String> = Vec::new();
        // The items that were in the trash before the delete. The new ones
        // are the files that were just sent to the trash, and they can be
        // put back.
        let before: HashSet<std::ffi::OsString> = if self.config.behavior.use_trash {
            crate::trash_os::list()
                .map(|items| items.into_iter().map(|item| item.id).collect())
                .unwrap_or_default()
        } else {
            HashSet::new()
        };

        for path in &paths {
            let result = if self.config.behavior.use_trash {
                trash::delete(path).map_err(anyhow::Error::from)
            } else if path.is_dir() {
                tokio::fs::remove_dir_all(path)
                    .await
                    .map_err(anyhow::Error::from)
            } else {
                tokio::fs::remove_file(path)
                    .await
                    .map_err(anyhow::Error::from)
            };
            if let Err(error) = result {
                failures.push(format!("{}: {error}", path.display()));
            }
        }

        // What went to the trash can be put back, so it goes on the undo
        // stack. What was deleted for good cannot.
        if self.config.behavior.use_trash
            && let Ok(items) = crate::trash_os::list()
        {
            for item in items {
                let is_new = !before.contains(&item.id);
                let is_ours = paths.iter().any(|path| item.original_path() == *path);
                if is_new && is_ours {
                    self.push_undo(crate::undo::Entry {
                        step: crate::undo::Step::Trashed { item },
                    });
                }
            }
        }

        if failures.len() == 1 {
            self.notice = Some(format!("Could not delete {}", failures[0]));
        } else if failures.len() > 1 {
            self.notice = Some(format!(
                "Could not delete {} items, for example {}",
                failures.len(),
                failures[0]
            ));
        } else {
            // The files are gone. The user should know that, and how many
            // of them were gone.
            let deleted = paths.len();
            self.notice = Some(if deleted == 1 {
                if self.config.behavior.use_trash {
                    "Moved 1 item to trash".to_string()
                } else {
                    "Deleted 1 item".to_string()
                }
            } else if self.config.behavior.use_trash {
                format!("Moved {deleted} items to trash")
            } else {
                format!("Deleted {deleted} items")
            });
        }

        self.clear_marks();
        self.refresh();
        Ok(())
    }

    /// Put a step on the undo stack.
    ///
    /// The stack has a limit, so it cannot grow forever. The oldest step is
    /// dropped when it is full.
    fn push_undo(&mut self, entry: crate::undo::Entry) {
        self.undo_stack.push(entry);
        while self.undo_stack.len() > crate::undo::MAX_STEPS {
            self.undo_stack.remove(0);
        }
    }

    /// Take the last thing back.
    ///
    /// A step that cannot be made safe is put back on the stack, so the user
    /// can try again after fixing what is in the way.
    ///
    /// A copy or a move is only written down when it is really finished. If
    /// such work is still going and there is nothing else to take back, the
    /// request waits for the work instead of doing nothing at all.
    async fn handle_undo(&mut self) -> Result<()> {
        if self.queue_running && self.undo_stack.is_empty() {
            self.undo_after_queue = true;
            self.notice = Some("Waiting for the work to finish".to_string());
            return Ok(());
        }
        self.undo_at(self.undo_stack.len().saturating_sub(1)).await
    }

    /// Take back the step that is at this place in the stack.
    ///
    /// A step that cannot be made safe goes back to the place it came from,
    /// so the user can try again after fixing what is in the way.
    async fn undo_at(&mut self, position: usize) -> Result<()> {
        if position >= self.undo_stack.len() {
            self.notice = Some("Nothing to undo".to_string());
            return Ok(());
        }

        let entry = self.undo_stack.remove(position);
        match crate::undo::take_back(&entry.step).await {
            Ok(message) => {
                self.notice = Some(message);
                self.clear_marks();
                self.refresh();
            }
            Err(reason) => {
                self.undo_stack.insert(position, entry);
                self.notice = Some(reason);
            }
        }
        Ok(())
    }
}

/// The question the delete box asks.
///
/// One file is named, so the user knows exactly what is going to happen.
/// More than one file is counted: the box has room for one line only, and
/// a number tells the truth just as well as a list of names would.
fn delete_message(paths: &[std::path::PathBuf], to_trash: bool) -> String {
    match paths.len() {
        0 => {
            if to_trash {
                "There is nothing to move to trash.".to_string()
            } else {
                "There is nothing to delete.".to_string()
            }
        }
        1 => {
            let name = paths[0]
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("this item");
            if to_trash {
                format!("Move \"{name}\" to trash?")
            } else {
                format!("Delete \"{name}\" permanently?")
            }
        }
        count => {
            if to_trash {
                format!("Move {count} items to trash?")
            } else {
                format!("Delete {count} items permanently?")
            }
        }
    }
}

/// The mode of a file from what the user typed.
///
/// Three digits are the rights of the owner, the group and the others.
/// Four digits have the extra bit of the set-user-id in front. Only the
/// digits of the eight are allowed, so a mode is never read as something
/// else.
fn parse_mode(text: &str) -> Option<u32> {
    if text.len() != 3 && text.len() != 4 {
        return None;
    }
    if !text
        .chars()
        .all(|character| ('0'..='7').contains(&character))
    {
        return None;
    }
    u32::from_str_radix(text, 8).ok()
}

/// Give a file the permissions the user asked for.
fn set_permissions(path: &Path, mode: u32) -> std::result::Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|error| error.to_string())
}

fn page_size() -> usize {
    crossterm::terminal::size()
        .map(|(_, height)| height.saturating_sub(5) as usize)
        .unwrap_or(15)
        .max(1)
}

/// Two clicks in this time on the same row are a double click.
///
/// The time is short enough that two slow clicks are two clicks, and long
/// enough that a click and later another click are two clicks.
const DOUBLE_CLICK_TIME: Duration = Duration::from_millis(400);

/// Is the pointer inside this place on the screen?
fn inside(area: ratatui::layout::Rect, row: u16, column: u16) -> bool {
    row >= area.y && row < area.y + area.height && column >= area.x && column < area.x + area.width
}

/// Is this click the second half of a double click?
///
/// Two clicks are a double click when they are on the same row, in the
/// same folder, and less than `DOUBLE_CLICK_TIME` apart. The folder is
/// part of it, so a click in one folder and a click in another one are
/// never a double click.
fn is_double_click(
    last: Option<&(PathBuf, usize, std::time::Instant)>,
    folder: &Path,
    row: usize,
    now: std::time::Instant,
) -> bool {
    match last {
        Some((old_folder, old_row, when)) => {
            old_folder == folder && *old_row == row && now.duration_since(*when) < DOUBLE_CLICK_TIME
        }
        None => false,
    }
}

/// The time a file was changed the last time.
///
/// A link is followed, so the time of the file behind the link is the one
/// that is seen.
fn file_mtime(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path)
        .and_then(|data| data.modified())
        .ok()
}

/// Can a text editor show this file?
///
/// A picture or a sound is not text, so it goes to the program of the
/// desktop and not to the editor of the user.
fn is_text_file(entry: &FileEntry) -> bool {
    let mime = entry.mime_type.as_deref().unwrap_or("");
    let extension = entry.extension().unwrap_or("").to_lowercase();
    crate::preview::is_text(mime, &extension)
}

fn dir_title(path: &Path) -> String {
    if let Some(home) = dirs::home_dir()
        && path == home
    {
        return "~".to_string();
    }
    if path.parent().is_none() {
        return "/".to_string();
    }
    path.file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.to_string())
        .unwrap_or_else(|| path.display().to_string())
}

/// Scale an image for the preview. Zooming in makes the picture bigger so
/// details are visible; zooming out fits the whole picture in the pane.
fn zoom_image(img: image::DynamicImage, zoom: f32) -> image::DynamicImage {
    if (zoom - 1.0).abs() < 0.01 {
        return img;
    }

    const MAX_DIMENSION: u32 = 4096;
    let width = ((img.width() as f32 * zoom).round() as u32).max(1);
    let height = ((img.height() as f32 * zoom).round() as u32).max(1);
    let (width, height) = if width > MAX_DIMENSION || height > MAX_DIMENSION {
        let scale = MAX_DIMENSION as f32 / width.max(height) as f32;
        (
            ((width as f32 * scale) as u32).max(1),
            ((height as f32 * scale) as u32).max(1),
        )
    } else {
        (width, height)
    };

    img.resize(width, height, image::imageops::FilterType::Triangle)
}

async fn execute_queue_item<F>(
    item: &QueueItem,
    on_progress: &mut F,
) -> std::result::Result<(), String>
where
    F: FnMut(u64, u64) + Send,
{
    if item.src == item.dst {
        return Err("source and destination are identical".to_string());
    }
    if !item.src.exists() {
        return Err("source no longer exists".to_string());
    }
    if item.dst.exists() && !item.overwrite {
        return Err(format!(
            "destination already exists: {}",
            item.dst.display()
        ));
    }

    // A folder cannot be copied into itself and cannot be put over one of
    // its own parents. Both would throw the files away.
    crate::transfer::check_transfer(&item.src, &item.dst)?;

    match item.op.as_str() {
        "copy" => copy_over(item, on_progress).await,
        "move" => move_over(item, on_progress).await,
        other => Err(format!("unknown operation: {other}")),
    }
}

/// True when the path is a folder.
async fn is_folder(path: &Path) -> bool {
    tokio::fs::symlink_metadata(path)
        .await
        .map(|meta| meta.is_dir())
        .unwrap_or(false)
}

/// Copy to a scratch name first and only then put it in place. A copy that
/// fails halfway through can therefore never destroy the file it replaces.
async fn copy_over<F>(item: &QueueItem, on_progress: &mut F) -> std::result::Result<(), String>
where
    F: FnMut(u64, u64) + Send,
{
    let src_is_folder = is_folder(&item.src).await;
    let dst_is_folder = is_folder(&item.dst).await;

    // A folder is in the way of a file. The folder is not thrown away,
    // because a folder can hold a whole tree.
    if dst_is_folder && !src_is_folder {
        return Err(format!("a folder is in the way of {}", item.dst.display()));
    }

    // Two folders are merged, so the other content of the destination
    // folder is not lost.
    if src_is_folder && dst_is_folder {
        return crate::transfer::merge_dir_with_progress(&item.src, &item.dst, on_progress).await;
    }

    let temp = crate::transfer::scratch_name(&item.dst);
    // A scratch name of an earlier run may still be there.
    let _ = crate::transfer::remove_path(&temp).await;

    if let Err(error) =
        crate::transfer::copy_path_with_progress(&item.src, &temp, on_progress).await
    {
        let _ = crate::transfer::remove_path(&temp).await;
        return Err(error);
    }

    if item.dst.exists() {
        crate::transfer::remove_path(&item.dst)
            .await
            .map_err(|error| format!("cannot replace destination: {error}"))?;
    }

    if let Err(error) = tokio::fs::rename(&temp, &item.dst).await {
        let _ = crate::transfer::remove_path(&temp).await;
        return Err(format!("cannot move the copy into place: {error}"));
    }
    Ok(())
}

/// Move the source. Renaming replaces a file in one step. A directory has to
/// be swapped out, so the new one is built next to it first and only then put
/// in place. Across filesystems the move falls back to copy + delete.
async fn move_over<F>(item: &QueueItem, on_progress: &mut F) -> std::result::Result<(), String>
where
    F: FnMut(u64, u64) + Send,
{
    let src_is_folder = is_folder(&item.src).await;
    let dst_is_folder = is_folder(&item.dst).await;

    // A folder is in the way of a file. The folder is not thrown away,
    // because a folder can hold a whole tree.
    if dst_is_folder && !src_is_folder {
        return Err(format!("a folder is in the way of {}", item.dst.display()));
    }

    // Two folders are merged, so the other content of the destination
    // folder is not lost.
    if src_is_folder && dst_is_folder {
        crate::transfer::merge_dir_with_progress(&item.src, &item.dst, on_progress).await?;
        return crate::transfer::remove_path(&item.src)
            .await
            .map_err(|error| format!("copied but could not remove source: {error}"));
    }

    let destination_is_dir = dst_is_folder;
    if destination_is_dir {
        // A rename cannot replace a directory, so the new folder is built
        // under a scratch name first. The old one stays untouched until the
        // copy is complete.
        let temp = crate::transfer::scratch_name(&item.dst);
        let _ = crate::transfer::remove_path(&temp).await;
        if let Err(error) =
            crate::transfer::copy_path_with_progress(&item.src, &temp, on_progress).await
        {
            let _ = crate::transfer::remove_path(&temp).await;
            return Err(error);
        }
        crate::transfer::remove_path(&item.dst)
            .await
            .map_err(|error| format!("cannot replace destination: {error}"))?;
        if let Err(error) = tokio::fs::rename(&temp, &item.dst).await {
            let _ = crate::transfer::remove_path(&temp).await;
            return Err(format!("cannot move the copy into place: {error}"));
        }
        crate::transfer::remove_path(&item.src)
            .await
            .map_err(|error| format!("copied but could not remove source: {error}"))
    } else {
        match tokio::fs::rename(&item.src, &item.dst).await {
            // Renaming over a file replaces it in one step.
            Ok(()) => Ok(()),
            Err(_) => {
                // `rename` fails across filesystems (EXDEV). Fall back to a
                // real copy followed by removing the source.
                let temp = crate::transfer::scratch_name(&item.dst);
                let _ = crate::transfer::remove_path(&temp).await;
                if let Err(error) =
                    crate::transfer::copy_path_with_progress(&item.src, &temp, on_progress).await
                {
                    let _ = crate::transfer::remove_path(&temp).await;
                    return Err(error);
                }
                if item.dst.exists() {
                    crate::transfer::remove_path(&item.dst)
                        .await
                        .map_err(|error| format!("cannot replace destination: {error}"))?;
                }
                if let Err(error) = tokio::fs::rename(&temp, &item.dst).await {
                    let _ = crate::transfer::remove_path(&temp).await;
                    return Err(format!("cannot move the copy into place: {error}"));
                }
                crate::transfer::remove_path(&item.src)
                    .await
                    .map_err(|error| format!("copied but could not remove source: {error}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_packed_order_is_the_same_as_the_order_with_a_function() {
        // The matches are put in order with a number that has the score and
        // the place packed into it. The answer has to be the same as the
        // old way, that compared two numbers at a time.
        let scores = [
            16i32,
            16,
            -3,
            0,
            100,
            -100,
            i32::MIN / 8,
            i32::MAX / 8,
            5,
            5,
        ];
        let matches: Vec<(i32, usize)> = scores
            .iter()
            .enumerate()
            .map(|(index, &score)| (score, index))
            .collect();

        let mut wanted = matches.clone();
        wanted.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));

        let mut keys: Vec<u64> = matches
            .iter()
            .map(|&(score, index)| {
                let flipped = !((score as u32) ^ 0x8000_0000);
                (u64::from(flipped) << 32) | index as u64
            })
            .collect();
        keys.sort_unstable();
        let got: Vec<usize> = keys
            .iter()
            .map(|key| (*key & 0xffff_ffff) as usize)
            .collect();

        let wanted: Vec<usize> = wanted.into_iter().map(|(_, index)| index).collect();
        assert_eq!(wanted, got);
    }

    #[test]
    fn a_pointer_inside_the_place_is_inside_it() {
        let area = ratatui::layout::Rect::new(10, 5, 20, 8);
        assert!(inside(area, 5, 10));
        assert!(inside(area, 12, 29));
    }

    #[test]
    fn a_pointer_outside_the_place_is_outside_it() {
        let area = ratatui::layout::Rect::new(10, 5, 20, 8);
        // Above, below, left and right.
        assert!(!inside(area, 4, 15));
        assert!(!inside(area, 13, 15));
        assert!(!inside(area, 6, 9));
        assert!(!inside(area, 6, 30));
    }

    #[test]
    fn an_empty_place_is_nowhere() {
        let area = ratatui::layout::Rect::default();
        assert!(!inside(area, 0, 0));
        assert!(!inside(area, 5, 5));
    }

    #[test]
    fn two_quick_clicks_on_the_same_row_are_a_double_click() {
        let now = std::time::Instant::now();
        let folder = PathBuf::from("/tmp");
        let earlier = now - Duration::from_millis(100);
        let last = Some((folder.clone(), 3usize, earlier));
        assert!(is_double_click(last.as_ref(), &folder, 3, now));
    }

    #[test]
    fn two_slow_clicks_are_not_a_double_click() {
        let now = std::time::Instant::now();
        let folder = PathBuf::from("/tmp");
        let earlier = now - Duration::from_millis(900);
        let last = Some((folder.clone(), 3usize, earlier));
        assert!(!is_double_click(last.as_ref(), &folder, 3, now));
    }

    #[test]
    fn two_clicks_on_different_rows_are_not_a_double_click() {
        let now = std::time::Instant::now();
        let folder = PathBuf::from("/tmp");
        let earlier = now - Duration::from_millis(100);
        let last = Some((folder.clone(), 3usize, earlier));
        assert!(!is_double_click(last.as_ref(), &folder, 4, now));
    }

    #[test]
    fn two_clicks_in_different_folders_are_not_a_double_click() {
        let now = std::time::Instant::now();
        let folder = PathBuf::from("/tmp");
        let earlier = now - Duration::from_millis(100);
        let last = Some((folder.clone(), 3usize, earlier));
        assert!(!is_double_click(last.as_ref(), Path::new("/other"), 3, now));
    }

    #[test]
    fn the_first_click_is_never_a_double_click() {
        let now = std::time::Instant::now();
        assert!(!is_double_click(None, Path::new("/tmp"), 3, now));
    }
}

mod app;
mod clipboard;
mod config;
mod content_search;
mod devices;
mod extract;
mod fs;
mod icons;
mod keys;
mod plugin;
mod preview;
mod search;
mod state;
mod terminal;
mod transfer;
mod trash_os;
mod types;
mod ui;
mod undo;

use crate::app::App;
use crate::config::AppConfig;
use anyhow::Result;
use clap::Parser;
use crossterm::{
    event::{DisableMouseCapture, EnableMouseCapture},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::backend::CrosstermBackend;
use std::io;

#[derive(Parser, Debug)]
// rfn has its own help text, because it also lists the keys. The help of
// clap is turned off, so the two do not fight over the same name.
#[command(
    name = "rfn",
    version,
    about = "A minimal async terminal file manager",
    disable_help_flag = true
)]
struct Args {
    /// Path to start in (default: home directory, restoring saved tabs)
    path: Option<String>,

    /// Generate default config file to stdout
    #[arg(long)]
    generate_config: bool,

    /// List built-in color themes with previews and mark the active one
    #[arg(long)]
    themes: bool,

    /// Set the color theme (use --themes to list names)
    #[arg(long, value_name = "NAME", num_args = 0..=1, default_missing_value = "")]
    theme: Option<String>,

    /// Print the path of the selected file when rfn is closed
    ///
    /// Without a file name the path goes to the screen. With a file name
    /// it is written to that file, which is what a shell needs: while rfn
    /// is open the screen belongs to rfn, so it cannot be read from a pipe.
    ///
    /// The file name has to follow the sign with an equal sign, so that a
    /// folder that is given to rfn is never mistaken for the file name.
    #[arg(long, value_name = "FILE", num_args = 0..=1,
          default_missing_value = "", require_equals = true)]
    print_path: Option<String>,

    /// Show help
    #[arg(short, long)]
    help: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    // Rust ignores SIGPIPE by default, which turns `rfn --themes | head` into
    // a panic/abort. Restore the normal Unix behavior for command-line output.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }

    let args = Args::parse();

    if args.help {
        print_help();
        return Ok(());
    }

    if args.generate_config {
        println!("{}", AppConfig::generate_default());
        return Ok(());
    }

    if args.themes {
        print_themes(&current_theme());
        return Ok(());
    }

    if let Some(theme) = args.theme {
        if theme.is_empty() {
            print_themes(&current_theme());
        } else {
            set_theme(&theme)?;
        }
        return Ok(());
    }

    let config = AppConfig::load()?;
    let picker = crate::app::create_picker(&config);
    crate::preview::clean_preview_cache();

    let restore_tabs = args.path.is_none();
    let start_path = args
        .path
        .map(std::path::PathBuf::from)
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| std::path::PathBuf::from("."));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = ratatui::Terminal::new(backend)?;

    let mut app = App::new(config, start_path, picker, restore_tabs).await?;

    let result = app.run(&mut terminal).await;

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;

    // The path is printed when the window is gone, so it does not land in
    // the middle of the screen.
    if let Some(target) = args.print_path {
        let path = app.exit_path();
        if target.is_empty() {
            println!("{}", path.display());
        } else {
            // The file is written in one go, so a shell that is waiting for
            // it never reads half a path.
            std::fs::write(&target, format!("{}\n", path.display()))?;
        }
    }

    result
}

fn color_enabled() -> bool {
    use std::io::IsTerminal;
    io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

fn hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    // The color comes from a config file, so it can hold anything. Slicing
    // it at fixed byte offsets would panic on a multi byte character.
    let hex = hex.strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let red = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let green = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let blue = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((red, green, blue))
}

fn ansi_fg(hex: &str) -> String {
    match hex_rgb(hex) {
        Some((red, green, blue)) => format!("\x1b[38;2;{red};{green};{blue}m"),
        None => String::new(),
    }
}

fn ansi_bg(hex: &str) -> String {
    match hex_rgb(hex) {
        Some((red, green, blue)) => format!("\x1b[48;2;{red};{green};{blue}m"),
        None => String::new(),
    }
}

fn theme_swatches(colors: &crate::config::ColorConfig) -> String {
    let entries = [
        ("bg", &colors.bg),
        ("fg", &colors.fg),
        ("accent", &colors.accent),
        ("dir", &colors.dir),
        ("exec", &colors.exec),
        ("link", &colors.symlink),
        ("added", &colors.git_added),
        ("deleted", &colors.git_deleted),
    ];

    if !color_enabled() {
        return entries
            .iter()
            .map(|(label, hex)| format!("{label} {hex}"))
            .collect::<Vec<_>>()
            .join("  ");
    }

    entries
        .iter()
        .map(|(label, hex)| {
            format!(
                "{}{} {}\x1b[0m",
                ansi_fg(&colors.muted),
                label,
                format_args!("{}{}", ansi_fg(hex), "███")
            )
        })
        .collect::<Vec<_>>()
        .join("  ")
}

fn theme_sample(colors: &crate::config::ColorConfig) -> String {
    if !color_enabled() {
        return "src/  README.md  install.sh  link  M app.rs".to_string();
    }

    let mut out = ansi_bg(&colors.bg);
    out.push_str(&ansi_fg(&colors.dir));
    out.push_str("src/");
    out.push_str(&ansi_fg(&colors.fg));
    out.push_str("  README.md");
    out.push_str(&ansi_fg(&colors.exec));
    out.push_str("  install.sh");
    out.push_str(&ansi_fg(&colors.symlink));
    out.push_str("  link");
    out.push_str(&ansi_fg(&colors.git_modified));
    out.push_str("  M app.rs");
    out.push_str("\x1b[0m");
    out
}

fn current_theme() -> String {
    AppConfig::load()
        .map(|config| config.ui.theme)
        .unwrap_or_else(|_| "tokyo-night".to_string())
}

fn print_themes(current: &str) {
    println!("rfn themes\n");

    // The colors of the user, if there are any, so the custom theme can be
    // shown next to the built-in ones.
    let user_colors = AppConfig::load()
        .ok()
        .map(|config| config.ui.colors)
        .unwrap_or_default();

    for name in crate::config::ColorConfig::picker_list() {
        let colors = if name == crate::config::ColorConfig::CUSTOM {
            Some(user_colors.clone())
        } else {
            crate::config::ColorConfig::preset(name)
        };
        let Some(colors) = colors else {
            continue;
        };
        let active = name == current;
        println!(
            "  {} {:<18}{}",
            if active { "*" } else { " " },
            name,
            if active { " (active)" } else { "" }
        );
        println!("      {}", theme_swatches(&colors));
        println!("      {}", theme_sample(&colors));
        println!();
    }

    if current != crate::config::ColorConfig::CUSTOM
        && !crate::config::ColorConfig::THEMES.contains(&current)
    {
        println!("  Active theme: {current} (not a built-in theme)\n");
    }

    println!("Set one with: rfn --theme <name>");
}

fn set_theme(name: &str) -> Result<()> {
    let preset = crate::config::ColorConfig::preset(name);
    if preset.is_none() && name != crate::config::ColorConfig::CUSTOM {
        eprintln!("error: unknown theme '{name}'");
        eprintln!(
            "available themes: {}",
            crate::config::ColorConfig::picker_list().join(", ")
        );
        eprintln!("run `rfn --themes` to preview them");
        std::process::exit(2);
    }

    let path = AppConfig::save_theme(name)?;

    println!("Theme set to {name}");
    match preset {
        Some(colors) => {
            println!("  {}", theme_swatches(&colors));
            println!("  {}", theme_sample(&colors));
        }
        None => println!("  custom: edit [ui.colors] in the config below"),
    }
    println!("\nConfig: {}", path.display());
    Ok(())
}

fn print_help() {
    println!(
        r#"rfn - A minimal async terminal file manager

USAGE:
    rfn [OPTIONS] [PATH]

ARGS:
    <PATH>    Path to start in (default: home directory)

OPTIONS:
    -h, --help              Print help
        --generate-config   Generate default config file to stdout
        --themes            List themes with color previews and mark the active one
        --theme <NAME>      Set the theme in ~/.config/rfn/config.toml
        --print-path[=FILE] Print the path of the selected file when rfn is closed
                            (with FILE, the path is written to that file)

KEYBINDINGS:
    Navigation:
        j / Down        Move down
        k / Up          Move up
        h / Left        Parent directory
        l / Right / Enter   Enter directory / open file
        H / Ctrl+h      Go to parent
        ~               Go to home
        Home            Go to top
        G / End         Go to bottom
        [ / ]           Back / forward through the folders you were in
        Ctrl+d          The drives of the machine (mount and unmount)
        Ctrl+u / PgDn   Page up / down
        Mouse wheel     Scroll the list or the preview
        Left click      Select
        Double click    Open the file or go into the folder

    File Operations:
        n               New file
        N / Shift+n     New directory
        r               Rename
        z               Make a link to the file
        u / Ctrl+z      Take the last thing back
        d / Delete      Delete (trash by default)
        y               Copy (yank)
        x               Cut
        p               Paste (queued in the background)
        Q               Open the transfer queue
        T               Trash browser (r restore, d delete forever)
        o               Open with...
        b               Bulk rename marked files

    Selection:
        v               Visual mode
        Space           Toggle mark
        Esc             Leave visual mode / clear marks

    Tabs:
        t               New tab
        w               Close tab
        Tab / Shift+Tab Next / previous tab
        1 - 9           Jump to tab

    View:
        .               Toggle hidden files
        P               Toggle preview
        g               Toggle git status
        R / Ctrl+r      Refresh
        m               Bookmark current directory
        M               Open bookmark list (j / k move, Enter jump, a add, d remove)
        J / K           Scroll preview down / up
        = / -           Zoom preview in / out
        0               Reset preview
        Ctrl+t          Change theme (in-app picker)

    Sorting:
        s               Cycle name -> size -> time -> extension
        S               Reverse sort order

    Other:
        /               Search
        ?               Toggle help
        q / Ctrl+c      Quit
"#
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_color_with_a_multi_byte_character_does_not_panic() {
        assert_eq!(hex_rgb("#aébcd"), None);
        assert_eq!(hex_rgb("#é"), None);
    }

    #[test]
    fn a_valid_color_is_parsed() {
        assert_eq!(hex_rgb("#7aa2f7"), Some((0x7a, 0xa2, 0xf7)));
    }
}

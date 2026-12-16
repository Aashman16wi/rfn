use crate::config::ColorConfig;
use crate::types::FileEntry;
use crate::ui::dialog::{self, Kind, Popup};
use crate::ui::format::{format_age, format_permissions, format_size};
use crate::ui::parse_color;
use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
};
use unicode_width::UnicodeWidthStr;

/// The window that tells what is known about the file on the screen.
pub fn render(frame: &mut Frame, area: Rect, entry: &FileEntry, colors: &ColorConfig) {
    if area.width < 6 || area.height < 5 {
        return;
    }

    let bg = parse_color(&colors.bg);
    let fg = parse_color(&colors.fg);
    let muted = parse_color(&colors.muted);

    // The rows of the window: the name of the thing and what is known about
    // it.
    let mut rows: Vec<(&str, String)> = vec![
        ("Type", type_name(entry).to_string()),
        ("Size", format_size(entry.size)),
        ("Permissions", format_permissions(entry.permissions)),
        ("Modified", format_age(entry.modified)),
    ];
    if let Some(owner) = owner_of(entry) {
        rows.push(("Owner", owner));
    }
    if let Some(mime) = &entry.mime_type {
        rows.push(("Type name", mime.clone()));
    }
    rows.push(("Path", entry.path.display().to_string()));
    rows.push((
        "Link",
        link_target(entry).unwrap_or_else(|| "-".to_string()),
    ));

    // The name of the thing gets the room of the longest name, so the value
    // behind it always starts in the same column.
    let name_width = rows
        .iter()
        .map(|(name, _)| name.width() as u16)
        .max()
        .unwrap_or(0)
        .max(4);

    // The window is as wide as the longest row, so nothing is cut off and no
    // empty band is left over.
    let mut needed = name_width as usize + 2;
    for (_, value) in &rows {
        needed = needed.max(name_width as usize + value.width() + 2);
    }
    let width = (needed as u16 + 2).min(area.width);
    let inner_width = width.saturating_sub(2);

    let height = (rows.len() as u16 + 2).min(area.height);
    let popup = Popup::centered(area, width, height);
    let inner = dialog::frame(frame, &popup, &entry.name, colors, Kind::Plain);
    if inner.height == 0 {
        return;
    }

    let room = inner_width.saturating_sub(name_width + 2);
    let lines: Vec<Line> = rows
        .iter()
        .map(|(name, value)| {
            Line::from(vec![
                Span::styled(
                    format!(" {} ", dialog::pad(name, name_width)),
                    Style::default().fg(muted),
                ),
                Span::styled(dialog::fit(value, room), Style::default().fg(fg)),
            ])
        })
        .collect();

    frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), inner);
}

/// The kind of the file in words.
fn type_name(entry: &FileEntry) -> &'static str {
    use crate::types::FileType;
    match entry.file_type {
        FileType::Directory => "Directory",
        FileType::File => "File",
        FileType::Symlink => "Link",
        FileType::BlockDevice => "Block device",
        FileType::CharDevice => "Character device",
        FileType::Fifo => "Pipe",
        FileType::Socket => "Socket",
        FileType::Unknown => "Unknown",
    }
}

/// The name of the user the file belongs to.
fn owner_of(entry: &FileEntry) -> Option<String> {
    use std::os::unix::fs::MetadataExt;

    let metadata = std::fs::metadata(&entry.path).ok()?;
    let uid = metadata.uid();
    let user = std::process::Command::new("id")
        .arg("-nu")
        .arg(uid.to_string())
        .output()
        .ok()?;
    let name = String::from_utf8_lossy(&user.stdout).trim().to_string();
    if name.is_empty() { None } else { Some(name) }
}

/// Where a link points to.
fn link_target(entry: &FileEntry) -> Option<String> {
    if !entry.is_symlink() {
        return None;
    }
    std::fs::read_link(&entry.path)
        .ok()
        .map(|target| target.display().to_string())
}

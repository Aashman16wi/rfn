use crate::config::ColorConfig;
use crate::types::FileEntry;
use crate::ui::format::{format_age, format_permissions, format_size};
use crate::ui::parse_color;
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
    Frame,
};

/// The window that tells what is known about the file on the screen.
pub fn render(
    frame: &mut Frame,
    area: Rect,
    entry: &FileEntry,
    colors: &ColorConfig,
) {
    // The popup has to stay inside the terminal. A popup that reaches past
    // the edge makes ratatui panic while it clears the area.
    let width = 60.min(area.width.saturating_sub(4)).max(24).min(area.width);
    let height = 14.min(area.height);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    let popup = Rect::new(x, y, width, height);

    frame.render_widget(Clear, popup);

    let block = Block::default()
        .title(Line::from(Span::styled(
            format!(" {} ", entry.name),
            Style::default()
                .fg(parse_color(&colors.accent))
                .add_modifier(Modifier::BOLD),
        )))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(parse_color(&colors.border)))
        .style(Style::default().bg(parse_color(&colors.bg)));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let mut lines = Vec::new();
    let mut row = |name: &str, value: String| {
        lines.push(Line::from(vec![
            Span::styled(
                format!(" {name:<12}"),
                Style::default().fg(parse_color(&colors.muted)),
            ),
            Span::styled(value, Style::default().fg(parse_color(&colors.fg))),
        ]));
    };

    row("Type", type_name(entry).to_string());
    row("Size", format_size(entry.size));
    row("Permissions", format_permissions(entry.permissions));
    row("Modified", format_age(entry.modified));
    if let Some(owner) = owner_of(entry) {
        row("Owner", owner);
    }
    if let Some(mime) = &entry.mime_type {
        row("Type name", mime.clone());
    }
    row("Path", entry.path.display().to_string());
    row("Link", link_target(entry).unwrap_or_else(|| "-".to_string()));

    let text = Paragraph::new(lines).style(Style::default().bg(parse_color(&colors.bg)));
    frame.render_widget(text, inner);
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
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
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

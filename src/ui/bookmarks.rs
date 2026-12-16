use crate::config::ColorConfig;
use crate::ui::dialog::{self, Kind, Popup};
use crate::ui::parse_color;
use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{List, ListItem, Paragraph},
};
use std::path::PathBuf;
use unicode_width::UnicodeWidthStr;

/// Overlay listing the saved bookmarks.
pub fn render(
    frame: &mut Frame,
    area: Rect,
    bookmarks: &[PathBuf],
    state: &mut ratatui::widgets::ListState,
    colors: &ColorConfig,
) {
    if area.width < 6 || area.height < 5 {
        return;
    }

    let bg = parse_color(&colors.bg);
    let fg = parse_color(&colors.fg);
    let muted = parse_color(&colors.muted);

    let hints = [
        ("j/k", "move"),
        ("enter", "jump"),
        ("a", "add"),
        ("d", "remove"),
        ("esc", "close"),
    ];

    // The name of a bookmark gets the room of the longest name, so the path
    // behind it always starts in the same column.
    let name_width = bookmarks
        .iter()
        .map(|path| bookmark_name(path).width() as u16)
        .max()
        .unwrap_or(0)
        .max(4);

    // The box is as wide as the text it holds, so there is no empty band on
    // the right.
    let mut needed = name_width as usize + 2;
    for path in bookmarks {
        needed = needed.max(bookmark_name(path).width() + path.display().to_string().width() + 2);
    }
    needed = needed.max(dialog::hints_width(&hints) as usize);
    let width = (needed as u16 + 2).min(area.width);
    let inner_width = width.saturating_sub(2);

    let height = (bookmarks.len() as u16 + 3).min(area.height).max(5);
    let popup = Popup::centered(area, width, height);
    let inner = dialog::frame(frame, &popup, "Bookmarks", colors, Kind::Plain);
    if inner.height < 2 {
        return;
    }

    let list_area = Rect {
        x: inner.x,
        y: inner.y,
        width: inner.width,
        height: inner.height.saturating_sub(1),
    };
    let footer_area = Rect {
        x: inner.x,
        y: inner.y + inner.height - 1,
        width: inner.width,
        height: 1,
    };

    if bookmarks.is_empty() {
        let empty = Paragraph::new(vec![
            Line::from(Span::styled(
                "No bookmarks yet",
                Style::default().fg(fg).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "press a to bookmark this directory",
                Style::default().fg(muted),
            )),
        ])
        .alignment(Alignment::Center)
        .style(Style::default().bg(bg));
        frame.render_widget(empty, list_area);
    } else {
        // The sign in front of the row the cursor is on takes two columns.
        let room = inner_width.saturating_sub(name_width + 3);
        let items: Vec<ListItem> = bookmarks
            .iter()
            .map(|path| {
                let name = bookmark_name(path);
                let rest = path.display().to_string();
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!(" {} ", dialog::pad(&name, name_width)),
                        Style::default().fg(fg).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(dialog::fit(&rest, room), Style::default().fg(muted)),
                ]))
            })
            .collect();

        let list = List::new(items)
            .style(Style::default().bg(bg))
            .highlight_style(
                Style::default()
                    .bg(parse_color(&colors.selected_bg))
                    .fg(parse_color(&colors.selected_fg))
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol("▶ ");

        frame.render_stateful_widget(list, list_area, state);
    }

    dialog::hints(frame, footer_area, &hints, colors, Kind::Plain);
}

/// The name of a bookmark: the name of the folder it points at.
fn bookmark_name(path: &std::path::Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("/")
        .to_string()
}

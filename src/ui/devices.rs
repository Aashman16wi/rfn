use crate::config::ColorConfig;
use crate::devices::Device;
use crate::ui::dialog::{self, Kind, Popup};
use crate::ui::parse_color;
use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{List, ListItem, Paragraph},
};
use unicode_width::UnicodeWidthStr;

/// Overlay that lists the drives of the machine.
///
/// The box is as wide as the text it holds, so there is no empty band on
/// the right and nothing is cut off.
pub fn render(
    frame: &mut Frame,
    area: Rect,
    devices: &[Device],
    state: &mut ratatui::widgets::ListState,
    colors: &ColorConfig,
) {
    if area.width < 6 || area.height < 5 {
        return;
    }

    let bg = parse_color(&colors.bg);
    let fg = parse_color(&colors.fg);
    let muted = parse_color(&colors.muted);
    let accent = parse_color(&colors.accent);

    let hints = [
        ("j/k", "move"),
        ("enter", "open"),
        ("m", "mount"),
        ("u", "unmount"),
        ("esc", "close"),
    ];

    // Every column gets the room of the longest text in it, so the paths
    // behind it always start in the same place.
    let name_width = devices
        .iter()
        .map(|device| device.name.width() as u16)
        .max()
        .unwrap_or(0)
        .max(4);
    let size_width = devices
        .iter()
        .map(|device| device.size_text().width() as u16)
        .max()
        .unwrap_or(0);
    let kind_width = devices
        .iter()
        .map(|device| device.filesystem.as_deref().unwrap_or("").width() as u16)
        .max()
        .unwrap_or(0);

    // The box is as wide as the text it holds.
    let mut needed = name_width as usize + size_width as usize + kind_width as usize + 8;
    for device in devices {
        let place = device
            .mount
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        needed = needed.max(
            (name_width as usize)
                .saturating_add(size_width as usize)
                .saturating_add(kind_width as usize)
                .saturating_add(place.width())
                .saturating_add(6),
        );
    }
    needed = needed.max(dialog::hints_width(&hints) as usize);
    let width = (needed as u16 + 2).min(area.width);
    let inner_width = width.saturating_sub(2);

    let height = (devices.len() as u16 + 3).min(area.height).max(5);
    let popup = Popup::centered(area, width, height);
    let inner = dialog::frame(frame, &popup, "Drives", colors, Kind::Plain);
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

    if devices.is_empty() {
        let empty = Paragraph::new(vec![
            Line::from(Span::styled(
                "No drives found",
                Style::default().fg(fg).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "plug one in and press ctrl+d again",
                Style::default().fg(muted),
            )),
        ])
        .alignment(Alignment::Center)
        .style(Style::default().bg(bg));
        frame.render_widget(empty, list_area);
    } else {
        let items: Vec<ListItem> = devices
            .iter()
            .map(|device| {
                let place = device
                    .mount
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "not mounted".to_string());
                let kind = device.filesystem.as_deref().unwrap_or("");
                let room = inner_width.saturating_sub(
                    name_width
                        .saturating_add(size_width)
                        .saturating_add(kind_width)
                        .saturating_add(6),
                );

                ListItem::new(Line::from(vec![
                    Span::styled(
                        dialog::pad(&device.name, name_width),
                        Style::default().fg(fg).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("  ", Style::default().fg(bg)),
                    Span::styled(
                        dialog::pad(&device.size_text(), size_width),
                        Style::default().fg(muted),
                    ),
                    Span::styled("  ", Style::default().fg(bg)),
                    Span::styled(dialog::pad(kind, kind_width), Style::default().fg(accent)),
                    Span::styled("  ", Style::default().fg(bg)),
                    Span::styled(dialog::fit(&place, room), Style::default().fg(muted)),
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

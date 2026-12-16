use crate::config::ColorConfig;
use crate::types::AppMode;
use crate::ui::dialog::{self, Kind, Popup};
use crate::ui::parse_color;
use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};
use unicode_width::UnicodeWidthStr;

pub fn render_input(
    frame: &mut Frame,
    area: Rect,
    mode: AppMode,
    buffer: &str,
    colors: &ColorConfig,
) {
    let (label, color) = match mode {
        AppMode::Search => ("Search", Color::Cyan),
        AppMode::FindInFiles => ("Find in files", Color::Cyan),
        AppMode::Rename => ("Rename", Color::Yellow),
        AppMode::NewFile => ("New file", Color::Green),
        AppMode::NewDir => ("New dir", Color::Green),
        AppMode::Shell => ("Shell", Color::Magenta),
        AppMode::GotoPath => ("Go to path", Color::Cyan),
        _ => return,
    };

    render_input_labeled(frame, area, label, color, buffer, colors);
}

/// The prompt with a label that is chosen by the caller.
///
/// The label takes the first columns, the text gets the rest.
pub fn render_input_labeled(
    frame: &mut Frame,
    area: Rect,
    label: &str,
    color: Color,
    buffer: &str,
    colors: &ColorConfig,
) {
    // The label takes the first columns, the text gets the rest.
    let prefix = label.width() + 3;
    let available = area.width.saturating_sub(prefix as u16).max(1) as usize;
    // Long text scrolls to the left, so the caret stays on the last
    // character that is visible.
    let visible = tail_by_width(buffer, available);

    let line = Line::from(vec![
        Span::styled(
            format!(" {label} "),
            Style::default()
                .bg(color)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(visible.to_string(), Style::default().fg(Color::White)),
    ]);

    let paragraph =
        Paragraph::new(line).style(Style::default().bg(parse_color(&colors.preview_bg)));

    // The prompt stands where the status bar was. The old text is cleared
    // first, so the two do not lie on top of each other.
    frame.render_widget(Clear, area);
    frame.render_widget(paragraph, area);

    let x = area
        .x
        .saturating_add(prefix as u16)
        .saturating_add(visible.width() as u16)
        .min(area.x + area.width.saturating_sub(1));
    frame.set_cursor_position((x, area.y));
}

/// The end of the text that fits into `columns` columns.
fn tail_by_width(text: &str, columns: usize) -> &str {
    use unicode_width::UnicodeWidthChar;

    let mut width = 0;
    let mut cut = text.len();
    for (index, character) in text.char_indices().rev() {
        let character_width = UnicodeWidthChar::width(character).unwrap_or(0);
        if width + character_width > columns {
            break;
        }
        width += character_width;
        cut = index;
    }
    &text[cut..]
}

pub fn render_confirm(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    message: &str,
    colors: &ColorConfig,
    kind: Kind,
) {
    // The popup has to stay inside the terminal. A popup that reaches past
    // the edge makes ratatui panic while it clears the area.
    if area.width < 6 || area.height < 4 {
        return;
    }

    let hints = [("y", "confirm"), ("esc", "cancel")];

    // The box is as wide as the text it holds, so there is no empty band
    // and nothing is cut off.
    let mut needed = message.width() as u16 + 2;
    needed = needed.max(dialog::hints_width(&hints) + 2);
    needed = needed.max(title.trim().width() as u16 + 4);
    let width = needed.max(24).min(area.width);
    let inner_width = width.saturating_sub(2);

    // A message that does not fit on one line is put on two.
    let lines = if message.width() as u16 <= inner_width {
        vec![message.to_string()]
    } else {
        dialog::wrap(message, inner_width)
    };
    // One row for the border on top, one for the message, one empty row,
    // one for the hints and one for the border at the bottom.
    let height = (lines.len() as u16 + 4).min(area.height);

    let popup = Popup::centered(area, width, height);
    let inner = dialog::frame(frame, &popup, title, colors, kind);
    if inner.height < 3 {
        return;
    }

    let bg = parse_color(&colors.bg);
    let fg = parse_color(&colors.fg);
    let text = lines
        .into_iter()
        .map(|line| {
            Line::from(Span::styled(
                line,
                Style::default().fg(fg).add_modifier(Modifier::BOLD),
            ))
        })
        .collect::<Vec<_>>();

    frame.render_widget(
        Paragraph::new(text)
            .style(Style::default().bg(bg))
            .alignment(Alignment::Center),
        Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: inner.height.saturating_sub(2),
        },
    );

    let footer = Rect {
        x: inner.x,
        y: inner.y + inner.height - 1,
        width: inner.width,
        height: 1,
    };
    dialog::hints(frame, footer, &hints, colors, kind);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_stays_as_it_is() {
        assert_eq!(tail_by_width("hello", 10), "hello");
    }

    #[test]
    fn long_text_keeps_its_end() {
        assert_eq!(tail_by_width("hello world", 5), "world");
    }

    #[test]
    fn a_multi_byte_character_is_never_cut_in_half() {
        // Every letter is one column wide, so two of them fit.
        let text = "äöü";
        let tail = tail_by_width(text, 2);
        assert_eq!(tail, "öü");
    }

    #[test]
    fn the_width_of_the_tail_is_never_bigger_than_the_room() {
        for length in 0..40 {
            let text = "ä".repeat(length);
            let tail = tail_by_width(&text, 7);
            assert!(tail.width() <= 7, "{tail:?} is wider than 7");
        }
    }
}

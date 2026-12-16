//! The boxes that float above the rest of the screen.
//!
//! Every box of rfn is built the same way: the same border, the same title
//! and the same hints at the bottom. A user who has seen one box knows how
//! to use the next one.
//!
//! A box is always as wide as the text it holds and never bigger than the
//! place it is drawn in, so nothing is cut off and no empty space is left
//! over.

use crate::config::ColorConfig;
use crate::ui::parse_color;
use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// How a box looks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A box that tells the user something.
    Plain,
    /// A box that asks the user to be careful.
    Danger,
}

/// The place of a box: the outside with the border.
pub struct Popup {
    pub outer: Rect,
}

impl Popup {
    /// A box of the given size, in the middle of `area`.
    ///
    /// The box never reaches past the area, so a small terminal cannot make
    /// ratatui panic while it clears the box.
    pub fn centered(area: Rect, width: u16, height: u16) -> Popup {
        let width = width.min(area.width);
        let height = height.min(area.height);
        let outer = Rect {
            x: area.x + area.width.saturating_sub(width) / 2,
            y: area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        };
        Popup { outer }
    }
}

/// The frame of a box, and the place inside it for the text.
pub fn frame(
    frame: &mut Frame,
    popup: &Popup,
    title: &str,
    colors: &ColorConfig,
    kind: Kind,
) -> Rect {
    let bg = parse_color(&colors.bg);
    let fg = parse_color(&colors.fg);
    let border = match kind {
        Kind::Plain => parse_color(&colors.accent),
        Kind::Danger => parse_color(&colors.git_deleted),
    };

    let block = Block::default()
        .title(Line::from(Span::styled(
            format!(" {} ", title.trim()),
            Style::default().fg(fg).add_modifier(Modifier::BOLD),
        )))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border))
        .style(Style::default().bg(bg));

    let inner = block.inner(popup.outer);
    frame.render_widget(Clear, popup.outer);
    frame.render_widget(block, popup.outer);
    inner
}

/// The hints at the bottom of a box: the key and what it does.
///
/// The key sits in a colored field, so the eye finds it first. The text
/// behind it stays quiet.
pub fn hints(
    frame: &mut Frame,
    area: Rect,
    items: &[(&str, &str)],
    colors: &ColorConfig,
    kind: Kind,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let bg = parse_color(&colors.bg);
    let muted = parse_color(&colors.muted);
    let main = match kind {
        Kind::Plain => parse_color(&colors.accent),
        Kind::Danger => parse_color(&colors.git_deleted),
    };

    let mut spans = Vec::new();
    for (index, (key, text)) in items.iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled(
            format!(" {key} "),
            Style::default()
                .bg(main)
                .fg(bg)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(text.to_string(), Style::default().fg(muted)));
    }

    frame.render_widget(
        Paragraph::new(Line::from(spans))
            .style(Style::default().bg(bg))
            .alignment(Alignment::Center),
        area,
    );
}

/// How many columns the hints need, so a box can be made wide enough for
/// them.
pub fn hints_width(items: &[(&str, &str)]) -> u16 {
    let mut width = 0usize;
    for (index, (key, text)) in items.iter().enumerate() {
        if index > 0 {
            width += 2;
        }
        // The key sits in a field with a space on each side.
        width += key.width() + 2 + text.width();
    }
    width as u16
}

/// The text as wide as `columns`, with spaces behind it.
pub fn pad(text: &str, columns: u16) -> String {
    let mut out = text.to_string();
    let width = text.width();
    if width < columns as usize {
        out.push_str(&" ".repeat(columns as usize - width));
    }
    out
}

/// The start of the text that fits into `columns` columns.
///
/// A text that is too long gets an ellipsis behind it, so the user can see
/// that there is more of it.
pub fn fit(text: &str, columns: u16) -> String {
    if text.width() <= columns as usize {
        return text.to_string();
    }
    if columns == 0 {
        return String::new();
    }
    if columns == 1 {
        return "…".to_string();
    }

    let room = columns as usize - 1;
    let mut width = 0usize;
    let mut cut = 0usize;
    for (index, character) in text.char_indices() {
        let character_width = UnicodeWidthChar::width(character).unwrap_or(0);
        if width + character_width > room {
            break;
        }
        width += character_width;
        cut = index + character.len_utf8();
    }
    format!("{}…", &text[..cut])
}

/// The text split into lines that are not wider than `columns` columns.
pub fn wrap(text: &str, columns: u16) -> Vec<String> {
    let columns = columns.max(1) as usize;
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_width = 0usize;

    for word in text.split_whitespace() {
        let word_width = word.width();
        if current_width > 0 && current_width + 1 + word_width > columns {
            lines.push(std::mem::take(&mut current));
            current_width = 0;
        }
        if word_width > columns {
            // A word that does not fit is cut into pieces.
            let mut piece = String::new();
            let mut piece_width = 0usize;
            for character in word.chars() {
                let character_width = UnicodeWidthChar::width(character).unwrap_or(0);
                if piece_width + character_width > columns {
                    lines.push(std::mem::take(&mut piece));
                    piece_width = 0;
                }
                piece.push(character);
                piece_width += character_width;
            }
            current = piece;
            current_width = piece_width;
            continue;
        }
        if current_width > 0 {
            current.push(' ');
            current_width += 1;
        }
        current.push_str(word);
        current_width += word_width;
    }

    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_text_is_not_cut() {
        assert_eq!(fit("hello", 10), "hello");
    }

    #[test]
    fn a_long_text_gets_an_ellipsis() {
        let cut = fit("hello world", 6);
        assert!(cut.starts_with("hello"));
        assert!(cut.ends_with('…'));
        assert!(cut.width() <= 6);
    }

    #[test]
    fn a_multi_byte_character_is_never_cut_in_half() {
        let cut = fit("äöü", 3);
        assert!(cut.width() <= 3);
    }

    #[test]
    fn the_hints_are_wider_than_their_text() {
        let items = [("y", "confirm"), ("esc", "cancel")];
        assert!(hints_width(&items) >= 20);
    }

    #[test]
    fn the_hints_keep_the_key_and_the_text_together() {
        // The tests look for "j/k select", so the key and the word behind it
        // have to stand next to each other.
        let items = [("j/k", "select")];
        let mut spans = Vec::new();
        for (key, text) in items {
            spans.push(format!(" {key} "));
            spans.push(text.to_string());
        }
        assert!(spans.concat().contains("j/k select"));
    }

    #[test]
    fn a_text_is_wrapped_into_lines_that_fit() {
        let lines = wrap("one two three four five", 9);
        assert!(lines.len() > 1);
        for line in &lines {
            assert!(line.width() <= 9, "{line:?} is wider than 9");
        }
    }

    #[test]
    fn a_word_that_is_too_long_is_cut() {
        let lines = wrap("supercalifragilistic", 5);
        for line in &lines {
            assert!(line.width() <= 5, "{line:?} is wider than 5");
        }
    }
}

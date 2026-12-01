use crate::config::ColorConfig;
use crate::content_search::Results;
use crate::ui::parse_color;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
};

/// Show the places where the text was found.
///
/// The pane is the preview pane, so the list of files stays where it is
/// and the user can see both at the same time.
pub fn render(frame: &mut Frame, area: Rect, results: &Results, colors: &ColorConfig) -> Rect {
    let bg = parse_color(&colors.bg);
    let fg = parse_color(&colors.fg);
    let muted = parse_color(&colors.muted);
    let accent = parse_color(&colors.accent);

    let title = if results.running {
        " Find in files ".to_string()
    } else {
        format!(
            " Find in files ({}/{}) ",
            results
                .selected
                .min(results.matches.len().saturating_sub(1))
                + 1,
            results.matches.len()
        )
    };

    let block = Block::default()
        .title(Line::from(Span::styled(
            title,
            Style::default().fg(fg).add_modifier(Modifier::BOLD),
        )))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(parse_color(&colors.border)))
        .style(Style::default().bg(bg));

    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return inner;
    }

    let height = inner.height as usize;

    // The match that is on the screen has to be visible, so the list is
    // moved when the cursor comes near an end.
    let start = results
        .selected
        .saturating_sub(height / 2)
        .min(results.matches.len().saturating_sub(height));

    let mut lines: Vec<Line> = Vec::new();

    if let Some(error) = &results.error {
        lines.push(Line::from(Span::styled(
            error.clone(),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        )));
    } else if results.running {
        lines.push(Line::from(Span::styled(
            "Searching…",
            Style::default().fg(muted),
        )));
    } else if results.matches.is_empty() {
        lines.push(Line::from(Span::styled(
            format!("Nothing found for “{}”", results.query),
            Style::default().fg(muted),
        )));
    } else {
        for (index, found) in results.matches.iter().enumerate().skip(start).take(height) {
            let chosen = index == results.selected;
            let place = format!("{}:{}", found.path.display(), found.line);
            let mut spans = vec![
                Span::styled(
                    place,
                    Style::default()
                        .fg(if chosen { bg } else { accent })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(
                    found.text.clone(),
                    Style::default().fg(if chosen { bg } else { fg }),
                ),
            ];
            if chosen {
                // The line that is on the screen is shown on a background of
                // its own, so it can be found in a long list.
                spans = spans
                    .into_iter()
                    .map(|span| span.style(Style::default().bg(accent).fg(bg)))
                    .collect();
            }
            lines.push(Line::from(spans));
        }
    }

    if results.more {
        lines.push(Line::from(Span::styled(
            format!(
                "… and more, only the first {} are shown",
                crate::content_search::MAX_MATCHES
            ),
            Style::default().fg(muted),
        )));
    }

    let paragraph = Paragraph::new(lines).style(Style::default().bg(bg));
    frame.render_widget(paragraph, inner);
    inner
}

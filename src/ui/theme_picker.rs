use crate::config::ColorConfig;
use crate::ui::dialog::{self, Kind, Popup};
use crate::ui::parse_color;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use unicode_width::UnicodeWidthStr;

/// The word that stands in front of the theme that is used right now.
const ACTIVE: &str = "(active)";
/// The sign that stands in front of the row the cursor is on.
const MARKER: &str = "▶";

/// One theme of the list.
struct Theme {
    name: String,
    /// The colors of the theme.
    bg: Color,
    fg: Color,
    accent: Color,
    dir: Color,
    /// Is this the theme that is used right now?
    active: bool,
}

/// How the list is drawn when there is not enough room for everything.
struct Plan {
    /// How many columns the name of a theme gets.
    name_width: u16,
    /// How many cells every color of a theme gets.
    cells: u16,
    /// How many colors of a theme are shown.
    groups: u16,
    /// Is the word "active" shown?
    active: bool,
}

impl Plan {
    /// How many columns one row of the list needs.
    fn content_width(&self) -> u16 {
        // The sign that shows the cursor, and the space behind it.
        let mut width = MARKER.width() as u16 + 1 + self.name_width;
        if self.groups > 0 {
            // Every group of color, with a space between the groups.
            width += 1 + self.groups * self.cells + self.groups - 1;
        }
        if self.active {
            width += 1 + ACTIVE.width() as u16;
        }
        width
    }
}

/// Small overlay that lets the user switch theme without restarting.
///
/// The box is drawn in the column with the files, so it never stands over
/// the preview. It is exactly as wide as the text it holds, so there is no
/// empty band on the right.
pub fn render(
    frame: &mut Frame,
    area: Rect,
    selected: usize,
    scroll: &mut usize,
    active_theme: &str,
    colors: &ColorConfig,
    custom_colors: &ColorConfig,
) {
    let themes = themes(active_theme, custom_colors);
    if themes.is_empty() || area.width < 6 || area.height < 5 {
        return;
    }

    // The longest name decides how wide the name column is. A theme with a
    // long name must not run into its colors.
    let name_width = themes
        .iter()
        .map(|theme| theme.name.width() as u16)
        .max()
        .unwrap_or(0);
    let available = area.width.saturating_sub(2);
    let plan = choose_plan(available, name_width);
    let inner_width = plan.content_width().min(available);
    let hints = pick_hints(inner_width);

    let width = inner_width + 2;
    let height = (themes.len() as u16 + 3).min(area.height);
    let popup = Popup::centered(area, width, height);
    let inner = dialog::frame(frame, &popup, "Theme", colors, Kind::Plain);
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

    // The list of the themes.
    let visible = list_area.height as usize;
    let selected = selected.min(themes.len() - 1);
    if selected < *scroll {
        *scroll = selected;
    }
    if visible > 0 && selected >= *scroll + visible {
        *scroll = selected + 1 - visible;
    }
    *scroll = (*scroll).min(themes.len().saturating_sub(1));

    let mut lines = Vec::new();
    let end = (*scroll + visible).min(themes.len());
    for (index, theme) in themes.iter().enumerate().skip(*scroll).take(end) {
        lines.push(Line::from(row_spans(
            theme,
            &plan,
            index == selected,
            colors,
        )));
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(parse_color(&colors.bg))),
        list_area,
    );

    dialog::hints(frame, footer_area, &hints, colors, Kind::Plain);
}

/// Every theme of the picker: the colors of the user first, then the
/// built-in ones.
fn themes(active_theme: &str, custom_colors: &ColorConfig) -> Vec<Theme> {
    ColorConfig::picker_list()
        .into_iter()
        .map(|name| {
            let preset = if name == ColorConfig::CUSTOM {
                Some(custom_colors.clone())
            } else {
                ColorConfig::preset(name)
            };
            let (bg, fg, accent, dir) = match preset {
                Some(preset) => (
                    parse_color(&preset.bg),
                    parse_color(&preset.fg),
                    parse_color(&preset.accent),
                    parse_color(&preset.dir),
                ),
                None => (Color::Reset, Color::Reset, Color::Reset, Color::Reset),
            };
            Theme {
                name: name.to_string(),
                bg,
                fg,
                accent,
                dir,
                active: name == active_theme,
            }
        })
        .collect()
}

/// The parts of one row of the list.
fn row_spans(
    theme: &Theme,
    plan: &Plan,
    selected: bool,
    colors: &ColorConfig,
) -> Vec<Span<'static>> {
    let bg = parse_color(&colors.bg);
    let fg = parse_color(&colors.fg);
    let accent = parse_color(&colors.accent);
    let selected_bg = parse_color(&colors.selected_bg);
    let selected_fg = parse_color(&colors.selected_fg);

    // The row the cursor is on gets the colors of the selection, so the user
    // sees where the cursor is.
    let base = if selected {
        Style::default()
            .bg(selected_bg)
            .fg(selected_fg)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().bg(bg).fg(fg)
    };

    let mut spans = Vec::new();

    // The sign that shows where the cursor is.
    spans.push(Span::styled(
        if selected {
            format!("{MARKER} ")
        } else {
            "  ".to_string()
        },
        if selected { base.fg(accent) } else { base },
    ));

    // The name of the theme. It gets the room it needs, so it never runs
    // into the colors behind it.
    spans.push(Span::styled(
        dialog::pad(&dialog::fit(&theme.name, plan.name_width), plan.name_width),
        base,
    ));

    // The colors of the theme. The first one is a half block, so the text
    // color and the background color are both visible.
    if plan.groups > 0 {
        // A space between the name and the colors, so the longest name does
        // not run into them.
        spans.push(Span::styled(" ", base));
    }
    let swatches = [
        ("▀", theme.fg, theme.bg),
        ("█", theme.accent, theme.accent),
        ("█", theme.dir, theme.dir),
    ];
    for (index, (glyph, text, background)) in swatches.iter().enumerate() {
        if index >= plan.groups as usize {
            break;
        }
        if index > 0 {
            spans.push(Span::styled(" ", base));
        }
        spans.push(Span::styled(
            glyph.repeat(plan.cells as usize),
            Style::default().fg(*text).bg(*background),
        ));
    }

    // The word that shows which theme is used right now.
    if theme.active && plan.active {
        spans.push(Span::styled(" ", base));
        spans.push(Span::styled(
            ACTIVE,
            base.fg(accent).add_modifier(Modifier::BOLD),
        ));
    }

    spans
}

/// How the list is drawn when there is not enough room for everything.
///
/// The name of a theme is the last thing that is given up: first the colors
/// get smaller, then there are fewer of them, and at the very end the word
/// "active" goes away.
fn choose_plan(available: u16, name_width: u16) -> Plan {
    let candidates = [
        (2u16, 3u16, true),
        (1, 3, true),
        (1, 2, true),
        (1, 1, true),
        (0, 0, true),
        (0, 0, false),
    ];
    for (cells, groups, active) in candidates {
        let plan = Plan {
            name_width,
            cells,
            groups,
            active,
        };
        if plan.content_width() <= available {
            return plan;
        }
    }

    // Nothing fits: the name is cut, so the other parts stay readable.
    Plan {
        name_width: available.saturating_sub(MARKER.width() as u16 + 1),
        cells: 0,
        groups: 0,
        active: false,
    }
}

/// The hints that fit into the box.
fn pick_hints(width: u16) -> Vec<(&'static str, &'static str)> {
    let full = [("j/k", "select"), ("enter", "apply"), ("esc", "cancel")];
    let medium = [("enter", "apply"), ("esc", "cancel")];
    let short = [("esc", "cancel")];
    for set in [&full[..], &medium[..], &short[..]] {
        if dialog::hints_width(set) <= width {
            return set.to_vec();
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_name_gets_its_own_room() {
        let themes = themes("tokyo-night", &ColorConfig::default());
        let name_width = themes
            .iter()
            .map(|theme| theme.name.width() as u16)
            .max()
            .unwrap();
        assert_eq!(name_width, "catppuccin-macchiato".len() as u16);
    }

    #[test]
    fn a_name_never_runs_into_the_colors() {
        let plan = choose_plan(42, 20);
        assert_eq!(plan.name_width, 20);
        // The sign (2), the name (20), a space, three colors (8) and the
        // word "active" (8).
        assert_eq!(plan.content_width(), 40);
    }

    #[test]
    fn a_narrow_box_gives_up_the_colors_first() {
        let plan = choose_plan(30, 20);
        assert_eq!(plan.name_width, 20);
        assert!(plan.content_width() <= 30);
    }

    #[test]
    fn a_very_narrow_box_still_shows_the_name() {
        let plan = choose_plan(22, 20);
        assert_eq!(plan.name_width, 20);
        assert!(plan.content_width() <= 22);
    }

    #[test]
    fn a_box_that_is_too_narrow_cuts_the_name() {
        let plan = choose_plan(12, 20);
        assert!(plan.content_width() <= 12);
    }
}

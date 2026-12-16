// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Borderless section chrome, 2-row underlined tab strip, and keycap status bar.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::ui::theme::Theme;

/// Tab labels shown across the top navigation strip.
pub const TAB_TITLES: [&str; 6] = [
    "Overview",
    "CPU",
    "GPU/NPU",
    "Net/Disk",
    "Processes",
    "Sensors",
];

/// Hitbox returned for each tab rendered by [`render_tab_bar`] so mouse clicks switch tabs.
#[derive(Debug, Clone, Copy)]
pub struct TabHitbox {
    pub index: usize,
    pub x_start: u16,
    pub x_end: u16,
    pub row: u16,
}

/// Draws a borderless section header with a single-colored metric string:
/// `▎ Title  metric ──────────`.
pub fn draw_section_header(
    buf: &mut Buffer,
    area: Rect,
    title: &str,
    metric: &str,
    accent: ratatui::style::Color,
    theme: &Theme,
) {
    let metrics = if metric.is_empty() {
        Vec::new()
    } else {
        vec![(metric, accent)]
    };
    draw_section_header_spans(buf, area, title, &metrics, accent, theme);
}

/// Draws a borderless section header with individually colored metric spans:
/// `▎ Title  span1 span2 ... ──────────`.
pub fn draw_section_header_spans(
    buf: &mut Buffer,
    area: Rect,
    title: &str,
    metrics: &[(&str, ratatui::style::Color)],
    accent: ratatui::style::Color,
    theme: &Theme,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let y = area.y;
    let bar_style = if theme.no_color {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(accent).add_modifier(Modifier::BOLD)
    };
    let title_style = Style::default().fg(theme.fg).add_modifier(Modifier::BOLD);
    let rule_style = Style::default().fg(theme.rule);

    let mut x = area.x;
    let put = |buf: &mut Buffer, x: &mut u16, s: &str, style: Style| {
        if *x >= area.right() {
            return;
        }
        let avail = (area.right() - *x) as usize;
        let clipped: String = s.chars().take(avail).collect();
        let w = clipped.chars().count() as u16;
        buf.set_string(*x, y, &clipped, style);
        *x = x.saturating_add(w);
    };

    put(buf, &mut x, "▎ ", bar_style);
    put(buf, &mut x, title, title_style);
    if !metrics.is_empty() {
        put(buf, &mut x, "  ", Style::default());
        for &(text, color) in metrics {
            let style = if theme.no_color {
                Style::default()
            } else {
                Style::default().fg(color)
            };
            put(buf, &mut x, text, style);
        }
    }
    if x + 1 < area.right() {
        put(buf, &mut x, " ", Style::default());
        while x < area.right() {
            buf[(x, y)].set_char('─').set_style(rule_style);
            x += 1;
        }
    }
}

/// Renders the 2-row top tab strip (`━` active underline, `─` inactive) plus live right telemetry.
pub fn render_tab_bar(
    buf: &mut Buffer,
    area: Rect,
    active_tab: usize,
    right_pill: &str,
    theme: &Theme,
) -> Vec<TabHitbox> {
    let mut hitboxes = Vec::with_capacity(TAB_TITLES.len());
    if area.width == 0 || area.height == 0 {
        return hitboxes;
    }
    let y_label = area.y;
    let y_rule = area.y + u16::from(area.height >= 2);
    let base_bg = if theme.no_color {
        Style::default()
    } else {
        Style::default().bg(theme.bg)
    };
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            buf[(x, y)].set_style(base_bg);
        }
    }

    let mut x = area.x;
    let brand = " tach ";
    let brand_style = if theme.no_color {
        Style::default().add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD)
    };
    buf.set_string(x, y_label, brand, brand_style);
    x += brand.chars().count() as u16;
    if area.height >= 2 {
        for bx in area.x..x.min(area.right()) {
            buf[(bx, y_rule)]
                .set_char('─')
                .set_style(Style::default().fg(theme.rule));
        }
    }

    let pill_w = right_pill.chars().count() as u16;
    let tabs_limit = area.right().saturating_sub(if area.width > pill_w + 20 {
        pill_w + 2
    } else {
        0
    });

    for (idx, title) in TAB_TITLES.iter().enumerate() {
        let num = format!("{} ", idx + 1);
        let text = *title;
        let total_w = (num.len() + text.len()) as u16;
        if x + total_w > tabs_limit {
            break;
        }
        let is_active = idx == active_tab;
        let num_style = if is_active {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.fg_dim)
        };
        let label_style = if is_active {
            let s = Style::default().fg(theme.fg).add_modifier(Modifier::BOLD);
            if theme.no_color {
                s.add_modifier(Modifier::REVERSED)
            } else {
                s
            }
        } else {
            Style::default().fg(theme.fg_muted)
        };
        let x_start = x;
        buf.set_string(x, y_label, &num, num_style);
        x += num.len() as u16;
        buf.set_string(x, y_label, text, label_style);
        x += text.len() as u16;
        if area.height >= 2 {
            let (ch, u_style) = if is_active {
                ('━', Style::default().fg(theme.accent))
            } else {
                ('─', Style::default().fg(theme.rule))
            };
            for ux in x_start..x {
                buf[(ux, y_rule)].set_char(ch).set_style(u_style);
            }
        }
        hitboxes.push(TabHitbox {
            index: idx,
            x_start,
            x_end: x,
            row: y_label,
        });
        x = x.saturating_add(1);
    }

    if area.height >= 2 {
        for rx in x.min(area.right())..area.right() {
            if buf[(rx, y_rule)].symbol() == " " {
                buf[(rx, y_rule)]
                    .set_char('─')
                    .set_style(Style::default().fg(theme.rule));
            }
        }
    }

    if area.width > pill_w + 20 && !right_pill.is_empty() {
        let px = area.right().saturating_sub(pill_w + 1);
        buf.set_string(px, y_label, right_pill, Style::default().fg(theme.fg_muted));
    }

    hitboxes
}

/// Renders the keycap-grammar bottom status bar with optional status message / mode chips.
pub fn render_status_bar(
    buf: &mut Buffer,
    area: Rect,
    hints: &[(&str, &str)],
    mode_chips: &[(&str, bool)],
    toast: Option<&str>,
    theme: &Theme,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let bg_style = if theme.no_color {
        Style::default()
    } else {
        Style::default().bg(theme.surface).fg(theme.fg_muted)
    };
    for x in area.x..area.right() {
        buf[(x, area.y)].set_char(' ').set_style(bg_style);
    }

    let mut chips_text = String::new();
    for (chip, active) in mode_chips {
        if *active {
            if !chips_text.is_empty() {
                chips_text.push(' ');
            }
            chips_text.push_str(&format!("[{chip}]"));
        }
    }
    let chips_w = chips_text.chars().count();
    let right_reserve = if toast.is_none() && chips_w > 0 && (area.width as usize) > chips_w + 14 {
        chips_w + 2
    } else {
        0
    };
    let hints_budget = (area.width as usize).saturating_sub(right_reserve);

    let base_chars: usize = hints
        .iter()
        .map(|(key, label)| key.chars().count() + 2 + label.chars().count())
        .sum();
    let count = hints.len();
    let gaps = count.saturating_sub(1);
    let wide_w = 1 + base_chars + count + gaps * 2;
    let med_w = 1 + base_chars + count + gaps;
    let (item_sep, key_sep) = if wide_w <= hints_budget {
        ("  ", " ")
    } else if med_w <= hints_budget {
        (" ", " ")
    } else {
        (" ", "")
    };

    let mut spans: Vec<Span<'_>> = Vec::new();
    spans.push(Span::styled(" ", bg_style));
    for (i, (key, label)) in hints.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(item_sep, bg_style));
        }
        let key_style = if theme.no_color {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .bg(theme.surface)
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        };
        spans.push(Span::styled(format!("[{key}]"), key_style));
        spans.push(Span::styled(format!("{key_sep}{label}"), bg_style));
    }

    let line = Line::from(spans);
    buf.set_line(area.x, area.y, &line, hints_budget as u16);

    // Right-aligned toast or mode chips.
    if let Some(msg) = toast {
        let style = if theme.no_color {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .bg(theme.surface)
                .fg(theme.warn)
                .add_modifier(Modifier::BOLD)
        };
        let clipped: String = msg.chars().take((area.width / 2) as usize).collect();
        let clipped_w = clipped.chars().count() as u16;
        let x = area.right().saturating_sub(clipped_w + 1);
        if x > area.x {
            buf[(x - 1, area.y)].set_char(' ').set_style(bg_style);
        }
        buf.set_string(x, area.y, &clipped, style);
        return;
    }

    if right_reserve > 0 {
        let rx = area.right().saturating_sub(chips_w as u16 + 1);
        let style = if theme.no_color {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .bg(theme.surface)
                .fg(theme.good)
                .add_modifier(Modifier::BOLD)
        };
        buf.set_string(rx, area.y, &chips_text, style);
    }
}

/// Formats a compact scroll range and directional cue (`1–22/31 ↓`), or `None` when everything fits.
pub fn format_scroll_badge(offset: usize, visible: usize, total: usize) -> Option<String> {
    if visible == 0 || total <= visible {
        return None;
    }
    let max_scroll = total - visible;
    let clamped = offset.min(max_scroll);
    let start = clamped + 1;
    let end = (clamped + visible).min(total);
    let arrow = if clamped > 0 && end < total {
        "↕"
    } else if end < total {
        "↓"
    } else {
        "↑"
    };
    Some(format!("{start}–{end}/{total} {arrow}"))
}

/// Renders a slim vertical scrollbar (`│` track, `┃` thumb) in the rightmost column of `area`
/// when `total > visible`. Avoids block glyphs so slim-bar UI invariants stay clean.
pub fn draw_vertical_scrollbar(
    buf: &mut Buffer,
    area: Rect,
    offset: usize,
    visible: usize,
    total: usize,
    theme: &Theme,
) {
    if total <= visible || visible == 0 || area.height < 2 || area.width < 2 {
        return;
    }
    let h = area.height as usize;
    let max_scroll = total.saturating_sub(visible);
    let thumb_h = ((visible * h) / total).clamp(1, h);
    let travel = h.saturating_sub(thumb_h);
    let thumb_top = if max_scroll == 0 || travel == 0 {
        0
    } else {
        (offset.min(max_scroll) * travel + max_scroll / 2) / max_scroll
    };
    let thumb_end = thumb_top + thumb_h;
    let x = area.right() - 1;
    let track_style = if theme.no_color {
        Style::default().add_modifier(Modifier::DIM)
    } else {
        Style::default().fg(theme.rule)
    };
    let thumb_style = if theme.no_color {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.accent)
    };
    for row in 0..h {
        let y = area.y + row as u16;
        if row >= thumb_top && row < thumb_end {
            buf[(x, y)].set_char('┃').set_style(thumb_style);
        } else {
            buf[(x, y)].set_char('│').set_style(track_style);
        }
    }
}

/// Draws right-aligned colored spans flush-right on `area.y` with a single leading space
/// separating them from the section rule, skipping if the header is too narrow for the title.
pub fn draw_section_header_right(
    buf: &mut Buffer,
    area: Rect,
    spans: &[(&str, ratatui::style::Color)],
    theme: &Theme,
) {
    if area.height == 0 {
        return;
    }
    let text_w: u16 = spans.iter().map(|(s, _)| s.chars().count() as u16).sum();
    if text_w == 0 {
        return;
    }
    let total_w = text_w.saturating_add(1);
    if area.width <= total_w + 10 {
        return;
    }
    let y = area.y;
    let mut x = area.right().saturating_sub(total_w);
    buf[(x, y)].set_char(' ').set_style(Style::default());
    x = x.saturating_add(1);
    for &(text, color) in spans {
        let style = if theme.no_color {
            Style::default()
        } else {
            Style::default().fg(color)
        };
        let w = text.chars().count() as u16;
        buf.set_string(x, y, text, style);
        x = x.saturating_add(w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::ThemeId;

    #[test]
    fn format_scroll_badge_covers_bounds_and_directions() {
        assert_eq!(format_scroll_badge(0, 10, 10), None);
        assert_eq!(format_scroll_badge(0, 10, 5), None);
        assert_eq!(format_scroll_badge(0, 0, 20), None);
        assert_eq!(format_scroll_badge(0, 10, 25).as_deref(), Some("1–10/25 ↓"));
        assert_eq!(format_scroll_badge(5, 10, 25).as_deref(), Some("6–15/25 ↕"));
        assert_eq!(
            format_scroll_badge(15, 10, 25).as_deref(),
            Some("16–25/25 ↑")
        );
        // Out-of-bounds offset clamps cleanly to the bottom range.
        assert_eq!(
            format_scroll_badge(999, 10, 25).as_deref(),
            Some("16–25/25 ↑")
        );
    }

    #[test]
    fn draw_vertical_scrollbar_positions_thumb_and_skips_when_fitting() {
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let area = Rect::new(0, 0, 10, 6);

        // No-op when everything fits.
        let mut fit_buf = Buffer::empty(area);
        draw_vertical_scrollbar(&mut fit_buf, area, 0, 10, 10, &theme);
        assert!(
            (0..6).all(|y| fit_buf[(9, y)].symbol() == " "),
            "expected no scrollbar when content fits"
        );

        let col_symbols = |offset: usize| -> Vec<String> {
            let mut buf = Buffer::empty(area);
            draw_vertical_scrollbar(&mut buf, area, offset, 10, 30, &theme);
            (0..6).map(|y| buf[(9, y)].symbol().to_string()).collect()
        };

        let top = col_symbols(0);
        assert_eq!(top, vec!["┃", "┃", "│", "│", "│", "│"]);

        let mid = col_symbols(10);
        assert_eq!(mid, vec!["│", "│", "┃", "┃", "│", "│"]);

        let bot = col_symbols(20);
        assert_eq!(bot, vec!["│", "│", "│", "│", "┃", "┃"]);
    }

    #[test]
    fn draw_section_header_right_preserves_title_and_guards_narrow_width() {
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let area = Rect::new(0, 0, 40, 1);
        let mut buf = Buffer::empty(area);
        draw_section_header(&mut buf, area, "Inspector", "", theme.accent, &theme);
        draw_section_header_right(
            &mut buf,
            area,
            &[("1–10/25 ↓", theme.accent), ("  [Esc/i]", theme.fg_dim)],
            &theme,
        );
        let line: String = (0..40).map(|x| buf[(x, 0)].symbol()).collect();
        assert!(
            line.starts_with("▎ Inspector "),
            "title clobbered: {line:?}"
        );
        assert!(
            line.ends_with(" 1–10/25 ↓  [Esc/i]"),
            "right badge misplaced: {line:?}"
        );

        // Narrow header skips drawing right spans instead of overwriting title.
        let narrow = Rect::new(0, 0, 20, 1);
        let mut narrow_buf = Buffer::empty(narrow);
        draw_section_header(
            &mut narrow_buf,
            narrow,
            "Inspector",
            "",
            theme.accent,
            &theme,
        );
        draw_section_header_right(
            &mut narrow_buf,
            narrow,
            &[("1–10/25 ↓", theme.accent)],
            &theme,
        );
        let nline: String = (0..20).map(|x| narrow_buf[(x, 0)].symbol()).collect();
        assert!(nline.starts_with("▎ Inspector"));
        assert!(!nline.contains("1–10/25"));
    }

    #[test]
    fn render_status_bar_reserves_mode_chip_width_at_80_cols() {
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let area = Rect::new(0, 0, 80, 1);
        let mut buf = Buffer::empty(area);
        let hints = [
            ("1-6", "Tabs"),
            ("Space", "Pause"),
            ("+/-", "Rate"),
            ("T", "Theme"),
            ("m", "Mirror"),
            ("?", "Help"),
            ("q", "Quit"),
        ];
        render_status_bar(&mut buf, area, &hints, &[("STACKED", true)], None, &theme);
        let line: String = (0..80).map(|x| buf[(x, 0)].symbol()).collect();
        assert!(
            line.contains("Quit [STACKED]") || line.contains("Quit  [STACKED]"),
            "expected Quit separated from [STACKED] at 80 cols: {line:?}"
        );
    }
}

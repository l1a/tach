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
    draw_section_header_full(buf, area, title, metrics, &[], accent, theme);
}

/// Draws a borderless section header with colored left metric spans and optional right-aligned
/// spans (`▎ Title  span1 span2 ────── right1 right2`). Never overwrites the title or right spans:
/// overflowing left metrics clip cleanly with `…`, and narrow headers omit right spans cleanly.
#[allow(clippy::too_many_arguments)]
pub fn draw_section_header_full(
    buf: &mut Buffer,
    area: Rect,
    title: &str,
    metrics: &[(&str, ratatui::style::Color)],
    right_spans: &[(&str, ratatui::style::Color)],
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

    let title_w = 2 + title.chars().count();
    let right_w: usize = right_spans.iter().map(|(s, _)| s.chars().count()).sum();
    let show_right = right_w > 0 && usize::from(area.width) >= title_w + 1 + right_w;
    let left_limit = if show_right {
        area.right().saturating_sub(right_w as u16 + 1)
    } else {
        area.right()
    };

    let mut x = area.x;
    let put_to = |buf: &mut Buffer, x: &mut u16, limit: u16, s: &str, style: Style| {
        if *x >= limit {
            return;
        }
        let avail = (limit - *x) as usize;
        let clipped: String = s.chars().take(avail).collect();
        let w = clipped.chars().count() as u16;
        buf.set_string(*x, y, &clipped, style);
        *x = x.saturating_add(w);
    };

    put_to(buf, &mut x, left_limit, "▎ ", bar_style);
    put_to(buf, &mut x, left_limit, title, title_style);
    if !metrics.is_empty() && left_limit.saturating_sub(x) >= 4 {
        let metrics_w: usize = metrics.iter().map(|(s, _)| s.chars().count()).sum();
        put_to(buf, &mut x, left_limit, "  ", Style::default());
        let avail_after_gap = left_limit.saturating_sub(x) as usize;
        let truncated = metrics_w > avail_after_gap;
        let text_limit = if truncated {
            left_limit.saturating_sub(1)
        } else {
            left_limit
        };
        let mut last_style = if theme.no_color {
            Style::default()
        } else {
            Style::default().fg(theme.fg_muted)
        };
        for &(text, color) in metrics {
            let style = if theme.no_color {
                Style::default()
            } else {
                Style::default().fg(color)
            };
            if x < text_limit {
                last_style = style;
                put_to(buf, &mut x, text_limit, text, style);
            }
        }
        if truncated && x < left_limit {
            buf[(x, y)].set_char('…').set_style(last_style);
            x = x.saturating_add(1);
        }
    }
    if x + 1 < left_limit {
        put_to(buf, &mut x, left_limit, " ", Style::default());
        while x < left_limit {
            buf[(x, y)].set_char('─').set_style(rule_style);
            x += 1;
        }
    }
    if show_right {
        if left_limit < area.right() {
            buf[(left_limit, y)]
                .set_char(' ')
                .set_style(Style::default());
        }
        let mut rx = left_limit.saturating_add(1);
        for &(text, color) in right_spans {
            let style = if theme.no_color {
                Style::default()
            } else {
                Style::default().fg(color)
            };
            put_to(buf, &mut rx, area.right(), text, style);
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

/// Width-adaptive shortcut groups rendered in the bottom status bar.
///
/// `primary` hints appear first, `extra` hints are progressively added when wide spacing fits
/// within the available width (after reserving active mode chips), and `tail` hints (such as
/// `? Help` and `q Quit`) are always pinned last so they are never crowded out.
#[derive(Debug, Clone, Copy, Default)]
pub struct StatusHints<'a> {
    pub primary: &'a [(&'a str, &'a str)],
    pub extra: &'a [(&'a str, &'a str)],
    pub tail: &'a [(&'a str, &'a str)],
}

fn measure_hints(items: &[(&str, &str)], item_sep_w: usize, key_sep_w: usize) -> usize {
    if items.is_empty() {
        return 0;
    }
    let body: usize = items
        .iter()
        .map(|(k, l)| k.chars().count() + 2 + key_sep_w + l.chars().count())
        .sum();
    1 + body + items.len().saturating_sub(1) * item_sep_w
}

/// Hitbox returned for each clickable shortcut or mode chip rendered by [`render_status_bar`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusBarHitbox {
    pub key: &'static str,
    pub x_start: u16,
    pub x_end: u16,
    pub row: u16,
}

/// Renders the keycap-grammar bottom status bar with width-adaptive hints and mode chips.
pub fn render_status_bar(
    buf: &mut Buffer,
    area: Rect,
    hints: &StatusHints<'static>,
    mode_chips: &[(&'static str, bool)],
    toast: Option<&str>,
    theme: &Theme,
) -> Vec<StatusBarHitbox> {
    let mut hitboxes = Vec::new();
    if area.width == 0 || area.height == 0 {
        return hitboxes;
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

    let mut base: Vec<(&str, &str)> =
        Vec::with_capacity(hints.primary.len() + hints.extra.len() + hints.tail.len());
    base.extend_from_slice(hints.primary);
    base.extend_from_slice(hints.tail);

    let (chosen, item_sep, key_sep) = if measure_hints(&base, 2, 1) <= hints_budget {
        let mut selected: Vec<(&str, &str)> =
            Vec::with_capacity(hints.primary.len() + hints.extra.len() + hints.tail.len());
        selected.extend_from_slice(hints.primary);
        for &item in hints.extra {
            let mut cand = selected.clone();
            cand.push(item);
            cand.extend_from_slice(hints.tail);
            if measure_hints(&cand, 2, 1) <= hints_budget {
                selected.push(item);
            }
        }
        selected.extend_from_slice(hints.tail);
        (selected, "  ", " ")
    } else if measure_hints(&base, 1, 1) <= hints_budget {
        (base, " ", " ")
    } else if measure_hints(&base, 1, 0) <= hints_budget {
        (base, " ", "")
    } else {
        let mut selected: Vec<(&str, &str)> =
            Vec::with_capacity(hints.primary.len() + hints.tail.len());
        if measure_hints(hints.tail, 1, 0) <= hints_budget {
            for &item in hints.primary {
                let mut cand = selected.clone();
                cand.push(item);
                cand.extend_from_slice(hints.tail);
                if measure_hints(&cand, 1, 0) <= hints_budget {
                    selected.push(item);
                } else {
                    break;
                }
            }
            selected.extend_from_slice(hints.tail);
        } else {
            for &item in hints.tail.iter().rev() {
                let mut cand = vec![item];
                cand.extend_from_slice(&selected);
                if measure_hints(&cand, 1, 0) <= hints_budget {
                    selected = cand;
                }
            }
        }
        if selected.is_empty()
            && let Some(&fallback) = hints.tail.last().or_else(|| hints.primary.first())
        {
            selected.push(fallback);
        }
        (selected, " ", "")
    };

    let mut spans: Vec<Span<'_>> = Vec::new();
    spans.push(Span::styled(" ", bg_style));
    let hints_limit = area.x.saturating_add(hints_budget as u16);
    let mut cur_x = area.x.saturating_add(1);
    for (i, (key, label)) in chosen.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(item_sep, bg_style));
            cur_x = cur_x.saturating_add(item_sep.chars().count() as u16);
        }
        let key_style = if theme.no_color {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .bg(theme.surface)
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        };
        let item_w =
            (key.chars().count() + 2 + key_sep.chars().count() + label.chars().count()) as u16;
        let x_end = cur_x.saturating_add(item_w).min(hints_limit);
        if cur_x < x_end {
            hitboxes.push(StatusBarHitbox {
                key,
                x_start: cur_x,
                x_end,
                row: area.y,
            });
        }
        cur_x = cur_x.saturating_add(item_w);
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
        let toast_start = if x > area.x { x - 1 } else { x };
        hitboxes.retain_mut(|h| {
            h.x_end = h.x_end.min(toast_start);
            h.x_start < h.x_end
        });
        return hitboxes;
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
        let mut cx = rx;
        for &(chip, active) in mode_chips {
            if active {
                let w = (chip.chars().count() + 2) as u16;
                let x_end = cx.saturating_add(w).min(area.right());
                if cx < x_end {
                    hitboxes.push(StatusBarHitbox {
                        key: chip,
                        x_start: cx,
                        x_end,
                        row: area.y,
                    });
                }
                cx = cx.saturating_add(w + 1);
            }
        }
    }
    hitboxes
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
    fn draw_section_header_full_clips_left_metric_and_guards_narrow_width() {
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        // Wide header: title, left metric, rule, and right spans all render with spacing.
        let area = Rect::new(0, 0, 48, 1);
        let mut buf = Buffer::empty(area);
        draw_section_header_full(
            &mut buf,
            area,
            "Inspector",
            &[("Running", theme.good)],
            &[("1–10/25 ↓", theme.accent), ("  [Esc/i]", theme.fg_dim)],
            theme.accent,
            &theme,
        );
        let line: String = (0..48).map(|x| buf[(x, 0)].symbol()).collect();
        assert!(line.starts_with("▎ Inspector  Running ─"), "{line:?}");
        assert!(line.ends_with(" 1–10/25 ↓  [Esc/i]"), "{line:?}");

        // Medium header: colliding left metric truncates cleanly with `…` before right badge.
        let med = Rect::new(0, 0, 35, 1);
        let mut med_buf = Buffer::empty(med);
        draw_section_header_full(
            &mut med_buf,
            med,
            "Interfaces",
            &[("State / Rate / Packets", theme.net_tx)],
            &[("1–6/8 ↓", theme.accent)],
            theme.net_tx,
            &theme,
        );
        let mline: String = (0..35).map(|x| med_buf[(x, 0)].symbol()).collect();
        assert!(mline.starts_with("▎ Interfaces  "), "{mline:?}");
        assert!(
            mline.ends_with("… 1–6/8 ↓"),
            "expected ellipsis before badge: {mline:?}"
        );
        assert!(!mline.contains("Pac "), "mid-word overwrite: {mline:?}");

        // Narrow header: title stays intact and right spans are cleanly omitted.
        let narrow = Rect::new(0, 0, 20, 1);
        let mut narrow_buf = Buffer::empty(narrow);
        draw_section_header_full(
            &mut narrow_buf,
            narrow,
            "Inspector",
            &[("Running 4 thr", theme.good)],
            &[("1–10/25 ↓", theme.accent)],
            theme.accent,
            &theme,
        );
        let nline: String = (0..20).map(|x| narrow_buf[(x, 0)].symbol()).collect();
        assert!(nline.starts_with("▎ Inspector"), "{nline:?}");
        assert!(!nline.contains("1–10/25"), "{nline:?}");
    }

    #[test]
    fn render_status_bar_reserves_mode_chip_width_at_80_cols() {
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let area = Rect::new(0, 0, 80, 1);
        let mut buf = Buffer::empty(area);
        let hints = StatusHints {
            primary: &[
                ("m", "Mirror"),
                ("I", "CPU%"),
                ("Space", "Pause"),
                ("+/-", "Rate"),
            ],
            extra: &[("r", "Refresh"), ("T", "Theme"), ("Enter", "Procs")],
            tail: &[("?", "Help"), ("q", "Quit")],
        };
        let hits = render_status_bar(&mut buf, area, &hints, &[("STACKED", true)], None, &theme);
        let line: String = (0..80).map(|x| buf[(x, 0)].symbol()).collect();
        assert!(
            line.contains("Quit [STACKED]") || line.contains("Quit  [STACKED]"),
            "expected Quit separated from [STACKED] at 80 cols: {line:?}"
        );
        assert!(
            line.contains("Help"),
            "expected pinned Help at 80 cols: {line:?}"
        );
        assert!(
            !line.contains("Refresh"),
            "extra Refresh should be omitted cleanly at 80 cols with [STACKED]: {line:?}"
        );
        let chip_hit = hits
            .iter()
            .find(|h| h.key == "STACKED")
            .expect("STACKED chip hitbox");
        let chip_slice: String = (chip_hit.x_start..chip_hit.x_end)
            .map(|x| buf[(x, chip_hit.row)].symbol())
            .collect();
        assert_eq!(chip_slice, "[STACKED]");
        let help_hit = hits.iter().find(|h| h.key == "?").expect("? hint hitbox");
        let help_slice: String = (help_hit.x_start..help_hit.x_end)
            .map(|x| buf[(x, help_hit.row)].symbol())
            .collect();
        assert!(help_slice.starts_with("[?]") && help_slice.ends_with("Help"));

        // Wide 120-col terminal progressively reveals extra hints while keeping tail last.
        let wide_area = Rect::new(0, 0, 120, 1);
        let mut wide_buf = Buffer::empty(wide_area);
        let wide_hits = render_status_bar(
            &mut wide_buf,
            wide_area,
            &hints,
            &[("STACKED", true)],
            None,
            &theme,
        );
        let wide_line: String = (0..120).map(|x| wide_buf[(x, 0)].symbol()).collect();
        assert!(
            wide_line.contains("Refresh")
                && wide_line.contains("Theme")
                && wide_line.contains("Procs")
                && wide_line.contains("Help")
                && wide_line.contains("Quit"),
            "expected extra hints and pinned tail at 120 cols: {wide_line:?}"
        );
        let refresh_hit = wide_hits
            .iter()
            .find(|h| h.key == "r")
            .expect("Refresh hint hitbox");
        let refresh_text: String = (refresh_hit.x_start..refresh_hit.x_end)
            .map(|x| wide_buf[(x, refresh_hit.row)].symbol())
            .collect();
        assert_eq!(refresh_text, "[r] Refresh");

        // Multiple active mode chips each receive exact hitboxes.
        let multi_area = Rect::new(0, 0, 132, 1);
        let mut multi_buf = Buffer::empty(multi_area);
        let multi_hits = render_status_bar(
            &mut multi_buf,
            multi_area,
            &hints,
            &[("PAUSED", true), ("STACKED", true)],
            None,
            &theme,
        );
        for (key, expected) in [("PAUSED", "[PAUSED]"), ("STACKED", "[STACKED]")] {
            let h = multi_hits
                .iter()
                .find(|h| h.key == key)
                .expect("mode chip hitbox");
            let text: String = (h.x_start..h.x_end)
                .map(|x| multi_buf[(x, h.row)].symbol())
                .collect();
            assert_eq!(text, expected);
        }

        // Narrow 48-col terminal drops whole hints instead of mid-word clipping and preserves tail.
        let narrow_area = Rect::new(0, 0, 48, 1);
        let mut narrow_buf = Buffer::empty(narrow_area);
        let narrow_hits =
            render_status_bar(&mut narrow_buf, narrow_area, &hints, &[], None, &theme);
        let narrow_line: String = (0..48).map(|x| narrow_buf[(x, 0)].symbol()).collect();
        assert!(
            narrow_line.contains("Help") && narrow_line.contains("Quit"),
            "expected pinned tail preserved at 48 cols: {narrow_line:?}"
        );
        assert!(narrow_hits.iter().any(|h| h.key == "q"));

        // Very narrow modal (empty tail) clips its first primary hint rather than going blank.
        let modal_hints = StatusHints {
            primary: &[("Esc/?/h/q", "Close")],
            extra: &[],
            tail: &[],
        };
        let tiny_area = Rect::new(0, 0, 12, 1);
        let mut tiny_buf = Buffer::empty(tiny_area);
        let tiny_hits =
            render_status_bar(&mut tiny_buf, tiny_area, &modal_hints, &[], None, &theme);
        let tiny_line: String = (0..12).map(|x| tiny_buf[(x, 0)].symbol()).collect();
        assert!(
            tiny_line.contains("[Esc/?/h/q]"),
            "expected clipped modal hint instead of blank bar at 12 cols: {tiny_line:?}"
        );
        assert_eq!(tiny_hits.len(), 1);
        assert_eq!(tiny_hits[0].key, "Esc/?/h/q");
        assert_eq!(tiny_hits[0].x_start, 1);
        assert_eq!(tiny_hits[0].x_end, 12);

        // Active toast trims/drops overlapping hint hitboxes so clicking the toast cannot quit.
        let toast_msg = "Overview GPU: Auto";
        let toast_area = Rect::new(0, 0, 80, 1);
        let mut toast_buf = Buffer::empty(toast_area);
        let toast_hits = render_status_bar(
            &mut toast_buf,
            toast_area,
            &hints,
            &[("STACKED", true)],
            Some(toast_msg),
            &theme,
        );
        let toast_x = toast_area
            .right()
            .saturating_sub(toast_msg.chars().count() as u16 + 1);
        let toast_start = toast_x.saturating_sub(1);
        assert!(
            toast_hits.iter().all(|h| h.x_end <= toast_start),
            "expected no hitbox overlapping toast ({toast_start}..): {toast_hits:?}"
        );
        assert!(
            !toast_hits.iter().any(|h| h.key == "q"),
            "expected covered [q] Quit hitbox to be dropped: {toast_hits:?}"
        );
    }
}

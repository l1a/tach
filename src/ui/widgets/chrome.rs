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
    "Disk/Net",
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

    let base_chars: usize = hints
        .iter()
        .map(|(key, label)| key.chars().count() + 2 + label.chars().count())
        .sum();
    let count = hints.len();
    let gaps = count.saturating_sub(1);
    let wide_w = 1 + base_chars + count + gaps * 2;
    let med_w = 1 + base_chars + count + gaps;
    let (item_sep, key_sep) = if wide_w <= area.width as usize {
        ("  ", " ")
    } else if med_w <= area.width as usize {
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
    buf.set_line(area.x, area.y, &line, area.width);

    // Right-aligned toast or mode chips.
    let right_text = if let Some(msg) = toast {
        let style = if theme.no_color {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .bg(theme.surface)
                .fg(theme.warn)
                .add_modifier(Modifier::BOLD)
        };
        let clipped: String = msg.chars().take((area.width / 2) as usize).collect();
        let x = area
            .right()
            .saturating_sub(clipped.chars().count() as u16 + 1);
        buf.set_string(x, area.y, &clipped, style);
        return;
    } else {
        let mut s = String::new();
        for (chip, active) in mode_chips {
            if *active {
                if !s.is_empty() {
                    s.push(' ');
                }
                s.push_str(&format!("[{chip}]"));
            }
        }
        s
    };

    if !right_text.is_empty() && area.width > right_text.chars().count() as u16 + 12 {
        let rx = area
            .right()
            .saturating_sub(right_text.chars().count() as u16 + 1);
        let style = if theme.no_color {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .bg(theme.surface)
                .fg(theme.good)
                .add_modifier(Modifier::BOLD)
        };
        buf.set_string(rx, area.y, &right_text, style);
    }
}

// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Compact multi-column P/E-aware per-core glow-bar grid.

use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Widget;
use retch_sysinfo::{CoreKind, CoreSnapshot};

use crate::ui::theme::Theme;
use crate::ui::widgets::glow_bar::{BarAnimations, GlowBar};

/// Renders a responsive multi-column grid of per-core glow bars with P/E tier labels.
pub fn render_core_grid(
    buf: &mut Buffer,
    area: Rect,
    cores: &[CoreSnapshot],
    show_freq: bool,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    if area.width < 12 || area.height == 0 || cores.is_empty() {
        return;
    }
    let min_col_w = if show_freq { 21u16 } else { 14u16 };
    let max_cols = (area.width / min_col_w).max(1) as usize;
    let rows_avail = area.height as usize;
    let cols = if cores.len() <= rows_avail {
        1
    } else {
        cores.len().div_ceil(rows_avail).min(max_cols).max(1)
    };
    let col_w = area.width / cols as u16;
    let gap = u16::from(cols > 1);
    let inner_w = col_w.saturating_sub(gap);

    let max_items = cols * rows_avail;
    let display_count = cores.len().min(max_items);
    let rows_per_col = display_count.div_ceil(cols).max(1);

    for (idx, core) in cores.iter().take(display_count).enumerate() {
        let col = idx / rows_per_col;
        let row = idx % rows_per_col;
        let x = area.x + col as u16 * col_w;
        let y = area.y + row as u16;
        if x >= area.right() || y >= area.bottom() {
            continue;
        }
        let (prefix, label_color) = match core.kind {
            CoreKind::Performance => ("P", theme.accent),
            CoreKind::Efficiency => ("E", theme.good),
            _ => ("C", theme.fg_muted),
        };
        let id_str = format!("{prefix}{:<2} ", core.id);
        let pct_anim = anims.sample(&format!("cpu.core.{}", core.id), core.usage.total_pct, now);
        let pct_str = format!(" {:>3.0}%", pct_anim);
        let freq_str = if show_freq {
            core.freq_mhz
                .map(|m| format!(" {:>3.1}G", m as f64 / 1000.0))
                .unwrap_or_else(|| "     ".to_string())
        } else {
            String::new()
        };

        let id_w = id_str.len() as u16;
        let tail_w = (pct_str.len() + freq_str.len()) as u16;
        let bar_w = inner_w.saturating_sub(id_w + tail_w);

        let id_style = if theme.no_color {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(label_color)
        };
        buf.set_string(x, y, &id_str, id_style);
        if bar_w > 0 {
            GlowBar {
                pct: pct_anim,
                ramp: if pct_anim >= 85.0 {
                    theme.temp_ramp
                } else {
                    theme.cpu_ramp
                },
                track_style: Style::default().fg(theme.rule),
                no_color: theme.no_color,
            }
            .render(Rect::new(x + id_w, y, bar_w, 1), buf);
        }
        let tail_x = x + id_w + bar_w;
        buf.set_string(tail_x, y, &pct_str, Style::default().fg(theme.fg));
        if show_freq && !freq_str.is_empty() {
            buf.set_string(
                tail_x + pct_str.len() as u16,
                y,
                &freq_str,
                Style::default().fg(theme.fg_dim),
            );
        }
    }
}

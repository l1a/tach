// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Segmented multi-category memory bar (`Active`, `Cached`, `Buffers`, `Slab`, `Free`).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::Widget;

use crate::ui::theme::Theme;

/// Stacked horizontal RAM allocation bar with proportional color segments.
pub struct SegmentedMemBar<'a> {
    pub mem: &'a retch_sysinfo::MemorySnapshot,
    pub theme: &'a Theme,
}

impl Widget for SegmentedMemBar<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width == 0 || area.height == 0 || self.mem.total_bytes == 0 {
            return;
        }
        let total = self.mem.total_bytes as f64;
        let cached = self.mem.cached_bytes.min(self.mem.total_bytes);
        let buffers = self.mem.buffers_bytes.min(self.mem.total_bytes);
        let slab = self.mem.slab_reclaimable_bytes.min(self.mem.total_bytes);
        // Active RAM approximates used excluding reclaimable caches/buffers/slab.
        let active = self.mem.used_bytes.min(self.mem.total_bytes);

        let w = usize::from(area.width);
        let segs = [
            (active, self.theme.mem_active, '█'),
            (buffers, self.theme.mem_buffers, '█'),
            (cached, self.theme.mem_cached, '▓'),
            (slab, self.theme.mem_slab, '▒'),
        ];

        let mut col = 0usize;
        for (bytes, color, glyph) in segs {
            if bytes == 0 || col >= w {
                continue;
            }
            let cells = ((bytes as f64 / total) * w as f64).round() as usize;
            let end = (col + cells).min(w);
            while col < end {
                let cell = &mut buf[(area.x + col as u16, area.y)];
                cell.set_char(glyph);
                if !self.theme.no_color {
                    cell.set_fg(color);
                }
                col += 1;
            }
        }
        let track_style = Style::default().fg(self.theme.rule);
        while col < w {
            buf[(area.x + col as u16, area.y)]
                .set_char('·')
                .set_style(track_style);
            col += 1;
        }
    }
}

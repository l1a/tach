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
        let segs = if self.theme.no_color {
            [
                (active, self.theme.mem_active, '█'),
                (buffers, self.theme.mem_buffers, '█'),
                (cached, self.theme.mem_cached, '▓'),
                (slab, self.theme.mem_slab, '▒'),
            ]
        } else {
            [
                (active, self.theme.mem_active, '▃'),
                (buffers, self.theme.mem_buffers, '▃'),
                (cached, self.theme.mem_cached, '▃'),
                (slab, self.theme.mem_slab, '▃'),
            ]
        };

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
        let track_ch = if self.theme.no_color { '·' } else { '▃' };
        let track_style = Style::default().fg(self.theme.rule);
        while col < w {
            buf[(area.x + col as u16, area.y)]
                .set_char(track_ch)
                .set_style(track_style);
            col += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::ThemeId;

    #[test]
    fn segmented_mem_bar_uses_slim_blocks_in_color_and_shades_in_no_color() {
        let mut mem = retch_sysinfo::MemorySnapshot::default();
        mem.total_bytes = 100;
        mem.used_bytes = 30;
        mem.buffers_bytes = 10;
        mem.cached_bytes = 20;
        mem.slab_reclaimable_bytes = 10;

        let area = Rect::new(0, 0, 10, 1);
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut buf = Buffer::empty(area);
        SegmentedMemBar {
            mem: &mem,
            theme: &theme,
        }
        .render(area, &mut buf);
        for x in 0..10 {
            assert_eq!(buf[(x, 0)].symbol(), "▃");
        }
        assert_eq!(buf[(0, 0)].fg, theme.mem_active);
        assert_eq!(buf[(3, 0)].fg, theme.mem_buffers);
        assert_eq!(buf[(4, 0)].fg, theme.mem_cached);
        assert_eq!(buf[(6, 0)].fg, theme.mem_slab);
        assert_eq!(buf[(7, 0)].fg, theme.rule);

        let nc_theme = Theme::from_id(ThemeId::CatppuccinMocha, true);
        let mut nc_buf = Buffer::empty(area);
        SegmentedMemBar {
            mem: &mem,
            theme: &nc_theme,
        }
        .render(area, &mut nc_buf);
        assert_eq!(nc_buf[(0, 0)].symbol(), "█");
        assert_eq!(nc_buf[(3, 0)].symbol(), "█");
        assert_eq!(nc_buf[(4, 0)].symbol(), "▓");
        assert_eq!(nc_buf[(6, 0)].symbol(), "▒");
        assert_eq!(nc_buf[(7, 0)].symbol(), "·");
    }
}

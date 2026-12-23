// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Segmented multi-category memory bar (`Active`/`Buffers`/`Cached`/`Slab` or macOS `App`/`Wired`/`Compressed`/`Cached`).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::Widget;

use crate::ui::theme::Theme;

/// Single memory segment shared by [`SegmentedMemBar`] and the Overview legend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MemorySegment {
    pub label: &'static str,
    pub short_label: &'static str,
    pub bytes: u64,
    pub color: Color,
    pub mono_glyph: char,
}

/// Returns the OS-accurate memory segments for `mem` in display order.
pub(crate) fn memory_segments(
    mem: &retch_sysinfo::MemorySnapshot,
    theme: &Theme,
) -> Vec<MemorySegment> {
    if mem.app_bytes.is_some() || mem.wired_bytes.is_some() || mem.compressed_bytes.is_some() {
        let mut out = Vec::with_capacity(4);
        if let Some(bytes) = mem.app_bytes {
            out.push(MemorySegment {
                label: "app",
                short_label: "app",
                bytes,
                color: theme.mem_active,
                mono_glyph: '█',
            });
        }
        if let Some(bytes) = mem.wired_bytes {
            out.push(MemorySegment {
                label: "wired",
                short_label: "wir",
                bytes,
                color: theme.mem_buffers,
                mono_glyph: '▓',
            });
        }
        if let Some(bytes) = mem.compressed_bytes {
            out.push(MemorySegment {
                label: "comp",
                short_label: "cmp",
                bytes,
                color: theme.mem_slab,
                mono_glyph: '▒',
            });
        }
        if let Some(bytes) = mem.cached_bytes {
            out.push(MemorySegment {
                label: "cache",
                short_label: "cch",
                bytes,
                color: theme.mem_cached,
                mono_glyph: '░',
            });
        }
        out
    } else {
        let mut out = Vec::with_capacity(4);
        out.push(MemorySegment {
            label: "act",
            short_label: "act",
            bytes: mem.used_bytes,
            color: theme.mem_active,
            mono_glyph: '█',
        });
        if let Some(bytes) = mem.buffers_bytes {
            out.push(MemorySegment {
                label: "buf",
                short_label: "buf",
                bytes,
                color: theme.mem_buffers,
                mono_glyph: '█',
            });
        }
        if let Some(bytes) = mem.cached_bytes {
            out.push(MemorySegment {
                label: "cache",
                short_label: "cch",
                bytes,
                color: theme.mem_cached,
                mono_glyph: '▓',
            });
        }
        if let Some(bytes) = mem.slab_reclaimable_bytes {
            out.push(MemorySegment {
                label: "slab",
                short_label: "slb",
                bytes,
                color: theme.mem_slab,
                mono_glyph: '▒',
            });
        }
        out
    }
}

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
        let w = usize::from(area.width);
        let segs = memory_segments(self.mem, self.theme);

        let mut col = 0usize;
        for seg in segs {
            let bytes = seg.bytes.min(self.mem.total_bytes);
            if bytes == 0 || col >= w {
                continue;
            }
            let glyph = if self.theme.no_color {
                seg.mono_glyph
            } else {
                '▃'
            };
            let cells = ((bytes as f64 / total) * w as f64).round() as usize;
            let end = (col + cells).min(w);
            while col < end {
                let cell = &mut buf[(area.x + col as u16, area.y)];
                cell.set_char(glyph);
                if !self.theme.no_color {
                    cell.set_fg(seg.color);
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
        mem.buffers_bytes = Some(10);
        mem.cached_bytes = Some(20);
        mem.slab_reclaimable_bytes = Some(10);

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

    #[test]
    fn segmented_mem_bar_supports_macos_vm_and_minimal_modes() {
        let mut mac_mem = retch_sysinfo::MemorySnapshot::default();
        mac_mem.total_bytes = 100;
        mac_mem.used_bytes = 60;
        mac_mem.app_bytes = Some(30);
        mac_mem.wired_bytes = Some(10);
        mac_mem.compressed_bytes = Some(20);
        mac_mem.cached_bytes = Some(20);

        let area = Rect::new(0, 0, 10, 1);
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut buf = Buffer::empty(area);
        SegmentedMemBar {
            mem: &mac_mem,
            theme: &theme,
        }
        .render(area, &mut buf);
        assert_eq!(buf[(0, 0)].fg, theme.mem_active);
        assert_eq!(buf[(3, 0)].fg, theme.mem_buffers);
        assert_eq!(buf[(4, 0)].fg, theme.mem_slab);
        assert_eq!(buf[(6, 0)].fg, theme.mem_cached);
        assert_eq!(buf[(8, 0)].fg, theme.rule);

        let nc_theme = Theme::from_id(ThemeId::CatppuccinMocha, true);
        let mut nc_buf = Buffer::empty(area);
        SegmentedMemBar {
            mem: &mac_mem,
            theme: &nc_theme,
        }
        .render(area, &mut nc_buf);
        assert_eq!(nc_buf[(0, 0)].symbol(), "█");
        assert_eq!(nc_buf[(3, 0)].symbol(), "▓");
        assert_eq!(nc_buf[(4, 0)].symbol(), "▒");
        assert_eq!(nc_buf[(6, 0)].symbol(), "░");
        assert_eq!(nc_buf[(8, 0)].symbol(), "·");

        let mut win_mem = retch_sysinfo::MemorySnapshot::default();
        win_mem.total_bytes = 100;
        win_mem.used_bytes = 40;
        let segs = memory_segments(&win_mem, &theme);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].label, "act");
        assert_eq!(segs[0].bytes, 40);

        // Windows NT with SystemMemoryListInformation reports disjoint act + cache (no buf/slab).
        win_mem.cached_bytes = Some(25);
        let win_segs = memory_segments(&win_mem, &theme);
        let labels: Vec<&str> = win_segs.iter().map(|s| s.label).collect();
        assert_eq!(labels, vec!["act", "cache"]);
        assert_eq!(win_segs[1].bytes, 25);
    }
}

// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Smooth-scrolling 2×4 Unicode braille filled area waves and mirrored dual-horizon panels.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Widget;

use crate::format::{format_bit_rate_compact, format_horizon_label, format_rate_compact};
use crate::ui::theme::GradientRamp;

/// Unicode braille dot bits indexed by `[dx][dy]` (`dx ∈ 0..2`, `dy ∈ 0..4`).
const BRAILLE_BITS: [[u8; 4]; 2] = [
    [0x01, 0x02, 0x04, 0x40], // left column top -> bottom
    [0x08, 0x10, 0x20, 0x80], // right column top -> bottom
];

/// Converts a normalized sample slice into `dot_cols` column heights in `[0.0, 1.0]`.
///
/// Maps a fixed `window` (ring buffer capacity, never `samples.len()`) across `dot_cols` so
/// data enters from the right edge and marches steadily leftward with constant velocity.
/// `scroll_frac ∈ [-2.0, 0.0]` shifts smoothly left from the previous sample position toward
/// the newest sample without extrapolating past it.
pub fn resample_wave_columns(
    samples: &[f64],
    window: usize,
    max_val: f64,
    dot_cols: usize,
    scroll_frac: f64,
) -> Vec<f64> {
    if dot_cols == 0 {
        return Vec::new();
    }
    if samples.is_empty() || !max_val.is_finite() || max_val <= 0.0 {
        return vec![0.0; dot_cols];
    }

    let n = samples.len();
    // Reserve two guard samples off the left edge so continuous left-endpoint lookups never
    // drop an on-screen segment on full-ring eviction (including `[-2.0, -1.0]` catch-up).
    let span = window.saturating_sub(3).max(1);
    let per_dot = if dot_cols > 1 {
        span as f64 / (dot_cols - 1) as f64
    } else {
        0.0
    };
    let scroll = if n > 1 && scroll_frac.is_finite() {
        scroll_frac.clamp(-2.0, 0.0)
    } else {
        0.0
    };
    let right = ((n - 1) as f64 + scroll).max(0.0);
    let half = per_dot * 0.5;

    let mut out = Vec::with_capacity(dot_cols);
    for col in 0..dot_cols {
        let col_from_right = (dot_cols - 1 - col) as f64;
        let pos = right - col_from_right * per_dot;
        let val = column_peak(samples, pos, half, right);
        out.push((val / max_val).clamp(0.0, 1.0));
    }
    out
}

/// Evaluates the peak of the smoothstep curve across `[pos - half, min(pos + half, right)]`.
///
/// Including both footprint endpoints guarantees continuous column-boundary joins so the
/// frontside and backside of peaks never drop into holes or cliffs as they scroll.
fn column_peak(samples: &[f64], pos: f64, half: f64, right: f64) -> f64 {
    let left_ep = pos - half;
    let right_ep = (pos + half).min(right);
    if right_ep < 0.0 || samples.is_empty() {
        return 0.0;
    }
    let n = samples.len();
    let mut val = sample_smoothstep(samples, pos.min(right))
        .max(sample_smoothstep(samples, left_ep))
        .max(sample_smoothstep(samples, right_ep));
    let lo_f = left_ep.ceil().max(0.0);
    let hi_f = right_ep.floor();
    if hi_f >= lo_f {
        let start = (lo_f as usize).min(n - 1);
        let end = (hi_f as usize).min(n - 1);
        for &raw in &samples[start..=end] {
            if raw.is_finite() {
                val = val.max(raw.max(0.0));
            }
        }
    }
    val
}

/// Evaluates `samples` at continuous coordinate `pos` using smoothstep interpolation.
fn sample_smoothstep(samples: &[f64], pos: f64) -> f64 {
    if pos < 0.0 || samples.is_empty() {
        return 0.0;
    }
    let clean = |v: f64| if v.is_finite() { v.max(0.0) } else { 0.0 };
    let last = samples.len() - 1;
    let clamped = pos.clamp(0.0, last as f64);
    let lo = clamped as usize;
    if lo >= last {
        return clean(samples[last]);
    }
    let t = (clamped - lo as f64).clamp(0.0, 1.0);
    let st = t * t * (3.0 - 2.0 * t);
    let a = clean(samples[lo]);
    let b = clean(samples[lo + 1]);
    a + (b - a) * st
}

/// Renders an upward-growing or downward-hanging filled 2×4 braille area wave directly into `buf`.
#[allow(clippy::too_many_arguments)]
pub fn draw_braille_wave(
    buf: &mut Buffer,
    area: Rect,
    samples: &[f64],
    window: usize,
    max_val: f64,
    scroll_frac: f64,
    ramp: GradientRamp,
    inverted: bool,
    no_color: bool,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let dot_cols = (area.width as usize) * 2;
    let dot_rows = (area.height as usize) * 4;
    let heights = resample_wave_columns(samples, window, max_val, dot_cols, scroll_frac);

    let to_dots = |h: f64| -> usize {
        if h > 1e-6 {
            (((h * dot_rows as f64) - 1e-9).ceil().max(1.0) as usize).min(dot_rows)
        } else {
            0
        }
    };

    let row_intensity = |cy: usize, height: usize, inv: bool| -> f32 {
        if height <= 1 {
            0.25
        } else if height == 2 {
            let is_crest = if inv { cy == 1 } else { cy == 0 };
            if is_crest { 0.80 } else { 0.0 }
        } else {
            let dist = if inv { cy } else { height - 1 - cy };
            dist as f32 / (height - 1) as f32
        }
    };
    let h_cells = area.height as usize;
    let row_colors: Vec<ratatui::style::Color> = (0..h_cells)
        .map(|cy| {
            if no_color {
                ratatui::style::Color::Reset
            } else {
                ramp.sample_smooth(row_intensity(cy, h_cells, inverted))
            }
        })
        .collect();

    for cx in 0..area.width as usize {
        let h_left = to_dots(heights[cx * 2]);
        let h_right = to_dots(heights[cx * 2 + 1]);

        for (cy, &row_fg) in row_colors.iter().enumerate() {
            let mut mask = 0u8;
            for (dx, &col_h) in [h_left, h_right].iter().enumerate() {
                for (dy, &bit) in BRAILLE_BITS[dx].iter().enumerate() {
                    let dist_from_base = if inverted {
                        cy * 4 + dy
                    } else {
                        (dot_rows - 1).saturating_sub(cy * 4 + dy)
                    };
                    if dist_from_base < col_h {
                        mask |= bit;
                    }
                }
            }
            // Emit `\u{2800}` instead of ASCII `' '` for empty cells so terminals that
            // widen `<braille><space>` sequences never clip the right dots on peak backsides.
            let ch = char::from_u32(0x2800 + u32::from(mask)).unwrap_or('\u{2800}');
            let x = area.x + cx as u16;
            let y = area.y + cy as u16;
            if x >= area.right() || y >= area.bottom() {
                continue;
            }
            let cell = &mut buf[(x, y)];
            cell.set_char(ch);
            if !no_color {
                cell.set_fg(row_fg);
            }
        }
    }
}

/// Number of right-aligned Y-axis label columns reserved left of `│` in [`DualWavePanel`].
pub const DUAL_WAVE_LABEL_CHARS: u16 = 7;

/// Renders a single-series braille wave with Y-axis labels and optional time horizon footer.
pub struct BrailleWavePanel<'a> {
    pub samples: &'a [f64],
    pub window: usize,
    pub max_val: f64,
    pub scroll_frac: f64,
    pub ramp: GradientRamp,
    pub label_max: String,
    pub label_mid: String,
    pub label_mid_style: Option<Style>,
    pub label_min: String,
    /// Minimum label-column width left of `│` when `area.width >= 22` (pass
    /// [`DUAL_WAVE_LABEL_CHARS`] to align vertically with [`DualWavePanel`]).
    pub min_label_width: u16,
    pub horizon_secs: Option<u64>,
    pub axis_style: Style,
    pub no_color: bool,
}

impl Widget for BrailleWavePanel<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let show_x_axis = self.horizon_secs.is_some() && area.height >= 4;
        let chart_h = if show_x_axis {
            area.height - 1
        } else {
            area.height
        };
        let label_w = if area.width >= 18 {
            let natural = self
                .label_max
                .chars()
                .count()
                .max(self.label_mid.chars().count())
                .max(self.label_min.chars().count());
            let min_w = if area.width >= 22 {
                usize::from(self.min_label_width)
            } else {
                0
            };
            natural.max(min_w).min(8) as u16 + 1
        } else {
            0
        };
        // Reserve one trailing `\u{2800}` guard cell when neighboring panels follow so
        // the rightmost plotted braille cell never borders an ASCII `' '` gutter.
        let trailing_guard =
            u16::from(area.right() < buf.area.right() && area.width.saturating_sub(label_w) > 4);
        let wave_area = Rect {
            x: area.x + label_w,
            y: area.y,
            width: area.width.saturating_sub(label_w + trailing_guard),
            height: chart_h,
        };

        if label_w > 0 && chart_h > 0 {
            let max_w = (label_w - 1) as usize;
            write_right_aligned(buf, area.x, area.y, max_w, &self.label_max, self.axis_style);
            if chart_h >= 3 {
                write_right_aligned(
                    buf,
                    area.x,
                    area.y + chart_h / 2,
                    max_w,
                    &self.label_mid,
                    self.label_mid_style.unwrap_or(self.axis_style),
                );
            }
            if chart_h >= 2 {
                write_right_aligned(
                    buf,
                    area.x,
                    area.y + chart_h - 1,
                    max_w,
                    &self.label_min,
                    self.axis_style,
                );
            }
            let axis_x = area.x + label_w - 1;
            for y in area.y..area.y + chart_h {
                if axis_x < area.right() && y < area.bottom() {
                    buf[(axis_x, y)].set_char('│').set_style(self.axis_style);
                }
            }
        }

        draw_braille_wave(
            buf,
            wave_area,
            self.samples,
            self.window,
            self.max_val,
            self.scroll_frac,
            self.ramp,
            false,
            self.no_color,
        );

        if trailing_guard == 1 {
            let gx = wave_area.right();
            for y in wave_area.y..wave_area.bottom() {
                if gx < buf.area.right() && y < buf.area.bottom() {
                    buf[(gx, y)].set_char('\u{2800}');
                }
            }
        }

        if show_x_axis {
            let y = area.y + chart_h;
            let secs = self.horizon_secs.unwrap_or(60);
            let left = format_horizon_label(secs);
            let mid = format_horizon_label(secs / 2);
            let right = " now";
            if label_w > 0 && y < area.bottom() {
                let axis_x = area.x + label_w - 1;
                if axis_x < area.right() {
                    buf[(axis_x, y)].set_char('└').set_style(self.axis_style);
                }
            }
            let pw = wave_area.width as usize;
            let mut cells = vec!['─'; pw];
            let stamp = |cells: &mut [char], offset: usize, text: &str| {
                for (slot, ch) in cells.iter_mut().skip(offset).zip(text.chars()) {
                    *slot = ch;
                }
            };
            if pw >= left.chars().count() + 8 {
                stamp(&mut cells, 1, &format!(" {left} "));
                stamp(&mut cells, pw - right.chars().count(), right);
                if pw >= left.chars().count() + mid.chars().count() + 14 {
                    let mid_lbl = format!(" {mid} ");
                    let offset = (pw - mid_lbl.chars().count()) / 2;
                    stamp(&mut cells, offset, &mid_lbl);
                }
            } else if pw >= left.chars().count() + 4 {
                stamp(&mut cells, 0, &left);
                stamp(&mut cells, pw - 3, "now");
            }
            for (i, ch) in cells.into_iter().enumerate() {
                let x = wave_area.x + i as u16;
                if x < area.right() && y < area.bottom() {
                    buf[(x, y)].set_char(ch).set_style(self.axis_style);
                }
            }
        }
    }
}

/// Unit system used for Y-axis peak labels on [`DualWavePanel`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RateUnit {
    /// Binary bytes per second (`0B/s`, `4.0K/s`, `12M/s`).
    #[default]
    BytesPerSec,
    /// Decimal SI bits per second (`0bps`, `10Kbps`, `1.0Mbps`).
    BitsPerSec,
}

/// Renders a paired dual-series wave (upper TX/Read, lower RX/Write) in either mirrored
/// dual-horizon mode or stacked mode.
pub struct DualWavePanel<'a> {
    pub upper: &'a [f64],
    pub lower: &'a [f64],
    pub window: usize,
    pub upper_max: f64,
    pub lower_max: f64,
    pub upper_tag: &'a str,
    pub lower_tag: &'a str,
    pub upper_ramp: GradientRamp,
    pub lower_ramp: GradientRamp,
    pub scroll_frac: f64,
    pub mirrored: bool,
    pub rate_unit: RateUnit,
    pub horizon_secs: Option<u64>,
    pub axis_style: Style,
    pub divider_style: Style,
    pub no_color: bool,
}

impl Widget for DualWavePanel<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let label_w = if area.width >= 22 {
            DUAL_WAVE_LABEL_CHARS + 1
        } else {
            0u16
        };
        let trailing_guard =
            u16::from(area.right() < buf.area.right() && area.width.saturating_sub(label_w) > 4);
        let plot_w = area.width.saturating_sub(label_w + trailing_guard);
        let plot_x = area.x + label_w;

        let (upper_rect, div_y, lower_rect) = if area.height >= 5 {
            let uh = (area.height - 1) / 2;
            let lh = area.height - 1 - uh;
            (
                Rect::new(plot_x, area.y, plot_w, uh),
                Some(area.y + uh),
                Rect::new(plot_x, area.y + uh + 1, plot_w, lh),
            )
        } else {
            let uh = area.height / 2;
            let lh = area.height - uh;
            (
                Rect::new(plot_x, area.y, plot_w, uh),
                None,
                Rect::new(plot_x, area.y + uh, plot_w, lh),
            )
        };

        draw_braille_wave(
            buf,
            upper_rect,
            self.upper,
            self.window,
            self.upper_max,
            self.scroll_frac,
            self.upper_ramp,
            false,
            self.no_color,
        );

        if let Some(y) = div_y {
            let pw = plot_w as usize;
            let mut cells = vec![('─', false); pw];
            if let Some(secs) = self.horizon_secs {
                let left = format_horizon_label(secs);
                let mid = format_horizon_label(secs / 2);
                let right = " now";
                let stamp = |cells: &mut [(char, bool)], offset: usize, text: &str| {
                    for (slot, ch) in cells.iter_mut().skip(offset).zip(text.chars()) {
                        *slot = (ch, true);
                    }
                };
                if pw >= left.chars().count() + 8 {
                    stamp(&mut cells, 1, &format!(" {left} "));
                    stamp(&mut cells, pw - right.chars().count(), right);
                    if pw >= left.chars().count() + mid.chars().count() + 14 {
                        let mid_lbl = format!(" {mid} ");
                        let offset = (pw - mid_lbl.chars().count()) / 2;
                        stamp(&mut cells, offset, &mid_lbl);
                    }
                }
            }
            for (i, (ch, is_label)) in cells.into_iter().enumerate() {
                let x = plot_x + i as u16;
                if x < area.right() && y < area.bottom() {
                    let cell = &mut buf[(x, y)];
                    cell.set_char(ch);
                    cell.set_style(if is_label {
                        self.axis_style
                    } else {
                        self.divider_style
                    });
                }
            }
            if label_w > 0 && y < area.bottom() {
                write_right_aligned(buf, area.x, y, (label_w - 1) as usize, "0", self.axis_style);
                let axis_x = plot_x - 1;
                if axis_x < area.right() {
                    buf[(axis_x, y)].set_char('┼').set_style(self.axis_style);
                }
            }
        }

        draw_braille_wave(
            buf,
            lower_rect,
            self.lower,
            self.window,
            self.lower_max,
            self.scroll_frac,
            self.lower_ramp,
            self.mirrored,
            self.no_color,
        );

        if trailing_guard == 1 {
            let gx = plot_x + plot_w;
            for y in (upper_rect.y..upper_rect.bottom()).chain(lower_rect.y..lower_rect.bottom()) {
                if gx < buf.area.right() && y < buf.area.bottom() {
                    buf[(gx, y)].set_char('\u{2800}');
                }
            }
        }

        if label_w > 0 {
            let max_w = (label_w - 1) as usize;
            let axis_x = plot_x - 1;
            for y in (upper_rect.y..upper_rect.bottom()).chain(lower_rect.y..lower_rect.bottom()) {
                if axis_x < area.right() && y < area.bottom() {
                    buf[(axis_x, y)].set_char('│').set_style(self.axis_style);
                }
            }
            let fmt = |v: f64| match self.rate_unit {
                RateUnit::BytesPerSec => format_rate_compact(v),
                RateUnit::BitsPerSec => format_bit_rate_compact(v),
            };
            let u_lbl = fmt(self.upper_max);
            let l_lbl = fmt(self.lower_max);
            if upper_rect.height > 0 {
                write_right_aligned(buf, area.x, upper_rect.y, max_w, &u_lbl, self.axis_style);
                if upper_rect.height >= 2 {
                    write_right_aligned(
                        buf,
                        area.x,
                        upper_rect.bottom() - 1,
                        max_w,
                        self.upper_tag,
                        if self.no_color {
                            self.axis_style
                        } else {
                            Style::default()
                                .fg(self.upper_ramp.at(0.0))
                                .add_modifier(Modifier::BOLD)
                        },
                    );
                }
            }
            if lower_rect.height > 0 {
                let l_peak_y = if self.mirrored {
                    lower_rect.bottom() - 1
                } else {
                    lower_rect.y
                };
                write_right_aligned(buf, area.x, l_peak_y, max_w, &l_lbl, self.axis_style);
                if lower_rect.height >= 2 {
                    let l_tag_y = if self.mirrored {
                        lower_rect.y
                    } else {
                        lower_rect.bottom() - 1
                    };
                    write_right_aligned(
                        buf,
                        area.x,
                        l_tag_y,
                        max_w,
                        self.lower_tag,
                        if self.no_color {
                            self.axis_style
                        } else {
                            Style::default()
                                .fg(self.lower_ramp.at(0.0))
                                .add_modifier(Modifier::BOLD)
                        },
                    );
                }
            }
        }
    }
}

fn write_right_aligned(buf: &mut Buffer, x: u16, y: u16, width: usize, text: &str, style: Style) {
    let trimmed: String = if text.chars().count() > width {
        text.chars().take(width).collect()
    } else {
        text.to_string()
    };
    let len = trimmed.chars().count();
    let pad = width.saturating_sub(len) as u16;
    buf.set_string(x + pad, y, &trimmed, style);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    fn test_ramp() -> GradientRamp {
        GradientRamp([
            Color::Rgb(20, 40, 80),
            Color::Rgb(40, 80, 140),
            Color::Rgb(70, 130, 210),
            Color::Rgb(120, 180, 240),
            Color::Rgb(200, 230, 255),
        ])
    }

    #[test]
    fn resample_preserves_peaks_when_downsampling() {
        let mut samples = vec![0.0; 100];
        samples[50] = 100.0;
        let cols = resample_wave_columns(&samples, 100, 100.0, 20, 0.0);
        assert_eq!(cols.len(), 20);
        assert!(
            cols.iter().copied().fold(0.0_f64, f64::max) > 0.9,
            "expected spike preserved in {cols:?}"
        );
    }

    #[test]
    fn single_sample_anchors_to_right_edge_only() {
        let cols = resample_wave_columns(&[80.0], 60, 100.0, 40, -0.5);
        assert_eq!(cols.len(), 40);
        assert!(
            cols[..39].iter().all(|&v| v == 0.0),
            "expected empty columns before rightmost edge, got {cols:?}"
        );
        assert!((cols[39] - 0.8).abs() < 1e-12, "got {}", cols[39]);
    }

    #[test]
    fn scroll_is_continuous_across_arrivals_while_filling_and_when_full() {
        let window = 12usize;
        let dot_cols = 48usize;

        // Filling regime (n < window).
        let before_fill = vec![10.0, 45.0, 90.0, 20.0, 60.0];
        let mut after_fill = before_fill.clone();
        after_fill.push(75.0);
        let prev = resample_wave_columns(&before_fill, window, 100.0, dot_cols, 0.0);
        let next = resample_wave_columns(&after_fill, window, 100.0, dot_cols, -1.0);
        for (i, (a, b)) in prev.iter().zip(next.iter()).enumerate() {
            assert!(
                (a - b).abs() < 1e-12,
                "filling jump at col {i}: before={a} after={b}"
            );
        }

        // Full ring eviction regime (n == window).
        let before_full: Vec<f64> = (0..window).map(|i| ((i * 37) % 100) as f64).collect();
        let mut after_full = before_full[1..].to_vec();
        after_full.push(88.0);
        let prev_f = resample_wave_columns(&before_full, window, 100.0, dot_cols, 0.0);
        let next_f = resample_wave_columns(&after_full, window, 100.0, dot_cols, -1.0);
        for (i, (a, b)) in prev_f.iter().zip(next_f.iter()).enumerate() {
            assert!(
                (a - b).abs() < 1e-12,
                "eviction jump at col {i}: before={a} after={b}"
            );
        }
    }

    #[test]
    fn spike_advances_monotonically_leftward_never_backward() {
        let window = 15usize;
        let dot_cols = 60usize;
        let mut ring = Vec::new();
        let mut prev_centroid: Option<f64> = None;

        for tick in 0..25usize {
            let val = if tick == 2 { 100.0 } else { 0.0 };
            if ring.len() == window {
                ring.remove(0);
            }
            ring.push(val);

            let phases: &[f64] = if tick == 0 {
                &[0.0]
            } else {
                &[-1.0, -0.75, -0.5, -0.25, 0.0]
            };
            for &phase in phases {
                let cols = resample_wave_columns(&ring, window, 100.0, dot_cols, phase);
                let sum: f64 = cols.iter().sum();
                if sum > 1e-6 {
                    let centroid = cols
                        .iter()
                        .enumerate()
                        .map(|(i, &v)| i as f64 * v)
                        .sum::<f64>()
                        / sum;
                    if let Some(prev) = prev_centroid {
                        assert!(
                            centroid <= prev + 1e-9,
                            "spike moved backward at tick={tick} phase={phase}: {prev} -> {centroid}"
                        );
                    }
                    prev_centroid = Some(centroid);
                }
            }
        }
        assert!(prev_centroid.is_some(), "spike was never visible");
    }

    #[test]
    fn peak_crosses_column_boundaries_without_a_height_jump() {
        let samples = [0.0, 0.0, 100.0, 0.0, 0.0];
        let right = 4.0;
        for footprint in [0.25_f64, 0.8, 1.2, 1.7, 3.0] {
            let half = footprint * 0.5;
            for boundary in [2.0 - half, 2.0 + half] {
                let before = column_peak(&samples, boundary - 1e-6, half, right);
                let after = column_peak(&samples, boundary + 1e-6, half, right);
                assert!(
                    (after - before).abs() < 1e-5,
                    "footprint={footprint} boundary={boundary}: {before} -> {after}"
                );
            }
        }
    }

    #[test]
    fn filled_contour_has_no_holes_at_any_scroll_phase() {
        let samples: Vec<f64> = (0..120)
            .map(|i| match i % 13 {
                0 => 100.0,
                1 => 2.0,
                3 => 35.0,
                7 => 0.0,
                _ => 6.0,
            })
            .collect();
        for inverted in [false, true] {
            for width in [8u16, 30, 70] {
                let height = 8u16;
                let area = Rect::new(0, 0, width, height);
                for step in -20..=0 {
                    let frac = f64::from(step) / 10.0;
                    let mut buf = Buffer::empty(area);
                    draw_braille_wave(
                        &mut buf,
                        area,
                        &samples,
                        120,
                        100.0,
                        frac,
                        test_ramp(),
                        inverted,
                        true,
                    );
                    for x in 0..usize::from(width) * 2 {
                        let mut past_fill = false;
                        for y in 0..usize::from(height) * 4 {
                            let cy = if inverted {
                                y / 4
                            } else {
                                usize::from(height) - 1 - y / 4
                            };
                            let dy = if inverted { y % 4 } else { 3 - y % 4 };
                            let sym = buf[((x / 2) as u16, cy as u16)]
                                .symbol()
                                .chars()
                                .next()
                                .unwrap_or(' ');
                            let bits = if ('\u{2800}'..='\u{28ff}').contains(&sym) {
                                (sym as u32 - 0x2800) as u8
                            } else {
                                0
                            };
                            let filled = bits & BRAILLE_BITS[x % 2][dy] != 0;
                            assert!(
                                !(filled && past_fill),
                                "hole at col {x}, y {y}, phase {frac}, width {width}, inverted {inverted}"
                            );
                            past_fill |= !filled;
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn scrolling_translates_the_curve_without_reshaping_it() {
        let samples: Vec<f64> = (0..120).map(|i| ((i * 137) % 100) as f64).collect();
        let width = 100u16;
        let height = 10u16;
        let area = Rect::new(0, 0, width, height);
        let per_dot = 117.0 / 199.0;
        let render_rows = |frac: f64| -> Vec<String> {
            let mut buf = Buffer::empty(area);
            draw_braille_wave(
                &mut buf,
                area,
                &samples,
                120,
                100.0,
                frac,
                test_ramp(),
                false,
                true,
            );
            (0..height)
                .map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect())
                .collect()
        };
        let before = render_rows(-1.5);
        let after = render_rows(-1.5 + 2.0 * per_dot);
        for (y, (b, a)) in before.iter().zip(&after).enumerate() {
            let b_slice: String = b.chars().skip(1).take(usize::from(width) - 3).collect();
            let a_slice: String = a.chars().take(usize::from(width) - 3).collect();
            assert_eq!(b_slice, a_slice, "shape changed on row {y}");
        }
    }

    #[test]
    fn flat_steady_series_has_no_ceil_jitter() {
        let samples = vec![5.0; 20];
        let area = Rect::new(0, 0, 40, 5);
        for step in -10..=0 {
            let mut buf = Buffer::empty(area);
            draw_braille_wave(
                &mut buf,
                area,
                &samples,
                20,
                100.0,
                f64::from(step) / 10.0,
                test_ramp(),
                false,
                true,
            );
            // Only the bottom row may contain dots (5% of 20 dot rows == 1 dot high).
            for y in 0..4 {
                for x in 0..40 {
                    assert_eq!(
                        buf[(x, y)].symbol(),
                        "\u{2800}",
                        "unexpected jitter at ({x},{y}) phase {}",
                        f64::from(step) / 10.0
                    );
                }
            }
        }
    }

    #[test]
    fn braille_wave_renders_filled_glyphs_and_mirrors_cleanly() {
        let area = Rect::new(0, 0, 40, 8);
        let mut buf = Buffer::empty(area);
        let upper = [10.0, 40.0, 80.0, 60.0, 95.0, 30.0];
        let lower = [5.0, 25.0, 70.0, 45.0, 20.0, 65.0];
        DualWavePanel {
            upper: &upper,
            lower: &lower,
            window: 12,
            upper_max: 100.0,
            lower_max: 100.0,
            upper_tag: "RX",
            lower_tag: "TX",
            upper_ramp: test_ramp(),
            lower_ramp: test_ramp(),
            scroll_frac: -0.35,
            mirrored: true,
            rate_unit: RateUnit::BytesPerSec,
            horizon_secs: Some(60),
            axis_style: Style::default(),
            divider_style: Style::default(),
            no_color: false,
        }
        .render(area, &mut buf);

        let braille_count = buf
            .content()
            .iter()
            .filter(|cell| {
                cell.symbol()
                    .chars()
                    .next()
                    .is_some_and(|c| ('\u{2801}'..='\u{28ff}').contains(&c))
            })
            .count();
        assert!(braille_count > 10, "expected braille cells rendered");
        let text: String = buf.content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains('┼'), "expected center horizon junction ┼");
        assert!(text.contains('│'), "expected Y-axis separator │");
        assert!(text.contains("now"), "expected embedded horizon label now");
        assert!(text.contains("1 min"), "expected rounded 1 min horizon");
        assert!(text.contains("30s"), "expected rounded 30s midpoint");
        assert!(!text.contains("-01:") && !text.contains("-00:"));
    }

    #[test]
    fn zero_area_and_empty_samples_never_panic() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 4));
        draw_braille_wave(
            &mut buf,
            Rect::new(0, 0, 0, 0),
            &[],
            10,
            0.0,
            0.0,
            test_ramp(),
            false,
            false,
        );
        draw_braille_wave(
            &mut buf,
            Rect::new(0, 0, 10, 4),
            &[],
            10,
            100.0,
            -0.5,
            test_ramp(),
            true,
            true,
        );
    }

    #[test]
    fn draw_braille_wave_emits_braille_blank_never_ascii_space() {
        let samples = [0.0, 0.0, 95.0, 10.0, 0.0, 0.0];
        let area = Rect::new(0, 0, 20, 5);
        let mut buf = Buffer::empty(area);
        draw_braille_wave(
            &mut buf,
            area,
            &samples,
            12,
            100.0,
            0.0,
            test_ramp(),
            false,
            false,
        );
        for y in 0..area.height {
            for x in 0..area.width {
                let ch = buf[(x, y)].symbol().chars().next().unwrap_or(' ');
                assert!(
                    ('\u{2800}'..='\u{28ff}').contains(&ch),
                    "expected braille cell at ({x},{y}), got {ch:?}"
                );
            }
        }

        // Panels that do not touch buf.area.right() reserve a trailing `\u{2800}` guard col.
        let full = Rect::new(0, 0, 60, 8);
        let left_half = Rect::new(0, 0, 30, 8);
        let mut pbuf = Buffer::empty(full);
        BrailleWavePanel {
            samples: &samples,
            window: 12,
            max_val: 100.0,
            scroll_frac: 0.0,
            ramp: test_ramp(),
            label_max: "100%".to_string(),
            label_mid: "50%".to_string(),
            label_mid_style: None,
            label_min: "0%".to_string(),
            min_label_width: 0,
            horizon_secs: None,
            axis_style: Style::default(),
            no_color: false,
        }
        .render(left_half, &mut pbuf);
        for y in 0..left_half.height {
            assert_eq!(
                pbuf[(left_half.right() - 1, y)].symbol(),
                "\u{2800}",
                "missing trailing guard on BrailleWavePanel row {y}"
            );
        }

        let mut dbuf = Buffer::empty(full);
        DualWavePanel {
            upper: &samples,
            lower: &samples,
            window: 12,
            upper_max: 100.0,
            lower_max: 100.0,
            upper_tag: "RX",
            lower_tag: "TX",
            upper_ramp: test_ramp(),
            lower_ramp: test_ramp(),
            scroll_frac: 0.0,
            mirrored: true,
            rate_unit: RateUnit::BytesPerSec,
            horizon_secs: Some(30),
            axis_style: Style::default(),
            divider_style: Style::default(),
            no_color: false,
        }
        .render(left_half, &mut dbuf);
        for y in [0u16, 1, 2, 4, 5, 6, 7] {
            assert_eq!(
                dbuf[(left_half.right() - 1, y)].symbol(),
                "\u{2800}",
                "missing trailing guard on DualWavePanel row {y}"
            );
        }
    }

    #[test]
    fn dual_wave_tags_use_vibrant_ramp_base_color() {
        let upper_ramp = GradientRamp([
            Color::Rgb(0x94, 0xe2, 0xd5),
            Color::Rgb(0xaa, 0xee, 0xe2),
            Color::Rgb(0xc0, 0xf5, 0xee),
            Color::Rgb(0xd8, 0xfb, 0xf7),
            Color::Rgb(0xff, 0xff, 0xff),
        ]);
        let lower_ramp = GradientRamp([
            Color::Rgb(0xfa, 0xb3, 0x87),
            Color::Rgb(0xfb, 0xc3, 0x9f),
            Color::Rgb(0xfc, 0xd3, 0xb7),
            Color::Rgb(0xfd, 0xe3, 0xcf),
            Color::Rgb(0xff, 0xff, 0xff),
        ]);
        let area = Rect::new(0, 0, 40, 7);
        let mut buf = Buffer::empty(area);
        DualWavePanel {
            upper: &[10.0, 50.0, 80.0],
            lower: &[20.0, 40.0, 70.0],
            window: 6,
            upper_max: 100.0,
            lower_max: 100.0,
            upper_tag: "RX",
            lower_tag: "TX",
            upper_ramp,
            lower_ramp,
            scroll_frac: 0.0,
            mirrored: true,
            rate_unit: RateUnit::BytesPerSec,
            horizon_secs: Some(30),
            axis_style: Style::default().fg(Color::DarkGray),
            divider_style: Style::default(),
            no_color: false,
        }
        .render(area, &mut buf);

        // upper_rect is rows 0..3 (tag on row 2), divider row 3, lower_rect rows 4..7 (tag on row 4).
        let rx_cells: Vec<_> = (0..7).map(|x| &buf[(x, 2)]).collect();
        let rx_text: String = rx_cells.iter().map(|c| c.symbol()).collect();
        assert!(rx_text.ends_with("RX"), "got {rx_text:?}");
        assert_eq!(rx_cells[5].fg, upper_ramp.at(0.0));
        assert_eq!(rx_cells[6].fg, upper_ramp.at(0.0));

        let tx_cells: Vec<_> = (0..7).map(|x| &buf[(x, 4)]).collect();
        let tx_text: String = tx_cells.iter().map(|c| c.symbol()).collect();
        assert!(tx_text.ends_with("TX"), "got {tx_text:?}");
        assert_eq!(tx_cells[5].fg, lower_ramp.at(0.0));
        assert_eq!(tx_cells[6].fg, lower_ramp.at(0.0));
    }

    #[test]
    fn idle_braille_wave_panel_renders_crisp_x_axis_baseline() {
        let area = Rect::new(0, 0, 48, 5);
        let mut buf = Buffer::empty(area);
        BrailleWavePanel {
            samples: &[0.0, 0.0, 0.0],
            window: 60,
            max_val: 100.0,
            scroll_frac: 0.0,
            ramp: test_ramp(),
            label_max: "100%".to_string(),
            label_mid: "Util".to_string(),
            label_mid_style: None,
            label_min: "0%".to_string(),
            min_label_width: 0,
            horizon_secs: Some(120),
            axis_style: Style::default(),
            no_color: false,
        }
        .render(area, &mut buf);

        let x_axis: String = (0..area.width).map(|x| buf[(x, 4)].symbol()).collect();
        for token in ["└", "─", "2 min", "1 min", "now"] {
            assert!(
                x_axis.contains(token),
                "missing {token:?} in idle X-axis row: {x_axis:?}"
            );
        }
    }

    #[test]
    fn dual_wave_formats_axis_labels_in_bits_or_bytes_per_sec() {
        let area = Rect::new(0, 0, 40, 7);
        let mut net_buf = Buffer::empty(area);
        DualWavePanel {
            upper: &[1_000.0, 125_000.0],
            lower: &[2_000.0, 12_500.0],
            window: 6,
            upper_max: 125_000.0, // 1.0Mbps
            lower_max: 12_500.0,  // 100Kbps
            upper_tag: "TX",
            lower_tag: "RX",
            upper_ramp: test_ramp(),
            lower_ramp: test_ramp(),
            scroll_frac: 0.0,
            mirrored: true,
            rate_unit: RateUnit::BitsPerSec,
            horizon_secs: Some(30),
            axis_style: Style::default(),
            divider_style: Style::default(),
            no_color: false,
        }
        .render(area, &mut net_buf);
        let net_txt: String = net_buf.content().iter().map(|c| c.symbol()).collect();
        assert!(net_txt.contains("1.0Mbps"), "missing 1.0Mbps: {net_txt:?}");
        assert!(net_txt.contains("100Kbps"), "missing 100Kbps: {net_txt:?}");

        let mut disk_buf = Buffer::empty(area);
        DualWavePanel {
            upper: &[1_000.0, 1_048_576.0],
            lower: &[2_000.0, 4_096.0],
            window: 6,
            upper_max: 1_048_576.0, // 1.0M/s
            lower_max: 4_096.0,     // 4.0K/s
            upper_tag: "READ",
            lower_tag: "WRITE",
            upper_ramp: test_ramp(),
            lower_ramp: test_ramp(),
            scroll_frac: 0.0,
            mirrored: true,
            rate_unit: RateUnit::BytesPerSec,
            horizon_secs: Some(30),
            axis_style: Style::default(),
            divider_style: Style::default(),
            no_color: false,
        }
        .render(area, &mut disk_buf);
        let disk_txt: String = disk_buf.content().iter().map(|c| c.symbol()).collect();
        assert!(disk_txt.contains("1.0M/s"), "missing 1.0M/s: {disk_txt:?}");
        assert!(disk_txt.contains("4.0K/s"), "missing 4.0K/s: {disk_txt:?}");
    }

    #[test]
    fn braille_wave_min_label_width_aligns_axis_with_dual_wave() {
        let area = Rect::new(0, 0, 40, 5);
        let mut aligned_buf = Buffer::empty(area);
        BrailleWavePanel {
            samples: &[10.0, 50.0, 80.0],
            window: 6,
            max_val: 100.0,
            scroll_frac: 0.0,
            ramp: test_ramp(),
            label_max: "100%".to_string(),
            label_mid: "50%".to_string(),
            label_mid_style: None,
            label_min: "0%".to_string(),
            min_label_width: DUAL_WAVE_LABEL_CHARS,
            horizon_secs: Some(30),
            axis_style: Style::default(),
            no_color: false,
        }
        .render(area, &mut aligned_buf);
        assert_eq!(aligned_buf[(DUAL_WAVE_LABEL_CHARS, 0)].symbol(), "│");
        assert_eq!(aligned_buf[(DUAL_WAVE_LABEL_CHARS, 4)].symbol(), "└");

        let mut dual_buf = Buffer::empty(area);
        DualWavePanel {
            upper: &[10.0, 50.0],
            lower: &[20.0, 40.0],
            window: 6,
            upper_max: 100.0,
            lower_max: 100.0,
            upper_tag: "TX",
            lower_tag: "RX",
            upper_ramp: test_ramp(),
            lower_ramp: test_ramp(),
            scroll_frac: 0.0,
            mirrored: true,
            rate_unit: RateUnit::BitsPerSec,
            horizon_secs: Some(30),
            axis_style: Style::default(),
            divider_style: Style::default(),
            no_color: false,
        }
        .render(area, &mut dual_buf);
        assert_eq!(dual_buf[(DUAL_WAVE_LABEL_CHARS, 0)].symbol(), "│");
        assert_eq!(dual_buf[(DUAL_WAVE_LABEL_CHARS, 2)].symbol(), "┼");

        let mut compact_buf = Buffer::empty(area);
        BrailleWavePanel {
            samples: &[10.0, 50.0, 80.0],
            window: 6,
            max_val: 100.0,
            scroll_frac: 0.0,
            ramp: test_ramp(),
            label_max: "100%".to_string(),
            label_mid: "50%".to_string(),
            label_mid_style: None,
            label_min: "0%".to_string(),
            min_label_width: 0,
            horizon_secs: Some(30),
            axis_style: Style::default(),
            no_color: false,
        }
        .render(area, &mut compact_buf);
        assert_eq!(compact_buf[(4, 0)].symbol(), "│");
        assert_eq!(compact_buf[(4, 4)].symbol(), "└");
    }
}

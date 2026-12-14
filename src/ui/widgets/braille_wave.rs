// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Smooth-scrolling 2×4 Unicode braille filled area waves and mirrored dual-horizon panels.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::Widget;

use crate::format::{format_duration, format_rate_compact};
use crate::ui::theme::GradientRamp;

/// Unicode braille dot bits indexed by `[dx][dy]` (`dx ∈ 0..2`, `dy ∈ 0..4`).
const BRAILLE_BITS: [[u8; 4]; 2] = [
    [0x01, 0x02, 0x04, 0x40], // left column top -> bottom
    [0x08, 0x10, 0x20, 0x80], // right column top -> bottom
];

/// Converts a normalized sample slice into `dot_cols` column heights in `[0.0, 1.0]`.
///
/// Uses sub-sample horizontal scroll (`scroll_frac ∈ [0.0, 1.0)`), smoothstep interpolation
/// when upsampling, and peak preservation (`max`) when downsampling so brief spikes never vanish.
pub fn resample_wave_columns(
    samples: &[f64],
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
    let frac = if scroll_frac.is_finite() {
        scroll_frac.clamp(0.0, 0.999)
    } else {
        0.0
    };
    let smooth = smooth_five_tap(samples);

    // Map all retained samples across `dot_cols`, shifting subtly left by `frac`.
    let max_idx = (n - 1) as f64;
    let span = max_idx;
    let cols_per_sample = if span > 0.0 {
        dot_cols as f64 / span
    } else {
        dot_cols as f64
    };

    let mut out = Vec::with_capacity(dot_cols);
    for col in 0..dot_cols {
        if n == 1 {
            out.push((smooth[0] / max_val).clamp(0.0, 1.0));
            continue;
        }
        let col_from_right = (dot_cols - 1 - col) as f64;
        let center = max_idx + frac - (col_from_right / cols_per_sample);
        if center < 0.0 {
            out.push(0.0);
            continue;
        }
        let val = if cols_per_sample >= 1.0 {
            // Upsampling: smoothstep interpolate between neighboring smoothed samples.
            let lo = (center.floor() as usize).min(n - 1);
            let hi = (lo + 1).min(n - 1);
            let t = (center - lo as f64).clamp(0.0, 1.0);
            let st = t * t * (3.0 - 2.0 * t);
            smooth[lo] + (smooth[hi] - smooth[lo]) * st
        } else {
            // Downsampling: peak-preserving window across the raw samples covered by this column.
            let half = 0.5 / cols_per_sample;
            let start = ((center - half).floor().max(0.0) as usize).min(n - 1);
            let end = ((center + half).ceil().max(0.0) as usize).min(n - 1);
            let mut peak = 0.0_f64;
            for &raw in &samples[start..=end] {
                if raw.is_finite() {
                    peak = peak.max(raw);
                }
            }
            peak
        };
        out.push((val / max_val).clamp(0.0, 1.0));
    }
    out
}

/// Applies a gentle 5-tap binomial filter while preserving sharp peaks.
fn smooth_five_tap(samples: &[f64]) -> Vec<f64> {
    let n = samples.len();
    if n < 3 {
        return samples
            .iter()
            .map(|&v| if v.is_finite() { v.max(0.0) } else { 0.0 })
            .collect();
    }
    let get = |idx: isize| -> f64 {
        let clamped = idx.clamp(0, n as isize - 1) as usize;
        let v = samples[clamped];
        if v.is_finite() { v.max(0.0) } else { 0.0 }
    };
    (0..n)
        .map(|i| {
            let ii = i as isize;
            let raw = get(ii);
            let avg =
                (get(ii - 2) + 4.0 * get(ii - 1) + 6.0 * raw + 4.0 * get(ii + 1) + get(ii + 2))
                    / 16.0;
            // Blend smoothed body with raw peak so visual waves stay fluid without hiding spikes.
            avg * 0.65 + raw * 0.35
        })
        .collect()
}

/// Renders an upward-growing or downward-hanging filled 2×4 braille area wave directly into `buf`.
#[allow(clippy::too_many_arguments)]
pub fn draw_braille_wave(
    buf: &mut Buffer,
    area: Rect,
    samples: &[f64],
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
    let heights = resample_wave_columns(samples, max_val, dot_cols, scroll_frac);

    for cx in 0..area.width as usize {
        let h_left = (heights[cx * 2] * dot_rows as f64).round() as usize;
        let h_right = (heights[cx * 2 + 1] * dot_rows as f64).round() as usize;
        let h_left = h_left.min(dot_rows);
        let h_right = h_right.min(dot_rows);

        for cy in 0..area.height as usize {
            let mut mask = 0u8;
            let mut max_filled_intensity = 0.0_f32;
            for (dx, &col_h) in [h_left, h_right].iter().enumerate() {
                for (dy, &bit) in BRAILLE_BITS[dx].iter().enumerate() {
                    let dist_from_base = if inverted {
                        cy * 4 + dy
                    } else {
                        (dot_rows - 1).saturating_sub(cy * 4 + dy)
                    };
                    if dist_from_base < col_h {
                        mask |= bit;
                        let t = (dist_from_base as f32 + 1.0) / dot_rows.max(1) as f32;
                        max_filled_intensity = max_filled_intensity.max(t);
                    }
                }
            }
            if mask == 0 {
                continue;
            }
            let ch = char::from_u32(0x2800 + u32::from(mask)).unwrap_or('⣿');
            let x = area.x + cx as u16;
            let y = area.y + cy as u16;
            if x >= area.right() || y >= area.bottom() {
                continue;
            }
            let cell = &mut buf[(x, y)];
            cell.set_char(ch);
            if !no_color {
                cell.set_fg(ramp.sample_smooth(max_filled_intensity));
            }
        }
    }
}

/// Renders a single-series braille wave with Y-axis labels and optional time horizon footer.
pub struct BrailleWavePanel<'a> {
    pub samples: &'a [f64],
    pub max_val: f64,
    pub scroll_frac: f64,
    pub ramp: GradientRamp,
    pub label_max: String,
    pub label_mid: String,
    pub label_min: String,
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
            self.label_max
                .chars()
                .count()
                .max(self.label_mid.chars().count())
                .max(self.label_min.chars().count())
                .min(8) as u16
                + 1
        } else {
            0
        };
        let wave_area = Rect {
            x: area.x + label_w,
            y: area.y,
            width: area.width.saturating_sub(label_w),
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
                    self.axis_style,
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
        }

        draw_braille_wave(
            buf,
            wave_area,
            self.samples,
            self.max_val,
            self.scroll_frac,
            self.ramp,
            false,
            self.no_color,
        );

        if show_x_axis {
            let y = area.y + chart_h;
            let secs = self.horizon_secs.unwrap_or(60);
            let left = format!("-{}", format_duration(secs));
            let mid = format!("-{}", format_duration(secs / 2));
            let right = "now";
            buf.set_string(wave_area.x, y, &left, self.axis_style);
            if wave_area.width >= 20 {
                let mid_x = wave_area.x + wave_area.width / 2 - (mid.len() as u16 / 2);
                buf.set_string(mid_x, y, &mid, self.axis_style);
            }
            if wave_area.width >= left.len() as u16 + 4 {
                let rx = wave_area.right().saturating_sub(right.len() as u16);
                buf.set_string(rx, y, right, self.axis_style);
            }
        }
    }
}

/// Renders a paired dual-series wave (upper RX/Read, lower TX/Write) in either mirrored
/// dual-horizon mode or stacked mode.
pub struct DualWavePanel<'a> {
    pub upper: &'a [f64],
    pub lower: &'a [f64],
    pub upper_max: f64,
    pub lower_max: f64,
    pub upper_tag: &'a str,
    pub lower_tag: &'a str,
    pub upper_ramp: GradientRamp,
    pub lower_ramp: GradientRamp,
    pub scroll_frac: f64,
    pub mirrored: bool,
    pub axis_style: Style,
    pub divider_style: Style,
    pub no_color: bool,
}

impl Widget for DualWavePanel<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let label_w = if area.width >= 22 { 8u16 } else { 0u16 };
        let plot_w = area.width.saturating_sub(label_w);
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
            self.upper_max,
            self.scroll_frac,
            self.upper_ramp,
            false,
            self.no_color,
        );

        if let Some(y) = div_y {
            for x in plot_x..plot_x + plot_w {
                if x < area.right() && y < area.bottom() {
                    let cell = &mut buf[(x, y)];
                    cell.set_char('─');
                    cell.set_style(self.divider_style);
                }
            }
            if label_w > 0 {
                write_right_aligned(buf, area.x, y, (label_w - 1) as usize, "0", self.axis_style);
            }
        }

        draw_braille_wave(
            buf,
            lower_rect,
            self.lower,
            self.lower_max,
            self.scroll_frac,
            self.lower_ramp,
            self.mirrored,
            self.no_color,
        );

        if label_w > 0 {
            let max_w = (label_w - 1) as usize;
            let u_lbl = format_rate_compact(self.upper_max);
            let l_lbl = format_rate_compact(self.lower_max);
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
                            Style::default().fg(self.upper_ramp.at(0.85))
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
                            Style::default().fg(self.lower_ramp.at(0.85))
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
        let cols = resample_wave_columns(&samples, 100.0, 20, 0.0);
        assert_eq!(cols.len(), 20);
        assert!(
            cols.iter().copied().fold(0.0_f64, f64::max) > 0.9,
            "expected spike preserved in {cols:?}"
        );
    }

    #[test]
    fn braille_wave_renders_filled_glyphs_and_mirrors_cleanly() {
        let area = Rect::new(0, 0, 30, 8);
        let mut buf = Buffer::empty(area);
        let upper = [10.0, 40.0, 80.0, 60.0, 95.0, 30.0];
        let lower = [5.0, 25.0, 70.0, 45.0, 20.0, 65.0];
        DualWavePanel {
            upper: &upper,
            lower: &lower,
            upper_max: 100.0,
            lower_max: 100.0,
            upper_tag: "RX",
            lower_tag: "TX",
            upper_ramp: test_ramp(),
            lower_ramp: test_ramp(),
            scroll_frac: 0.35,
            mirrored: true,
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
    }

    #[test]
    fn zero_area_and_empty_samples_never_panic() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 4));
        draw_braille_wave(
            &mut buf,
            Rect::new(0, 0, 0, 0),
            &[],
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
            100.0,
            0.5,
            test_ramp(),
            true,
            true,
        );
    }
}

// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sub-cell 1/8th-block animated glow bars with smoothstep transitions.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::Widget;

use crate::ui::theme::GradientRamp;

/// Eighths block characters indexed `0..=8` (`' '` through `'█'`).
const EIGHTHS: [char; 9] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];

/// Smoothstep transition duration for animated bars.
pub const ANIM_DURATION: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy)]
struct AnimatedValue {
    from: f32,
    target: f32,
    started_at: Instant,
}

impl AnimatedValue {
    fn value_at(&self, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.started_at);
        if elapsed >= ANIM_DURATION {
            return self.target;
        }
        let t = (elapsed.as_secs_f32() / ANIM_DURATION.as_secs_f32()).clamp(0.0, 1.0);
        let smooth = t * t * (3.0 - 2.0 * t);
        self.from + (self.target - self.from) * smooth
    }

    fn is_done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started_at) >= ANIM_DURATION
    }
}

/// Registry of animated bar percentages keyed by metric identity (e.g. `"cpu.total"`).
#[derive(Debug, Default)]
pub struct BarAnimations {
    entries: HashMap<String, AnimatedValue>,
}

impl BarAnimations {
    /// Creates an empty animation registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Updates the target percentage (`0.0..=100.0`) for `key` and returns the interpolated value.
    pub fn sample(&mut self, key: &str, target_pct: f32, now: Instant) -> f32 {
        let target = if target_pct.is_finite() {
            target_pct.clamp(0.0, 100.0)
        } else {
            0.0
        };
        if let Some(entry) = self.entries.get_mut(key) {
            if (entry.target - target).abs() > 0.05 {
                let current = entry.value_at(now);
                *entry = AnimatedValue {
                    from: current,
                    target,
                    started_at: now,
                };
            }
            entry.value_at(now)
        } else {
            self.entries.insert(
                key.to_string(),
                AnimatedValue {
                    from: target,
                    target,
                    started_at: now,
                },
            );
            target
        }
    }

    /// Returns `true` when at least one bar is mid-transition and needs another animation frame.
    pub fn has_active(&self, now: Instant) -> bool {
        self.entries.values().any(|v| !v.is_done(now))
    }
}

/// Horizontal 1/8th-block bar with horizontal luminance shading and a quiet dotted track.
pub struct GlowBar {
    pub pct: f32,
    pub ramp: GradientRamp,
    pub track_style: Style,
    pub no_color: bool,
}

impl Widget for GlowBar {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let pct = if self.pct.is_finite() {
            self.pct.clamp(0.0, 100.0)
        } else {
            0.0
        };
        let total_eighths = ((pct / 100.0) * f32::from(area.width) * 8.0).round() as usize;
        let full_cells = total_eighths / 8;
        let rem = total_eighths % 8;
        let y = area.y;

        for i in 0..area.width as usize {
            let x = area.x + i as u16;
            if x >= area.right() {
                break;
            }
            let cell = &mut buf[(x, y)];
            if i < full_cells {
                let t = (i as f32 + 0.5) / (full_cells.max(1) as f32);
                cell.set_char('█');
                if !self.no_color {
                    cell.set_fg(self.ramp.sample_smooth(0.2 + 0.8 * t));
                }
            } else if i == full_cells && rem > 0 {
                cell.set_char(EIGHTHS[rem]);
                if !self.no_color {
                    cell.set_fg(self.ramp.sample_smooth(1.0));
                }
            } else {
                cell.set_char('·');
                cell.set_style(self.track_style);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    #[test]
    fn bar_animations_interpolates_and_settles() {
        let mut anim = BarAnimations::new();
        let t0 = Instant::now();
        assert_eq!(anim.sample("cpu", 0.0, t0), 0.0);
        let mid = anim.sample("cpu", 100.0, t0);
        assert_eq!(mid, 0.0);
        assert!(anim.has_active(t0 + Duration::from_millis(50)));
        let halfway = anim.sample("cpu", 100.0, t0 + Duration::from_millis(125));
        assert!(halfway > 40.0 && halfway < 60.0, "got {halfway}");
        let end = anim.sample("cpu", 100.0, t0 + Duration::from_millis(300));
        assert_eq!(end, 100.0);
        assert!(!anim.has_active(t0 + Duration::from_millis(300)));
    }

    #[test]
    fn glow_bar_uses_fractional_block_and_track() {
        let area = Rect::new(0, 0, 10, 1);
        let mut buf = Buffer::empty(area);
        let ramp = GradientRamp([
            Color::Rgb(10, 20, 30),
            Color::Rgb(30, 60, 90),
            Color::Rgb(60, 120, 180),
            Color::Rgb(100, 170, 220),
            Color::Rgb(180, 220, 255),
        ]);
        GlowBar {
            pct: 55.0, // 5.5 cells -> 5 full + 1 half block (`▍`)
            ramp,
            track_style: Style::default(),
            no_color: false,
        }
        .render(area, &mut buf);
        assert_eq!(buf[(0, 0)].symbol(), "█");
        assert_eq!(buf[(4, 0)].symbol(), "█");
        assert_eq!(buf[(5, 0)].symbol(), "▌");
        assert_eq!(buf[(6, 0)].symbol(), "·");
    }
}

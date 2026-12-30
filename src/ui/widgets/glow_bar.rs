// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! 3/8-height solid (`▃`) animated glow bars with recessed track and smoothstep transitions.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::Widget;

use crate::ui::theme::GradientRamp;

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
        (self.target - self.from).abs() <= 0.05
            || now.saturating_duration_since(self.started_at) >= ANIM_DURATION
    }
}

/// Registry of animated bar percentages keyed by metric identity (e.g. `"cpu.total"`).
#[derive(Debug, Default)]
pub struct BarAnimations {
    entries: HashMap<String, AnimatedValue>,
    instant: bool,
}

impl BarAnimations {
    /// Creates an empty animation registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Enables or disables instant snapping (used by eco mode to eliminate 30 FPS bar transitions).
    ///
    /// Enabling instant mode settles all in-flight bars immediately so toggling back to smooth
    /// mode never resumes stale animations.
    pub fn set_instant(&mut self, instant: bool) {
        self.instant = instant;
        if instant {
            for v in self.entries.values_mut() {
                v.from = v.target;
            }
        }
    }

    /// Updates the target percentage (`0.0..=100.0`) for `key` and returns the interpolated value.
    pub fn sample(&mut self, key: &str, target_pct: f32, now: Instant) -> f32 {
        let target = if target_pct.is_finite() {
            target_pct.clamp(0.0, 100.0)
        } else {
            0.0
        };
        if self.instant {
            let val = AnimatedValue {
                from: target,
                target,
                started_at: now,
            };
            if let Some(entry) = self.entries.get_mut(key) {
                *entry = val;
            } else {
                self.entries.insert(key.to_string(), val);
            }
            return target;
        }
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
        !self.instant && self.entries.values().any(|v| !v.is_done(now))
    }
}

fn lerp_rgb(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> Color {
    let f = |x: u8, y: u8| -> u8 {
        (f32::from(x) + (f32::from(y) - f32::from(x)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color::Rgb(f(a.0, b.0), f(a.1, b.1), f(a.2, b.2))
}

/// Horizontal 3/8-height solid (`▃`) bar with horizontal glow shading and a recessed dim track.
///
/// In truecolor themes, the partial leading cell blends smoothly between `track_style.fg` and the
/// ramp tip color so narrow bars (e.g. 7-cell CPU cores) distinguish low percentages cleanly.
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
        let y = area.y;

        if self.no_color {
            let filled = ((pct / 100.0) * f32::from(area.width)).round() as usize;
            for i in 0..area.width as usize {
                let x = area.x + i as u16;
                if i < filled {
                    buf[(x, y)].set_char('▃');
                } else {
                    buf[(x, y)].set_char('▁').set_style(self.track_style);
                }
            }
            return;
        }

        let exact = (pct / 100.0) * f32::from(area.width);
        let full = (exact.floor() as usize).min(area.width as usize);
        let frac = (exact - full as f32).clamp(0.0, 1.0);
        let span = exact.max(1.0);

        for i in 0..area.width as usize {
            let x = area.x + i as u16;
            if x >= area.right() {
                break;
            }
            let cell = &mut buf[(x, y)];
            if i < full {
                let t = ((i as f32 + 0.5) / span).min(1.0);
                cell.set_char('▃').set_fg(self.ramp.sample_smooth(0.55 * t));
            } else if i == full {
                let t = ((i as f32 + 0.5) / span).min(1.0);
                let tip_color = self.ramp.sample_smooth(0.55 * t);
                match (self.track_style.fg, tip_color) {
                    (Some(Color::Rgb(tr, tg, tb)), Color::Rgb(fr, fg, fb)) => {
                        if (full == 0 && pct < 0.5) || frac <= f32::EPSILON {
                            cell.set_char('▃').set_style(self.track_style);
                        } else {
                            let alpha = if full == 0 { 0.25 + 0.75 * frac } else { frac };
                            cell.set_char('▃')
                                .set_fg(lerp_rgb((tr, tg, tb), (fr, fg, fb), alpha));
                        }
                    }
                    _ => {
                        if frac >= 0.5 {
                            cell.set_char('▃').set_fg(tip_color);
                        } else {
                            cell.set_char('▃').set_style(self.track_style);
                        }
                    }
                }
            } else {
                cell.set_char('▃').set_style(self.track_style);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn bar_animations_instant_mode_snaps_and_suppresses_active_frames() {
        let mut anim = BarAnimations::new();
        let t0 = Instant::now();
        anim.set_instant(true);
        assert_eq!(anim.sample("cpu", 0.0, t0), 0.0);
        assert_eq!(anim.sample("cpu", 100.0, t0), 100.0);
        assert!(!anim.has_active(t0));
        assert!(!anim.has_active(t0 + Duration::from_millis(50)));

        // Turning off instant mode later must not trigger a stale transition for settled keys.
        anim.set_instant(false);
        assert!(!anim.has_active(t0 + Duration::from_millis(50)));

        // Mid-transition enablement settles in-flight bars cleanly.
        let t1 = t0 + Duration::from_millis(100);
        let _ = anim.sample("cpu", 20.0, t1);
        assert!(anim.has_active(t1 + Duration::from_millis(20)));
        anim.set_instant(true);
        assert!(!anim.has_active(t1 + Duration::from_millis(20)));
        anim.set_instant(false);
        assert!(!anim.has_active(t1 + Duration::from_millis(20)));
    }

    #[test]
    fn glow_bar_renders_slim_blocks_recessed_track_and_subcell_tip() {
        let area = Rect::new(0, 0, 10, 1);
        let ramp = GradientRamp([
            Color::Rgb(10, 20, 30),
            Color::Rgb(30, 60, 90),
            Color::Rgb(60, 120, 180),
            Color::Rgb(100, 170, 220),
            Color::Rgb(180, 220, 255),
        ]);
        let track_rgb = (70u8, 72u8, 90u8);
        let track_style = Style::default().fg(Color::Rgb(track_rgb.0, track_rgb.1, track_rgb.2));

        let mut buf = Buffer::empty(area);
        GlowBar {
            pct: 55.0,
            ramp,
            track_style,
            no_color: false,
        }
        .render(area, &mut buf);
        for x in 0..5 {
            assert_eq!(buf[(x, 0)].symbol(), "▃");
            let t = ((x as f32 + 0.5) / 5.5).min(1.0);
            assert_eq!(buf[(x, 0)].fg, ramp.sample_smooth(0.55 * t));
        }
        assert_eq!(buf[(5, 0)].symbol(), "▃");
        let Color::Rgb(fr, fg, fb) = ramp.sample_smooth(0.55) else {
            panic!("expected rgb tip");
        };
        assert_eq!(buf[(5, 0)].fg, lerp_rgb(track_rgb, (fr, fg, fb), 0.5));
        for x in 6..10 {
            assert_eq!(buf[(x, 0)].symbol(), "▃");
            assert_eq!(
                buf[(x, 0)].fg,
                Color::Rgb(track_rgb.0, track_rgb.1, track_rgb.2)
            );
        }

        let mut zero_buf = Buffer::empty(area);
        GlowBar {
            pct: 0.0,
            ramp,
            track_style,
            no_color: false,
        }
        .render(area, &mut zero_buf);
        for x in 0..10 {
            assert_eq!(zero_buf[(x, 0)].symbol(), "▃");
            assert_eq!(
                zero_buf[(x, 0)].fg,
                Color::Rgb(track_rgb.0, track_rgb.1, track_rgb.2)
            );
        }

        let mut full_buf = Buffer::empty(area);
        GlowBar {
            pct: 100.0,
            ramp,
            track_style,
            no_color: false,
        }
        .render(area, &mut full_buf);
        for x in 0..10 {
            assert_eq!(full_buf[(x, 0)].symbol(), "▃");
            let t = ((x as f32 + 0.5) / 10.0).min(1.0);
            assert_eq!(full_buf[(x, 0)].fg, ramp.sample_smooth(0.55 * t));
        }

        let mut nc_buf = Buffer::empty(area);
        GlowBar {
            pct: 40.0,
            ramp,
            track_style: Style::default(),
            no_color: true,
        }
        .render(area, &mut nc_buf);
        for x in 0..4 {
            assert_eq!(nc_buf[(x, 0)].symbol(), "▃");
        }
        for x in 4..10 {
            assert_eq!(nc_buf[(x, 0)].symbol(), "▁");
        }
    }

    #[test]
    fn glow_bar_low_pct_visible_on_narrow_bar_and_ansi_rounds() {
        let narrow = Rect::new(0, 0, 7, 1);
        let ramp = GradientRamp([
            Color::Rgb(137, 180, 250),
            Color::Rgb(150, 195, 252),
            Color::Rgb(170, 210, 253),
            Color::Rgb(195, 225, 254),
            Color::Rgb(255, 255, 255),
        ]);
        let track_color = Color::Rgb(69, 71, 90);
        let track_style = Style::default().fg(track_color);

        let mut zero_buf = Buffer::empty(narrow);
        GlowBar {
            pct: 0.0,
            ramp,
            track_style,
            no_color: false,
        }
        .render(narrow, &mut zero_buf);
        assert_eq!(zero_buf[(0, 0)].fg, track_color);

        let mut low_buf = Buffer::empty(narrow);
        GlowBar {
            pct: 2.0,
            ramp,
            track_style,
            no_color: false,
        }
        .render(narrow, &mut low_buf);
        let mut mid_buf = Buffer::empty(narrow);
        GlowBar {
            pct: 10.0,
            ramp,
            track_style,
            no_color: false,
        }
        .render(narrow, &mut mid_buf);
        assert_ne!(low_buf[(0, 0)].fg, track_color);
        let Color::Rgb(lr, _, _) = low_buf[(0, 0)].fg else {
            panic!("expected rgb");
        };
        let Color::Rgb(mr, _, _) = mid_buf[(0, 0)].fg else {
            panic!("expected rgb");
        };
        assert!(mr > lr, "expected 10% ({mr}) brighter than 2% ({lr})");

        let ansi_area = Rect::new(0, 0, 10, 1);
        let ansi_ramp = GradientRamp([
            Color::Cyan,
            Color::Cyan,
            Color::Cyan,
            Color::Cyan,
            Color::White,
        ]);
        let mut ansi_buf = Buffer::empty(ansi_area);
        GlowBar {
            pct: 55.0,
            ramp: ansi_ramp,
            track_style: Style::default().fg(Color::DarkGray),
            no_color: false,
        }
        .render(ansi_area, &mut ansi_buf);
        assert_eq!(ansi_buf[(5, 0)].symbol(), "▃");
        assert_eq!(ansi_buf[(5, 0)].fg, Color::Cyan);
        assert_eq!(ansi_buf[(6, 0)].symbol(), "▃");
        assert_eq!(ansi_buf[(6, 0)].fg, Color::DarkGray);
    }
}

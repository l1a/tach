// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Truecolor HSL glow-ramp theme system with 7 built-in palettes and `NO_COLOR` mode.

use clap::ValueEnum;
use ratatui::style::Color;

/// Built-in color theme identifiers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum ThemeId {
    #[default]
    CatppuccinMocha,
    TokyoNight,
    Nord,
    Gruvbox,
    RosePine,
    Everforest,
    Ansi,
}

impl ThemeId {
    /// Ordered list used for live cycling with `T`.
    pub const ALL: [Self; 7] = [
        Self::CatppuccinMocha,
        Self::TokyoNight,
        Self::Nord,
        Self::Gruvbox,
        Self::RosePine,
        Self::Everforest,
        Self::Ansi,
    ];

    /// Short display name for status bars and config files.
    pub const fn name(self) -> &'static str {
        match self {
            Self::CatppuccinMocha => "catppuccin-mocha",
            Self::TokyoNight => "tokyo-night",
            Self::Nord => "nord",
            Self::Gruvbox => "gruvbox",
            Self::RosePine => "rose-pine",
            Self::Everforest => "everforest",
            Self::Ansi => "ansi",
        }
    }

    /// Parses a theme identifier case-insensitively.
    pub fn parse_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "catppuccin-mocha" | "catppuccin" | "mocha" => Some(Self::CatppuccinMocha),
            "tokyo-night" | "tokyonight" | "tokyo" => Some(Self::TokyoNight),
            "nord" => Some(Self::Nord),
            "gruvbox" => Some(Self::Gruvbox),
            "rose-pine" | "rosepine" | "rose" => Some(Self::RosePine),
            "everforest" => Some(Self::Everforest),
            "ansi" | "16" | "muted" => Some(Self::Ansi),
            _ => None,
        }
    }

    /// Cycles to the next built-in theme.
    pub const fn next(self) -> Self {
        match self {
            Self::CatppuccinMocha => Self::TokyoNight,
            Self::TokyoNight => Self::Nord,
            Self::Nord => Self::Gruvbox,
            Self::Gruvbox => Self::RosePine,
            Self::RosePine => Self::Everforest,
            Self::Everforest => Self::Ansi,
            Self::Ansi => Self::CatppuccinMocha,
        }
    }
}

/// Five-stop gradient ramp ordered from quiet baseline (`[0]`) to luminous crest (`[4]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GradientRamp(pub [Color; 5]);

impl GradientRamp {
    /// Samples the ramp at normalized position `t ∈ [0.0, 1.0]`.
    pub fn at(&self, t: f32) -> Color {
        let clamped = t.clamp(0.0, 1.0);
        let idx = (clamped * 4.0).round() as usize;
        self.0[idx.min(4)]
    }

    /// Smoothly interpolates RGB stops when using truecolor, falling back to discrete steps.
    pub fn sample_smooth(&self, t: f32) -> Color {
        let clamped = t.clamp(0.0, 1.0);
        let scaled = clamped * 4.0;
        let lo = (scaled.floor() as usize).min(4);
        let hi = (lo + 1).min(4);
        let frac = scaled - lo as f32;
        match (self.0[lo], self.0[hi]) {
            (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) => Color::Rgb(
                lerp_u8(r1, r2, frac),
                lerp_u8(g1, g2, frac),
                lerp_u8(b1, b2, frac),
            ),
            _ => self.at(clamped),
        }
    }
}

/// Semantic color roles and pre-derived glow ramps consumed by widgets and views.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub id: ThemeId,
    pub no_color: bool,
    pub bg: Color,
    pub surface: Color,
    pub fg: Color,
    pub fg_muted: Color,
    pub fg_dim: Color,
    pub rule: Color,
    pub accent: Color,
    pub cpu: Color,
    pub cpu_sys: Color,
    pub cpu_iowait: Color,
    pub mem_active: Color,
    pub mem_cached: Color,
    pub mem_buffers: Color,
    pub mem_slab: Color,
    pub mem_zram: Color,
    pub gpu: Color,
    pub vram: Color,
    pub net_rx: Color,
    pub net_tx: Color,
    pub disk_r: Color,
    pub disk_w: Color,
    pub good: Color,
    pub warn: Color,
    pub crit: Color,
    pub selection_bg: Color,
    pub selection_fg: Color,
    pub accent_ramp: GradientRamp,
    pub cpu_ramp: GradientRamp,
    pub cpu_sys_ramp: GradientRamp,
    pub cpu_iowait_ramp: GradientRamp,
    pub mem_zram_ramp: GradientRamp,
    pub gpu_ramp: GradientRamp,
    pub vram_ramp: GradientRamp,
    pub net_rx_ramp: GradientRamp,
    pub net_tx_ramp: GradientRamp,
    pub disk_r_ramp: GradientRamp,
    pub disk_w_ramp: GradientRamp,
    pub mem_ramp: GradientRamp,
    pub good_ramp: GradientRamp,
    pub warn_ramp: GradientRamp,
    pub crit_ramp: GradientRamp,
    pub temp_ramp: GradientRamp,
}

impl Theme {
    /// Builds a [`Theme`] from a preset identifier, honoring `no_color`.
    pub fn from_id(id: ThemeId, no_color: bool) -> Self {
        if no_color {
            return Self::monochrome(id);
        }
        match id {
            ThemeId::CatppuccinMocha => Self::from_palette(
                id,
                rgb(0x1e1e2e),
                rgb(0x313244),
                rgb(0xcdd6f4),
                rgb(0xa6adc8),
                rgb(0x6c7086),
                rgb(0x45475a),
                rgb(0x89dceb), // accent sky
                rgb(0x89b4fa), // cpu blue
                rgb(0xf38ba8), // cpu_sys red
                rgb(0xfab387), // cpu_iowait peach
                rgb(0xa6e3a1), // mem_active green
                rgb(0xf9e2af), // mem_cached yellow
                rgb(0x89dceb), // mem_buffers sky
                rgb(0xcba6f7), // mem_slab mauve
                rgb(0x94e2d5), // mem_zram teal
                rgb(0xcba6f7), // gpu mauve
                rgb(0x94e2d5), // net_rx teal
                rgb(0xfab387), // net_tx peach
                rgb(0x89b4fa), // disk_r blue
                rgb(0xf5c2e7), // disk_w pink
                rgb(0xa6e3a1), // good
                rgb(0xf9e2af), // warn
                rgb(0xf38ba8), // crit
                rgb(0x45475a), // sel bg
                rgb(0xcdd6f4), // sel fg
            ),
            ThemeId::TokyoNight => Self::from_palette(
                id,
                rgb(0x1a1b26),
                rgb(0x292e42),
                rgb(0xc0caf5),
                rgb(0x9aa5ce),
                rgb(0x565f89),
                rgb(0x3b4261),
                rgb(0x7dcfff),
                rgb(0x7aa2f7),
                rgb(0xf7768e),
                rgb(0xff9e64),
                rgb(0x9ece6a),
                rgb(0xe0af68),
                rgb(0x7dcfff),
                rgb(0xbb9af7),
                rgb(0x73daca),
                rgb(0xbb9af7),
                rgb(0x73daca),
                rgb(0xff9e64),
                rgb(0x7aa2f7),
                rgb(0xf7768e),
                rgb(0x9ece6a),
                rgb(0xe0af68),
                rgb(0xf7768e),
                rgb(0x33467c),
                rgb(0xc0caf5),
            ),
            ThemeId::Nord => Self::from_palette(
                id,
                rgb(0x2e3440),
                rgb(0x3b4252),
                rgb(0xecedf4),
                rgb(0xd8dee9),
                rgb(0x616e88),
                rgb(0x4c566a),
                rgb(0x88c0d0),
                rgb(0x81a1c1),
                rgb(0xbf616a),
                rgb(0xd08770),
                rgb(0xa3be8c),
                rgb(0xebcb8b),
                rgb(0x88c0d0),
                rgb(0xb48ead),
                rgb(0x8fbcbb),
                rgb(0xb48ead),
                rgb(0x8fbcbb),
                rgb(0xd08770),
                rgb(0x81a1c1),
                rgb(0xebcb8b),
                rgb(0xa3be8c),
                rgb(0xebcb8b),
                rgb(0xbf616a),
                rgb(0x434c5e),
                rgb(0xecedf4),
            ),
            ThemeId::Gruvbox => Self::from_palette(
                id,
                rgb(0x282828),
                rgb(0x3c3836),
                rgb(0xebdbb2),
                rgb(0xbdae93),
                rgb(0x7c6f64),
                rgb(0x504945),
                rgb(0x8ec07c),
                rgb(0x83a598),
                rgb(0xfb4934),
                rgb(0xfe8019),
                rgb(0xb8bb26),
                rgb(0xfabd2f),
                rgb(0x8ec07c),
                rgb(0xd3869b),
                rgb(0x83a598),
                rgb(0xd3869b),
                rgb(0x8ec07c),
                rgb(0xfe8019),
                rgb(0x83a598),
                rgb(0xfabd2f),
                rgb(0xb8bb26),
                rgb(0xfabd2f),
                rgb(0xfb4934),
                rgb(0x504945),
                rgb(0xfbf1c7),
            ),
            ThemeId::RosePine => Self::from_palette(
                id,
                rgb(0x191724),
                rgb(0x26233a),
                rgb(0xe0def4),
                rgb(0x908caa),
                rgb(0x6e6a86),
                rgb(0x403d52),
                rgb(0x9ccfd8),
                rgb(0x31748f),
                rgb(0xeb6f92),
                rgb(0xf6c177),
                rgb(0x9ccfd8),
                rgb(0xf6c177),
                rgb(0xebbcba),
                rgb(0xc4a7e7),
                rgb(0x9ccfd8),
                rgb(0xc4a7e7),
                rgb(0x9ccfd8),
                rgb(0xebbcba),
                rgb(0x56949f),
                rgb(0xf6c177),
                rgb(0x9ccfd8),
                rgb(0xf6c177),
                rgb(0xeb6f92),
                rgb(0x403d52),
                rgb(0xe0def4),
            ),
            ThemeId::Everforest => Self::from_palette(
                id,
                rgb(0x2d353b),
                rgb(0x343f44),
                rgb(0xd3c6aa),
                rgb(0x9da9a0),
                rgb(0x7a8478),
                rgb(0x475258),
                rgb(0x83c092),
                rgb(0x7fbbb3),
                rgb(0xe67e80),
                rgb(0xe69875),
                rgb(0xa7c080),
                rgb(0xdbbc7f),
                rgb(0x83c092),
                rgb(0xd699b6),
                rgb(0x7fbbb3),
                rgb(0xd699b6),
                rgb(0x83c092),
                rgb(0xe69875),
                rgb(0x7fbbb3),
                rgb(0xdbbc7f),
                rgb(0xa7c080),
                rgb(0xdbbc7f),
                rgb(0xe67e80),
                rgb(0x475258),
                rgb(0xd3c6aa),
            ),
            ThemeId::Ansi => Self::ansi(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn from_palette(
        id: ThemeId,
        bg: Color,
        surface: Color,
        fg: Color,
        fg_muted: Color,
        fg_dim: Color,
        rule: Color,
        accent: Color,
        cpu: Color,
        cpu_sys: Color,
        cpu_iowait: Color,
        mem_active: Color,
        mem_cached: Color,
        mem_buffers: Color,
        mem_slab: Color,
        mem_zram: Color,
        gpu: Color,
        net_rx: Color,
        net_tx: Color,
        disk_r: Color,
        disk_w: Color,
        good: Color,
        warn: Color,
        crit: Color,
        selection_bg: Color,
        selection_fg: Color,
    ) -> Self {
        Self {
            id,
            no_color: false,
            bg,
            surface,
            fg,
            fg_muted,
            fg_dim,
            rule,
            accent,
            cpu,
            cpu_sys,
            cpu_iowait,
            mem_active,
            mem_cached,
            mem_buffers,
            mem_slab,
            mem_zram,
            gpu,
            vram: accent,
            net_rx,
            net_tx,
            disk_r,
            disk_w,
            good,
            warn,
            crit,
            selection_bg,
            selection_fg,
            accent_ramp: derive_glow_ramp(accent, bg),
            cpu_ramp: derive_glow_ramp(cpu, bg),
            cpu_sys_ramp: derive_glow_ramp(cpu_sys, bg),
            cpu_iowait_ramp: derive_glow_ramp(cpu_iowait, bg),
            mem_zram_ramp: derive_glow_ramp(mem_zram, bg),
            gpu_ramp: derive_glow_ramp(gpu, bg),
            vram_ramp: derive_glow_ramp(accent, bg),
            net_rx_ramp: derive_glow_ramp(net_rx, bg),
            net_tx_ramp: derive_glow_ramp(net_tx, bg),
            disk_r_ramp: derive_glow_ramp(disk_r, bg),
            disk_w_ramp: derive_glow_ramp(disk_w, bg),
            mem_ramp: derive_glow_ramp(mem_active, bg),
            good_ramp: derive_glow_ramp(good, bg),
            warn_ramp: derive_glow_ramp(warn, bg),
            crit_ramp: derive_glow_ramp(crit, bg),
            temp_ramp: GradientRamp([good, good, warn, cpu_iowait, crit]),
        }
    }

    fn ansi() -> Self {
        let ramp = |c: Color| GradientRamp([c, c, c, c, Color::White]);
        Self {
            id: ThemeId::Ansi,
            no_color: false,
            bg: Color::Reset,
            surface: Color::Black,
            fg: Color::White,
            fg_muted: Color::Gray,
            fg_dim: Color::DarkGray,
            rule: Color::DarkGray,
            accent: Color::Cyan,
            cpu: Color::Blue,
            cpu_sys: Color::Red,
            cpu_iowait: Color::Yellow,
            mem_active: Color::Green,
            mem_cached: Color::Yellow,
            mem_buffers: Color::Cyan,
            mem_slab: Color::Magenta,
            mem_zram: Color::Cyan,
            gpu: Color::Magenta,
            vram: Color::Cyan,
            net_rx: Color::Cyan,
            net_tx: Color::Yellow,
            disk_r: Color::Blue,
            disk_w: Color::Magenta,
            good: Color::Green,
            warn: Color::Yellow,
            crit: Color::Red,
            selection_bg: Color::DarkGray,
            selection_fg: Color::White,
            accent_ramp: ramp(Color::Cyan),
            cpu_ramp: ramp(Color::Blue),
            cpu_sys_ramp: ramp(Color::Red),
            cpu_iowait_ramp: ramp(Color::Yellow),
            mem_zram_ramp: ramp(Color::Cyan),
            gpu_ramp: ramp(Color::Magenta),
            vram_ramp: ramp(Color::Cyan),
            net_rx_ramp: ramp(Color::Cyan),
            net_tx_ramp: ramp(Color::Yellow),
            disk_r_ramp: ramp(Color::Blue),
            disk_w_ramp: ramp(Color::Magenta),
            mem_ramp: ramp(Color::Green),
            good_ramp: ramp(Color::Green),
            warn_ramp: ramp(Color::Yellow),
            crit_ramp: ramp(Color::Red),
            temp_ramp: GradientRamp([
                Color::Green,
                Color::Green,
                Color::Yellow,
                Color::Yellow,
                Color::Red,
            ]),
        }
    }

    fn monochrome(id: ThemeId) -> Self {
        let r = Color::Reset;
        let ramp = GradientRamp([r, r, r, r, r]);
        Self {
            id,
            no_color: true,
            bg: r,
            surface: r,
            fg: r,
            fg_muted: r,
            fg_dim: r,
            rule: r,
            accent: r,
            cpu: r,
            cpu_sys: r,
            cpu_iowait: r,
            mem_active: r,
            mem_cached: r,
            mem_buffers: r,
            mem_slab: r,
            mem_zram: r,
            gpu: r,
            vram: r,
            net_rx: r,
            net_tx: r,
            disk_r: r,
            disk_w: r,
            good: r,
            warn: r,
            crit: r,
            selection_bg: r,
            selection_fg: r,
            accent_ramp: ramp,
            cpu_ramp: ramp,
            cpu_sys_ramp: ramp,
            cpu_iowait_ramp: ramp,
            mem_zram_ramp: ramp,
            gpu_ramp: ramp,
            vram_ramp: ramp,
            net_rx_ramp: ramp,
            net_tx_ramp: ramp,
            disk_r_ramp: ramp,
            disk_w_ramp: ramp,
            mem_ramp: ramp,
            good_ramp: ramp,
            warn_ramp: ramp,
            crit_ramp: ramp,
            temp_ramp: ramp,
        }
    }
}

const fn rgb(hex: u32) -> Color {
    Color::Rgb(
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    )
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t)
        .round()
        .clamp(0.0, 255.0) as u8
}

/// Derives a 5-stop vertical glow ramp starting at the exact `accent` seed and walking up
/// in HSL lightness to a white-hot crest.
pub fn derive_glow_ramp(accent: Color, _bg: Color) -> GradientRamp {
    let Color::Rgb(ar, ag, ab) = accent else {
        return GradientRamp([accent, accent, accent, accent, accent]);
    };
    let (ah, asat, al) = rgb_to_hsl(ar, ag, ab);
    let cap = (al + 0.24).min(0.85).max(al);
    let s0 = accent;
    let s1 = hsl_to_rgb(ah, asat, al + (cap - al) / 3.0);
    let s2 = hsl_to_rgb(ah, asat, al + (cap - al) * (2.0 / 3.0));
    let s3 = hsl_to_rgb(ah, asat, cap);
    let s4 = Color::Rgb(0xFF, 0xFF, 0xFF);
    GradientRamp([s0, s1, s2, s3, s4])
}

/// Converts 8-bit RGB to HSL `(hue ∈ [0, 360), sat ∈ [0, 1], lum ∈ [0, 1])`.
pub fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let l = (max + min) * 0.5;
    if delta <= f32::EPSILON {
        return (0.0, 0.0, l);
    }
    let s = if l < 0.5 {
        delta / (max + min)
    } else {
        delta / (2.0 - max - min)
    };
    let h = if (max - rf).abs() <= f32::EPSILON {
        60.0 * (((gf - bf) / delta).rem_euclid(6.0))
    } else if (max - gf).abs() <= f32::EPSILON {
        60.0 * (((bf - rf) / delta) + 2.0)
    } else {
        60.0 * (((rf - gf) / delta) + 4.0)
    };
    (h, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

/// Converts HSL `(hue ∈ [0, 360), sat ∈ [0, 1], lum ∈ [0, 1])` to `Color::Rgb`.
pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> Color {
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let h_prime = (h.rem_euclid(360.0)) / 60.0;
    let x = c * (1.0 - ((h_prime % 2.0) - 1.0).abs());
    let (r1, g1, b1) = if h_prime < 1.0 {
        (c, x, 0.0)
    } else if h_prime < 2.0 {
        (x, c, 0.0)
    } else if h_prime < 3.0 {
        (0.0, c, x)
    } else if h_prime < 4.0 {
        (0.0, x, c)
    } else if h_prime < 5.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    let m = l - c * 0.5;
    Color::Rgb(
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsl_round_trip_and_glow_ramp_luminance_ascends() {
        let orig = (137u8, 180u8, 250u8);
        let (h, s, l) = rgb_to_hsl(orig.0, orig.1, orig.2);
        let Color::Rgb(r, g, b) = hsl_to_rgb(h, s, l) else {
            panic!("expected RGB");
        };
        assert!((r as i16 - orig.0 as i16).abs() <= 1);
        assert!((g as i16 - orig.1 as i16).abs() <= 1);
        assert!((b as i16 - orig.2 as i16).abs() <= 1);

        let ramp = derive_glow_ramp(rgb(0x89b4fa), rgb(0x1e1e2e));
        let lums: Vec<f32> = ramp
            .0
            .iter()
            .map(|c| match *c {
                Color::Rgb(r, g, b) => rgb_to_hsl(r, g, b).2,
                _ => 0.0,
            })
            .collect();
        for pair in lums.windows(2) {
            assert!(pair[1] >= pair[0], "expected ascending luminance: {lums:?}");
        }
    }

    #[test]
    fn no_color_mode_uses_reset_everywhere() {
        let t = Theme::from_id(ThemeId::TokyoNight, true);
        assert!(t.no_color);
        assert_eq!(t.accent, Color::Reset);
        assert_eq!(t.cpu_ramp.at(1.0), Color::Reset);
    }

    #[test]
    fn theme_cycle_visits_all_presets() {
        let mut cur = ThemeId::CatppuccinMocha;
        for _ in 0..ThemeId::ALL.len() {
            cur = cur.next();
        }
        assert_eq!(cur, ThemeId::CatppuccinMocha);
    }

    #[test]
    fn all_themes_match_ramp_seed_to_semantic_color() {
        for id in ThemeId::ALL {
            let t = Theme::from_id(id, false);
            assert_eq!(t.accent_ramp.at(0.0), t.accent, "{id:?} accent");
            assert_eq!(t.cpu_ramp.at(0.0), t.cpu, "{id:?} cpu");
            assert_eq!(t.cpu_sys_ramp.at(0.0), t.cpu_sys, "{id:?} cpu_sys");
            assert_eq!(t.cpu_iowait_ramp.at(0.0), t.cpu_iowait, "{id:?} cpu_iowait");
            assert_eq!(t.mem_ramp.at(0.0), t.mem_active, "{id:?} mem");
            assert_eq!(t.mem_zram_ramp.at(0.0), t.mem_zram, "{id:?} mem_zram");
            assert_eq!(t.gpu_ramp.at(0.0), t.gpu, "{id:?} gpu");
            assert_eq!(t.vram_ramp.at(0.0), t.vram, "{id:?} vram");
            assert_eq!(t.net_rx_ramp.at(0.0), t.net_rx, "{id:?} net_rx");
            assert_eq!(t.net_tx_ramp.at(0.0), t.net_tx, "{id:?} net_tx");
            assert_eq!(t.disk_r_ramp.at(0.0), t.disk_r, "{id:?} disk_r");
            assert_eq!(t.disk_w_ramp.at(0.0), t.disk_w, "{id:?} disk_w");
            assert_eq!(t.good_ramp.at(0.0), t.good, "{id:?} good");
            assert_eq!(t.warn_ramp.at(0.0), t.warn, "{id:?} warn");
            assert_eq!(t.crit_ramp.at(0.0), t.crit, "{id:?} crit");
        }
    }
}

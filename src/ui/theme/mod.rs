// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Truecolor HSL glow-ramp theme system with 8 built-in presets, overrides, and `NO_COLOR` mode.

use anyhow::{Result, bail};
use ratatui::style::Color;
use serde::Deserialize;

pub mod palette;
pub use palette::{TerminalPalette, probe_terminal_palette};

/// Built-in color theme identifiers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ThemeId {
    #[default]
    None,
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
    pub const ALL: [Self; 8] = [
        Self::None,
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
            Self::None => "none",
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
            "none" | "terminal" | "default" => Some(Self::None),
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
            Self::Ansi => Self::None,
            Self::None => Self::CatppuccinMocha,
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

/// Optional semantic color overrides loaded from `[colors]` / `[custom_theme]` or external TOML theme files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ColorOverrides {
    pub name: Option<String>,
    pub base: Option<String>,
    pub bg: Option<String>,
    pub surface: Option<String>,
    pub fg: Option<String>,
    pub fg_muted: Option<String>,
    pub fg_dim: Option<String>,
    pub rule: Option<String>,
    pub accent: Option<String>,
    pub cpu: Option<String>,
    pub cpu_sys: Option<String>,
    pub cpu_iowait: Option<String>,
    pub mem_active: Option<String>,
    pub mem_cached: Option<String>,
    pub mem_buffers: Option<String>,
    pub mem_slab: Option<String>,
    pub mem_zram: Option<String>,
    pub gpu: Option<String>,
    pub vram: Option<String>,
    pub net_rx: Option<String>,
    pub net_tx: Option<String>,
    pub disk_r: Option<String>,
    pub disk_w: Option<String>,
    pub good: Option<String>,
    pub warn: Option<String>,
    pub crit: Option<String>,
    pub selection_bg: Option<String>,
    pub selection_fg: Option<String>,
}

impl ColorOverrides {
    /// Returns `true` when at least one semantic color slot is specified.
    pub fn has_color_overrides(&self) -> bool {
        self.bg.is_some()
            || self.surface.is_some()
            || self.fg.is_some()
            || self.fg_muted.is_some()
            || self.fg_dim.is_some()
            || self.rule.is_some()
            || self.accent.is_some()
            || self.cpu.is_some()
            || self.cpu_sys.is_some()
            || self.cpu_iowait.is_some()
            || self.mem_active.is_some()
            || self.mem_cached.is_some()
            || self.mem_buffers.is_some()
            || self.mem_slab.is_some()
            || self.mem_zram.is_some()
            || self.gpu.is_some()
            || self.vram.is_some()
            || self.net_rx.is_some()
            || self.net_tx.is_some()
            || self.disk_r.is_some()
            || self.disk_w.is_some()
            || self.good.is_some()
            || self.warn.is_some()
            || self.crit.is_some()
            || self.selection_bg.is_some()
            || self.selection_fg.is_some()
    }

    /// Overlays every `Some` field from `other` onto `self`.
    pub fn overlay_with(&mut self, other: &Self) {
        macro_rules! overlay {
            ($($field:ident),+ $(,)?) => {
                $(if other.$field.is_some() {
                    self.$field.clone_from(&other.$field);
                })+
            };
        }
        overlay!(
            name,
            base,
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
            vram,
            net_rx,
            net_tx,
            disk_r,
            disk_w,
            good,
            warn,
            crit,
            selection_bg,
            selection_fg,
        );
    }
}

/// Semantic color roles and pre-derived glow ramps consumed by widgets and views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub id: ThemeId,
    pub label: String,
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
    /// Returns the display name shown in the tab pill and theme-cycle toast.
    pub fn display_name(&self) -> &str {
        &self.label
    }

    /// Converts this theme to monochrome `NO_COLOR` mode while preserving `id` and `label`.
    pub fn into_monochrome(self) -> Self {
        let mut mono = Self::monochrome(self.id);
        mono.label = self.label;
        mono
    }

    /// Applies `overrides` strictly on top of `base` and recomputes all derived ramps.
    pub fn with_overrides(
        mut base: Self,
        overrides: &ColorOverrides,
        fallback_label: Option<&str>,
        no_color: bool,
    ) -> Result<Self> {
        macro_rules! apply_color {
            ($field:ident) => {
                if let Some(raw) = overrides.$field.as_deref() {
                    let Some(color) = parse_color(raw) else {
                        bail!("invalid color for '{}': {raw:?}", stringify!($field));
                    };
                    base.$field = color;
                }
            };
        }
        apply_color!(bg);
        apply_color!(surface);
        apply_color!(fg);
        apply_color!(fg_muted);
        apply_color!(fg_dim);
        apply_color!(rule);
        apply_color!(accent);
        apply_color!(cpu);
        apply_color!(cpu_sys);
        apply_color!(cpu_iowait);
        apply_color!(mem_active);
        apply_color!(mem_cached);
        apply_color!(mem_buffers);
        apply_color!(mem_slab);
        apply_color!(mem_zram);
        apply_color!(gpu);
        apply_color!(vram);
        apply_color!(net_rx);
        apply_color!(net_tx);
        apply_color!(disk_r);
        apply_color!(disk_w);
        apply_color!(good);
        apply_color!(warn);
        apply_color!(crit);
        apply_color!(selection_bg);
        apply_color!(selection_fg);

        if overrides.accent.is_some() && overrides.vram.is_none() {
            base.vram = base.accent;
        }
        base.recompute_ramps();

        let explicit_name = overrides
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let fallback = fallback_label.map(str::trim).filter(|s| !s.is_empty());
        if let Some(name) = explicit_name {
            base.label = name.to_string();
        } else if let Some(name) = fallback {
            base.label = name.to_string();
        } else if overrides.has_color_overrides() {
            base.label = "custom".to_string();
        }

        if no_color {
            Ok(base.into_monochrome())
        } else {
            Ok(base)
        }
    }

    fn recompute_ramps(&mut self) {
        self.recompute_ramps_with_bg(self.bg);
    }

    fn recompute_ramps_with_bg(&mut self, ramp_bg: Color) {
        self.accent_ramp = derive_glow_ramp(self.accent, ramp_bg);
        self.cpu_ramp = derive_glow_ramp(self.cpu, ramp_bg);
        self.cpu_sys_ramp = derive_glow_ramp(self.cpu_sys, ramp_bg);
        self.cpu_iowait_ramp = derive_glow_ramp(self.cpu_iowait, ramp_bg);
        self.mem_zram_ramp = derive_glow_ramp(self.mem_zram, ramp_bg);
        self.gpu_ramp = derive_glow_ramp(self.gpu, ramp_bg);
        self.vram_ramp = derive_glow_ramp(self.vram, ramp_bg);
        self.net_rx_ramp = derive_glow_ramp(self.net_rx, ramp_bg);
        self.net_tx_ramp = derive_glow_ramp(self.net_tx, ramp_bg);
        self.disk_r_ramp = derive_glow_ramp(self.disk_r, ramp_bg);
        self.disk_w_ramp = derive_glow_ramp(self.disk_w, ramp_bg);
        self.mem_ramp = derive_glow_ramp(self.mem_active, ramp_bg);
        self.good_ramp = derive_glow_ramp(self.good, ramp_bg);
        self.warn_ramp = derive_glow_ramp(self.warn, ramp_bg);
        self.crit_ramp = derive_glow_ramp(self.crit, ramp_bg);
        self.temp_ramp =
            GradientRamp([self.good, self.good, self.warn, self.cpu_iowait, self.crit]);
    }

    /// Builds a [`Theme`] from a preset identifier, upgrading `none` with a probed terminal
    /// palette when available while keeping `ansi` strictly 16-color.
    pub fn from_id_with_palette(
        id: ThemeId,
        palette: Option<&TerminalPalette>,
        no_color: bool,
    ) -> Self {
        if no_color {
            return Self::monochrome(id);
        }
        if id == ThemeId::None
            && let Some(pal) = palette
            && !pal.is_empty()
        {
            return Self::none_with_palette(pal);
        }
        Self::from_id(id, false)
    }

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
            ThemeId::None => Self::none(),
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
            label: id.name().to_string(),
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
            label: ThemeId::Ansi.name().to_string(),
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

    fn none() -> Self {
        Self {
            id: ThemeId::None,
            label: ThemeId::None.name().to_string(),
            no_color: false,
            bg: Color::Reset,
            surface: Color::Reset,
            fg: Color::Reset,
            fg_muted: Color::DarkGray,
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
            selection_bg: Color::Reset,
            selection_fg: Color::Reset,
            accent_ramp: ansi_glow_ramp(Color::Cyan),
            cpu_ramp: ansi_glow_ramp(Color::Blue),
            cpu_sys_ramp: ansi_glow_ramp(Color::Red),
            cpu_iowait_ramp: ansi_glow_ramp(Color::Yellow),
            mem_zram_ramp: ansi_glow_ramp(Color::Cyan),
            gpu_ramp: ansi_glow_ramp(Color::Magenta),
            vram_ramp: ansi_glow_ramp(Color::Cyan),
            net_rx_ramp: ansi_glow_ramp(Color::Cyan),
            net_tx_ramp: ansi_glow_ramp(Color::Yellow),
            disk_r_ramp: ansi_glow_ramp(Color::Blue),
            disk_w_ramp: ansi_glow_ramp(Color::Magenta),
            mem_ramp: ansi_glow_ramp(Color::Green),
            good_ramp: ansi_glow_ramp(Color::Green),
            warn_ramp: ansi_glow_ramp(Color::Yellow),
            crit_ramp: ansi_glow_ramp(Color::Red),
            temp_ramp: GradientRamp([
                Color::Green,
                Color::Green,
                Color::Yellow,
                Color::LightYellow,
                Color::Red,
            ]),
        }
    }

    fn none_with_palette(palette: &TerminalPalette) -> Self {
        let mut t = Self::none();
        // Keep terminal-default bg/surface/fg/selection so transparency, underlined headers,
        // and reversed row selection stay intact while accents and ramps upgrade to truecolor.
        if let (Some(bg), Some(fg)) = (palette.bg, palette.fg) {
            let dist = u16::from(bg.0.abs_diff(fg.0))
                + u16::from(bg.1.abs_diff(fg.1))
                + u16::from(bg.2.abs_diff(fg.2));
            if dist >= 48 {
                t.fg_muted = blend_rgb(bg, fg, 0.65);
                t.fg_dim = blend_rgb(bg, fg, 0.42);
                t.rule = blend_rgb(bg, fg, 0.24);
            } else if let Some((r, g, b)) = palette.ansi[8] {
                let c = Color::Rgb(r, g, b);
                t.fg_muted = c;
                t.fg_dim = c;
                t.rule = c;
            }
        } else if let Some((r, g, b)) = palette.ansi[8] {
            let c = Color::Rgb(r, g, b);
            t.fg_muted = c;
            t.fg_dim = c;
            t.rule = c;
        }

        t.accent = palette.resolve_ansi(t.accent);
        t.cpu = palette.resolve_ansi(t.cpu);
        t.cpu_sys = palette.resolve_ansi(t.cpu_sys);
        t.cpu_iowait = palette.resolve_ansi(t.cpu_iowait);
        t.mem_active = palette.resolve_ansi(t.mem_active);
        t.mem_cached = palette.resolve_ansi(t.mem_cached);
        t.mem_buffers = palette.resolve_ansi(t.mem_buffers);
        t.mem_slab = palette.resolve_ansi(t.mem_slab);
        t.mem_zram = palette.resolve_ansi(t.mem_zram);
        t.gpu = palette.resolve_ansi(t.gpu);
        t.vram = palette.resolve_ansi(t.vram);
        t.net_rx = palette.resolve_ansi(t.net_rx);
        t.net_tx = palette.resolve_ansi(t.net_tx);
        t.disk_r = palette.resolve_ansi(t.disk_r);
        t.disk_w = palette.resolve_ansi(t.disk_w);
        t.good = palette.resolve_ansi(t.good);
        t.warn = palette.resolve_ansi(t.warn);
        t.crit = palette.resolve_ansi(t.crit);

        let ramp_bg = palette
            .bg
            .map(|(r, g, b)| Color::Rgb(r, g, b))
            .unwrap_or(Color::Reset);
        t.recompute_ramps_with_bg(ramp_bg);
        let hot_mid = match (t.warn, t.crit) {
            (Color::Rgb(wr, wg, wb), Color::Rgb(cr, cg, cb)) => {
                blend_rgb((wr, wg, wb), (cr, cg, cb), 0.5)
            }
            _ => palette.resolve_ansi(Color::LightYellow),
        };
        t.temp_ramp = GradientRamp([t.good, t.good, t.warn, hot_mid, t.crit]);
        t
    }

    fn monochrome(id: ThemeId) -> Self {
        let r = Color::Reset;
        let ramp = GradientRamp([r, r, r, r, r]);
        Self {
            id,
            label: id.name().to_string(),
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

fn blend_rgb(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> Color {
    Color::Rgb(
        lerp_u8(a.0, b.0, t),
        lerp_u8(a.1, b.1, t),
        lerp_u8(a.2, b.2, t),
    )
}

/// Parses a hex string (`#rrggbb`, `rrggbb`, `#rgb`), named ANSI color, `reset`/`none`/`default`,
/// or 256-color index (`ansi(N)`, `indexed(N)`, `colorN`) into a [`Color`].
pub fn parse_color(input: &str) -> Option<Color> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }

    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            return Some(Color::Rgb(r, g, b));
        }
        if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            return Some(Color::Rgb(r, g, b));
        }
        return None;
    }
    if s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        let r = u8::from_str_radix(&s[0..2], 16).ok()?;
        let g = u8::from_str_radix(&s[2..4], 16).ok()?;
        let b = u8::from_str_radix(&s[4..6], 16).ok()?;
        return Some(Color::Rgb(r, g, b));
    }

    let lower = s.to_ascii_lowercase();
    if matches!(lower.as_str(), "reset" | "none" | "default" | "transparent") {
        return Some(Color::Reset);
    }
    for (prefix, suffix) in [("ansi(", ")"), ("indexed(", ")")] {
        if let Some(inner) = lower
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_suffix(suffix))
            && let Ok(idx) = inner.trim().parse::<u8>()
        {
            return Some(Color::Indexed(idx));
        }
    }
    if let Some(rest) = lower.strip_prefix("color")
        && let Ok(idx) = rest.parse::<u8>()
    {
        return Some(Color::Indexed(idx));
    }

    let norm = lower.replace('_', "-");
    match norm.as_str() {
        "black" => Some(Color::Black),
        "red" => Some(Color::Red),
        "green" => Some(Color::Green),
        "yellow" => Some(Color::Yellow),
        "blue" => Some(Color::Blue),
        "magenta" | "purple" => Some(Color::Magenta),
        "cyan" => Some(Color::Cyan),
        "gray" | "grey" => Some(Color::Gray),
        "bright-black" | "dark-gray" | "darkgray" | "dark-grey" | "darkgrey" => {
            Some(Color::DarkGray)
        }
        "bright-red" | "light-red" | "lightred" => Some(Color::LightRed),
        "bright-green" | "light-green" | "lightgreen" => Some(Color::LightGreen),
        "bright-yellow" | "light-yellow" | "lightyellow" => Some(Color::LightYellow),
        "bright-blue" | "light-blue" | "lightblue" => Some(Color::LightBlue),
        "bright-magenta" | "bright-purple" | "light-magenta" | "lightmagenta" => {
            Some(Color::LightMagenta)
        }
        "bright-cyan" | "light-cyan" | "lightcyan" => Some(Color::LightCyan),
        "white" | "bright-white" | "brightwhite" => Some(Color::White),
        _ => None,
    }
}

fn ansi_bright(c: Color) -> Color {
    match c {
        Color::Red => Color::LightRed,
        Color::Green => Color::LightGreen,
        Color::Yellow => Color::LightYellow,
        Color::Blue => Color::LightBlue,
        Color::Magenta => Color::LightMagenta,
        Color::Cyan => Color::LightCyan,
        Color::Gray => Color::White,
        Color::DarkGray => Color::Gray,
        other => other,
    }
}

fn ansi_glow_ramp(c: Color) -> GradientRamp {
    let bright = ansi_bright(c);
    GradientRamp([c, c, c, bright, bright])
}

/// Derives a 5-stop vertical glow ramp starting at the exact `accent` seed, lightening toward
/// white on dark/reset backgrounds and deepening on light RGB backgrounds.
pub fn derive_glow_ramp(accent: Color, bg: Color) -> GradientRamp {
    if let Color::Rgb(ar, ag, ab) = accent {
        let (ah, asat, al) = rgb_to_hsl(ar, ag, ab);
        let is_light_bg =
            matches!(bg, Color::Rgb(br, bg_g, bb) if rgb_to_hsl(br, bg_g, bb).2 > 0.5);
        if is_light_bg {
            let floor = (al - 0.24).max(0.16).min(al);
            let s0 = accent;
            let s1 = hsl_to_rgb(ah, asat, al + (floor - al) / 3.0);
            let s2 = hsl_to_rgb(ah, asat, al + (floor - al) * (2.0 / 3.0));
            let s3 = hsl_to_rgb(ah, asat, floor);
            let s4 = hsl_to_rgb(ah, (asat * 1.1).min(1.0), (floor - 0.08).max(0.08));
            return GradientRamp([s0, s1, s2, s3, s4]);
        }
        let cap = (al + 0.24).min(0.85).max(al);
        let s0 = accent;
        let s1 = hsl_to_rgb(ah, asat, al + (cap - al) / 3.0);
        let s2 = hsl_to_rgb(ah, asat, al + (cap - al) * (2.0 / 3.0));
        let s3 = hsl_to_rgb(ah, asat, cap);
        let s4 = Color::Rgb(0xFF, 0xFF, 0xFF);
        return GradientRamp([s0, s1, s2, s3, s4]);
    }
    if matches!(
        accent,
        Color::Red
            | Color::Green
            | Color::Yellow
            | Color::Blue
            | Color::Magenta
            | Color::Cyan
            | Color::Gray
            | Color::DarkGray
    ) {
        ansi_glow_ramp(accent)
    } else {
        GradientRamp([accent, accent, accent, accent, accent])
    }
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
        assert_eq!(ThemeId::default(), ThemeId::None);
        let mut cur = ThemeId::default();
        for _ in 0..ThemeId::ALL.len() {
            cur = cur.next();
        }
        assert_eq!(cur, ThemeId::None);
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

    #[test]
    fn none_theme_uses_reset_surfaces_and_ansi_accents() {
        let t = Theme::from_id(ThemeId::None, false);
        assert_eq!(t.id, ThemeId::None);
        assert_eq!(t.display_name(), "none");
        assert!(!t.no_color);
        assert_eq!(t.bg, Color::Reset);
        assert_eq!(t.surface, Color::Reset);
        assert_eq!(t.fg, Color::Reset);
        assert_eq!(t.selection_bg, Color::Reset);
        assert_eq!(t.selection_fg, Color::Reset);
        assert_eq!(t.accent, Color::Cyan);
        assert_eq!(t.accent_ramp.at(0.0), Color::Cyan);
        assert_eq!(t.accent_ramp.at(1.0), Color::LightCyan);
        assert_eq!(ThemeId::parse_name("terminal"), Some(ThemeId::None));
        assert_eq!(ThemeId::parse_name("default"), Some(ThemeId::None));
        assert_eq!(ThemeId::parse_name("NONE"), Some(ThemeId::None));
    }

    #[test]
    fn parse_color_supports_hex_names_reset_and_indexed() {
        assert_eq!(parse_color("#1e1e2e"), Some(Color::Rgb(0x1e, 0x1e, 0x2e)));
        assert_eq!(parse_color("89B4FA"), Some(Color::Rgb(0x89, 0xb4, 0xfa)));
        assert_eq!(parse_color("#f0a"), Some(Color::Rgb(0xff, 0x00, 0xaa)));
        assert_eq!(parse_color("reset"), Some(Color::Reset));
        assert_eq!(parse_color("none"), Some(Color::Reset));
        assert_eq!(parse_color("default"), Some(Color::Reset));
        assert_eq!(parse_color("transparent"), Some(Color::Reset));
        assert_eq!(parse_color("bright_cyan"), Some(Color::LightCyan));
        assert_eq!(parse_color("bright-black"), Some(Color::DarkGray));
        assert_eq!(parse_color("purple"), Some(Color::Magenta));
        assert_eq!(parse_color("ansi(42)"), Some(Color::Indexed(42)));
        assert_eq!(parse_color("indexed( 208 )"), Some(Color::Indexed(208)));
        assert_eq!(parse_color("color196"), Some(Color::Indexed(196)));
        assert_eq!(parse_color("#+12345"), None);
        assert_eq!(parse_color("not-a-color"), None);
        assert_eq!(parse_color("ansi(256)"), None);
        assert_eq!(parse_color(""), None);
    }

    #[test]
    fn derive_glow_ramp_lightens_on_dark_bg_and_deepens_on_light_bg() {
        let dark_ramp = derive_glow_ramp(rgb(0x89b4fa), rgb(0x1e1e2e));
        let Color::Rgb(dr0, dg0, db0) = dark_ramp.0[0] else {
            panic!("expected rgb");
        };
        let Color::Rgb(dr4, dg4, db4) = dark_ramp.0[4] else {
            panic!("expected rgb");
        };
        assert!(rgb_to_hsl(dr4, dg4, db4).2 > rgb_to_hsl(dr0, dg0, db0).2);

        let light_ramp = derive_glow_ramp(rgb(0x1e66f5), rgb(0xeff1f5));
        let Color::Rgb(lr0, lg0, lb0) = light_ramp.0[0] else {
            panic!("expected rgb");
        };
        let Color::Rgb(lr4, lg4, lb4) = light_ramp.0[4] else {
            panic!("expected rgb");
        };
        assert!(rgb_to_hsl(lr4, lg4, lb4).2 < rgb_to_hsl(lr0, lg0, lb0).2);

        let ansi_ramp = derive_glow_ramp(Color::Cyan, Color::Reset);
        assert_eq!(ansi_ramp.0[0], Color::Cyan);
        assert_eq!(ansi_ramp.0[4], Color::LightCyan);
    }

    #[test]
    fn with_overrides_applies_partial_colors_accent_vram_and_validates() {
        let base = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let overrides = ColorOverrides {
            accent: Some("#ff5500".to_string()),
            bg: Some("reset".to_string()),
            ..Default::default()
        };
        let custom = Theme::with_overrides(base.clone(), &overrides, Some("noctalia"), false)
            .expect("valid overrides");
        assert_eq!(custom.display_name(), "noctalia");
        assert_eq!(custom.accent, Color::Rgb(0xff, 0x55, 0x00));
        assert_eq!(custom.vram, Color::Rgb(0xff, 0x55, 0x00));
        assert_eq!(custom.bg, Color::Reset);
        assert_eq!(custom.cpu, base.cpu);
        assert_eq!(custom.accent_ramp.at(0.0), custom.accent);

        let mono = Theme::with_overrides(base.clone(), &overrides, Some("noctalia"), true).unwrap();
        assert!(mono.no_color);
        assert_eq!(mono.display_name(), "noctalia");
        assert_eq!(mono.accent, Color::Reset);

        let bad = ColorOverrides {
            cpu: Some("sparkle".to_string()),
            ..Default::default()
        };
        let err = Theme::with_overrides(base, &bad, None, false).unwrap_err();
        assert!(err.to_string().contains("invalid color for 'cpu'"));
    }

    fn sample_oxocarbon_palette(bg: (u8, u8, u8), fg: (u8, u8, u8)) -> TerminalPalette {
        let mut pal = TerminalPalette {
            fg: Some(fg),
            bg: Some(bg),
            ansi: [None; 16],
        };
        // Regular and bright chromatic slots intentionally identical (like Noctalia Oxocarbon).
        pal.ansi[0] = Some((0x26, 0x26, 0x26));
        pal.ansi[1] = Some((0xee, 0x53, 0x96));
        pal.ansi[2] = Some((0x42, 0xbe, 0x65));
        pal.ansi[3] = Some((0x82, 0xcf, 0xff));
        pal.ansi[4] = Some((0x33, 0xb1, 0xff));
        pal.ansi[5] = Some((0xff, 0x7e, 0xb6));
        pal.ansi[6] = Some((0x3d, 0xdb, 0xd9));
        pal.ansi[7] = Some((0xdd, 0xe1, 0xe6));
        pal.ansi[8] = Some((0x39, 0x39, 0x39));
        for idx in 1..=6 {
            pal.ansi[idx + 8] = pal.ansi[idx];
        }
        pal.ansi[15] = Some((0xff, 0xff, 0xff));
        pal
    }

    #[test]
    fn none_with_dark_palette_upgrades_ramps_and_preserves_reset_surfaces() {
        let pal = sample_oxocarbon_palette((0x00, 0x00, 0x00), (0xf2, 0xf4, 0xf8));
        let t = Theme::from_id_with_palette(ThemeId::None, Some(&pal), false);
        assert_eq!(t.id, ThemeId::None);
        assert_eq!(t.bg, Color::Reset);
        assert_eq!(t.surface, Color::Reset);
        assert_eq!(t.fg, Color::Reset);
        assert_eq!(t.selection_bg, Color::Reset);
        assert_eq!(t.selection_fg, Color::Reset);
        assert_eq!(t.cpu, Color::Rgb(0x33, 0xb1, 0xff));
        assert_eq!(t.accent, Color::Rgb(0x3d, 0xdb, 0xd9));
        assert!(matches!(t.fg_muted, Color::Rgb(_, _, _)));
        assert!(matches!(t.fg_dim, Color::Rgb(_, _, _)));
        assert!(matches!(t.rule, Color::Rgb(_, _, _)));
        assert_ne!(t.fg_muted, t.rule);

        // Glow ramp ascends smoothly instead of flattening when regular == bright.
        let (Color::Rgb(r0, g0, b0), Color::Rgb(r4, g4, b4)) = (t.cpu_ramp.0[0], t.cpu_ramp.0[4])
        else {
            panic!("expected RGB cpu_ramp stops");
        };
        assert!(rgb_to_hsl(r4, g4, b4).2 > rgb_to_hsl(r0, g0, b0).2);
        assert_ne!(t.cpu_ramp.0[0], t.cpu_ramp.0[2]);
        assert_eq!(
            t.temp_ramp.0[3],
            blend_rgb((0x82, 0xcf, 0xff), (0xee, 0x53, 0x96), 0.5)
        );
    }

    #[test]
    fn none_with_light_palette_deepens_glow_ramps_while_keeping_reset_bg() {
        let pal = sample_oxocarbon_palette((0xef, 0xf1, 0xf5), (0x4c, 0x4f, 0x69));
        let t = Theme::from_id_with_palette(ThemeId::None, Some(&pal), false);
        assert_eq!(t.bg, Color::Reset);
        let (Color::Rgb(r0, g0, b0), Color::Rgb(r4, g4, b4)) = (t.cpu_ramp.0[0], t.cpu_ramp.0[4])
        else {
            panic!("expected RGB cpu_ramp stops");
        };
        assert!(rgb_to_hsl(r4, g4, b4).2 < rgb_to_hsl(r0, g0, b0).2);
    }

    #[test]
    fn from_id_with_palette_keeps_ansi_strict_and_empty_palette_falls_back() {
        let pal = sample_oxocarbon_palette((0x00, 0x00, 0x00), (0xf2, 0xf4, 0xf8));
        let ansi = Theme::from_id_with_palette(ThemeId::Ansi, Some(&pal), false);
        assert_eq!(ansi.accent, Color::Cyan);
        assert_eq!(ansi.cpu, Color::Blue);
        assert_eq!(ansi.rule, Color::DarkGray);

        let empty = TerminalPalette::default();
        let fallback = Theme::from_id_with_palette(ThemeId::None, Some(&empty), false);
        assert_eq!(fallback.accent, Color::Cyan);
        assert_eq!(fallback.rule, Color::DarkGray);
        assert_eq!(fallback.bg, Color::Reset);

        let mono = Theme::from_id_with_palette(ThemeId::None, Some(&pal), true);
        assert!(mono.no_color);
        assert_eq!(mono.accent, Color::Reset);
    }
}

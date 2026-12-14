// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Command-line argument parsing for `tach`.

use std::path::PathBuf;

use clap::{Parser, ValueEnum};

use crate::ui::theme::ThemeId;

/// Initial tab selection passed via `--tab`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum TabArg {
    #[default]
    Overview,
    Cpu,
    Gpu,
    Io,
    Processes,
    Sensors,
}

impl TabArg {
    /// Zero-based tab index matching the top tab strip.
    pub const fn index(self) -> usize {
        match self {
            Self::Overview => 0,
            Self::Cpu => 1,
            Self::Gpu => 2,
            Self::Io => 3,
            Self::Processes => 4,
            Self::Sensors => 5,
        }
    }
}

/// Pure-Rust terminal system monitor with braille wave graphs and glow bars.
#[derive(Debug, Clone, Parser)]
#[command(name = "tach", version, about, long_about = None)]
pub struct Cli {
    /// Color theme preset (`catppuccin-mocha`, `tokyo-night`, `nord`, `gruvbox`, `rose-pine`, `everforest`, `ansi`).
    #[arg(long, value_enum)]
    pub theme: Option<ThemeId>,

    /// Sampling interval in milliseconds (clamped to 200..=10000).
    #[arg(short = 'i', long)]
    pub interval: Option<u64>,

    /// Initial tab to display.
    #[arg(short = 't', long, value_enum)]
    pub tab: Option<TabArg>,

    /// Emit a single warmed JSON telemetry snapshot and exit.
    #[arg(long, conflicts_with = "jsonl")]
    pub json: bool,

    /// Stream newline-delimited JSON snapshots continuously to stdout.
    #[arg(long)]
    pub jsonl: bool,

    /// Maximum number of snapshots to emit in `--jsonl` mode.
    #[arg(long, requires = "jsonl")]
    pub count: Option<u64>,

    /// Disable ANSI colors (also honored automatically when `NO_COLOR` is non-empty).
    #[arg(long)]
    pub no_color: bool,

    /// Render Net/Disk I/O waves stacked rather than mirrored dual-horizon.
    #[arg(long, conflicts_with = "mirrored")]
    pub stacked: bool,

    /// Render Net/Disk I/O waves as mirrored dual-horizon panels (default).
    #[arg(long)]
    pub mirrored: bool,

    /// Include `fuse.*` filesystems in disk usage telemetry.
    #[arg(long)]
    pub include_fuse: bool,

    /// Include loopback (`lo` / `lo0`) interfaces in network telemetry.
    #[arg(long)]
    pub include_loopback: bool,

    /// Path to an alternate TOML configuration file.
    #[arg(long)]
    pub config: Option<PathBuf>,
}

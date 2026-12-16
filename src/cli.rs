// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Command-line argument parsing for `tach`.

use std::io::Write;
use std::path::PathBuf;

use clap::{CommandFactory, Parser, ValueEnum};
use clap_complete::Shell;
use clap_complete_nushell::Nushell;

/// Supported shells for `--completions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CompletionShell {
    Bash,
    Elvish,
    Fish,
    #[value(alias = "powershell")]
    PowerShell,
    Zsh,
    Nushell,
}

/// Initial tab selection passed via `--tab`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum TabArg {
    #[default]
    Overview,
    Cpu,
    #[value(alias = "npu", alias = "gpu-npu")]
    Gpu,
    #[value(alias = "net", alias = "disk", alias = "net-disk", alias = "disk-net")]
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
    /// Color theme preset (`none` default, `catppuccin-mocha`, `tokyo-night`, `nord`, `gruvbox`, `rose-pine`, `everforest`, `ansi`), external theme name, or path to a `.toml` theme file.
    #[arg(long, value_name = "THEME")]
    pub theme: Option<String>,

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

    /// Generate shell completions for the specified shell and exit.
    #[arg(long, value_enum, value_name = "SHELL")]
    pub completions: Option<CompletionShell>,
}

/// Write shell completions for `shell` to `out`.
pub fn print_completions(shell: CompletionShell, out: &mut impl Write) {
    let mut cmd = Cli::command();
    match shell {
        CompletionShell::Bash => clap_complete::generate(Shell::Bash, &mut cmd, "tach", out),
        CompletionShell::Elvish => clap_complete::generate(Shell::Elvish, &mut cmd, "tach", out),
        CompletionShell::Fish => clap_complete::generate(Shell::Fish, &mut cmd, "tach", out),
        CompletionShell::PowerShell => {
            clap_complete::generate(Shell::PowerShell, &mut cmd, "tach", out)
        }
        CompletionShell::Zsh => clap_complete::generate(Shell::Zsh, &mut cmd, "tach", out),
        CompletionShell::Nushell => clap_complete::generate(Nushell, &mut cmd, "tach", out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completions_parse_and_generate_for_all_shells() {
        for shell in [
            "bash",
            "elvish",
            "fish",
            "power-shell",
            "powershell",
            "zsh",
            "nushell",
        ] {
            let cli = Cli::try_parse_from(["tach", "--completions", shell])
                .unwrap_or_else(|e| panic!("failed to parse --completions {shell}: {e}"));
            let parsed = cli.completions.expect("completions option should be Some");
            let mut buf = Vec::new();
            print_completions(parsed, &mut buf);
            let text = String::from_utf8(buf).expect("completions output should be valid UTF-8");
            assert!(
                text.contains("tach"),
                "completions for {shell} did not reference `tach`: {text}"
            );
        }
    }

    #[test]
    fn completions_flag_present_in_help() {
        let help = Cli::command().render_help().to_string();
        assert!(help.contains("--completions"));
    }

    #[test]
    fn tab_cli_accepts_net_disk_aliases() {
        for alias in ["io", "net", "disk", "net-disk", "disk-net"] {
            let cli = Cli::try_parse_from(["tach", "--tab", alias])
                .unwrap_or_else(|e| panic!("failed to parse --tab {alias}: {e}"));
            assert_eq!(cli.tab, Some(TabArg::Io));
        }
    }
}

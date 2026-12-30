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

    /// Enable eco mode: redraw only on each refresh interval (no smooth animations) to minimize CPU and remote terminal traffic.
    #[arg(long)]
    pub eco: bool,

    /// Disable eco mode (overrides `eco_mode = true` in config.toml).
    #[arg(long, conflicts_with = "eco")]
    pub no_eco: bool,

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

    /// Print a fully-commented default `config.toml` to stdout and exit.
    #[arg(
        long,
        help_heading = "Configuration",
        conflicts_with_all = [
            "write_config",
            "merge_config",
            "print_config",
            "check_config",
            "json",
            "jsonl",
            "completions",
        ]
    )]
    pub generate_config: bool,

    /// Write the default config to PATH (or `--config` / `$XDG_CONFIG_HOME/tach/config.toml`). Overwrites existing files.
    #[arg(
        long,
        value_name = "PATH",
        num_args = 0..=1,
        default_missing_value = "",
        help_heading = "Configuration",
        conflicts_with_all = [
            "generate_config",
            "merge_config",
            "print_config",
            "check_config",
            "json",
            "jsonl",
            "completions",
        ]
    )]
    pub write_config: Option<String>,

    /// Add any missing default options (as comments) into the existing config file, or create it if missing.
    #[arg(
        long,
        help_heading = "Configuration",
        conflicts_with_all = [
            "generate_config",
            "write_config",
            "print_config",
            "check_config",
            "json",
            "jsonl",
            "completions",
        ]
    )]
    pub merge_config: bool,

    /// Print resolved config, include chain, effective settings, and warnings without launching the TUI.
    #[arg(
        long,
        help_heading = "Configuration",
        conflicts_with_all = [
            "generate_config",
            "write_config",
            "merge_config",
            "check_config",
            "jsonl",
            "completions",
        ]
    )]
    pub print_config: bool,

    /// Validate active config and options (exits non-zero on any error or warning).
    #[arg(
        long,
        help_heading = "Configuration",
        conflicts_with_all = [
            "generate_config",
            "write_config",
            "merge_config",
            "print_config",
            "jsonl",
            "completions",
        ]
    )]
    pub check_config: bool,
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

    #[test]
    fn config_management_flags_parse_and_enforce_conflicts() {
        let gen_cfg = Cli::try_parse_from(["tach", "--generate-config"]).unwrap();
        assert!(gen_cfg.generate_config);

        let write_default = Cli::try_parse_from(["tach", "--write-config"]).unwrap();
        assert_eq!(write_default.write_config.as_deref(), Some(""));

        let write_path = Cli::try_parse_from(["tach", "--write-config", "/tmp/c.toml"]).unwrap();
        assert_eq!(write_path.write_config.as_deref(), Some("/tmp/c.toml"));

        let merge = Cli::try_parse_from(["tach", "--merge-config"]).unwrap();
        assert!(merge.merge_config);

        let print_json = Cli::try_parse_from(["tach", "--print-config", "--json"]).unwrap();
        assert!(print_json.print_config && print_json.json);

        let check_json = Cli::try_parse_from(["tach", "--check-config", "--json"]).unwrap();
        assert!(check_json.check_config && check_json.json);

        for bad in [
            vec!["tach", "--print-config", "--check-config"],
            vec!["tach", "--generate-config", "--merge-config"],
            vec!["tach", "--generate-config", "--json"],
            vec!["tach", "--write-config", "--print-config"],
            vec!["tach", "--merge-config", "--check-config"],
            vec!["tach", "--print-config", "--jsonl"],
            vec!["tach", "--check-config", "--completions", "bash"],
        ] {
            assert!(
                Cli::try_parse_from(&bad).is_err(),
                "expected conflict error for {bad:?}"
            );
        }
    }

    #[test]
    fn eco_flags_parse_and_enforce_conflict() {
        let default_cli = Cli::try_parse_from(["tach"]).unwrap();
        assert!(!default_cli.eco);
        assert!(!default_cli.no_eco);

        let eco_cli = Cli::try_parse_from(["tach", "--eco"]).unwrap();
        assert!(eco_cli.eco);
        assert!(!eco_cli.no_eco);

        let no_eco_cli = Cli::try_parse_from(["tach", "--no-eco"]).unwrap();
        assert!(!no_eco_cli.eco);
        assert!(no_eco_cli.no_eco);

        assert!(Cli::try_parse_from(["tach", "--eco", "--no-eco"]).is_err());
    }
}

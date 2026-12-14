// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! TOML configuration loading and CLI override merging.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::cli::{Cli, TabArg};
use crate::ui::theme::ThemeId;

/// Minimum allowed sampling interval in milliseconds.
pub const MIN_INTERVAL_MS: u64 = 200;
/// Maximum allowed sampling interval in milliseconds.
pub const MAX_INTERVAL_MS: u64 = 10_000;
/// Default sampling interval in milliseconds.
pub const DEFAULT_INTERVAL_MS: u64 = 1_000;

/// Raw TOML configuration schema (all fields optional).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct FileConfig {
    pub theme: Option<String>,
    pub interval_ms: Option<u64>,
    pub tab: Option<String>,
    pub mirrored: Option<bool>,
    pub no_color: Option<bool>,
    pub include_fuse: Option<bool>,
    pub include_loopback: Option<bool>,
    pub history_len: Option<usize>,
}

/// Resolved runtime settings after merging defaults, config file, env, and CLI flags.
#[derive(Debug, Clone)]
pub struct AppConfig {
    pub theme: ThemeId,
    pub interval_ms: u64,
    pub initial_tab: usize,
    pub mirrored: bool,
    pub no_color: bool,
    pub include_fuse: bool,
    pub include_loopback: bool,
    pub history_len: usize,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme: ThemeId::CatppuccinMocha,
            interval_ms: DEFAULT_INTERVAL_MS,
            initial_tab: 0,
            mirrored: true,
            no_color: false,
            include_fuse: false,
            include_loopback: false,
            history_len: 120,
        }
    }
}

/// Returns the default platform config path (`$XDG_CONFIG_HOME/tach/config.toml`).
pub fn default_config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("tach").join("config.toml"))
}

/// Loads an optional TOML config file; missing default files return `FileConfig::default()`.
pub fn load_file_config(explicit: Option<&Path>) -> Result<FileConfig> {
    let path = match explicit {
        Some(p) => p.to_path_buf(),
        None => match default_config_path() {
            Some(p) if p.exists() => p,
            _ => return Ok(FileConfig::default()),
        },
    };
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("failed to read config file {}", path.display()))?;
    toml::from_str::<FileConfig>(&text)
        .with_context(|| format!("failed to parse TOML config {}", path.display()))
}

/// Resolves runtime configuration from defaults, config file, `NO_COLOR`, and CLI flags.
pub fn resolve_config(cli: &Cli) -> Result<AppConfig> {
    let file = load_file_config(cli.config.as_deref())?;
    let env_no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
    Ok(merge_config(file, cli, env_no_color))
}

fn parse_tab_name(s: &str) -> Option<TabArg> {
    match s.trim().to_ascii_lowercase().as_str() {
        "overview" | "1" => Some(TabArg::Overview),
        "cpu" | "2" => Some(TabArg::Cpu),
        "gpu" | "npu" | "gpu/npu" | "gpu-npu" | "3" => Some(TabArg::Gpu),
        "io" | "disk" | "net" | "disk/net" | "4" => Some(TabArg::Io),
        "processes" | "procs" | "proc" | "5" => Some(TabArg::Processes),
        "sensors" | "temps" | "6" => Some(TabArg::Sensors),
        _ => None,
    }
}

pub fn merge_config(file: FileConfig, cli: &Cli, env_no_color: bool) -> AppConfig {
    let mut cfg = AppConfig::default();

    if let Some(theme) = file.theme.as_deref().and_then(ThemeId::parse_name) {
        cfg.theme = theme;
    }
    if let Some(ms) = file.interval_ms {
        cfg.interval_ms = ms.clamp(MIN_INTERVAL_MS, MAX_INTERVAL_MS);
    }
    if let Some(tab) = file.tab.as_deref().and_then(parse_tab_name) {
        cfg.initial_tab = tab.index();
    }
    if let Some(mirrored) = file.mirrored {
        cfg.mirrored = mirrored;
    }
    if let Some(nc) = file.no_color {
        cfg.no_color = nc;
    }
    if let Some(f) = file.include_fuse {
        cfg.include_fuse = f;
    }
    if let Some(l) = file.include_loopback {
        cfg.include_loopback = l;
    }
    if let Some(len) = file.history_len {
        cfg.history_len = len.clamp(30, 600);
    }

    if let Some(theme) = cli.theme {
        cfg.theme = theme;
    }
    if let Some(ms) = cli.interval {
        cfg.interval_ms = ms.clamp(MIN_INTERVAL_MS, MAX_INTERVAL_MS);
    }
    if let Some(tab) = cli.tab {
        cfg.initial_tab = tab.index();
    }
    if cli.stacked {
        cfg.mirrored = false;
    } else if cli.mirrored {
        cfg.mirrored = true;
    }
    if cli.no_color || env_no_color {
        cfg.no_color = true;
    }
    if cli.include_fuse {
        cfg.include_fuse = true;
    }
    if cli.include_loopback {
        cfg.include_loopback = true;
    }
    cfg
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn merge_config_clamps_interval_and_applies_cli_overrides() {
        let file = FileConfig {
            theme: Some("nord".to_string()),
            interval_ms: Some(50),
            tab: Some("sensors".to_string()),
            mirrored: Some(false),
            history_len: Some(10),
            ..Default::default()
        };
        let cli = Cli::parse_from(["tach", "--theme", "tokyo-night", "--interval", "50000"]);
        let cfg = merge_config(file, &cli, false);
        assert_eq!(cfg.theme, ThemeId::TokyoNight);
        assert_eq!(cfg.interval_ms, MAX_INTERVAL_MS);
        assert_eq!(cfg.initial_tab, 5);
        assert!(!cfg.mirrored);
        assert_eq!(cfg.history_len, 30);
    }

    #[test]
    fn merge_config_honors_no_color_env() {
        let cli = Cli::parse_from(["tach"]);
        let cfg = merge_config(FileConfig::default(), &cli, true);
        assert!(cfg.no_color);
    }
}

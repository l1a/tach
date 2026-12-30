// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! TOML configuration loading (with `include` / `include_optional` and external themes) and CLI override merging.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::cli::{Cli, TabArg};
use crate::ui::theme::{ColorOverrides, Theme, ThemeId};
use crate::ui::views::processes::SortColumn;

/// Minimum allowed sampling interval in milliseconds.
pub const MIN_INTERVAL_MS: u64 = 200;
/// Maximum allowed sampling interval in milliseconds.
pub const MAX_INTERVAL_MS: u64 = 10_000;
/// Default sampling interval in milliseconds.
pub const DEFAULT_INTERVAL_MS: u64 = 1_000;
/// Maximum size of a single config, include, or theme file (1 MiB).
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
/// Maximum nesting depth for `include` / `include_optional` chains (root counts as depth 0).
const MAX_INCLUDE_DEPTH: usize = 8;
/// Minimum allowed history sample buffer length.
pub const MIN_HISTORY_LEN: usize = 30;
/// Maximum allowed history sample buffer length.
pub const MAX_HISTORY_LEN: usize = 600;
/// Default history sample buffer length.
pub const DEFAULT_HISTORY_LEN: usize = 120;

const DEFAULT_CONFIG_HEADER: &str = r#"# tach configuration file
# All settings are optional and commented out by default.
# Uncomment and edit as needed. CLI flags override config file values.
# Default location: $XDG_CONFIG_HOME/tach/config.toml (~/.config/tach/config.toml)
# Do not write other option names followed by `=` in comments; --merge-config
# treats any commented `key =` line as that option already being present."#;

const TOP_LEVEL_KEY_BLOCKS: &[(&str, &str)] = &[
    (
        "include",
        r#"# Required TOML file path or array of paths merged before this file.
# Relative paths resolve against this file's directory. Missing files error.
# include = "base.toml""#,
    ),
    (
        "include_optional",
        r#"# Optional TOML file path or array of paths merged before this file.
# Missing files are skipped silently; invalid files still error.
# include_optional = "themes/noctalia.toml""#,
    ),
    (
        "theme",
        r#"# Built-in preset ("none" default, "catppuccin-mocha", "tokyo-night", "nord",
# "gruvbox", "rose-pine", "everforest", "ansi"), "custom", external theme name
# under $XDG_CONFIG_HOME/tach/themes/, or path to a .toml theme file.
# theme = "none""#,
    ),
    (
        "theme_file",
        r#"# Path to a standalone TOML theme file (flat color keys or [colors] table).
# Relative paths resolve against the declaring config file.
# theme_file = "themes/noctalia.toml""#,
    ),
    (
        "interval_ms",
        r#"# Sampling interval in milliseconds (clamped to 200..=10000).
# interval_ms = 1000"#,
    ),
    (
        "tab",
        r#"# Initial tab ("overview", "cpu", "gpu", "io", "processes", "sensors", or "1".."6").
# Accepts net/disk aliases ("net/disk", "net-disk", "disk/net", "disk-net", "net", "disk").
# tab = "overview""#,
    ),
    (
        "mirrored",
        r#"# Render Network and Disk I/O waves as mirrored dual-horizon panels.
# mirrored = true"#,
    ),
    (
        "no_color",
        r#"# Disable ANSI colors (also enabled when NO_COLOR is set and non-empty).
# no_color = false"#,
    ),
    (
        "include_fuse",
        r#"# Include fuse.* filesystems in disk usage telemetry.
# include_fuse = false"#,
    ),
    (
        "include_loopback",
        r#"# Include loopback (lo / lo0) interfaces in network telemetry.
# include_loopback = false"#,
    ),
    (
        "history_len",
        r#"# Number of rolling history samples retained for wave graphs (clamped to 30..=600).
# history_len = 120"#,
    ),
    (
        "process_sort",
        r#"# Default sort column on Processes ("pid", "user", "state", "cpu", "gpu",
# "memory", "disk_io", "uptime", or "name").
# process_sort = "cpu""#,
    ),
    (
        "process_sort_desc",
        r#"# Sort descending on Processes (omitted uses the chosen column's default direction).
# process_sort_desc = true"#,
    ),
    (
        "process_tree",
        r#"# Start Processes tab in tree view instead of flat table view.
# process_tree = false"#,
    ),
    (
        "irix_mode",
        r#"# Show process CPU% per-core (Irix mode, 0..N*100%) instead of total CPU (0..100%).
# irix_mode = false"#,
    ),
    (
        "eco_mode",
        r#"# Minimize CPU and remote terminal traffic by redrawing only on each refresh
# interval (disables smooth wave scrolling, bar transitions, and scale easing).
# eco_mode = false"#,
    ),
    (
        "overview_gpu",
        r#"# Featured GPU on Overview ("auto", adapter index, card ID, or name substring).
# overview_gpu = "auto""#,
    ),
    (
        "net_interface",
        r#"# Pin Network waves to one interface name (use "all" for aggregate traffic).
# net_interface = "all""#,
    ),
    (
        "disk_device",
        r#"# Pin Disk I/O waves to one device name (use "all" for aggregate throughput).
# disk_device = "all""#,
    ),
];

const DEFAULT_COLORS_BLOCK: &str = r##"# Optional semantic color overrides (alias: [custom_theme]).
# Values accept hex (#rrggbb / #rgb), ANSI names, "reset", or 256-color indices.
# [colors]
# name = "my-theme"
# base = "none"
# bg = "reset"
# surface = "#1e1e2e"
# fg = "#cdd6f4"
# fg_muted = "#a6adc8"
# fg_dim = "#6c7086"
# rule = "#45475a"
# accent = "#89dceb"
# cpu = "#89b4fa"
# cpu_sys = "#f38ba8"
# cpu_iowait = "#fab387"
# mem_active = "#a6e3a1"
# mem_cached = "#89dceb"
# mem_buffers = "#f9e2af"
# mem_slab = "#cba6f7"
# mem_zram = "#94e2d5"
# gpu = "#cba6f7"
# vram = "#f5c2e7"
# net_rx = "#a6e3a1"
# net_tx = "#89b4fa"
# disk_r = "#94e2d5"
# disk_w = "#fab387"
# good = "#a6e3a1"
# warn = "#f9e2af"
# crit = "#f38ba8"
# selection_bg = "#313244"
# selection_fg = "#cdd6f4""##;

/// All recognized top-level [`FileConfig`] keys (`include`/`include_optional` are stripped earlier).
const KNOWN_CONFIG_KEYS: &[&str] = &[
    "theme",
    "theme_file",
    "colors",
    "custom_theme",
    "interval_ms",
    "tab",
    "mirrored",
    "no_color",
    "include_fuse",
    "include_loopback",
    "history_len",
    "process_sort",
    "process_sort_desc",
    "process_tree",
    "irix_mode",
    "eco_mode",
    "overview_gpu",
    "net_interface",
    "disk_device",
];

/// All recognized `[colors]` / `[custom_theme]` keys (must stay 1:1 with [`ColorOverrides`]).
const KNOWN_COLOR_KEYS: &[&str] = &[
    "name",
    "base",
    "bg",
    "surface",
    "fg",
    "fg_muted",
    "fg_dim",
    "rule",
    "accent",
    "cpu",
    "cpu_sys",
    "cpu_iowait",
    "mem_active",
    "mem_cached",
    "mem_buffers",
    "mem_slab",
    "mem_zram",
    "gpu",
    "vram",
    "net_rx",
    "net_tx",
    "disk_r",
    "disk_w",
    "good",
    "warn",
    "crit",
    "selection_bg",
    "selection_fg",
];

/// Raw TOML configuration schema (all fields optional).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct FileConfig {
    pub theme: Option<String>,
    pub theme_file: Option<PathBuf>,
    #[serde(alias = "custom_theme")]
    pub colors: Option<ColorOverrides>,
    pub interval_ms: Option<u64>,
    pub tab: Option<String>,
    pub mirrored: Option<bool>,
    pub no_color: Option<bool>,
    pub include_fuse: Option<bool>,
    pub include_loopback: Option<bool>,
    pub history_len: Option<usize>,
    pub process_sort: Option<String>,
    pub process_sort_desc: Option<bool>,
    pub process_tree: Option<bool>,
    pub irix_mode: Option<bool>,
    pub eco_mode: Option<bool>,
    pub overview_gpu: Option<String>,
    pub net_interface: Option<String>,
    pub disk_device: Option<String>,
}

/// Inputs needed to hot-reload the active theme when config or theme files change on disk.
#[derive(Debug, Clone, Default)]
pub struct ThemeReloadSpec {
    pub explicit_config: Option<PathBuf>,
    pub cli_theme: Option<String>,
    pub env_no_color: bool,
    pub cli_no_color: bool,
    pub themes_dirs: Vec<PathBuf>,
    pub watch_targets: Vec<PathBuf>,
}

/// Resolved runtime settings after merging defaults, config file, env, and CLI flags.
#[derive(Debug, Clone)]
pub struct AppConfig {
    pub theme: ThemeId,
    pub resolved_theme: Theme,
    pub custom_theme: Option<Theme>,
    pub theme_reload: ThemeReloadSpec,
    pub interval_ms: u64,
    pub initial_tab: usize,
    pub mirrored: bool,
    pub no_color: bool,
    pub include_fuse: bool,
    pub include_loopback: bool,
    pub history_len: usize,
    pub process_sort: SortColumn,
    pub process_sort_desc: bool,
    pub process_tree: bool,
    pub irix_mode: bool,
    pub eco_mode: bool,
    pub overview_gpu: Option<String>,
    pub net_interface: Option<String>,
    pub disk_device: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme: ThemeId::None,
            resolved_theme: Theme::from_id(ThemeId::None, false),
            custom_theme: None,
            theme_reload: ThemeReloadSpec::default(),
            interval_ms: DEFAULT_INTERVAL_MS,
            initial_tab: 0,
            mirrored: true,
            no_color: false,
            include_fuse: false,
            include_loopback: false,
            history_len: DEFAULT_HISTORY_LEN,
            process_sort: SortColumn::Cpu,
            process_sort_desc: true,
            process_tree: false,
            irix_mode: false,
            eco_mode: false,
            overview_gpu: None,
            net_interface: None,
            disk_device: None,
        }
    }
}

/// Trace entry describing a visited config root or `include` / `include_optional` file.
#[derive(Debug, Clone, Serialize)]
pub struct ConfigIncludeEntry {
    pub path: PathBuf,
    pub kind: &'static str,
    pub depth: usize,
    pub loaded: bool,
}

/// Loaded file configuration paired with include trace and non-fatal validation warnings.
#[derive(Debug, Clone)]
pub struct LoadedConfig {
    pub source_path: Option<PathBuf>,
    pub source_exists: bool,
    pub include_chain: Vec<ConfigIncludeEntry>,
    pub file: FileConfig,
    pub warnings: Vec<String>,
}

/// Effective resolved settings exposed by `--print-config` and `--check-config`.
#[derive(Debug, Clone, Serialize)]
pub struct EffectiveConfig {
    pub theme: String,
    pub theme_preset: String,
    pub is_custom_theme: bool,
    pub theme_file: Option<PathBuf>,
    pub theme_search_dirs: Vec<PathBuf>,
    pub interval_ms: u64,
    pub tab: String,
    pub mirrored: bool,
    pub no_color: bool,
    pub include_fuse: bool,
    pub include_loopback: bool,
    pub history_len: usize,
    pub process_sort: String,
    pub process_sort_desc: bool,
    pub process_tree: bool,
    pub irix_mode: bool,
    pub eco_mode: bool,
    pub overview_gpu: Option<String>,
    pub net_interface: Option<String>,
    pub disk_device: Option<String>,
}

/// Complete configuration diagnostic report for `--print-config` and `--check-config`.
#[derive(Debug, Clone, Serialize)]
pub struct ConfigReport {
    pub source_path: Option<PathBuf>,
    pub source_exists: bool,
    pub include_chain: Vec<ConfigIncludeEntry>,
    pub effective: EffectiveConfig,
    pub warnings: Vec<String>,
}

/// Returns the fully-commented default `config.toml` template.
pub fn default_config_content() -> String {
    let mut out = String::from(DEFAULT_CONFIG_HEADER);
    for &(_, block) in TOP_LEVEL_KEY_BLOCKS {
        out.push_str("\n\n");
        out.push_str(block);
    }
    out.push_str("\n\n");
    out.push_str(DEFAULT_COLORS_BLOCK);
    out.push('\n');
    out
}

fn is_active_table_header(line: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.starts_with('[') {
        return false;
    }
    let before_comment = trimmed.split('#').next().unwrap_or(trimmed).trim_end();
    before_comment.ends_with(']')
}

fn strip_toml_key_prefix<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    if let Some(rest) = s.strip_prefix(key) {
        return Some(rest);
    }
    if let Some(after_q) = s.strip_prefix('"')
        && let Some(after_key) = after_q.strip_prefix(key)
        && let Some(rest) = after_key.strip_prefix('"')
    {
        return Some(rest);
    }
    if let Some(after_q) = s.strip_prefix('\'')
        && let Some(after_key) = after_q.strip_prefix(key)
        && let Some(rest) = after_key.strip_prefix('\'')
    {
        return Some(rest);
    }
    None
}

fn contains_top_level_key(content: &str, key: &str) -> bool {
    for line in content.lines() {
        if is_active_table_header(line) {
            break;
        }
        let trimmed = line.trim();
        let without_comment = trimmed
            .strip_prefix('#')
            .map(str::trim_start)
            .unwrap_or(trimmed);
        if let Some(rest) = strip_toml_key_prefix(without_comment, key)
            && rest.trim_start().starts_with('=')
        {
            return true;
        }
    }
    false
}

fn contains_colors_table(content: &str) -> bool {
    let mut in_table = false;
    for line in content.lines() {
        let trimmed = line.trim();
        let without_comment = trimmed
            .strip_prefix('#')
            .map(str::trim_start)
            .unwrap_or(trimmed);
        if let Some(after_open) = without_comment.strip_prefix('[') {
            let inner = after_open.split('#').next().unwrap_or(after_open);
            let header_key = inner.trim_start();
            for name in ["colors", "custom_theme"] {
                if let Some(rest) = strip_toml_key_prefix(header_key, name) {
                    let after = rest.trim_start();
                    if after.starts_with(']') || after.starts_with('.') {
                        return true;
                    }
                }
            }
        }
        if is_active_table_header(line) {
            in_table = true;
            continue;
        }
        if !in_table {
            for name in ["colors", "custom_theme"] {
                if let Some(rest) = strip_toml_key_prefix(without_comment, name) {
                    let after = rest.trim_start();
                    if after.starts_with('=') || after.starts_with('.') {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Inserts commented default blocks for any config options missing from `existing`.
///
/// Missing top-level keys are placed before the first active `[table]` header (so uncommented
/// keys always parse as top-level settings rather than inside `[colors]` / `[custom_theme]`).
/// Re-running on its own output is always idempotent.
pub fn merge_defaults(existing: &str) -> (String, Vec<&'static str>) {
    if existing.trim().is_empty() {
        let mut added: Vec<&'static str> = TOP_LEVEL_KEY_BLOCKS.iter().map(|&(k, _)| k).collect();
        added.push("colors");
        return (default_config_content(), added);
    }

    let missing_top: Vec<(&'static str, &'static str)> = TOP_LEVEL_KEY_BLOCKS
        .iter()
        .copied()
        .filter(|&(key, _)| !contains_top_level_key(existing, key))
        .collect();
    let missing_colors = !contains_colors_table(existing);

    let mut additions: Vec<&'static str> = missing_top.iter().map(|&(k, _)| k).collect();
    if missing_colors {
        additions.push("colors");
    }

    if additions.is_empty() {
        let mut normalized = existing.trim_end().to_string();
        if !normalized.is_empty() {
            normalized.push('\n');
        }
        return (normalized, additions);
    }

    let lines: Vec<&str> = existing.lines().collect();
    let first_table_idx = lines.iter().position(|line| is_active_table_header(line));

    let mut out = String::new();
    let push_blocks = |buf: &mut String, blocks: &[(&'static str, &'static str)]| {
        for &(_, block) in blocks {
            if !buf.is_empty() {
                buf.push_str("\n\n");
            }
            buf.push_str(block);
        }
    };

    if let Some(split) = first_table_idx {
        let before = lines[..split].join("\n");
        let after = lines[split..].join("\n");
        let before_trimmed = before.trim_end();
        if !before_trimmed.is_empty() {
            out.push_str(before_trimmed);
        }
        if !missing_top.is_empty() {
            push_blocks(&mut out, &missing_top);
        }
        let after_trimmed = after.trim_end();
        if !after_trimmed.is_empty() {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str(after_trimmed);
        }
    } else {
        let trimmed = existing.trim_end();
        if !trimmed.is_empty() {
            out.push_str(trimmed);
        }
        if !missing_top.is_empty() {
            push_blocks(&mut out, &missing_top);
        }
    }

    if missing_colors {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(DEFAULT_COLORS_BLOCK);
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    (out, additions)
}

fn resolve_target_config_path(
    target: Option<&Path>,
    explicit_config: Option<&Path>,
) -> Result<PathBuf> {
    if let Some(path) = target {
        return Ok(path.to_path_buf());
    }
    if let Some(path) = explicit_config {
        return Ok(path.to_path_buf());
    }
    default_config_path().ok_or_else(|| {
        anyhow::anyhow!("could not determine default config directory; pass an explicit PATH")
    })
}

/// Writes [`default_config_content`] to `target`, `explicit_config`, or the default config path.
pub fn write_default_config(
    target: Option<&Path>,
    explicit_config: Option<&Path>,
) -> Result<PathBuf> {
    let path = resolve_target_config_path(target, explicit_config)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    fs::write(&path, default_config_content())
        .with_context(|| format!("failed to write config {}", path.display()))?;
    Ok(path)
}

/// Merges missing commented default options into `explicit_config` or the default config file.
///
/// Returns `(path, created_new, additions)`.
pub fn merge_config_file(
    explicit_config: Option<&Path>,
) -> Result<(PathBuf, bool, Vec<&'static str>)> {
    let path = resolve_target_config_path(None, explicit_config)?;
    if !path.exists() {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create directory {}", parent.display()))?;
        }
        fs::write(&path, default_config_content())
            .with_context(|| format!("failed to write config {}", path.display()))?;
        let added = TOP_LEVEL_KEY_BLOCKS
            .iter()
            .map(|&(k, _)| k)
            .chain(std::iter::once("colors"))
            .collect();
        return Ok((path, true, added));
    }
    let existing = fs::read_to_string(&path)
        .with_context(|| format!("failed to read config {}", path.display()))?;
    let (updated, additions) = merge_defaults(&existing);
    if !additions.is_empty() {
        fs::write(&path, updated)
            .with_context(|| format!("failed to write config {}", path.display()))?;
    }
    Ok((path, false, additions))
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

fn closest_match<'a>(needle: &str, candidates: &[&'a str]) -> Option<&'a str> {
    let lower = needle.to_ascii_lowercase();
    let max_dist = (lower.len() / 2).clamp(1, 3);
    candidates
        .iter()
        .copied()
        .map(|cand| (cand, edit_distance(&lower, cand)))
        .filter(|&(_, dist)| dist <= max_dist)
        .min_by_key(|&(_, dist)| dist)
        .map(|(cand, _)| cand)
}

/// Returns non-fatal warnings for unrecognized top-level or `[colors]` / `[custom_theme]` keys.
pub fn unknown_key_warnings(table: &toml::Table) -> Vec<String> {
    let mut warnings = Vec::new();
    for (key, value) in table {
        if !KNOWN_CONFIG_KEYS.contains(&key.as_str()) {
            let msg = if let Some(suggestion) = closest_match(key, KNOWN_CONFIG_KEYS) {
                format!("warning: unknown config key \"{key}\" (did you mean '{suggestion}'?)")
            } else {
                format!(
                    "warning: unknown config key \"{key}\" (run `tach --generate-config` to see valid keys)"
                )
            };
            warnings.push(msg);
        } else if (key == "colors" || key == "custom_theme")
            && let Some(sub) = value.as_table()
        {
            for subkey in sub.keys() {
                if !KNOWN_COLOR_KEYS.contains(&subkey.as_str()) {
                    let msg = if let Some(suggestion) = closest_match(subkey, KNOWN_COLOR_KEYS) {
                        format!(
                            "warning: unknown [{key}] key \"{subkey}\" (did you mean '{suggestion}'?)"
                        )
                    } else {
                        format!(
                            "warning: unknown [{key}] key \"{subkey}\" (valid keys: {})",
                            KNOWN_COLOR_KEYS.join(", ")
                        )
                    };
                    warnings.push(msg);
                }
            }
        }
    }
    warnings
}

/// Returns the default platform config path (`$XDG_CONFIG_HOME/tach/config.toml`).
pub fn default_config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("tach").join("config.toml"))
}

/// Returns the default platform themes directory (`$XDG_CONFIG_HOME/tach/themes`).
pub fn default_themes_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("tach").join("themes"))
}

/// Loads an optional TOML config file (resolving `include` / `include_optional`) along with its
/// include trace and non-fatal unknown-key warnings.
pub fn load_file_config_with_diagnostics(explicit: Option<&Path>) -> Result<LoadedConfig> {
    let (path, exists) = match explicit {
        Some(p) => (p.to_path_buf(), true),
        None => match default_config_path() {
            Some(p) if p.exists() => (p, true),
            other => {
                return Ok(LoadedConfig {
                    source_path: other,
                    source_exists: false,
                    include_chain: Vec::new(),
                    file: FileConfig::default(),
                    warnings: Vec::new(),
                });
            }
        },
    };
    let mut visiting = HashSet::new();
    let mut trace = Vec::new();
    let table = load_toml_table(&path, 0, false, "root", &mut visiting, &mut trace)?
        .expect("required root config load always yields a table");
    let warnings = unknown_key_warnings(&table);
    ensure!(
        !(table.contains_key("colors") && table.contains_key("custom_theme")),
        "failed to parse TOML config {}: both [colors] and [custom_theme] are set ([custom_theme] is an alias for [colors]; keep only one)",
        path.display()
    );
    let file = table
        .try_into::<FileConfig>()
        .with_context(|| format!("failed to parse TOML config {}", path.display()))?;
    Ok(LoadedConfig {
        source_path: Some(path),
        source_exists: exists,
        include_chain: trace,
        file,
        warnings,
    })
}

/// Loads an optional TOML config file (resolving `include` / `include_optional`); missing default
/// files return `FileConfig::default()`.
pub fn load_file_config(explicit: Option<&Path>) -> Result<FileConfig> {
    load_file_config_with_diagnostics(explicit).map(|loaded| loaded.file)
}

/// Loads a standalone TOML theme file (either flat color keys or a `[colors]` / `[custom_theme]` table).
pub fn load_external_theme_file(path: &Path) -> Result<(ColorOverrides, Option<String>)> {
    let contents = read_config_bytes(path, false)?
        .expect("required external theme file always yields contents");
    let mut table: toml::Table = toml::from_str(&contents)
        .with_context(|| format!("failed to parse theme file {}", path.display()))?;
    let top_name = table
        .get("name")
        .and_then(toml::Value::as_str)
        .map(str::to_string);
    let top_base = table
        .get("base")
        .and_then(toml::Value::as_str)
        .map(str::to_string);
    let overrides = if let Some(sub) = table
        .remove("colors")
        .or_else(|| table.remove("custom_theme"))
    {
        let mut parsed: ColorOverrides = sub
            .try_into()
            .with_context(|| format!("failed to parse [colors] in {}", path.display()))?;
        if parsed.name.is_none() {
            parsed.name = top_name;
        }
        if parsed.base.is_none() {
            parsed.base = top_base;
        }
        parsed
    } else {
        table
            .try_into::<ColorOverrides>()
            .with_context(|| format!("failed to parse theme colors in {}", path.display()))?
    };
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_string);
    Ok((overrides, stem))
}

fn collect_themes_dirs(explicit_config: Option<&Path>) -> Vec<PathBuf> {
    let mut themes_dirs = Vec::new();
    if let Some(cfg_path) = explicit_config
        && let Some(parent) = cfg_path.parent()
        && !parent.as_os_str().is_empty()
    {
        themes_dirs.push(parent.join("themes"));
    }
    if let Some(default_dir) = default_themes_dir() {
        themes_dirs.push(default_dir);
    }
    themes_dirs
}

fn tab_name(index: usize) -> &'static str {
    match index {
        0 => "overview",
        1 => "cpu",
        2 => "gpu",
        3 => "io",
        4 => "processes",
        5 => "sensors",
        _ => "overview",
    }
}

fn collect_watch_targets(
    source_path: Option<&Path>,
    include_chain: &[ConfigIncludeEntry],
    theme_path: Option<&Path>,
) -> Vec<PathBuf> {
    let mut targets = Vec::new();
    let mut push_unique = |path: &Path| {
        let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        if !targets.iter().any(|existing: &PathBuf| existing == &abs) {
            targets.push(abs);
        }
    };
    if let Some(src) = source_path {
        push_unique(src);
    }
    for entry in include_chain {
        push_unique(&entry.path);
    }
    if let Some(tp) = theme_path {
        push_unique(tp);
    }
    targets
}

/// Resolves runtime configuration from defaults, config file, `NO_COLOR`, and CLI flags.
pub fn resolve_config(cli: &Cli) -> Result<AppConfig> {
    let loaded = load_file_config_with_diagnostics(cli.config.as_deref())?;
    let env_no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
    let themes_dirs = collect_themes_dirs(cli.config.as_deref());
    let (mut cfg, theme_path) = merge_config_inner(loaded.file, cli, env_no_color, &themes_dirs)?;
    let watch_targets = collect_watch_targets(
        loaded.source_path.as_deref(),
        &loaded.include_chain,
        theme_path.as_deref(),
    );
    cfg.theme_reload = ThemeReloadSpec {
        explicit_config: cli.config.clone(),
        cli_theme: cli.theme.clone(),
        env_no_color,
        cli_no_color: cli.no_color,
        themes_dirs,
        watch_targets,
    };
    Ok(cfg)
}

/// Re-reads config and theme files from disk for OS-driven live theme reloading.
pub fn reload_theme(spec: &ThemeReloadSpec) -> Result<(Theme, Option<Theme>, Vec<PathBuf>)> {
    let loaded = load_file_config_with_diagnostics(spec.explicit_config.as_deref())?;
    let no_color = loaded.file.no_color.unwrap_or(false) || spec.cli_no_color || spec.env_no_color;
    let (resolved, custom, theme_path) = resolve_theme_with_path(
        &loaded.file,
        spec.cli_theme.as_deref(),
        no_color,
        &spec.themes_dirs,
    )?;
    let watch_targets = collect_watch_targets(
        loaded.source_path.as_deref(),
        &loaded.include_chain,
        theme_path.as_deref(),
    );
    Ok((resolved, custom, watch_targets))
}

/// Builds a diagnostic [`ConfigReport`] for `--print-config` and `--check-config`.
pub fn build_config_report(cli: &Cli, env_no_color: bool) -> Result<ConfigReport> {
    let loaded = load_file_config_with_diagnostics(cli.config.as_deref())?;
    let mut warnings = loaded.warnings.clone();
    if let Some(raw_tab) = loaded.file.tab.as_deref()
        && parse_tab_name(raw_tab).is_none()
    {
        warnings.push(format!(
            "warning: unrecognized tab {raw_tab:?} (expected overview, cpu, gpu, io, processes, sensors, or 1..6)"
        ));
    }
    if let Some(ms) = loaded.file.interval_ms
        && !(MIN_INTERVAL_MS..=MAX_INTERVAL_MS).contains(&ms)
    {
        let clamped = ms.clamp(MIN_INTERVAL_MS, MAX_INTERVAL_MS);
        warnings.push(format!(
            "warning: interval_ms {ms} is outside {MIN_INTERVAL_MS}..={MAX_INTERVAL_MS} (clamped to {clamped})"
        ));
    }
    if let Some(ms) = cli.interval
        && !(MIN_INTERVAL_MS..=MAX_INTERVAL_MS).contains(&ms)
    {
        let clamped = ms.clamp(MIN_INTERVAL_MS, MAX_INTERVAL_MS);
        warnings.push(format!(
            "warning: --interval {ms} is outside {MIN_INTERVAL_MS}..={MAX_INTERVAL_MS} (clamped to {clamped})"
        ));
    }
    if let Some(len) = loaded.file.history_len
        && !(MIN_HISTORY_LEN..=MAX_HISTORY_LEN).contains(&len)
    {
        let clamped = len.clamp(MIN_HISTORY_LEN, MAX_HISTORY_LEN);
        warnings.push(format!(
            "warning: history_len {len} is outside {MIN_HISTORY_LEN}..={MAX_HISTORY_LEN} (clamped to {clamped})"
        ));
    }
    if let Some(raw_sort) = loaded.file.process_sort.as_deref()
        && SortColumn::parse_name(raw_sort).is_none()
    {
        warnings.push(format!(
            "warning: unrecognized process_sort {raw_sort:?} (expected pid, user, state, cpu, gpu, memory, disk_io, uptime, or name)"
        ));
    }
    let themes_dirs = collect_themes_dirs(cli.config.as_deref());
    let merged = merge_config(loaded.file.clone(), cli, env_no_color, &themes_dirs)?;
    let effective = EffectiveConfig {
        theme: merged.resolved_theme.display_name().to_string(),
        theme_preset: merged.theme.name().to_string(),
        is_custom_theme: merged.custom_theme.is_some(),
        theme_file: loaded.file.theme_file,
        theme_search_dirs: themes_dirs,
        interval_ms: merged.interval_ms,
        tab: tab_name(merged.initial_tab).to_string(),
        mirrored: merged.mirrored,
        no_color: merged.no_color,
        include_fuse: merged.include_fuse,
        include_loopback: merged.include_loopback,
        history_len: merged.history_len,
        process_sort: merged.process_sort.config_name().to_string(),
        process_sort_desc: merged.process_sort_desc,
        process_tree: merged.process_tree,
        irix_mode: merged.irix_mode,
        eco_mode: merged.eco_mode,
        overview_gpu: merged.overview_gpu,
        net_interface: merged.net_interface,
        disk_device: merged.disk_device,
    };
    Ok(ConfigReport {
        source_path: loaded.source_path,
        source_exists: loaded.source_exists,
        include_chain: loaded.include_chain,
        effective,
        warnings,
    })
}

/// Renders a human-readable multi-section diagnostic report for `--print-config`.
pub fn format_config_report_text(report: &ConfigReport) -> String {
    let mut out = String::new();
    match &report.source_path {
        Some(path) if report.source_exists => {
            let _ = writeln!(out, "Config file: {} (loaded)", path.display());
        }
        Some(path) => {
            let _ = writeln!(
                out,
                "Config file: {} (not found; using defaults)",
                path.display()
            );
        }
        None => {
            let _ = writeln!(out, "Config file: none (using defaults)");
        }
    }

    if !report.include_chain.is_empty() {
        out.push_str("\nInclude chain:\n");
        for entry in &report.include_chain {
            let indent = "  ".repeat(entry.depth);
            let status = if entry.loaded {
                "loaded"
            } else {
                "skipped (missing)"
            };
            let _ = writeln!(
                out,
                "  {indent}[{}] {} ({})",
                entry.kind,
                entry.path.display(),
                status
            );
        }
    }

    let eff = &report.effective;
    out.push_str("\nEffective settings:\n");
    let _ = writeln!(
        out,
        "  theme:            {} (preset: {}{})",
        eff.theme,
        eff.theme_preset,
        if eff.is_custom_theme { ", custom" } else { "" }
    );
    if let Some(ref tf) = eff.theme_file {
        let _ = writeln!(out, "  theme_file:       {}", tf.display());
    }
    if !eff.theme_search_dirs.is_empty() {
        out.push_str("  theme_dirs:\n");
        for dir in &eff.theme_search_dirs {
            let _ = writeln!(out, "    - {}", dir.display());
        }
    }
    let _ = writeln!(out, "  interval_ms:      {}", eff.interval_ms);
    let _ = writeln!(out, "  tab:              {}", eff.tab);
    let _ = writeln!(out, "  mirrored:         {}", eff.mirrored);
    let _ = writeln!(out, "  no_color:         {}", eff.no_color);
    let _ = writeln!(out, "  include_fuse:      {}", eff.include_fuse);
    let _ = writeln!(out, "  include_loopback:  {}", eff.include_loopback);
    let _ = writeln!(out, "  history_len:       {}", eff.history_len);
    let _ = writeln!(out, "  process_sort:      {}", eff.process_sort);
    let _ = writeln!(out, "  process_sort_desc: {}", eff.process_sort_desc);
    let _ = writeln!(out, "  process_tree:      {}", eff.process_tree);
    let _ = writeln!(out, "  irix_mode:         {}", eff.irix_mode);
    let _ = writeln!(out, "  eco_mode:          {}", eff.eco_mode);
    let _ = writeln!(
        out,
        "  overview_gpu:      {}",
        eff.overview_gpu.as_deref().unwrap_or("auto")
    );
    let _ = writeln!(
        out,
        "  net_interface:     {}",
        eff.net_interface.as_deref().unwrap_or("all")
    );
    let _ = writeln!(
        out,
        "  disk_device:       {}",
        eff.disk_device.as_deref().unwrap_or("all")
    );

    out.push_str("\nWarnings:\n");
    if report.warnings.is_empty() {
        out.push_str("  (none)\n");
    } else {
        for warning in &report.warnings {
            let _ = writeln!(out, "  {warning}");
        }
    }
    out
}

/// Serializes `report` as pretty-printed JSON for `--print-config --json` / `--check-config --json`.
pub fn format_config_report_json(report: &ConfigReport) -> Result<String> {
    serde_json::to_string_pretty(report).context("failed to serialize config report as JSON")
}

fn parse_tab_name(s: &str) -> Option<TabArg> {
    match s.trim().to_ascii_lowercase().as_str() {
        "overview" | "1" => Some(TabArg::Overview),
        "cpu" | "2" => Some(TabArg::Cpu),
        "gpu" | "npu" | "gpu/npu" | "gpu-npu" | "3" => Some(TabArg::Gpu),
        "io" | "disk" | "net" | "net/disk" | "net-disk" | "disk/net" | "disk-net" | "4" => {
            Some(TabArg::Io)
        }
        "processes" | "procs" | "proc" | "5" => Some(TabArg::Processes),
        "sensors" | "temps" | "6" => Some(TabArg::Sensors),
        _ => None,
    }
}

fn looks_like_path(s: &str) -> bool {
    s.contains('/')
        || s.contains('\\')
        || s.starts_with('~')
        || s.starts_with('.')
        || (s.ends_with(".toml") && Path::new(s).exists())
}

fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from(raw));
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\"))
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

fn resolve_path_with_tilde(base: &Path, raw: &str) -> PathBuf {
    let expanded = expand_tilde(raw);
    if expanded.is_absolute() || base.as_os_str().is_empty() {
        expanded
    } else {
        base.join(expanded)
    }
}

fn find_named_theme_file(name: &str, themes_dirs: &[PathBuf]) -> Option<PathBuf> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
    {
        return None;
    }
    let filename = if trimmed.ends_with(".toml") {
        trimmed.to_string()
    } else {
        format!("{trimmed}.toml")
    };
    for dir in themes_dirs {
        let candidate = dir.join(&filename);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn parse_base_theme(raw: &str) -> Result<ThemeId> {
    ThemeId::parse_name(raw).ok_or_else(|| {
        anyhow::anyhow!(
            "unknown base theme {raw:?} (expected one of: {})",
            ThemeId::ALL
                .iter()
                .map(|t| t.name())
                .collect::<Vec<_>>()
                .join(", ")
        )
    })
}

fn unknown_theme_err(raw: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "unknown theme {raw:?} (expected a preset [{}], a .toml path, or a file under tach/themes/)",
        ThemeId::ALL
            .iter()
            .map(|t| t.name())
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn resolve_theme_with_path(
    file: &FileConfig,
    cli_theme: Option<&str>,
    no_color: bool,
    themes_dirs: &[PathBuf],
) -> Result<(Theme, Option<Theme>, Option<PathBuf>)> {
    if let Some(cli_raw) = cli_theme {
        if let Some(id) = ThemeId::parse_name(cli_raw) {
            return Ok((Theme::from_id(id, no_color), None, None));
        }
        let path = if looks_like_path(cli_raw) {
            resolve_path_with_tilde(Path::new(""), cli_raw)
        } else if let Some(found) = find_named_theme_file(cli_raw, themes_dirs) {
            found
        } else {
            return Err(unknown_theme_err(cli_raw));
        };
        let (overrides, stem) = load_external_theme_file(&path)?;
        let base_id = match overrides.base.as_deref() {
            Some(b) => parse_base_theme(b)?,
            None => ThemeId::None,
        };
        let theme = Theme::with_overrides(
            Theme::from_id(base_id, false),
            &overrides,
            stem.as_deref(),
            no_color,
        )?;
        return Ok((theme.clone(), Some(theme), Some(path)));
    }

    if let Some(ref tf) = file.theme_file {
        let path = expand_tilde(&tf.to_string_lossy());
        let (mut merged, stem) = load_external_theme_file(&path)?;
        if let Some(ref inline) = file.colors {
            merged.overlay_with(inline);
        }
        let base_id = if let Some(b) = merged.base.as_deref() {
            parse_base_theme(b)?
        } else if let Some(id) = file.theme.as_deref().and_then(ThemeId::parse_name) {
            id
        } else {
            ThemeId::None
        };
        let theme = Theme::with_overrides(
            Theme::from_id(base_id, false),
            &merged,
            stem.as_deref(),
            no_color,
        )?;
        return Ok((theme.clone(), Some(theme), Some(path)));
    }

    if let Some(file_raw) = file.theme.as_deref() {
        if let Some(id) = ThemeId::parse_name(file_raw) {
            if let Some(ref colors) = file.colors {
                let base_id = match colors.base.as_deref() {
                    Some(b) => parse_base_theme(b)?,
                    None => id,
                };
                let theme =
                    Theme::with_overrides(Theme::from_id(base_id, false), colors, None, no_color)?;
                let custom =
                    (colors.has_color_overrides() || colors.name.is_some()).then(|| theme.clone());
                return Ok((theme, custom, None));
            }
            return Ok((Theme::from_id(id, no_color), None, None));
        }
        if file_raw.trim().eq_ignore_ascii_case("custom") {
            let colors = file.colors.clone().unwrap_or_default();
            let base_id = match colors.base.as_deref() {
                Some(b) => parse_base_theme(b)?,
                None => ThemeId::None,
            };
            let theme =
                Theme::with_overrides(Theme::from_id(base_id, false), &colors, None, no_color)?;
            return Ok((theme.clone(), Some(theme), None));
        }
        let path = if looks_like_path(file_raw) {
            resolve_path_with_tilde(Path::new(""), file_raw)
        } else if let Some(found) = find_named_theme_file(file_raw, themes_dirs) {
            found
        } else {
            return Err(unknown_theme_err(file_raw));
        };
        let (mut merged, stem) = load_external_theme_file(&path)?;
        if let Some(ref inline) = file.colors {
            merged.overlay_with(inline);
        }
        let base_id = match merged.base.as_deref() {
            Some(b) => parse_base_theme(b)?,
            None => ThemeId::None,
        };
        let theme = Theme::with_overrides(
            Theme::from_id(base_id, false),
            &merged,
            stem.as_deref(),
            no_color,
        )?;
        return Ok((theme.clone(), Some(theme), Some(path)));
    }

    if let Some(ref colors) = file.colors {
        let base_id = match colors.base.as_deref() {
            Some(b) => parse_base_theme(b)?,
            None => ThemeId::None,
        };
        let theme = Theme::with_overrides(Theme::from_id(base_id, false), colors, None, no_color)?;
        let custom = (colors.has_color_overrides() || colors.name.is_some()).then(|| theme.clone());
        return Ok((theme, custom, None));
    }

    Ok((Theme::from_id(ThemeId::None, no_color), None, None))
}

fn normalize_pin_setting(raw: Option<String>, reset_word: &str) -> Option<String> {
    raw.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(reset_word) {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

/// Merges defaults, parsed file config, `NO_COLOR`, and CLI flags into an [`AppConfig`].
pub fn merge_config(
    file: FileConfig,
    cli: &Cli,
    env_no_color: bool,
    themes_dirs: &[PathBuf],
) -> Result<AppConfig> {
    merge_config_inner(file, cli, env_no_color, themes_dirs).map(|(cfg, _)| cfg)
}

fn merge_config_inner(
    file: FileConfig,
    cli: &Cli,
    env_no_color: bool,
    themes_dirs: &[PathBuf],
) -> Result<(AppConfig, Option<PathBuf>)> {
    let mut cfg = AppConfig::default();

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
        cfg.history_len = len.clamp(MIN_HISTORY_LEN, MAX_HISTORY_LEN);
    }
    cfg.process_sort = file
        .process_sort
        .as_deref()
        .and_then(SortColumn::parse_name)
        .unwrap_or(SortColumn::Cpu);
    cfg.process_sort_desc = file
        .process_sort_desc
        .unwrap_or_else(|| cfg.process_sort.default_descending());
    if let Some(tree) = file.process_tree {
        cfg.process_tree = tree;
    }
    if let Some(irix) = file.irix_mode {
        cfg.irix_mode = irix;
    }
    if let Some(eco) = file.eco_mode {
        cfg.eco_mode = eco;
    }
    cfg.overview_gpu = normalize_pin_setting(file.overview_gpu.clone(), "auto");
    cfg.net_interface = normalize_pin_setting(file.net_interface.clone(), "all");
    cfg.disk_device = normalize_pin_setting(file.disk_device.clone(), "all");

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
    if cli.eco {
        cfg.eco_mode = true;
    } else if cli.no_eco {
        cfg.eco_mode = false;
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

    let (resolved_theme, custom_theme, theme_path) =
        resolve_theme_with_path(&file, cli.theme.as_deref(), cfg.no_color, themes_dirs)?;
    cfg.theme = resolved_theme.id;
    cfg.resolved_theme = resolved_theme;
    cfg.custom_theme = custom_theme;
    Ok((cfg, theme_path))
}

fn load_toml_table(
    path: &Path,
    depth: usize,
    optional: bool,
    kind: &'static str,
    visiting: &mut HashSet<PathBuf>,
    trace: &mut Vec<ConfigIncludeEntry>,
) -> Result<Option<toml::Table>> {
    ensure!(
        depth <= MAX_INCLUDE_DEPTH,
        "config include nesting exceeds maximum depth ({MAX_INCLUDE_DEPTH}) at {}",
        path.display()
    );

    let identity = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    ensure!(
        visiting.insert(identity.clone()),
        "config include cycle detected at {}",
        path.display()
    );

    let Some(contents) = read_config_bytes(path, optional)? else {
        visiting.remove(&identity);
        trace.push(ConfigIncludeEntry {
            path: path.to_path_buf(),
            kind,
            depth,
            loaded: false,
        });
        return Ok(None);
    };
    trace.push(ConfigIncludeEntry {
        path: path.to_path_buf(),
        kind,
        depth,
        loaded: true,
    });
    let mut table: toml::Table = toml::from_str(&contents)
        .with_context(|| format!("failed to parse TOML config {}", path.display()))?;

    let include_paths = take_include_paths(&mut table, "include", path)?;
    let optional_paths = take_include_paths(&mut table, "include_optional", path)?;
    let mut merged = toml::Table::new();
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    for inc in include_paths {
        let resolved = resolve_path_with_tilde(parent, &inc);
        let included = load_toml_table(&resolved, depth + 1, false, "include", visiting, trace)?
            .expect("required include always yields a table");
        deep_merge_table(&mut merged, included);
    }
    for inc in optional_paths {
        let resolved = resolve_path_with_tilde(parent, &inc);
        if let Some(included) = load_toml_table(
            &resolved,
            depth + 1,
            true,
            "include_optional",
            visiting,
            trace,
        )? {
            deep_merge_table(&mut merged, included);
        }
    }
    if !parent.as_os_str().is_empty()
        && let Some(toml::Value::String(raw_tf)) = table.get_mut("theme_file")
    {
        let trimmed = raw_tf.trim();
        if !trimmed.is_empty() {
            let resolved = resolve_path_with_tilde(parent, trimmed);
            *raw_tf = resolved.to_string_lossy().into_owned();
        }
    }
    deep_merge_table(&mut merged, table);

    visiting.remove(&identity);
    Ok(Some(merged))
}

fn read_config_bytes(path: &Path, optional: bool) -> Result<Option<String>> {
    let path_meta = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(err) if optional && err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err).with_context(|| format!("failed to read config {}", path.display()));
        }
    };
    ensure!(
        path_meta.is_file(),
        "config path {} is not a regular file",
        path.display()
    );
    ensure!(
        path_meta.len() <= MAX_CONFIG_BYTES,
        "config file {} exceeds maximum size ({MAX_CONFIG_BYTES} bytes)",
        path.display()
    );
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(err) if optional && err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err).with_context(|| format!("failed to read config {}", path.display()));
        }
    };
    let meta = file
        .metadata()
        .with_context(|| format!("failed to read config {}", path.display()))?;
    ensure!(
        meta.is_file(),
        "config path {} is not a regular file",
        path.display()
    );
    ensure!(
        meta.len() <= MAX_CONFIG_BYTES,
        "config file {} exceeds maximum size ({MAX_CONFIG_BYTES} bytes)",
        path.display()
    );
    let mut contents = String::with_capacity(meta.len() as usize);
    file.take(MAX_CONFIG_BYTES)
        .read_to_string(&mut contents)
        .with_context(|| format!("failed to read config {}", path.display()))?;
    Ok(Some(contents))
}

fn take_include_paths(table: &mut toml::Table, key: &str, source: &Path) -> Result<Vec<String>> {
    let Some(value) = table.remove(key) else {
        return Ok(Vec::new());
    };
    match value {
        toml::Value::String(s) => {
            ensure!(
                !s.trim().is_empty(),
                "config {key} entry in {} must not be empty",
                source.display()
            );
            Ok(vec![s])
        }
        toml::Value::Array(items) => {
            let mut paths = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    toml::Value::String(s) => {
                        ensure!(
                            !s.trim().is_empty(),
                            "config {key} entry in {} must not be empty",
                            source.display()
                        );
                        paths.push(s);
                    }
                    other => bail!(
                        "config {key} in {} must be a string or array of strings, got {}",
                        source.display(),
                        other.type_str()
                    ),
                }
            }
            Ok(paths)
        }
        other => bail!(
            "config {key} in {} must be a string or array of strings, got {}",
            source.display(),
            other.type_str()
        ),
    }
}

fn deep_merge_table(base: &mut toml::Table, overlay: toml::Table) {
    for (key, overlay_value) in overlay {
        match (base.get_mut(&key), overlay_value) {
            (Some(toml::Value::Table(base_table)), toml::Value::Table(overlay_table)) => {
                deep_merge_table(base_table, overlay_table);
            }
            (_, overlay_value) => {
                base.insert(key, overlay_value);
            }
        }
    }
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
        let cfg = merge_config(file, &cli, false, &[]).unwrap();
        assert_eq!(cfg.theme, ThemeId::TokyoNight);
        assert_eq!(cfg.resolved_theme.display_name(), "tokyo-night");
        assert!(cfg.custom_theme.is_none());
        assert_eq!(cfg.interval_ms, MAX_INTERVAL_MS);
        assert_eq!(cfg.initial_tab, 5);
        assert!(!cfg.mirrored);
        assert_eq!(cfg.history_len, 30);
    }

    #[test]
    fn merge_config_honors_no_color_env() {
        let cli = Cli::parse_from(["tach"]);
        let cfg = merge_config(FileConfig::default(), &cli, true, &[]).unwrap();
        assert!(cfg.no_color);
        assert!(cfg.resolved_theme.no_color);
    }

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tach-config-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn config_includes_merge_order_optional_skip_and_errors() {
        let dir = temp_test_dir("includes");
        fs::write(
            dir.join("req.toml"),
            "interval_ms = 500\n[colors]\naccent = \"#112233\"\ncpu = \"#445566\"\n",
        )
        .unwrap();
        fs::write(
            dir.join("opt.toml"),
            "interval_ms = 750\n[colors]\naccent = \"#aabbcc\"\n",
        )
        .unwrap();
        let main = dir.join("config.toml");
        fs::write(
            &main,
            "include = \"req.toml\"\ninclude_optional = [\"missing.toml\", \"opt.toml\"]\ntheme = \"none\"\n",
        )
        .unwrap();

        let file = load_file_config(Some(&main)).unwrap();
        assert_eq!(file.interval_ms, Some(750));
        let cli = Cli::parse_from(["tach"]);
        let cfg = merge_config(file, &cli, false, &[]).unwrap();
        assert_eq!(cfg.theme, ThemeId::None);
        assert_eq!(
            cfg.resolved_theme.accent,
            ratatui::style::Color::Rgb(0xaa, 0xbb, 0xcc)
        );
        assert_eq!(
            cfg.resolved_theme.cpu,
            ratatui::style::Color::Rgb(0x44, 0x55, 0x66)
        );
        assert!(cfg.custom_theme.is_some());

        // Missing optional include falls back cleanly to theme = "none".
        let fallback = dir.join("fallback.toml");
        fs::write(
            &fallback,
            "include_optional = \"absent.toml\"\ntheme = \"none\"\n",
        )
        .unwrap();
        let fb_cfg =
            merge_config(load_file_config(Some(&fallback)).unwrap(), &cli, false, &[]).unwrap();
        assert_eq!(fb_cfg.theme, ThemeId::None);
        assert_eq!(fb_cfg.resolved_theme.bg, ratatui::style::Color::Reset);
        assert!(fb_cfg.custom_theme.is_none());

        // Required missing include fails loudly.
        let bad_req = dir.join("bad_req.toml");
        fs::write(&bad_req, "include = \"nope.toml\"\n").unwrap();
        assert!(load_file_config(Some(&bad_req)).is_err());

        // Invalid optional include fails loudly.
        fs::write(dir.join("broken.toml"), "interval_ms = [not valid\n").unwrap();
        let bad_opt = dir.join("bad_opt.toml");
        fs::write(&bad_opt, "include_optional = \"broken.toml\"\n").unwrap();
        assert!(load_file_config(Some(&bad_opt)).is_err());

        // Directory include fails loudly.
        fs::create_dir_all(dir.join("subdir")).unwrap();
        let dir_inc = dir.join("dir_inc.toml");
        fs::write(&dir_inc, "include_optional = \"subdir\"\n").unwrap();
        assert!(load_file_config(Some(&dir_inc)).is_err());

        // Include cycle fails loudly.
        fs::write(dir.join("a.toml"), "include = \"b.toml\"\n").unwrap();
        fs::write(dir.join("b.toml"), "include = \"a.toml\"\n").unwrap();
        assert!(load_file_config(Some(&dir.join("a.toml"))).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn external_themes_support_flat_and_table_formats_and_cli_precedence() {
        let dir = temp_test_dir("ext-themes");
        let themes_dir = dir.join("themes");
        fs::create_dir_all(&themes_dir).unwrap();

        let flat = themes_dir.join("noctalia.toml");
        fs::write(
            &flat,
            "base = \"nord\"\nbg = \"reset\"\naccent = \"#88c0d0\"\n",
        )
        .unwrap();
        let tabled = themes_dir.join("wrapped.toml");
        fs::write(
            &tabled,
            "name = \"wrapped-dark\"\n[colors]\nbase = \"tokyo-night\"\ngpu = \"#bb9af7\"\n",
        )
        .unwrap();

        // Named theme lookup.
        let cli_named = Cli::parse_from(["tach", "--theme", "noctalia"]);
        let cfg = merge_config(
            FileConfig::default(),
            &cli_named,
            false,
            std::slice::from_ref(&themes_dir),
        )
        .unwrap();
        assert_eq!(cfg.theme, ThemeId::Nord);
        assert_eq!(cfg.resolved_theme.display_name(), "noctalia");
        assert_eq!(cfg.resolved_theme.bg, ratatui::style::Color::Reset);
        assert!(cfg.custom_theme.is_some());

        // Direct path lookup on [colors] wrapper format.
        let cli_path = Cli::parse_from(["tach", "--theme", tabled.to_str().unwrap()]);
        let cfg_t = merge_config(FileConfig::default(), &cli_path, false, &[]).unwrap();
        assert_eq!(cfg_t.theme, ThemeId::TokyoNight);
        assert_eq!(cfg_t.resolved_theme.display_name(), "wrapped-dark");
        assert_eq!(
            cfg_t.resolved_theme.gpu,
            ratatui::style::Color::Rgb(0xbb, 0x9a, 0xf7)
        );

        // theme_file + inline [colors] overlay.
        let main = dir.join("config.toml");
        fs::write(
            &main,
            "theme_file = \"themes/noctalia.toml\"\n[colors]\naccent = \"#ff00aa\"\n",
        )
        .unwrap();
        let cfg_tf = merge_config(
            load_file_config(Some(&main)).unwrap(),
            &Cli::parse_from(["tach"]),
            false,
            &[],
        )
        .unwrap();
        assert_eq!(cfg_tf.resolved_theme.display_name(), "noctalia");
        assert_eq!(
            cfg_tf.resolved_theme.accent,
            ratatui::style::Color::Rgb(0xff, 0x00, 0xaa)
        );

        // CLI built-in preset clears config [colors] and theme_file.
        let cfg_cli = merge_config(
            load_file_config(Some(&main)).unwrap(),
            &Cli::parse_from(["tach", "--theme", "nord"]),
            false,
            std::slice::from_ref(&themes_dir),
        )
        .unwrap();
        assert_eq!(cfg_cli.theme, ThemeId::Nord);
        assert_eq!(cfg_cli.resolved_theme.display_name(), "nord");
        assert!(cfg_cli.custom_theme.is_none());

        // Path traversal rejected in named lookup.
        assert!(find_named_theme_file("../noctalia", &[themes_dir]).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_theme_is_none_and_tab_aliases_accept_net_and_disk() {
        let cfg = merge_config(
            FileConfig::default(),
            &Cli::parse_from(["tach"]),
            false,
            &[],
        )
        .expect("default config should resolve");
        assert_eq!(cfg.theme, ThemeId::None);
        assert_eq!(cfg.resolved_theme.display_name(), "none");
        assert_eq!(cfg.resolved_theme.bg, ratatui::style::Color::Reset);
        assert!(cfg.custom_theme.is_none());

        for name in [
            "io", "net", "disk", "net/disk", "net-disk", "disk/net", "disk-net", "4",
        ] {
            assert_eq!(parse_tab_name(name), Some(TabArg::Io), "tab alias {name}");
        }
    }

    #[test]
    fn default_config_template_parses_and_merge_is_idempotent() {
        let default_text = default_config_content();
        let parsed: FileConfig =
            toml::from_str(&default_text).expect("default config template must be valid TOML");
        assert!(parsed.theme.is_none());
        let (merged, added) = merge_defaults(&default_text);
        assert!(
            added.is_empty(),
            "merge_defaults on default template should add nothing, got {added:?}"
        );
        assert_eq!(merged, default_text);
    }

    #[test]
    fn merge_defaults_places_top_level_keys_before_active_table_and_honors_custom_theme() {
        let existing = "theme = \"nord\"\n\n[colors]\naccent = \"#88c0d0\"\n";
        let (merged, added) = merge_defaults(existing);
        assert!(added.contains(&"interval_ms"));
        assert!(!added.contains(&"theme"));
        assert!(!added.contains(&"colors"));

        let interval_pos = merged
            .find("# interval_ms = 1000")
            .expect("interval_ms block inserted");
        let colors_pos = merged
            .find("\n[colors]")
            .expect("active [colors] header preserved");
        assert!(
            interval_pos < colors_pos,
            "missing top-level keys must be placed above active [colors]:\n{merged}"
        );

        let uncommented = merged.replace("# interval_ms = 1000", "interval_ms = 1000");
        let parsed: FileConfig =
            toml::from_str(&uncommented).expect("uncommented merged config must parse cleanly");
        assert_eq!(parsed.interval_ms, Some(1000));
        assert_eq!(
            parsed.colors.as_ref().and_then(|c| c.accent.as_deref()),
            Some("#88c0d0")
        );

        let (_merged_again, added_again) = merge_defaults(&merged);
        assert!(added_again.is_empty(), "merge must be idempotent");

        let with_alias = "theme = \"custom\"\n\n[custom_theme]\naccent = \"#112233\"\n";
        let (_alias_merged, alias_added) = merge_defaults(with_alias);
        assert!(!alias_added.contains(&"colors"));
    }

    #[test]
    fn merge_defaults_handles_commented_headers_quoted_keys_and_alternate_color_tables() {
        // README-style snippet with commented `# [colors]` block and no active table header.
        let readme_snippet = "include_optional = \"~/.config/tach/themes/noctalia.toml\"\ntheme = \"none\"\n\n# [colors]\n# accent = \"#89b4fa\"\n# bg = \"reset\"\n";
        let (merged1, added1) = merge_defaults(readme_snippet);
        assert!(!added1.is_empty());
        assert!(!added1.contains(&"colors"));
        assert!(!added1.contains(&"theme"));
        assert!(!added1.contains(&"include_optional"));
        let (merged2, added2) = merge_defaults(&merged1);
        assert!(
            added2.is_empty(),
            "second merge on commented # [colors] must be idempotent, got {added2:?}"
        );
        assert_eq!(merged2, merged1);

        // Removing a single commented block from default_config_content() and merging twice.
        let default_text = default_config_content();
        let trimmed = default_text.replace("# mirrored = true\n", "");
        let (restored1, added_r1) = merge_defaults(&trimmed);
        assert_eq!(added_r1, vec!["mirrored"]);
        let (restored2, added_r2) = merge_defaults(&restored1);
        assert!(added_r2.is_empty(), "second merge must be idempotent");
        assert_eq!(restored2, restored1);

        // Active table header with inline comment.
        let inline_hdr = "theme = \"nord\"\n\n[colors] # custom overrides\naccent = \"#88c0d0\"\n";
        let (hdr1, hdr_added1) = merge_defaults(inline_hdr);
        let interval_pos = hdr1
            .find("# interval_ms = 1000")
            .expect("interval_ms block inserted");
        let colors_pos = hdr1
            .find("\n[colors] # custom overrides")
            .expect("active [colors] header preserved");
        assert!(
            interval_pos < colors_pos,
            "missing top-level keys must precede [colors] # comment:\n{hdr1}"
        );
        let parsed: FileConfig =
            toml::from_str(&hdr1.replace("# interval_ms = 1000", "interval_ms = 1000"))
                .expect("uncommented merged config must parse cleanly");
        assert_eq!(parsed.interval_ms, Some(1000));
        assert!(hdr_added1.contains(&"interval_ms"));
        let (_hdr2, hdr_added2) = merge_defaults(&hdr1);
        assert!(hdr_added2.is_empty(), "second merge must be idempotent");

        // Quoted top-level keys are detected.
        let quoted = "\"interval_ms\" = 500\n'tab' = \"cpu\"\n";
        let (_q_merged, q_added) = merge_defaults(quoted);
        assert!(!q_added.contains(&"interval_ms"), "quoted interval_ms");
        assert!(!q_added.contains(&"tab"), "single-quoted tab");

        // Inline, dotted, and quoted color tables suppress appending `[colors]`.
        for snippet in [
            "colors = { accent = \"#89b4fa\" }\n",
            "custom_theme = { bg = \"reset\" }\n",
            "colors.accent = \"#89b4fa\"\n",
            "\"colors\".accent = \"#89b4fa\"\n",
            "[\"colors\"]\naccent = \"#89b4fa\"\n",
        ] {
            let (_m, a) = merge_defaults(snippet);
            assert!(
                !a.contains(&"colors"),
                "expected colors table detected in {snippet:?}, got {a:?}"
            );
        }

        // Unrelated table with `colors` prefix does not suppress `[colors]`.
        let (_extra_m, extra_a) = merge_defaults("[colors_extra]\nfoo = 1\n");
        assert!(extra_a.contains(&"colors"));
    }

    #[test]
    fn unknown_key_warnings_and_config_report_catch_typos_and_range_issues() {
        let tbl: toml::Table = toml::from_str(
            "intervl_ms = 500\nunknown_flag = true\n[colors]\nacent = \"#ffffff\"\n",
        )
        .unwrap();
        let warnings = unknown_key_warnings(&tbl);
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("intervl_ms") && w.contains("interval_ms")),
            "expected typo suggestion for intervl_ms: {warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.contains("unknown_flag")),
            "expected warning for unknown_flag: {warnings:?}"
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("acent") && w.contains("accent")),
            "expected typo suggestion for acent: {warnings:?}"
        );

        let dir = temp_test_dir("report");
        let both_path = dir.join("both.toml");
        fs::write(
            &both_path,
            "[colors]\naccent = \"#111111\"\n[custom_theme]\ngpu = \"#222222\"\n",
        )
        .unwrap();
        let both_err = load_file_config_with_diagnostics(Some(&both_path))
            .expect_err("both [colors] and [custom_theme] must error")
            .to_string();
        assert!(
            both_err.contains("both [colors] and [custom_theme] are set"),
            "unexpected error: {both_err}"
        );

        let inc = dir.join("base.toml");
        fs::write(&inc, "mirrored = false\n").unwrap();
        let main = dir.join("config.toml");
        fs::write(
            &main,
            "include = \"base.toml\"\ninclude_optional = \"absent.toml\"\ntab = \"bogus\"\ninterval_ms = 50\nhistory_len = 5\n",
        )
        .unwrap();
        let cli = Cli::parse_from(["tach", "--config", main.to_str().unwrap()]);
        let report = build_config_report(&cli, false).expect("report builds");
        assert!(report.source_exists);
        assert_eq!(report.include_chain.len(), 3);
        assert!(report.include_chain[0].loaded);
        assert!(report.include_chain[1].loaded);
        assert!(!report.include_chain[2].loaded);
        assert_eq!(report.effective.interval_ms, MIN_INTERVAL_MS);
        assert_eq!(report.effective.history_len, MIN_HISTORY_LEN);
        assert!(!report.effective.mirrored);
        assert!(report.warnings.iter().any(|w| w.contains("bogus")));
        assert!(report.warnings.iter().any(|w| w.contains("interval_ms")));
        assert!(report.warnings.iter().any(|w| w.contains("history_len")));

        let cli_bad_interval = Cli::parse_from([
            "tach",
            "--config",
            main.to_str().unwrap(),
            "--interval",
            "50",
        ]);
        let bad_report = build_config_report(&cli_bad_interval, false).expect("report builds");
        assert_eq!(bad_report.effective.interval_ms, MIN_INTERVAL_MS);
        assert!(
            bad_report
                .warnings
                .iter()
                .any(|w| w.contains("--interval") && w.contains("50")),
            "expected CLI --interval warning: {:?}",
            bad_report.warnings
        );

        let text = format_config_report_text(&report);
        assert!(text.contains("Config file:"));
        assert!(text.contains("Include chain:"));
        assert!(text.contains("Effective settings:"));
        assert!(text.contains("Warnings:"));

        let json_str = format_config_report_json(&report).expect("json report");
        let parsed_json: serde_json::Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed_json["effective"]["interval_ms"], MIN_INTERVAL_MS);

        // Missing explicit config fails loudly.
        let missing_cli =
            Cli::parse_from(["tach", "--config", dir.join("nope.toml").to_str().unwrap()]);
        assert!(build_config_report(&missing_cli, false).is_err());

        // Write + merge round-trip.
        let written_path = dir.join("nested").join("tach.toml");
        let out = write_default_config(Some(&written_path), None).unwrap();
        assert_eq!(out, written_path);
        let (_, created, adds) = merge_config_file(Some(&written_path)).unwrap();
        assert!(!created);
        assert!(adds.is_empty());

        let fresh_path = dir.join("created.toml");
        let (_, created_new, fresh_adds) = merge_config_file(Some(&fresh_path)).unwrap();
        assert!(created_new);
        assert!(!fresh_adds.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persistent_process_and_pin_defaults_parse_warn_and_merge_idempotently() {
        let cli = Cli::parse_from(["tach"]);

        // Column default direction applies when process_sort_desc is omitted.
        let pid_file = FileConfig {
            process_sort: Some("pid".to_string()),
            process_tree: Some(true),
            irix_mode: Some(true),
            eco_mode: Some(true),
            overview_gpu: Some("auto".to_string()),
            net_interface: Some("all".to_string()),
            disk_device: Some("all".to_string()),
            ..Default::default()
        };
        let pid_cfg = merge_config(pid_file, &cli, false, &[]).unwrap();
        assert_eq!(pid_cfg.process_sort, SortColumn::Pid);
        assert!(!pid_cfg.process_sort_desc);
        assert!(pid_cfg.process_tree);
        assert!(pid_cfg.irix_mode);
        assert!(pid_cfg.eco_mode);
        assert_eq!(pid_cfg.overview_gpu, None);
        assert_eq!(pid_cfg.net_interface, None);
        assert_eq!(pid_cfg.disk_device, None);

        // Explicit process_sort_desc and device pins override defaults.
        let pinned_file = FileConfig {
            process_sort: Some("rss".to_string()),
            process_sort_desc: Some(false),
            overview_gpu: Some("1".to_string()),
            net_interface: Some("eth0".to_string()),
            disk_device: Some("nvme0n1".to_string()),
            ..Default::default()
        };
        let pinned_cfg = merge_config(pinned_file, &cli, false, &[]).unwrap();
        assert_eq!(pinned_cfg.process_sort, SortColumn::Memory);
        assert!(!pinned_cfg.process_sort_desc);
        assert_eq!(pinned_cfg.overview_gpu.as_deref(), Some("1"));
        assert_eq!(pinned_cfg.net_interface.as_deref(), Some("eth0"));
        assert_eq!(pinned_cfg.disk_device.as_deref(), Some("nvme0n1"));

        // Invalid process_sort emits a warning in build_config_report and falls back to Cpu.
        let dir = temp_test_dir("pins");
        let cfg_path = dir.join("config.toml");
        fs::write(
            &cfg_path,
            "process_sort = \"bogus\"\nirix_mode = true\neco_mode = true\noverview_gpu = \"card1\"\nnet_interface = \"wlan0\"\ndisk_device = \"sda\"\n",
        )
        .unwrap();
        let report_cli = Cli::parse_from(["tach", "--config", cfg_path.to_str().unwrap()]);
        let report = build_config_report(&report_cli, false).unwrap();
        assert_eq!(report.effective.process_sort, "cpu");
        assert!(report.effective.process_sort_desc);
        assert!(report.effective.irix_mode);
        assert!(report.effective.eco_mode);
        let report_text = format_config_report_text(&report);
        assert!(report_text.contains("irix_mode:         true"));
        assert!(report_text.contains("eco_mode:          true"));

        // CLI --eco / --no-eco override file config.
        let cli_eco = Cli::parse_from(["tach", "--eco"]);
        assert!(
            merge_config(FileConfig::default(), &cli_eco, false, &[])
                .unwrap()
                .eco_mode
        );
        let cli_no_eco = Cli::parse_from(["tach", "--no-eco"]);
        assert!(
            !merge_config(
                FileConfig {
                    eco_mode: Some(true),
                    ..Default::default()
                },
                &cli_no_eco,
                false,
                &[],
            )
            .unwrap()
            .eco_mode
        );
        assert_eq!(report.effective.overview_gpu.as_deref(), Some("card1"));
        assert_eq!(report.effective.net_interface.as_deref(), Some("wlan0"));
        assert_eq!(report.effective.disk_device.as_deref(), Some("sda"));
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("process_sort") && w.contains("bogus")),
            "expected invalid process_sort warning: {:?}",
            report.warnings
        );

        // Generated config includes all 6 new keys and merge_defaults is idempotent on it.
        let generated = default_config_content();
        for key in [
            "process_sort",
            "process_sort_desc",
            "process_tree",
            "irix_mode",
            "eco_mode",
            "overview_gpu",
            "net_interface",
            "disk_device",
        ] {
            assert!(
                generated.contains(&format!("# {key} = ")),
                "missing {key} in generated config"
            );
        }
        let (_merged, added) = merge_defaults(&generated);
        assert!(
            added.is_empty(),
            "expected idempotent merge_defaults on generated config, got {added:?}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn collect_watch_targets_absolutizes_and_deduplicates_relative_paths() {
        let rel = Path::new("config.toml");
        let expected = std::path::absolute(rel).unwrap();
        let entries = vec![ConfigIncludeEntry {
            path: rel.to_path_buf(),
            kind: "include",
            depth: 1,
            loaded: true,
        }];
        let targets = collect_watch_targets(Some(rel), &entries, Some(&expected));
        assert_eq!(targets, vec![expected]);
        assert!(targets[0].is_absolute());
    }
}

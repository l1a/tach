// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! TOML configuration loading (with `include` / `include_optional` and external themes) and CLI override merging.

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

use crate::cli::{Cli, TabArg};
use crate::ui::theme::{ColorOverrides, Theme, ThemeId};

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
}

/// Resolved runtime settings after merging defaults, config file, env, and CLI flags.
#[derive(Debug, Clone)]
pub struct AppConfig {
    pub theme: ThemeId,
    pub resolved_theme: Theme,
    pub custom_theme: Option<Theme>,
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
            theme: ThemeId::None,
            resolved_theme: Theme::from_id(ThemeId::None, false),
            custom_theme: None,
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

/// Returns the default platform themes directory (`$XDG_CONFIG_HOME/tach/themes`).
pub fn default_themes_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("tach").join("themes"))
}

/// Loads an optional TOML config file (resolving `include` / `include_optional`); missing default
/// files return `FileConfig::default()`.
pub fn load_file_config(explicit: Option<&Path>) -> Result<FileConfig> {
    let path = match explicit {
        Some(p) => p.to_path_buf(),
        None => match default_config_path() {
            Some(p) if p.exists() => p,
            _ => return Ok(FileConfig::default()),
        },
    };
    let mut visiting = HashSet::new();
    let table = load_toml_table(&path, 0, false, &mut visiting)?
        .expect("required root config load always yields a table");
    table
        .try_into::<FileConfig>()
        .with_context(|| format!("failed to parse TOML config {}", path.display()))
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

/// Resolves runtime configuration from defaults, config file, `NO_COLOR`, and CLI flags.
pub fn resolve_config(cli: &Cli) -> Result<AppConfig> {
    let file = load_file_config(cli.config.as_deref())?;
    let env_no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
    let mut themes_dirs = Vec::new();
    if let Some(cfg_path) = cli.config.as_deref()
        && let Some(parent) = cfg_path.parent()
        && !parent.as_os_str().is_empty()
    {
        themes_dirs.push(parent.join("themes"));
    }
    if let Some(default_dir) = default_themes_dir() {
        themes_dirs.push(default_dir);
    }
    merge_config(file, cli, env_no_color, &themes_dirs)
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

fn resolve_theme(
    file: &FileConfig,
    cli: &Cli,
    no_color: bool,
    themes_dirs: &[PathBuf],
) -> Result<(Theme, Option<Theme>)> {
    if let Some(cli_raw) = cli.theme.as_deref() {
        if let Some(id) = ThemeId::parse_name(cli_raw) {
            return Ok((Theme::from_id(id, no_color), None));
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
        return Ok((theme.clone(), Some(theme)));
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
        return Ok((theme.clone(), Some(theme)));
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
                return Ok((theme, custom));
            }
            return Ok((Theme::from_id(id, no_color), None));
        }
        if file_raw.trim().eq_ignore_ascii_case("custom") {
            let colors = file.colors.clone().unwrap_or_default();
            let base_id = match colors.base.as_deref() {
                Some(b) => parse_base_theme(b)?,
                None => ThemeId::None,
            };
            let theme =
                Theme::with_overrides(Theme::from_id(base_id, false), &colors, None, no_color)?;
            return Ok((theme.clone(), Some(theme)));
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
        return Ok((theme.clone(), Some(theme)));
    }

    if let Some(ref colors) = file.colors {
        let base_id = match colors.base.as_deref() {
            Some(b) => parse_base_theme(b)?,
            None => ThemeId::None,
        };
        let theme = Theme::with_overrides(Theme::from_id(base_id, false), colors, None, no_color)?;
        let custom = (colors.has_color_overrides() || colors.name.is_some()).then(|| theme.clone());
        return Ok((theme, custom));
    }

    Ok((Theme::from_id(ThemeId::None, no_color), None))
}

/// Merges defaults, parsed file config, `NO_COLOR`, and CLI flags into an [`AppConfig`].
pub fn merge_config(
    file: FileConfig,
    cli: &Cli,
    env_no_color: bool,
    themes_dirs: &[PathBuf],
) -> Result<AppConfig> {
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
        cfg.history_len = len.clamp(30, 600);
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

    let (resolved_theme, custom_theme) = resolve_theme(&file, cli, cfg.no_color, themes_dirs)?;
    cfg.theme = resolved_theme.id;
    cfg.resolved_theme = resolved_theme;
    cfg.custom_theme = custom_theme;
    Ok(cfg)
}

fn load_toml_table(
    path: &Path,
    depth: usize,
    optional: bool,
    visiting: &mut HashSet<PathBuf>,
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
        return Ok(None);
    };
    let mut table: toml::Table = toml::from_str(&contents)
        .with_context(|| format!("failed to parse TOML config {}", path.display()))?;

    let include_paths = take_include_paths(&mut table, "include", path)?;
    let optional_paths = take_include_paths(&mut table, "include_optional", path)?;
    let mut merged = toml::Table::new();
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    for inc in include_paths {
        let resolved = resolve_path_with_tilde(parent, &inc);
        let included = load_toml_table(&resolved, depth + 1, false, visiting)?
            .expect("required include always yields a table");
        deep_merge_table(&mut merged, included);
    }
    for inc in optional_paths {
        let resolved = resolve_path_with_tilde(parent, &inc);
        if let Some(included) = load_toml_table(&resolved, depth + 1, true, visiting)? {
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
}

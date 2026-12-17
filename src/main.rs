// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! `tach` binary entry point.

use std::path::Path;

use anyhow::Result;
use clap::Parser;

use tach::app::{run_headless, run_tui, write_checked};
use tach::cli::Cli;
use tach::config::{
    build_config_report, default_config_content, format_config_report_json,
    format_config_report_text, merge_config_file, resolve_config, write_default_config,
};

fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Some(shell) = cli.completions {
        let mut buf = Vec::new();
        tach::cli::print_completions(shell, &mut buf);
        let mut out = std::io::stdout().lock();
        let _ = write_checked(&mut out, &buf)?;
        return Ok(());
    }
    if cli.generate_config {
        let body = default_config_content();
        let mut out = std::io::stdout().lock();
        let _ = write_checked(&mut out, body.as_bytes())?;
        return Ok(());
    }
    if let Some(raw_target) = cli.write_config.as_deref() {
        let target = (!raw_target.is_empty()).then(|| Path::new(raw_target));
        let path = write_default_config(target, cli.config.as_deref())?;
        let msg = format!("Wrote default config to {}\n", path.display());
        let mut out = std::io::stdout().lock();
        let _ = write_checked(&mut out, msg.as_bytes())?;
        return Ok(());
    }
    if cli.merge_config {
        let (path, created, additions) = merge_config_file(cli.config.as_deref())?;
        let msg = if created {
            format!("Created config at {}\n", path.display())
        } else if additions.is_empty() {
            format!(
                "Config {} already contains all default options.\n",
                path.display()
            )
        } else {
            format!(
                "Merged missing options ({}) into {}\n",
                additions.join(", "),
                path.display()
            )
        };
        let mut out = std::io::stdout().lock();
        let _ = write_checked(&mut out, msg.as_bytes())?;
        return Ok(());
    }
    if cli.print_config || cli.check_config {
        let env_no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
        let report = build_config_report(&cli, env_no_color)?;
        if cli.print_config {
            let body = if cli.json {
                format!("{}\n", format_config_report_json(&report)?)
            } else {
                format_config_report_text(&report)
            };
            let mut out = std::io::stdout().lock();
            let _ = write_checked(&mut out, body.as_bytes())?;
            return Ok(());
        }
        if !report.warnings.is_empty() {
            for warning in &report.warnings {
                eprintln!("{warning}");
            }
            anyhow::bail!(
                "configuration check failed with {} warning(s)",
                report.warnings.len()
            );
        }
        let body = if cli.json {
            format!("{}\n", format_config_report_json(&report)?)
        } else {
            match &report.source_path {
                Some(path) if report.source_exists => {
                    let loaded_count = report.include_chain.iter().filter(|e| e.loaded).count();
                    if loaded_count > 1 {
                        format!(
                            "Configuration OK ({}, {loaded_count} files loaded)\n",
                            path.display()
                        )
                    } else {
                        format!("Configuration OK ({})\n", path.display())
                    }
                }
                Some(path) => {
                    format!(
                        "Configuration OK ({} not found; using defaults)\n",
                        path.display()
                    )
                }
                None => "Configuration OK (using defaults)\n".to_string(),
            }
        };
        let mut out = std::io::stdout().lock();
        let _ = write_checked(&mut out, body.as_bytes())?;
        return Ok(());
    }
    let cfg = resolve_config(&cli)?;
    if cli.json || cli.jsonl {
        run_headless(&cfg, cli.jsonl, cli.count)
    } else {
        run_tui(cfg)
    }
}

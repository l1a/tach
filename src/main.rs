// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! `tach` binary entry point.

use anyhow::Result;
use clap::Parser;

use tach::app::{run_headless, run_tui};
use tach::cli::Cli;
use tach::config::resolve_config;

fn main() -> Result<()> {
    let cli = Cli::parse();
    let cfg = resolve_config(&cli)?;
    if cli.json || cli.jsonl {
        run_headless(&cfg, cli.jsonl, cli.count)
    } else {
        run_tui(cfg)
    }
}

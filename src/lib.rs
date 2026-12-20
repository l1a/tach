// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

#![doc(
    html_logo_url = "https://raw.githubusercontent.com/l1a/tach/main/assets/tach.svg",
    html_favicon_url = "https://raw.githubusercontent.com/l1a/tach/main/assets/tach.png"
)]
//! `tach` library crate exposing modules for integration and `TestBackend` tests.

pub mod app;
pub mod cli;
pub mod collector;
pub mod config;
pub mod format;
pub mod history;
pub mod theme_watch;
pub mod ui;

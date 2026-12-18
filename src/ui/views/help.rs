// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Centered keyboard and mouse shortcut overlay modal (`?` or `h`).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Clear, Widget};

use crate::ui::theme::Theme;

const SHORTCUTS: &[(&str, &str)] = &[
    (
        "1 – 6 / Click",
        "Switch tabs (Overview, CPU, GPU/NPU, Net/Disk, Processes, Sensors)",
    ),
    ("Tab / Shift+Tab", "Next / previous tab"),
    ("Space", "Pause / resume live telemetry sampling"),
    (
        "+ / -",
        "Speed up / slow down sampling interval (200 ms – 10 s)",
    ),
    (
        "r / R",
        "Force refresh (or reverse sort order in Processes)",
    ),
    ("T", "Cycle color theme preset"),
    (
        "m",
        "Toggle mirrored / stacked I/O waves (Overview, Net/Disk)",
    ),
    (
        "G",
        "Cycle / pin featured GPU on Overview (Esc resets to Auto)",
    ),
    (
        "n / d / Click",
        "Pin Net interface or Disk device wave on Net/Disk (Esc resets)",
    ),
    (
        "↑/↓ j/k Ctrl-U/D",
        "Scroll Processes, Inspector, Net/Disk & Sensors (PgUp/PgDn/Home/End)",
    ),
    (
        "←/→ [ ]",
        "Switch process in Inspector, focus pane in Net/Disk, or step sort",
    ),
    (
        "/",
        "Live filter processes (user:/pid:/state:/cmd:/!) or env & sockets",
    ),
    ("t", "Toggle process tree / flat view"),
    (
        "z / Z",
        "Collapse/expand selected or all subtrees in process tree view",
    ),
    (
        "s/S </> c/g/M/p/u/U/n/d",
        "Sort processes / GPU procs (repeat or R to reverse; works in Inspector)",
    ),
    (
        "i / Enter",
        "Open Inspector (also from GPU Processes) or jump from Overview/CPU",
    ),
    (
        "e / v",
        "Toggle Process Inspector env viewer / reveal or mask secrets",
    ),
    (
        "y / Y",
        "Copy command line / summary via OSC 52 in Process Inspector",
    ),
    (
        "K / x",
        "Open PID-reuse-safe signal dialog for selected process",
    ),
    ("? / h / Esc", "Toggle or close this help overlay"),
    ("q / Ctrl-C", "Quit tach cleanly"),
];

/// Draws the centered help overlay modal.
pub fn render_help_modal(buf: &mut Buffer, area: Rect, theme: &Theme) {
    let w = area.width.min(76).max(32.min(area.width));
    let h = area
        .height
        .min((SHORTCUTS.len() as u16) + 5)
        .max(10.min(area.height));
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    let modal = Rect::new(x, y, w, h);

    Clear.render(modal, buf);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.accent))
        .style(if theme.no_color {
            Style::default()
        } else {
            Style::default().bg(theme.surface).fg(theme.fg)
        })
        .title(" tach — Controls (? / Esc to close) ");
    let inner = block.inner(modal);
    block.render(modal, buf);

    let key_w = 19u16.min(inner.width / 2);
    for (row, (key, desc)) in SHORTCUTS.iter().enumerate() {
        let ry = inner.y + row as u16 + 1;
        if ry >= inner.bottom() {
            break;
        }
        buf.set_string(
            inner.x + 1,
            ry,
            format!("{key:<width$}", width = key_w as usize),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        );
        let desc_x = inner.x + 1 + key_w;
        let desc_w = inner.right().saturating_sub(desc_x + 1) as usize;
        let clipped: String = desc.chars().take(desc_w).collect();
        buf.set_string(desc_x, ry, &clipped, Style::default().fg(theme.fg));
    }
}

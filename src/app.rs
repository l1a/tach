// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Event loop, RAII terminal restoration guard, DEC Mode 2026 sync updates, and JSON output.

use std::io::{self, Write};
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use retch_sysinfo::{LiveCollector, LiveMask, LiveOptions, StaticHardware, send_process_signal};
use serde::Serialize;

use crate::collector::{CollectorCommand, CollectorHandle};
use crate::config::{AppConfig, MAX_INTERVAL_MS, MIN_INTERVAL_MS};
use crate::ui::theme::Theme;
use crate::ui::views::processes::{SIGNALS, build_display_rows, header_click_sort};
use crate::ui::{UiState, render_frame};

const SYNC_BEGIN: &[u8] = b"\x1b[?2026h";
const SYNC_END: &[u8] = b"\x1b[?2026l";

/// RAII guard restoring raw mode, mouse capture, cursor, and alternate screen unconditionally.
struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen, event::EnableMouseCapture)?;
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let mut stdout = io::stdout();
        let _ = stdout.write_all(SYNC_END);
        let _ = execute!(stdout, event::DisableMouseCapture, LeaveAlternateScreen);
        let _ = disable_raw_mode();
        let _ = stdout.flush();
    }
}

/// JSON wrapper emitted by `--json` and `--jsonl`.
#[derive(Debug, Serialize)]
struct HeadlessPayload<'a> {
    hardware: &'a StaticHardware,
    snapshot: &'a retch_sysinfo::LiveSnapshot,
}

/// Emits one warmed JSON snapshot or streams NDJSON lines without touching terminal raw mode.
pub fn run_headless(cfg: &AppConfig, jsonl: bool, count: Option<u64>) -> Result<()> {
    let hw = StaticHardware::detect();
    let opts = LiveOptions::new()
        .with_include_fuse(cfg.include_fuse)
        .with_include_loopback(cfg.include_loopback);
    let mut collector = LiveCollector::with_options(opts);
    // Warm counter baselines so the first emitted snapshot carries real delta rates.
    let _ = collector.sample_masked(LiveMask::ALL);
    let interval = Duration::from_millis(cfg.interval_ms);
    let stdout = io::stdout();
    let mut out = stdout.lock();

    if !jsonl {
        std::thread::sleep(interval.min(Duration::from_millis(350)));
        let snap = collector.sample_masked(LiveMask::ALL);
        serde_json::to_writer(
            &mut out,
            &HeadlessPayload {
                hardware: &hw,
                snapshot: &snap,
            },
        )?;
        writeln!(out)?;
        out.flush()?;
        return Ok(());
    }

    let mut emitted = 0u64;
    loop {
        std::thread::sleep(interval);
        let snap = collector.sample_masked(LiveMask::ALL);
        serde_json::to_writer(
            &mut out,
            &HeadlessPayload {
                hardware: &hw,
                snapshot: &snap,
            },
        )?;
        writeln!(out)?;
        out.flush()?;
        emitted = emitted.saturating_add(1);
        if count.is_some_and(|max| emitted >= max) {
            break;
        }
    }
    Ok(())
}

/// Launches the interactive TUI with ~30 fps animation-aware rendering and DEC 2026 sync.
pub fn run_tui(cfg: AppConfig) -> Result<()> {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let mut stdout = io::stdout();
        let _ = stdout.write_all(SYNC_END);
        let _ = execute!(stdout, event::DisableMouseCapture, LeaveAlternateScreen);
        let _ = disable_raw_mode();
        let _ = stdout.flush();
        prev_hook(info);
    }));

    let _guard = TerminalGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let mut interval_ms = cfg.interval_ms;
    let mut paused = false;
    let mut theme = Theme::from_id(cfg.theme, cfg.no_color);
    let mut ui = UiState {
        active_tab: cfg.initial_tab.min(5),
        mirrored: cfg.mirrored,
        ..UiState::default()
    };

    let collector = CollectorHandle::spawn(
        Duration::from_millis(interval_ms),
        cfg.history_len,
        cfg.include_fuse,
        cfg.include_loopback,
    );
    collector.send(CollectorCommand::SetActiveTab(ui.active_tab));

    loop {
        let now = Instant::now();
        let state = collector.latest();

        let _ = io::stdout().write_all(SYNC_BEGIN);
        let draw_res = terminal.draw(|frame| {
            let area = frame.area();
            render_frame(frame.buffer_mut(), area, &state, &mut ui, &theme, now);
        });
        let _ = io::stdout().write_all(SYNC_END);
        let _ = io::stdout().flush();
        draw_res?;

        let animating = !paused || ui.bar_anims.has_active(now);
        let poll_timeout = if animating {
            Duration::from_millis(33) // ~30 fps for fluid continuous scrolling & glow bars
        } else {
            Duration::from_millis(100)
        };

        if event::poll(poll_timeout)? {
            match event::read()? {
                Event::Key(key) => {
                    if handle_key(
                        key,
                        &mut ui,
                        &mut theme,
                        &mut interval_ms,
                        &mut paused,
                        &collector,
                        &state,
                    ) {
                        break;
                    }
                }
                Event::Mouse(mouse) => {
                    handle_mouse(mouse, &mut ui, &collector);
                }
                Event::Resize(_, _) => {}
                _ => {}
            }
        }
    }

    Ok(())
}

fn handle_key(
    key: KeyEvent,
    ui: &mut UiState,
    theme: &mut Theme,
    interval_ms: &mut u64,
    paused: &mut bool,
    collector: &CollectorHandle,
    state: &crate::collector::TelemetryState,
) -> bool {
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        return true;
    }

    // Signal confirmation modal consumes navigation keys first.
    if let Some((pid, start_id, name, mut sig_idx)) = ui.proc_ui.signal_modal.take() {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return false,
            KeyCode::Up | KeyCode::Char('k') => {
                sig_idx = sig_idx.saturating_sub(1);
                ui.proc_ui.signal_modal = Some((pid, start_id, name, sig_idx));
            }
            KeyCode::Down | KeyCode::Char('j') => {
                sig_idx = (sig_idx + 1).min(SIGNALS.len() - 1);
                ui.proc_ui.signal_modal = Some((pid, start_id, name, sig_idx));
            }
            KeyCode::Enter => {
                let (sig, label, _) = SIGNALS[sig_idx];
                let msg = match send_process_signal(pid, start_id, sig) {
                    Ok(()) => format!("Sent {label} to PID {pid}"),
                    Err(e) => format!("Signal failed: {e}"),
                };
                ui.toast = Some((msg, Instant::now() + Duration::from_secs(4)));
                collector.send(CollectorCommand::ForceRefresh);
            }
            _ => {
                ui.proc_ui.signal_modal = Some((pid, start_id, name, sig_idx));
            }
        }
        return false;
    }

    // Live filter text input mode on Processes tab.
    if ui.active_tab == 4 && ui.proc_ui.filter_active {
        match key.code {
            KeyCode::Esc => {
                ui.proc_ui.filter.clear();
                ui.proc_ui.filter_active = false;
            }
            KeyCode::Enter => {
                ui.proc_ui.filter_active = false;
            }
            KeyCode::Backspace => {
                ui.proc_ui.filter.pop();
            }
            KeyCode::Char(c) => {
                ui.proc_ui.filter.push(c);
            }
            _ => {}
        }
        return false;
    }

    if ui.show_help {
        if matches!(
            key.code,
            KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('h') | KeyCode::Char('q')
        ) {
            ui.show_help = false;
        }
        return false;
    }

    match key.code {
        KeyCode::Char('q') => return true,
        KeyCode::Char('?') | KeyCode::Char('h') => ui.show_help = !ui.show_help,
        KeyCode::Char('1') => switch_tab(ui, collector, 0),
        KeyCode::Char('2') => switch_tab(ui, collector, 1),
        KeyCode::Char('3') => switch_tab(ui, collector, 2),
        KeyCode::Char('4') => switch_tab(ui, collector, 3),
        KeyCode::Char('5') => switch_tab(ui, collector, 4),
        KeyCode::Char('6') => switch_tab(ui, collector, 5),
        KeyCode::Tab => switch_tab(ui, collector, (ui.active_tab + 1) % 6),
        KeyCode::BackTab => switch_tab(ui, collector, (ui.active_tab + 5) % 6),
        KeyCode::Char(' ') => {
            *paused = !*paused;
            collector.send(CollectorCommand::SetPaused(*paused));
        }
        KeyCode::Char('+') | KeyCode::Char('=') => {
            *interval_ms = interval_ms.saturating_sub(200).max(MIN_INTERVAL_MS);
            collector.send(CollectorCommand::SetInterval(Duration::from_millis(
                *interval_ms,
            )));
            ui.toast = Some((
                format!("Interval: {interval_ms} ms"),
                Instant::now() + Duration::from_secs(2),
            ));
        }
        KeyCode::Char('-') => {
            *interval_ms = interval_ms.saturating_add(200).min(MAX_INTERVAL_MS);
            collector.send(CollectorCommand::SetInterval(Duration::from_millis(
                *interval_ms,
            )));
            ui.toast = Some((
                format!("Interval: {interval_ms} ms"),
                Instant::now() + Duration::from_secs(2),
            ));
        }
        KeyCode::Char('T') => {
            let next = theme.id.next();
            *theme = Theme::from_id(next, theme.no_color);
            ui.toast = Some((
                format!("Theme: {}", next.name()),
                Instant::now() + Duration::from_secs(2),
            ));
        }
        KeyCode::Char('m') => {
            ui.mirrored = !ui.mirrored;
        }
        KeyCode::Char('r') => {
            if ui.active_tab == 4 {
                ui.proc_ui.descending = !ui.proc_ui.descending;
            } else {
                collector.send(CollectorCommand::ForceRefresh);
            }
        }
        KeyCode::Esc if ui.active_tab == 4 && !ui.proc_ui.filter.is_empty() => {
            ui.proc_ui.filter.clear();
        }
        KeyCode::Char('/') if ui.active_tab == 4 => {
            ui.proc_ui.filter_active = true;
        }
        KeyCode::Char('t') if ui.active_tab == 4 => {
            ui.proc_ui.tree_view = !ui.proc_ui.tree_view;
        }
        KeyCode::Char('s') if ui.active_tab == 4 => {
            ui.proc_ui.sort = ui.proc_ui.sort.next();
        }
        KeyCode::Char('c') if ui.active_tab == 4 => {
            ui.proc_ui.sort = crate::ui::views::processes::SortColumn::Cpu;
            ui.proc_ui.descending = true;
        }
        KeyCode::Char('M') if ui.active_tab == 4 => {
            ui.proc_ui.sort = crate::ui::views::processes::SortColumn::Memory;
            ui.proc_ui.descending = true;
        }
        KeyCode::Char('p') if ui.active_tab == 4 => {
            ui.proc_ui.sort = crate::ui::views::processes::SortColumn::Pid;
            ui.proc_ui.descending = false;
        }
        KeyCode::Char('n') if ui.active_tab == 4 => {
            ui.proc_ui.sort = crate::ui::views::processes::SortColumn::Name;
            ui.proc_ui.descending = false;
        }
        KeyCode::Char('d') if ui.active_tab == 4 => {
            ui.proc_ui.sort = crate::ui::views::processes::SortColumn::DiskIo;
            ui.proc_ui.descending = true;
        }
        KeyCode::Char('i') | KeyCode::Enter if ui.active_tab == 4 => {
            ui.proc_ui.show_inspector = !ui.proc_ui.show_inspector;
        }
        KeyCode::Enter if ui.active_tab == 0 => {
            switch_tab(ui, collector, 4);
        }
        KeyCode::Char('K') | KeyCode::Char('x') if ui.active_tab == 4 => {
            if let Some(procs) = state.snapshot.processes.as_deref() {
                let rows = build_display_rows(procs, &ui.proc_ui);
                if let Some(row) = rows.get(ui.proc_ui.selected) {
                    ui.proc_ui.signal_modal =
                        Some((row.proc.pid, row.proc.start_id, row.proc.name.clone(), 0));
                }
            }
        }
        KeyCode::Up | KeyCode::Char('k') => {
            if ui.active_tab == 4 {
                ui.proc_ui.selected = ui.proc_ui.selected.saturating_sub(1);
                ui.proc_ui.selected_pid = None;
            } else if ui.active_tab == 5 {
                ui.sensors_scroll = ui.sensors_scroll.saturating_sub(1);
            }
        }
        KeyCode::Down | KeyCode::Char('j') => {
            if ui.active_tab == 4 {
                ui.proc_ui.selected = ui.proc_ui.selected.saturating_add(1);
                ui.proc_ui.selected_pid = None;
            } else if ui.active_tab == 5 {
                ui.sensors_scroll = ui.sensors_scroll.saturating_add(1);
            }
        }
        _ => {}
    }
    false
}

fn handle_mouse(mouse: MouseEvent, ui: &mut UiState, collector: &CollectorHandle) {
    match mouse.kind {
        MouseEventKind::Down(MouseButton::Left) => {
            for hit in &ui.tab_hitboxes {
                if mouse.row == hit.row && mouse.column >= hit.x_start && mouse.column < hit.x_end {
                    let idx = hit.index;
                    switch_tab(ui, collector, idx);
                    return;
                }
            }
            if ui.active_tab == 4 {
                if mouse.row == ui.proc_ui.header_row {
                    if let Some(col) = header_click_sort(mouse.column, ui.proc_ui.table_area.x) {
                        if ui.proc_ui.sort == col {
                            ui.proc_ui.descending = !ui.proc_ui.descending;
                        } else {
                            ui.proc_ui.sort = col;
                            ui.proc_ui.descending = !matches!(
                                col,
                                crate::ui::views::processes::SortColumn::Pid
                                    | crate::ui::views::processes::SortColumn::Name
                            );
                        }
                    }
                    return;
                }
                let area = ui.proc_ui.table_area;
                if mouse.row >= area.y && mouse.row < area.bottom() {
                    ui.proc_ui.selected = ui.proc_ui.scroll + (mouse.row - area.y) as usize;
                    ui.proc_ui.selected_pid = None;
                }
            }
        }
        MouseEventKind::ScrollUp => {
            if ui.active_tab == 4 {
                ui.proc_ui.selected = ui.proc_ui.selected.saturating_sub(3);
                ui.proc_ui.selected_pid = None;
            } else if ui.active_tab == 5 {
                ui.sensors_scroll = ui.sensors_scroll.saturating_sub(2);
            }
        }
        MouseEventKind::ScrollDown => {
            if ui.active_tab == 4 {
                ui.proc_ui.selected = ui.proc_ui.selected.saturating_add(3);
                ui.proc_ui.selected_pid = None;
            } else if ui.active_tab == 5 {
                ui.sensors_scroll = ui.sensors_scroll.saturating_add(2);
            }
        }
        _ => {}
    }
}

fn switch_tab(ui: &mut UiState, collector: &CollectorHandle, idx: usize) {
    ui.active_tab = idx.min(5);
    collector.send(CollectorCommand::SetActiveTab(ui.active_tab));
}

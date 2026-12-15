// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Event loop, RAII terminal restoration guard, DEC Mode 2026 sync updates, and JSON output.

use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::{Backend, ClearType, CrosstermBackend, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Size};
use retch_sysinfo::{LiveCollector, LiveMask, LiveOptions, StaticHardware, send_process_signal};
use serde::Serialize;

use crate::collector::{CollectorCommand, CollectorHandle, TelemetryState};
use crate::config::{AppConfig, MAX_INTERVAL_MS, MIN_INTERVAL_MS};
use crate::ui::theme::Theme;
use crate::ui::views::processes::{SIGNALS, build_display_rows, header_click_sort};
use crate::ui::{UiState, render_frame};

const SYNC_BEGIN: &[u8] = b"\x1b[?2026h";
const SYNC_END: &[u8] = b"\x1b[?2026l";

/// Staging `Write` sink that captures bytes emitted by `CrosstermBackend` until an atomic flush.
#[derive(Clone)]
struct StageWriter(Rc<RefCell<Vec<u8>>>);

impl Write for StageWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Buffered crossterm backend that skips empty frames and wraps each non-empty frame
/// atomically inside a single DEC Mode 2026 synchronized-update write.
struct SyncCrosstermBackend<W: Write> {
    inner: CrosstermBackend<StageWriter>,
    stage: Rc<RefCell<Vec<u8>>>,
    out: W,
    packet: Vec<u8>,
    cursor_hidden: bool,
    frame_dirty: bool,
}

impl<W: Write> SyncCrosstermBackend<W> {
    fn new(out: W) -> Self {
        let stage = Rc::new(RefCell::new(Vec::with_capacity(8192)));
        Self {
            inner: CrosstermBackend::new(StageWriter(Rc::clone(&stage))),
            stage,
            out,
            packet: Vec::with_capacity(8192),
            cursor_hidden: false,
            frame_dirty: false,
        }
    }

    #[cfg(test)]
    fn into_inner(self) -> W {
        self.out
    }
}

impl<W: Write> Backend for SyncCrosstermBackend<W> {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let mut iter = content.peekable();
        if iter.peek().is_none() {
            return Ok(());
        }
        self.frame_dirty = true;
        self.inner.draw(iter)
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        if self.cursor_hidden {
            return Ok(());
        }
        self.cursor_hidden = true;
        self.inner.hide_cursor()
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.cursor_hidden = false;
        self.inner.show_cursor()
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        self.inner.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.frame_dirty = true;
        self.inner.set_cursor_position(position)
    }

    fn clear(&mut self) -> io::Result<()> {
        self.frame_dirty = true;
        self.inner.clear()
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        self.frame_dirty = true;
        self.inner.clear_region(clear_type)
    }

    fn size(&self) -> io::Result<Size> {
        self.inner.size()
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        self.inner.window_size()
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut stage = self.stage.borrow_mut();
        if stage.is_empty() {
            self.frame_dirty = false;
            return Ok(());
        }
        self.packet.clear();
        let wrap_sync = self.frame_dirty;
        if wrap_sync {
            self.packet.extend_from_slice(SYNC_BEGIN);
        }
        self.packet.extend_from_slice(&stage);
        if wrap_sync {
            self.packet.extend_from_slice(SYNC_END);
        }
        stage.clear();
        drop(stage);
        self.frame_dirty = false;
        self.out.write_all(&self.packet)?;
        self.out.flush()
    }
}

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
        let _ = execute!(
            stdout,
            event::DisableMouseCapture,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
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

/// Launches the interactive TUI with dirty-driven animation-aware rendering and atomic DEC 2026 sync.
pub fn run_tui(cfg: AppConfig) -> Result<()> {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let mut stdout = io::stdout();
        let _ = stdout.write_all(SYNC_END);
        let _ = execute!(
            stdout,
            event::DisableMouseCapture,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
        let _ = disable_raw_mode();
        let _ = stdout.flush();
        prev_hook(info);
    }));

    let _guard = TerminalGuard::enter()?;
    let backend = SyncCrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    // Clear via the backend directly instead of `Terminal::clear()` so ratatui 0.30
    // never stalls waiting on an `ESC[6n]` cursor-position report.
    terminal.backend_mut().clear()?;
    terminal.hide_cursor()?;
    terminal.backend_mut().flush()?;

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

    let mut last_state: Option<Arc<TelemetryState>> = None;
    let mut needs_redraw = true;
    let mut last_draw = Instant::now();
    let mut had_active_toast = false;

    'main: loop {
        let now = Instant::now();
        let state = collector.latest();

        if last_state
            .as_ref()
            .is_none_or(|prev| !Arc::ptr_eq(prev, &state))
        {
            needs_redraw = true;
        }
        let toast_active = ui.toast.as_ref().is_some_and(|(_, until)| now < *until);
        if had_active_toast && !toast_active {
            ui.toast = None;
            needs_redraw = true;
        }

        let wave_animating = !ui.show_help
            && ((matches!(ui.active_tab, 0..=3) && state.scroll.is_scrolling(now))
                || (!state.paused
                    && matches!(ui.active_tab, 0 | 3)
                    && state.history.is_scale_transitioning(now)));
        let bar_animating = !ui.show_help && ui.bar_anims.has_active(now);
        let anim_interval = if bar_animating {
            Some(Duration::from_millis(33))
        } else if wave_animating {
            Some(Duration::from_millis(50))
        } else {
            None
        };
        if anim_interval.is_some_and(|d| last_draw.elapsed() >= d) {
            needs_redraw = true;
        }

        if needs_redraw {
            terminal.draw(|frame| {
                let area = frame.area();
                render_frame(frame.buffer_mut(), area, &state, &mut ui, &theme, now);
            })?;
            last_state = Some(Arc::clone(&state));
            had_active_toast = ui.toast.as_ref().is_some_and(|(_, until)| now < *until);
            last_draw = Instant::now();
            needs_redraw = false;
        }

        let now_after = Instant::now();
        let next_wave = !ui.show_help
            && ((matches!(ui.active_tab, 0..=3) && state.scroll.is_scrolling(now_after))
                || (!state.paused
                    && matches!(ui.active_tab, 0 | 3)
                    && state.history.is_scale_transitioning(now_after)));
        let next_bar = !ui.show_help && ui.bar_anims.has_active(now_after);
        let poll_timeout = if next_bar {
            Duration::from_millis(33).saturating_sub(last_draw.elapsed())
        } else if next_wave {
            Duration::from_millis(50).saturating_sub(last_draw.elapsed())
        } else {
            Duration::from_millis(50)
        };

        let mut wait = poll_timeout;
        'events: while event::poll(wait)? {
            wait = Duration::ZERO;
            match event::read()? {
                Event::Key(key) => {
                    if key.kind != KeyEventKind::Press {
                        continue 'events;
                    }
                    if handle_key(
                        key,
                        &mut ui,
                        &mut theme,
                        &mut interval_ms,
                        &mut paused,
                        &collector,
                        &state,
                    ) {
                        break 'main;
                    }
                    needs_redraw = true;
                }
                Event::Mouse(mouse) => {
                    if handle_mouse(mouse, &mut ui, &collector) {
                        needs_redraw = true;
                    }
                }
                Event::Resize(_, _) => {
                    needs_redraw = true;
                    break 'events;
                }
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
                ui.proc_ui.toggle_sort_order();
            } else {
                collector.send(CollectorCommand::ForceRefresh);
            }
        }
        KeyCode::Char('R') if ui.active_tab == 4 => {
            ui.proc_ui.toggle_sort_order();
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
            ui.proc_ui.cycle_sort();
        }
        KeyCode::Char('c') if ui.active_tab == 4 => {
            ui.proc_ui
                .select_sort(crate::ui::views::processes::SortColumn::Cpu);
        }
        KeyCode::Char('M') if ui.active_tab == 4 => {
            ui.proc_ui
                .select_sort(crate::ui::views::processes::SortColumn::Memory);
        }
        KeyCode::Char('p') if ui.active_tab == 4 => {
            ui.proc_ui
                .select_sort(crate::ui::views::processes::SortColumn::Pid);
        }
        KeyCode::Char('n') if ui.active_tab == 4 => {
            ui.proc_ui
                .select_sort(crate::ui::views::processes::SortColumn::Name);
        }
        KeyCode::Char('d') if ui.active_tab == 4 => {
            ui.proc_ui
                .select_sort(crate::ui::views::processes::SortColumn::DiskIo);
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
        KeyCode::PageUp => {
            if ui.active_tab == 4 {
                ui.proc_ui.selected = ui.proc_ui.selected.saturating_sub(10);
                ui.proc_ui.selected_pid = None;
            } else if ui.active_tab == 5 {
                ui.sensors_scroll = ui.sensors_scroll.saturating_sub(10);
            }
        }
        KeyCode::PageDown => {
            if ui.active_tab == 4 {
                ui.proc_ui.selected = ui.proc_ui.selected.saturating_add(10);
                ui.proc_ui.selected_pid = None;
            } else if ui.active_tab == 5 {
                ui.sensors_scroll = ui.sensors_scroll.saturating_add(10);
            }
        }
        KeyCode::Home => {
            if ui.active_tab == 4 {
                ui.proc_ui.selected = 0;
                ui.proc_ui.scroll = 0;
                ui.proc_ui.selected_pid = None;
            } else if ui.active_tab == 5 {
                ui.sensors_scroll = 0;
            }
        }
        _ => {}
    }
    false
}

fn handle_mouse(mouse: MouseEvent, ui: &mut UiState, collector: &CollectorHandle) -> bool {
    match mouse.kind {
        MouseEventKind::Down(MouseButton::Left) => {
            for hit in &ui.tab_hitboxes {
                if mouse.row == hit.row && mouse.column >= hit.x_start && mouse.column < hit.x_end {
                    let idx = hit.index;
                    switch_tab(ui, collector, idx);
                    return true;
                }
            }
            if ui.active_tab == 4 {
                if mouse.row == ui.proc_ui.header_row {
                    if let Some(col) = header_click_sort(mouse.column, ui.proc_ui.table_area.x) {
                        ui.proc_ui.select_sort(col);
                        return true;
                    }
                    return false;
                }
                let area = ui.proc_ui.table_area;
                if mouse.row >= area.y && mouse.row < area.bottom() {
                    ui.proc_ui.selected = ui.proc_ui.scroll + (mouse.row - area.y) as usize;
                    ui.proc_ui.selected_pid = None;
                    return true;
                }
            }
            false
        }
        MouseEventKind::ScrollUp => {
            if ui.active_tab == 4 {
                ui.proc_ui.selected = ui.proc_ui.selected.saturating_sub(3);
                ui.proc_ui.selected_pid = None;
                true
            } else if ui.active_tab == 5 {
                ui.sensors_scroll = ui.sensors_scroll.saturating_sub(2);
                true
            } else {
                false
            }
        }
        MouseEventKind::ScrollDown => {
            if ui.active_tab == 4 {
                ui.proc_ui.selected = ui.proc_ui.selected.saturating_add(3);
                ui.proc_ui.selected_pid = None;
                true
            } else if ui.active_tab == 5 {
                ui.sensors_scroll = ui.sensors_scroll.saturating_add(2);
                true
            } else {
                false
            }
        }
        _ => false,
    }
}

fn switch_tab(ui: &mut UiState, collector: &CollectorHandle, idx: usize) {
    ui.active_tab = idx.min(5);
    collector.send(CollectorCommand::SetActiveTab(ui.active_tab));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_backend_suppresses_empty_frames_and_wraps_nonempty_atomically() {
        let mut backend = SyncCrosstermBackend::new(Vec::new());
        backend.hide_cursor().unwrap();
        backend.draw(std::iter::empty()).unwrap();
        backend.flush().unwrap();
        // Second hide_cursor is a no-op and empty draw emits nothing extra.
        backend.hide_cursor().unwrap();
        backend.draw(std::iter::empty()).unwrap();
        backend.flush().unwrap();
        let after_empty = backend.out.len();
        // First hide_cursor writes escape bytes once without SYNC markers.
        assert_eq!(
            backend
                .out
                .windows(SYNC_BEGIN.len())
                .filter(|w| *w == SYNC_BEGIN)
                .count(),
            0
        );

        let mut cell = Cell::default();
        cell.set_char('X');
        backend.draw(std::iter::once((0, 0, &cell))).unwrap();
        backend.flush().unwrap();

        let frame_bytes = &backend.out[after_empty..];
        assert!(frame_bytes.starts_with(SYNC_BEGIN), "missing SYNC_BEGIN");
        assert!(frame_bytes.ends_with(SYNC_END), "missing SYNC_END");
        assert_eq!(
            frame_bytes
                .windows(SYNC_BEGIN.len())
                .filter(|w| *w == SYNC_BEGIN)
                .count(),
            1
        );
        assert_eq!(
            frame_bytes
                .windows(SYNC_END.len())
                .filter(|w| *w == SYNC_END)
                .count(),
            1
        );

        // Subsequent empty draw + redundant hide_cursor emits 0 bytes.
        let before_noop = backend.out.len();
        backend.draw(std::iter::empty()).unwrap();
        backend.hide_cursor().unwrap();
        backend.flush().unwrap();
        assert_eq!(backend.into_inner().len(), before_noop);
    }
}

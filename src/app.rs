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
    EnterAlternateScreen, LeaveAlternateScreen, SetTitle, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::{Backend, ClearType, CrosstermBackend, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Rect, Size};
use retch_sysinfo::{LiveCollector, LiveMask, LiveOptions, StaticHardware, send_process_signal};
use serde::Serialize;

use crate::collector::{CollectorCommand, CollectorHandle, TelemetryState};
use crate::config::{AppConfig, MAX_INTERVAL_MS, MIN_INTERVAL_MS};
use crate::format::format_osc52_clipboard;
use crate::theme_watch::ThemeWatcher;
use crate::ui::theme::{TerminalPalette, Theme, ThemeId, probe_terminal_palette};
use crate::ui::views::gpu::{gpu_header_click_sort, selected_gpu_proc_pid};
use crate::ui::views::io::IoPane;
use crate::ui::views::processes::{
    SIGNALS, SortColumn, build_display_rows, build_inspector_yank_text, expand_ancestors,
    header_click_sort, toggle_collapse_all, toggle_collapse_selected,
};
use crate::ui::{UiState, render_frame};

const SYNC_BEGIN: &[u8] = b"\x1b[?2026h";
const SYNC_END: &[u8] = b"\x1b[?2026l";
const TERMINAL_TITLE: &str = "tach";

/// Tracks whether [`PushTerminalTitle`] was emitted so exit/panic pops the stack at most once.
static TITLE_PUSHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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

/// Xterm `CSI 22;0t` command pushing the current icon and window title onto the terminal stack.
struct PushTerminalTitle;

impl crossterm::Command for PushTerminalTitle {
    fn write_ansi(&self, f: &mut impl std::fmt::Write) -> std::fmt::Result {
        f.write_str("\x1b[22;0t")
    }

    #[cfg(windows)]
    fn execute_winapi(&self) -> io::Result<()> {
        Ok(())
    }
}

/// Xterm `CSI 23;0t` command popping the saved icon and window title from the terminal stack.
struct PopTerminalTitle;

impl crossterm::Command for PopTerminalTitle {
    fn write_ansi(&self, f: &mut impl std::fmt::Write) -> std::fmt::Result {
        f.write_str("\x1b[23;0t")
    }

    #[cfg(windows)]
    fn execute_winapi(&self) -> io::Result<()> {
        Ok(())
    }
}

/// Enables SGR button-and-wheel mouse tracking (`?1000h` + `?1006h`) without drag (`?1002h`)
/// or all-motion hover (`?1003h`) reporting, avoiding hover traffic and wakeups over SSH/PTY.
struct EnableButtonMouseCapture;

impl crossterm::Command for EnableButtonMouseCapture {
    fn write_ansi(&self, f: &mut impl std::fmt::Write) -> std::fmt::Result {
        f.write_str("\x1b[?1000h\x1b[?1006h")
    }

    #[cfg(windows)]
    fn execute_winapi(&self) -> io::Result<()> {
        event::EnableMouseCapture.execute_winapi()
    }

    #[cfg(windows)]
    fn is_ansi_code_supported(&self) -> bool {
        false
    }
}

/// Formats the terminal window title for `active_tab` (`"tach:<Tab>"`, falling back to `"tach"`).
fn format_terminal_title(active_tab: usize) -> String {
    match crate::ui::widgets::chrome::TAB_TITLES.get(active_tab) {
        Some(tab) => format!("{TERMINAL_TITLE}:{tab}"),
        None => TERMINAL_TITLE.to_string(),
    }
}

fn write_terminal_title(writer: &mut impl Write, title: &str) -> io::Result<()> {
    execute!(writer, SetTitle(title))
}

#[cfg(windows)]
static WIN_SAVED_TITLE: std::sync::Mutex<Option<Vec<u16>>> = std::sync::Mutex::new(None);

#[cfg(windows)]
fn read_win_console_title() -> Option<Vec<u16>> {
    // Win32 console titles are capped at 64 KiB (65,536 UTF-16 code units).
    const MAX_LEN: usize = 65_536;
    let mut cap = 1024usize;
    let mut last_partial: Option<Vec<u16>> = None;
    loop {
        let mut buf = vec![0u16; cap];
        // SAFETY: clears calling thread's last-error slot so `len == 0` distinguishes empty title vs error.
        unsafe {
            win_input::SetLastError(0);
        }
        // SAFETY: `buf` provides valid writable storage of `buf.len()` UTF-16 code units.
        let len = unsafe { win_input::GetConsoleTitleW(buf.as_mut_ptr(), buf.len() as u32) };
        if len == 0 {
            // SAFETY: reads calling thread's last-error slot set by `GetConsoleTitleW`.
            if unsafe { win_input::GetLastError() } == 0 {
                return Some(vec![0u16]);
            }
            return last_partial;
        }
        let n = len as usize;
        let keep = n.min(buf.len() - 1);
        buf.truncate(keep);
        buf.push(0);
        if n + 1 >= cap && cap < MAX_LEN {
            last_partial = Some(buf);
            cap = (cap * 2).min(MAX_LEN);
            continue;
        }
        return Some(buf);
    }
}

#[cfg(windows)]
fn save_win_console_title() {
    let title = read_win_console_title();
    let mut slot = WIN_SAVED_TITLE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *slot = title;
}

#[cfg(windows)]
fn restore_win_console_title(apply: bool) {
    let saved = WIN_SAVED_TITLE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if apply && let Some(title) = saved {
        // SAFETY: `title` is a valid NUL-terminated UTF-16 buffer for `SetConsoleTitleW`.
        unsafe {
            let _ = win_input::SetConsoleTitleW(title.as_ptr());
        }
    }
}

fn write_enter_terminal(
    writer: &mut impl Write,
    title: &str,
    title_pushed: &std::sync::atomic::AtomicBool,
) -> io::Result<()> {
    execute!(writer, EnterAlternateScreen)?;
    title_pushed.store(true, std::sync::atomic::Ordering::Release);
    execute!(writer, PushTerminalTitle, SetTitle(title))
}

fn write_restore_terminal(writer: &mut impl Write, pop_title: bool) -> io::Result<()> {
    let _ = writer.write_all(SYNC_END);
    if pop_title {
        execute!(
            writer,
            event::DisableMouseCapture,
            PopTerminalTitle,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        )?;
    } else {
        execute!(
            writer,
            event::DisableMouseCapture,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        )?;
    }
    writer.flush()
}

fn restore_terminal() {
    let mut stdout = io::stdout();
    let pop_title = TITLE_PUSHED.swap(false, std::sync::atomic::Ordering::AcqRel);
    #[cfg(windows)]
    restore_win_console_title(pop_title);
    let _ = write_restore_terminal(&mut stdout, pop_title);
    let _ = disable_raw_mode();
}

/// RAII guard restoring raw mode, mouse capture, title, cursor, and alternate screen unconditionally.
struct TerminalGuard;

impl TerminalGuard {
    fn enter_raw(title: &str) -> Result<Self> {
        enable_raw_mode()?;
        // Construct the guard before emitting setup sequences so any mid-entry failure
        // unwinds through `Drop` (`restore_terminal`), leaving raw mode, alternate screen,
        // and terminal title clean.
        let guard = Self;
        #[cfg(windows)]
        save_win_console_title();
        let mut stdout = io::stdout();
        write_enter_terminal(&mut stdout, title, &TITLE_PUSHED)?;
        Ok(guard)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

/// JSON wrapper emitted by `--json` and `--jsonl`.
#[derive(Debug, Serialize)]
struct HeadlessPayload<'a> {
    hardware: &'a StaticHardware,
    snapshot: &'a retch_sysinfo::LiveSnapshot,
}

/// Writes `bytes` to `writer` and flushes, returning `Ok(false)` on [`io::ErrorKind::BrokenPipe`]
/// so piped callers exit cleanly while all other I/O errors propagate.
pub fn write_checked(writer: &mut impl Write, bytes: &[u8]) -> io::Result<bool> {
    match writer.write_all(bytes).and_then(|()| writer.flush()) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(err) => Err(err),
    }
}

#[cfg(unix)]
fn is_fifo_fd(fd: libc::c_int) -> bool {
    // SAFETY: `st` is zeroed before `fstat` writes into it for open descriptor `fd`.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `st` points to valid writable `libc::stat` storage.
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return false;
    }
    (st.st_mode & libc::S_IFMT) == libc::S_IFIFO
}

#[cfg(unix)]
fn is_pipe_write_end_closed(fd: libc::c_int) -> bool {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLOUT,
        revents: 0,
    };
    // SAFETY: `pfd` is a valid single-element stack struct referencing open `fd`.
    let ready = unsafe { libc::poll(&mut pfd, 1, 0) };
    // Check only POLLHUP | POLLERR (never POLLNVAL, which macOS reports for `/dev/null`).
    ready > 0 && (pfd.revents & (libc::POLLHUP | libc::POLLERR)) != 0
}

fn sleep_or_pipe_closed(duration: Duration, check_pipe: bool) -> bool {
    if !check_pipe {
        std::thread::sleep(duration);
        return false;
    }
    let slice = Duration::from_millis(50);
    let mut remaining = duration;
    while !remaining.is_zero() {
        #[cfg(unix)]
        if is_pipe_write_end_closed(libc::STDOUT_FILENO) {
            return true;
        }
        let step = remaining.min(slice);
        std::thread::sleep(step);
        remaining = remaining.saturating_sub(step);
    }
    #[cfg(unix)]
    {
        is_pipe_write_end_closed(libc::STDOUT_FILENO)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Returns the pre-sample sleep duration for headless frame `emitted`, capping the initial
/// baseline warmup at 350 ms (matching `--json`) while subsequent frames wait the full `interval`.
fn headless_frame_delay(interval: Duration, emitted: u64) -> Duration {
    if emitted == 0 {
        interval.min(Duration::from_millis(350))
    } else {
        interval
    }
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
    let mut line_buf = Vec::with_capacity(4096);

    #[cfg(unix)]
    let stdout_is_pipe = is_fifo_fd(libc::STDOUT_FILENO);
    #[cfg(not(unix))]
    let stdout_is_pipe = false;

    if !jsonl {
        if sleep_or_pipe_closed(headless_frame_delay(interval, 0), stdout_is_pipe) {
            return Ok(());
        }
        let snap = collector.sample_masked(LiveMask::ALL);
        serde_json::to_writer(
            &mut line_buf,
            &HeadlessPayload {
                hardware: &hw,
                snapshot: &snap,
            },
        )?;
        line_buf.push(b'\n');
        let _ = write_checked(&mut out, &line_buf)?;
        return Ok(());
    }

    let mut emitted = 0u64;
    loop {
        if sleep_or_pipe_closed(headless_frame_delay(interval, emitted), stdout_is_pipe) {
            break;
        }
        let snap = collector.sample_masked(LiveMask::ALL);
        line_buf.clear();
        serde_json::to_writer(
            &mut line_buf,
            &HeadlessPayload {
                hardware: &hw,
                snapshot: &snap,
            },
        )?;
        line_buf.push(b'\n');
        if !write_checked(&mut out, &line_buf)? {
            break;
        }
        emitted = emitted.saturating_add(1);
        if count.is_some_and(|max| emitted >= max) {
            break;
        }
    }
    Ok(())
}

enum AppEvent {
    Input(Event),
    InputError(io::Error),
    #[cfg(unix)]
    InputClosed,
    Telemetry,
    ThemeSignal,
}

#[cfg(unix)]
static WINCH_PIPE_WR: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
#[cfg(unix)]
static WINCH_IN_FLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(unix)]
#[inline]
fn errno_ptr() -> Option<*mut libc::c_int> {
    #[cfg(any(
        target_os = "linux",
        target_os = "l4re",
        target_os = "emscripten",
        target_os = "dragonfly",
        target_os = "hurd",
        target_os = "redox"
    ))]
    // SAFETY: returns the calling thread's errno slot.
    return Some(unsafe { libc::__errno_location() });
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
    // SAFETY: returns the calling thread's errno slot.
    return Some(unsafe { libc::__error() });
    #[cfg(any(
        target_os = "android",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "cygwin",
        target_os = "nuttx"
    ))]
    // SAFETY: returns the calling thread's errno slot.
    return Some(unsafe { libc::__errno() });
    #[cfg(any(target_os = "solaris", target_os = "illumos"))]
    // SAFETY: returns the calling thread's errno slot.
    return Some(unsafe { libc::___errno() });
    #[cfg(not(any(
        target_os = "linux",
        target_os = "l4re",
        target_os = "emscripten",
        target_os = "dragonfly",
        target_os = "hurd",
        target_os = "redox",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "android",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "cygwin",
        target_os = "nuttx",
        target_os = "solaris",
        target_os = "illumos"
    )))]
    None
}

#[cfg(unix)]
extern "C" fn handle_sigwinch(_: libc::c_int) {
    // Pair `SeqCst` increment/load with `Drop`'s `SeqCst` store(-1)/load so `Drop` never closes
    // the wake pipe while any thread's `SIGWINCH` handler is still about to `write(2)` it.
    WINCH_IN_FLIGHT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let fd = WINCH_PIPE_WR.load(std::sync::atomic::Ordering::SeqCst);
    if fd >= 0 {
        let ep = errno_ptr();
        // SAFETY: `errno_ptr()` returns the calling thread's valid errno slot when `Some`.
        let saved_errno = ep.map(|p| unsafe { *p });
        let byte = b'R';
        // SAFETY: `write(2)` is async-signal-safe and `fd` remains open until `WINCH_IN_FLIGHT` drops to 0.
        unsafe {
            let _ = libc::write(fd, (&byte as *const u8).cast(), 1);
        }
        if let (Some(p), Some(err)) = (ep, saved_errno) {
            // SAFETY: restores the calling thread's errno saved before `write(2)`.
            unsafe {
                *p = err;
            }
        }
    }
    WINCH_IN_FLIGHT.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(unix)]
fn set_cloexec_nonblock(fd: libc::c_int) {
    // SAFETY: `fcntl(F_GETFD/F_SETFD/F_GETFL/F_SETFL)` operate on a valid owned pipe fd.
    unsafe {
        let fd_flags = libc::fcntl(fd, libc::F_GETFD);
        if fd_flags >= 0 {
            let _ = libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC);
        }
        let fl_flags = libc::fcntl(fd, libc::F_GETFL);
        if fl_flags >= 0 {
            let _ = libc::fcntl(fd, libc::F_SETFL, fl_flags | libc::O_NONBLOCK);
        }
    }
}

#[cfg(unix)]
fn create_wake_pipe() -> io::Result<(libc::c_int, libc::c_int)> {
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: `fds` is a writable 2-element `c_int` array for `pipe(2)`.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    set_cloexec_nonblock(fds[0]);
    set_cloexec_nonblock(fds[1]);
    Ok((fds[0], fds[1]))
}

#[cfg(unix)]
fn tty_hung_up(fd: libc::c_int) -> bool {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        // SAFETY: `pfd` is a valid initialized `pollfd` pointing at an open fd.
        let rc = unsafe { libc::poll(&mut pfd, 1, 0) };
        if rc < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return rc > 0 && pfd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0;
    }
}

#[cfg(unix)]
fn open_tty_fd() -> (Option<std::fs::File>, Option<libc::c_int>) {
    use std::os::unix::io::AsRawFd;
    // SAFETY: `isatty(STDIN_FILENO)` only queries the stdin fd without transferring ownership.
    if unsafe { libc::isatty(libc::STDIN_FILENO) == 1 } {
        (None, Some(libc::STDIN_FILENO))
    } else {
        let file = std::fs::OpenOptions::new().read(true).open("/dev/tty").ok();
        let fd = file.as_ref().map(AsRawFd::as_raw_fd);
        (file, fd)
    }
}

#[cfg(unix)]
fn drain_ready_events(tx: &std::sync::mpsc::Sender<AppEvent>, tty_fd: Option<libc::c_int>) -> bool {
    loop {
        if tty_fd.is_some_and(tty_hung_up) {
            let _ = tx.send(AppEvent::InputClosed);
            return false;
        }
        match event::poll(Duration::ZERO) {
            Ok(true) => match event::read() {
                Ok(ev) => {
                    if tx.send(AppEvent::Input(ev)).is_err() {
                        return false;
                    }
                }
                Err(err) => {
                    let _ = tx.send(AppEvent::InputError(err));
                    return false;
                }
            },
            Ok(false) => return true,
            Err(err) => {
                let _ = tx.send(AppEvent::InputError(err));
                return false;
            }
        }
    }
}

#[cfg(unix)]
fn poll_input_loop(
    tx: std::sync::mpsc::Sender<AppEvent>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    wake_rd: libc::c_int,
    _tty_file: Option<std::fs::File>,
    tty_fd: Option<libc::c_int>,
) {
    let Some(tty_fd) = tty_fd else {
        while !stop.load(std::sync::atomic::Ordering::Acquire) {
            match event::poll(Duration::from_millis(250)) {
                Ok(true) => {
                    if !drain_ready_events(&tx, None) {
                        return;
                    }
                }
                Ok(false) => {}
                Err(err) => {
                    let _ = tx.send(AppEvent::InputError(err));
                    return;
                }
            }
        }
        return;
    };

    let mut pfds = [
        libc::pollfd {
            fd: tty_fd,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: wake_rd,
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    let mut wake_buf = [0u8; 64];
    // Deliver any events crossterm already buffered during the `event::poll(Duration::ZERO)`
    // init call in `InputReaderGuard::spawn`; the raw tty fd will not report POLLIN for them.
    if !drain_ready_events(&tx, Some(tty_fd)) {
        return;
    }
    while !stop.load(std::sync::atomic::Ordering::Acquire) {
        pfds[0].revents = 0;
        pfds[1].revents = 0;
        // SAFETY: `pfds` points to 2 initialized `pollfd` entries with valid open fds.
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, -1) };
        if rc < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            let _ = tx.send(AppEvent::InputError(io::Error::last_os_error()));
            return;
        }
        if stop.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        if pfds[1].revents & libc::POLLIN != 0 {
            let mut saw_resize = false;
            loop {
                // SAFETY: `wake_rd` is an open non-blocking pipe read end and `wake_buf` is writable.
                let n =
                    unsafe { libc::read(wake_rd, wake_buf.as_mut_ptr().cast(), wake_buf.len()) };
                if n > 0 {
                    if wake_buf[..n as usize].contains(&b'R') {
                        saw_resize = true;
                    }
                } else {
                    break;
                }
            }
            if stop.load(std::sync::atomic::Ordering::Acquire) {
                return;
            }
            if saw_resize
                && let Ok((w, h)) = crossterm::terminal::size()
                && tx.send(AppEvent::Input(Event::Resize(w, h))).is_err()
            {
                return;
            }
        }
        if pfds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
            let _ = tx.send(AppEvent::InputClosed);
            return;
        }
        if pfds[0].revents & libc::POLLIN != 0 && !drain_ready_events(&tx, Some(tty_fd)) {
            return;
        }
    }
}

#[cfg(windows)]
struct SendHandle(*mut std::ffi::c_void);

// SAFETY: Win32 kernel handles (events, console input handles) are process-global and thread-safe.
#[cfg(windows)]
unsafe impl Send for SendHandle {}

#[cfg(windows)]
mod win_input {
    use std::ffi::c_void;

    pub(super) const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
    pub(super) const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;
    pub(super) const GENERIC_READ: u32 = 0x8000_0000;
    pub(super) const GENERIC_WRITE: u32 = 0x4000_0000;
    pub(super) const FILE_SHARE_READ: u32 = 0x0000_0001;
    pub(super) const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    pub(super) const OPEN_EXISTING: u32 = 3;
    pub(super) const WAIT_OBJECT_0: u32 = 0;
    pub(super) const WAIT_FAILED: u32 = u32::MAX;
    pub(super) const INFINITE: u32 = u32::MAX;

    #[link(name = "kernel32")]
    // SAFETY: Win32 kernel32 FFI signatures match the Windows SDK ABI.
    unsafe extern "system" {
        pub(super) fn CreateEventW(
            lp_event_attributes: *mut c_void,
            b_manual_reset: i32,
            b_initial_state: i32,
            lp_name: *const u16,
        ) -> *mut c_void;
        pub(super) fn SetEvent(h_event: *mut c_void) -> i32;
        pub(super) fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *mut c_void,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: *mut c_void,
        ) -> *mut c_void;
        pub(super) fn GetStdHandle(n_std_handle: u32) -> *mut c_void;
        pub(super) fn WaitForMultipleObjects(
            n_count: u32,
            lp_handles: *const *mut c_void,
            b_wait_all: i32,
            dw_milliseconds: u32,
        ) -> u32;
        pub(super) fn CloseHandle(h_object: *mut c_void) -> i32;
        pub(super) fn GetConsoleTitleW(lp_console_title: *mut u16, n_size: u32) -> u32;
        pub(super) fn SetConsoleTitleW(lp_console_title: *const u16) -> i32;
        pub(super) fn SetLastError(dw_err_code: u32);
        pub(super) fn GetLastError() -> u32;
    }

    pub(super) struct OwnedHandle {
        raw: *mut c_void,
        owned: bool,
    }

    // SAFETY: Win32 kernel handles are process-global and thread-safe.
    unsafe impl Send for OwnedHandle {}

    impl OwnedHandle {
        pub(super) fn raw(&self) -> *mut c_void {
            self.raw
        }

        pub(super) fn open_console_input() -> Option<Self> {
            let name: [u16; 7] = [
                u16::from(b'C'),
                u16::from(b'O'),
                u16::from(b'N'),
                u16::from(b'I'),
                u16::from(b'N'),
                u16::from(b'$'),
                0,
            ];
            // SAFETY: `name` is NUL-terminated UTF-16 `"CONIN$"` matching crossterm's input handle.
            let raw = unsafe {
                CreateFileW(
                    name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null_mut(),
                    OPEN_EXISTING,
                    0,
                    std::ptr::null_mut(),
                )
            };
            if !raw.is_null() && raw != INVALID_HANDLE_VALUE {
                return Some(Self { raw, owned: true });
            }
            // SAFETY: `STD_INPUT_HANDLE` is a constant selector; do not close the borrowed handle.
            let stdin_h = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
            if !stdin_h.is_null() && stdin_h != INVALID_HANDLE_VALUE {
                Some(Self {
                    raw: stdin_h,
                    owned: false,
                })
            } else {
                None
            }
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if self.owned && !self.raw.is_null() && self.raw != INVALID_HANDLE_VALUE {
                // SAFETY: `self.raw` is an exclusively owned handle opened by `CreateFileW`.
                unsafe {
                    let _ = CloseHandle(self.raw);
                }
            }
        }
    }
}

/// RAII guard owning the terminal input reader thread so it stops and joins before
/// [`TerminalGuard`] restores raw mode and leaves the alternate screen.
struct InputReaderGuard {
    stop: Arc<std::sync::atomic::AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
    #[cfg(unix)]
    wake_rd: libc::c_int,
    #[cfg(unix)]
    wake_wr: libc::c_int,
    #[cfg(unix)]
    old_sigwinch: Option<libc::sigaction>,
    #[cfg(windows)]
    stop_event: SendHandle,
}

impl InputReaderGuard {
    fn spawn(tx: std::sync::mpsc::Sender<AppEvent>) -> Result<Self> {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        #[cfg(unix)]
        {
            let (tty_file, tty_fd) = open_tty_fd();
            if tty_fd.is_some_and(tty_hung_up) {
                let _ = tx.send(AppEvent::InputClosed);
                return Ok(Self {
                    stop,
                    join: None,
                    wake_rd: -1,
                    wake_wr: -1,
                    old_sigwinch: None,
                });
            }
            // Force crossterm's lazy EventSource (and its SIGWINCH hook) to initialize before
            // installing our self-pipe handler so ours stays active and restores cleanly on drop.
            let _ = event::poll(Duration::ZERO);
            let (wake_rd, wake_wr) = create_wake_pipe()?;
            // SAFETY: `libc::sigaction` is a plain C struct where zero-initialization is valid
            // before populating `sa_sigaction`, `sa_flags`, and `sa_mask`.
            let mut old_sa: libc::sigaction = unsafe { std::mem::zeroed() };
            // SAFETY: same as above.
            let mut sa: libc::sigaction = unsafe { std::mem::zeroed() };
            sa.sa_sigaction = handle_sigwinch as *const () as libc::sighandler_t;
            sa.sa_flags = libc::SA_RESTART;
            // SAFETY: `sa.sa_mask` is a valid `sigset_t` field inside `sa`.
            unsafe {
                libc::sigemptyset(&mut sa.sa_mask);
            }
            WINCH_PIPE_WR.store(wake_wr, std::sync::atomic::Ordering::SeqCst);
            // SAFETY: `sa` and `old_sa` are valid `sigaction` structs for `SIGWINCH`.
            let old_sigwinch = if unsafe { libc::sigaction(libc::SIGWINCH, &sa, &mut old_sa) } == 0
            {
                Some(old_sa)
            } else {
                WINCH_PIPE_WR.store(-1, std::sync::atomic::Ordering::SeqCst);
                None
            };
            let spawn_res = std::thread::Builder::new()
                .name("tach-input".to_string())
                .spawn(move || poll_input_loop(tx, stop_bg, wake_rd, tty_file, tty_fd));
            match spawn_res {
                Ok(join) => Ok(Self {
                    stop,
                    join: Some(join),
                    wake_rd,
                    wake_wr,
                    old_sigwinch,
                }),
                Err(err) => {
                    if let Some(prev) = old_sigwinch {
                        // SAFETY: restores the previous `SIGWINCH` handler saved above.
                        unsafe {
                            libc::sigaction(libc::SIGWINCH, &prev, std::ptr::null_mut());
                        }
                    }
                    WINCH_PIPE_WR.store(-1, std::sync::atomic::Ordering::SeqCst);
                    while WINCH_IN_FLIGHT.load(std::sync::atomic::Ordering::SeqCst) != 0 {
                        std::hint::spin_loop();
                    }
                    // SAFETY: closes both owned pipe fds after any in-flight handler exits.
                    unsafe {
                        libc::close(wake_wr);
                        libc::close(wake_rd);
                    }
                    Err(err.into())
                }
            }
        }

        #[cfg(windows)]
        {
            // SAFETY: creates an anonymous manual-reset unsignaled event handle.
            let raw_event =
                unsafe { win_input::CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null()) };
            if raw_event.is_null() || raw_event == win_input::INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error().into());
            }
            let Some(in_handle) = win_input::OwnedHandle::open_console_input() else {
                let err = io::Error::last_os_error();
                // SAFETY: closes the newly created event handle on initialization failure.
                unsafe {
                    let _ = win_input::CloseHandle(raw_event);
                }
                return Err(err.into());
            };
            let stop_event_bg = SendHandle(raw_event);
            let spawn_res = std::thread::Builder::new()
                .name("tach-input".to_string())
                .spawn(move || {
                    let stop_ev = stop_event_bg;
                    let handles = [in_handle.raw(), stop_ev.0];
                    'outer: while !stop_bg.load(std::sync::atomic::Ordering::Acquire) {
                        // SAFETY: both handles remain open until after this thread exits and joins.
                        let wait = unsafe {
                            win_input::WaitForMultipleObjects(
                                handles.len() as u32,
                                handles.as_ptr(),
                                0,
                                win_input::INFINITE,
                            )
                        };
                        match wait {
                            win_input::WAIT_OBJECT_0 => {
                                while !stop_bg.load(std::sync::atomic::Ordering::Acquire) {
                                    match event::poll(Duration::ZERO) {
                                        Ok(true) => match event::read() {
                                            Ok(ev) => {
                                                if tx.send(AppEvent::Input(ev)).is_err() {
                                                    break 'outer;
                                                }
                                            }
                                            Err(err) => {
                                                let _ = tx.send(AppEvent::InputError(err));
                                                break 'outer;
                                            }
                                        },
                                        Ok(false) => break,
                                        Err(err) => {
                                            let _ = tx.send(AppEvent::InputError(err));
                                            break 'outer;
                                        }
                                    }
                                }
                            }
                            x if x == win_input::WAIT_OBJECT_0 + 1 => break,
                            win_input::WAIT_FAILED => {
                                let _ = tx.send(AppEvent::InputError(io::Error::last_os_error()));
                                break;
                            }
                            _ => {
                                let _ = tx.send(AppEvent::InputError(io::Error::other(
                                    "WaitForMultipleObjects returned unexpected status",
                                )));
                                break;
                            }
                        }
                    }
                });
            match spawn_res {
                Ok(join) => Ok(Self {
                    stop,
                    join: Some(join),
                    stop_event: SendHandle(raw_event),
                }),
                Err(err) => {
                    // SAFETY: thread failed to spawn, so `raw_event` is unreferenced.
                    unsafe {
                        let _ = win_input::CloseHandle(raw_event);
                    }
                    Err(err.into())
                }
            }
        }

        #[cfg(not(any(unix, windows)))]
        {
            let join = std::thread::Builder::new()
                .name("tach-input".to_string())
                .spawn(move || {
                    while !stop_bg.load(std::sync::atomic::Ordering::Acquire) {
                        match event::poll(Duration::from_millis(250)) {
                            Ok(true) => match event::read() {
                                Ok(ev) => {
                                    if tx.send(AppEvent::Input(ev)).is_err() {
                                        break;
                                    }
                                }
                                Err(err) => {
                                    let _ = tx.send(AppEvent::InputError(err));
                                    break;
                                }
                            },
                            Ok(false) => {}
                            Err(err) => {
                                let _ = tx.send(AppEvent::InputError(err));
                                break;
                            }
                        }
                    }
                })?;
            Ok(Self {
                stop,
                join: Some(join),
            })
        }
    }
}

impl Drop for InputReaderGuard {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        #[cfg(unix)]
        {
            if let Some(prev) = self.old_sigwinch.take() {
                // SAFETY: restores the previous `SIGWINCH` handler saved in `spawn`.
                unsafe {
                    libc::sigaction(libc::SIGWINCH, &prev, std::ptr::null_mut());
                }
            }
            WINCH_PIPE_WR.store(-1, std::sync::atomic::Ordering::SeqCst);
            while WINCH_IN_FLIGHT.load(std::sync::atomic::Ordering::SeqCst) != 0 {
                std::hint::spin_loop();
            }
            if self.wake_wr >= 0 {
                let byte = b'Q';
                // SAFETY: `wake_wr` stays open until after `join` finishes below.
                unsafe {
                    let _ = libc::write(self.wake_wr, (&byte as *const u8).cast(), 1);
                }
            }
        }
        #[cfg(windows)]
        // SAFETY: signals the stop event so `WaitForMultipleObjects` wakes immediately.
        unsafe {
            let _ = win_input::SetEvent(self.stop_event.0);
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        #[cfg(windows)]
        // SAFETY: `tach-input` has exited and joined, so `self.stop_event` is unreferenced.
        unsafe {
            let _ = win_input::CloseHandle(self.stop_event.0);
        }
        #[cfg(unix)]
        // SAFETY: `tach-input` has exited and `SIGWINCH` is restored, so both fds are unreferenced.
        unsafe {
            if self.wake_wr >= 0 {
                libc::close(self.wake_wr);
            }
            if self.wake_rd >= 0 {
                libc::close(self.wake_rd);
            }
        }
    }
}

/// Computes the steady-state braille wave redraw interval from actual horizontal dot velocity.
///
/// Keeps scale transitions snappy at `50 ms` and clamps steady scrolling to `50..=125 ms`.
pub(crate) fn wave_redraw_interval(
    active_tab: usize,
    term_cols: u16,
    history_cap: usize,
    interval_ms: u64,
    scale_transitioning: bool,
) -> Duration {
    if scale_transitioning {
        return Duration::from_millis(50);
    }
    let wave_cols = if matches!(active_tab, 0 | 3) {
        (term_cols / 2).max(10)
    } else {
        term_cols.max(10)
    };
    let dot_cols = f64::from(wave_cols) * 2.0;
    let span = history_cap.saturating_sub(3).max(1) as f64;
    let dots_per_sample = (dot_cols / span).max(0.01);
    let ms_per_dot = (interval_ms.max(1) as f64) / dots_per_sample;
    let target_ms = (ms_per_dot / 4.0).round() as u64;
    Duration::from_millis(target_ms.clamp(50, 125))
}

/// Returns the next event-loop sleep timeout, or `None` when the thread can block indefinitely.
pub(crate) fn compute_wait_timeout(
    now: Instant,
    last_draw: Instant,
    bar_animating: bool,
    wave_interval: Option<Duration>,
    toast_until: Option<Instant>,
    theme_deadline: Option<Instant>,
) -> Option<Duration> {
    let elapsed_since_draw = now.saturating_duration_since(last_draw);
    let anim_wait = if bar_animating {
        Some(Duration::from_millis(33).saturating_sub(elapsed_since_draw))
    } else {
        wave_interval.map(|d| d.saturating_sub(elapsed_since_draw))
    };
    let toast_wait = toast_until.map(|until| until.saturating_duration_since(now));
    let theme_wait = theme_deadline.map(|dl| dl.saturating_duration_since(now));
    [anim_wait, toast_wait, theme_wait]
        .into_iter()
        .flatten()
        .min()
}

/// Returns active animation schedules `(bar_animating, wave_interval)`, suppressing all
/// inter-sample timers when eco mode or the help modal is active.
pub(crate) fn active_animation_schedule(
    ui: &UiState,
    state: &TelemetryState,
    term_cols: u16,
    interval_ms: u64,
    now: Instant,
) -> (bool, Option<Duration>) {
    if ui.eco_mode || ui.show_help {
        return (false, None);
    }
    let scale_transitioning = !state.paused
        && matches!(ui.active_tab, 0 | 3)
        && state.history.is_scale_transitioning(now);
    let wave_scrolling = matches!(ui.active_tab, 0..=3) && state.scroll.is_scrolling(now);
    let wave_interval = (wave_scrolling || scale_transitioning).then(|| {
        wave_redraw_interval(
            ui.active_tab,
            term_cols,
            state.history.capacity(),
            interval_ms,
            scale_transitioning,
        )
    });
    let bar_animating = ui.bar_anims.has_active(now);
    (bar_animating, wave_interval)
}

const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(450);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct MouseOutcome {
    redraw: bool,
    quit: bool,
}

fn cycle_overview_gpu(ui: &mut UiState, state: &TelemetryState, now: Instant) -> bool {
    let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
    if gpus.len() <= 1 {
        return false;
    }
    match ui
        .overview_gpu
        .cycle_pin(gpus, &state.static_hw.gpus, ui.overview_gpu_pin.as_deref())
    {
        Some((idx, pin_token)) => {
            ui.overview_gpu_pin = Some(pin_token);
            ui.toast = Some((
                format!("Overview GPU: [{idx}] {}", gpus[idx].name),
                now + Duration::from_secs(2),
            ));
        }
        None => {
            ui.overview_gpu_pin = None;
            ui.toast = Some((
                "Overview GPU: Auto".to_string(),
                now + Duration::from_secs(2),
            ));
        }
    }
    true
}

fn reset_overview_gpu_pin(ui: &mut UiState, now: Instant) -> bool {
    if ui.overview_gpu_pin.is_none() {
        return false;
    }
    ui.overview_gpu_pin = None;
    ui.overview_gpu.reset_all();
    ui.toast = Some((
        "Overview GPU: Auto".to_string(),
        now + Duration::from_secs(2),
    ));
    true
}

fn jump_to_process_inspector(
    ui: &mut UiState,
    collector: &CollectorHandle,
    state: &TelemetryState,
    pid: u32,
) -> bool {
    let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
    let procs = state.snapshot.processes.as_deref().unwrap_or(&[]);
    if !procs.iter().any(|p| p.pid == pid) {
        return false;
    }
    switch_tab(ui, collector, 4);
    ui.proc_ui.filter_active = false;
    ui.proc_ui.reset_inspector_filter();
    let visible = build_display_rows(procs, gpus, &ui.proc_ui)
        .iter()
        .any(|r| r.proc.pid == pid);
    if !visible {
        if !ui.proc_ui.filter.is_empty() {
            ui.proc_ui.filter.clear();
        }
        expand_ancestors(pid, procs, &mut ui.proc_ui);
    }
    let Some(pos) = build_display_rows(procs, gpus, &ui.proc_ui)
        .iter()
        .position(|r| r.proc.pid == pid)
    else {
        return false;
    };
    ui.proc_ui.selected = pos;
    ui.proc_ui.selected_pid = Some(pid);
    ui.proc_ui.show_inspector = true;
    ui.proc_ui.inspector_scroll = 0;
    true
}

fn status_hitbox_key_code(key: &str) -> Option<KeyCode> {
    match key {
        "Esc/?/h/q" | "Esc/q" | "Esc" => Some(KeyCode::Esc),
        "Esc/i" | "i" => Some(KeyCode::Char('i')),
        "Enter" => Some(KeyCode::Enter),
        "Backspace" => Some(KeyCode::Backspace),
        "Space" | "PAUSED" => Some(KeyCode::Char(' ')),
        "m" | "STACKED" => Some(KeyCode::Char('m')),
        "G" => Some(KeyCode::Char('G')),
        "I" | "IRIX" => Some(KeyCode::Char('I')),
        "E" | "ECO" => Some(KeyCode::Char('E')),
        "r" => Some(KeyCode::Char('r')),
        "T" => Some(KeyCode::Char('T')),
        "/" => Some(KeyCode::Char('/')),
        "t" => Some(KeyCode::Char('t')),
        "s/r" | "s/R" => Some(KeyCode::Char('s')),
        "z/Z" => Some(KeyCode::Char('z')),
        "e" => Some(KeyCode::Char('e')),
        "v" => Some(KeyCode::Char('v')),
        "y" => Some(KeyCode::Char('y')),
        "K" => Some(KeyCode::Char('K')),
        "?" => Some(KeyCode::Char('?')),
        "q" => Some(KeyCode::Char('q')),
        _ => None,
    }
}

/// Launches the interactive TUI with dirty-driven animation-aware rendering and atomic DEC 2026 sync.
pub fn run_tui(cfg: AppConfig) -> Result<()> {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev_hook(info);
    }));

    let initial_tab = cfg
        .initial_tab
        .min(crate::ui::widgets::chrome::TAB_TITLES.len() - 1);
    let initial_title = format_terminal_title(initial_tab);
    let _guard = TerminalGuard::enter_raw(&initial_title)?;
    // Probe the terminal palette before enabling mouse capture or crossterm event polling so
    // OSC 4/10/11 replies never race with input handling. Only skip probing for CLI/env
    // NO_COLOR so toggling config `no_color = false` live restores the probed `none` palette.
    let terminal_palette = (!(cfg.theme_reload.cli_no_color || cfg.theme_reload.env_no_color))
        .then(probe_terminal_palette)
        .flatten();
    execute!(io::stdout(), EnableButtonMouseCapture)?;
    let backend = SyncCrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    // Clear via the backend directly instead of `Terminal::clear()` so ratatui 0.30
    // never stalls waiting on an `ESC[6n]` cursor-position report.
    terminal.backend_mut().clear()?;
    terminal.hide_cursor()?;
    terminal.backend_mut().flush()?;

    let mut interval_ms = cfg.interval_ms;
    let mut paused = false;
    let mut theme = cfg.resolved_theme;
    let mut custom_theme = cfg.custom_theme;
    let mut active_custom = custom_theme.is_some();
    let mut user_cycled_theme = false;
    let mut theme_reload = cfg.theme_reload;
    if !cfg.no_color && !active_custom && theme.id == ThemeId::None {
        theme = Theme::from_id_with_palette(ThemeId::None, terminal_palette.as_ref(), false);
    }
    let (event_tx, event_rx) = std::sync::mpsc::channel::<AppEvent>();
    let theme_tx = event_tx.clone();
    let mut theme_watcher = (!(theme_reload.cli_no_color || theme_reload.env_no_color))
        .then(|| {
            ThemeWatcher::new_with_wakeup(&theme_reload.watch_targets, move || {
                let _ = theme_tx.send(AppEvent::ThemeSignal);
            })
        })
        .flatten();
    let mut ui = UiState {
        active_tab: initial_tab,
        mirrored: cfg.mirrored,
        irix_mode: cfg.irix_mode,
        eco_mode: cfg.eco_mode,
        overview_gpu_pin: cfg.overview_gpu,
        io_ui: crate::ui::views::io::IoUiState {
            pinned_net: cfg.net_interface,
            pinned_disk: cfg.disk_device,
            ..Default::default()
        },
        proc_ui: crate::ui::views::processes::ProcessUiState {
            sort: cfg.process_sort,
            descending: cfg.process_sort_desc,
            tree_view: cfg.process_tree,
            show_gpu_col: cfg.process_sort == SortColumn::Gpu,
            ..Default::default()
        },
        ..UiState::default()
    };
    ui.bar_anims.set_instant(ui.eco_mode);

    let collector_tx = event_tx.clone();
    let collector = CollectorHandle::spawn_with_wakeup(
        Duration::from_millis(interval_ms),
        cfg.history_len,
        cfg.include_fuse,
        cfg.include_loopback,
        move || {
            let _ = collector_tx.send(AppEvent::Telemetry);
        },
    );
    collector.send(CollectorCommand::SetActiveTab(ui.active_tab));

    // Start terminal input reading only after palette probing and mouse capture setup
    // so OSC 4/10/11 replies never race with crossterm event reading. Declared after `_guard`
    // so the reader stops and joins before raw mode and the alternate screen are restored.
    let input_guard = InputReaderGuard::spawn(event_tx)?;

    let mut last_state: Option<Arc<TelemetryState>> = None;
    let mut term_cols = terminal.size().map(|s| s.width).unwrap_or(160);
    let mut needs_redraw = true;
    let mut last_draw = Instant::now();
    let mut had_active_toast = false;
    let mut last_title_tab = ui.active_tab;

    'main: loop {
        let now = Instant::now();
        let state = collector.latest();

        if let Some(ref mut watcher) = theme_watcher
            && watcher.poll_reload_ready(now)
        {
            match crate::config::reload_theme(&theme_reload) {
                Ok((new_resolved, new_custom, new_targets)) => {
                    watcher.clear_retry();
                    watcher.update_targets(&new_targets);
                    theme_reload.watch_targets = new_targets;
                    if apply_reloaded_theme(
                        &mut theme,
                        &mut custom_theme,
                        &mut active_custom,
                        user_cycled_theme,
                        new_resolved,
                        new_custom,
                        terminal_palette.as_ref(),
                    ) {
                        ui.toast = Some((
                            format!("Theme reloaded: {}", theme.display_name()),
                            now + Duration::from_secs(2),
                        ));
                        needs_redraw = true;
                    }
                }
                Err(_) => {
                    watcher.refresh_watches();
                    watcher.schedule_retry(now);
                }
            }
        }

        if last_state
            .as_ref()
            .is_none_or(|prev| !Arc::ptr_eq(prev, &state))
        {
            sync_inspect_target(&mut ui, &collector, &state);
            needs_redraw = true;
        }
        let toast_active = ui.toast.as_ref().is_some_and(|(_, until)| now < *until);
        if had_active_toast && !toast_active {
            ui.toast = None;
            needs_redraw = true;
        }

        let (bar_animating, wave_interval) =
            active_animation_schedule(&ui, &state, term_cols, interval_ms, now);
        let anim_interval = if bar_animating {
            Some(Duration::from_millis(33))
        } else {
            wave_interval
        };
        if anim_interval.is_some_and(|d| last_draw.elapsed() >= d) {
            needs_redraw = true;
        }

        if ui.active_tab != last_title_tab {
            let title = format_terminal_title(ui.active_tab);
            let _ = write_terminal_title(&mut io::stdout(), &title);
            last_title_tab = ui.active_tab;
        }

        if needs_redraw {
            terminal.draw(|frame| {
                let area = frame.area();
                term_cols = area.width;
                render_frame(frame.buffer_mut(), area, &state, &mut ui, &theme, now);
            })?;
            last_state = Some(Arc::clone(&state));
            had_active_toast = ui.toast.as_ref().is_some_and(|(_, until)| now < *until);
            last_draw = Instant::now();
            needs_redraw = false;
        }

        let now_after = Instant::now();
        let (next_bar, next_wave_interval) =
            active_animation_schedule(&ui, &state, term_cols, interval_ms, now_after);
        let toast_until = ui.toast.as_ref().map(|(_, until)| *until);
        let theme_deadline = theme_watcher.as_ref().and_then(ThemeWatcher::next_deadline);
        let wait = compute_wait_timeout(
            now_after,
            last_draw,
            next_bar,
            next_wave_interval,
            toast_until,
            theme_deadline,
        );

        let first = match wait {
            Some(d) => match event_rx.recv_timeout(d) {
                Ok(ev) => Some(ev),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break 'main,
            },
            None => match event_rx.recv() {
                Ok(ev) => Some(ev),
                Err(_) => break 'main,
            },
        };

        let mut next_ev = first;
        'events: while let Some(ev) = next_ev {
            match ev {
                AppEvent::Input(Event::Key(key)) => {
                    if key.kind == KeyEventKind::Press {
                        if handle_key(
                            key,
                            &mut ui,
                            &mut theme,
                            custom_theme.as_ref(),
                            &mut active_custom,
                            &mut user_cycled_theme,
                            terminal_palette.as_ref(),
                            &mut interval_ms,
                            &mut paused,
                            &collector,
                            &state,
                        ) {
                            break 'main;
                        }
                        if let Some(seq) = ui.pending_osc52.take() {
                            let mut out = io::stdout();
                            let _ = out.write_all(seq.as_bytes()).and_then(|()| out.flush());
                        }
                        sync_inspect_target(&mut ui, &collector, &state);
                        needs_redraw = true;
                    }
                }
                AppEvent::Input(Event::Mouse(mouse)) => {
                    let outcome = handle_mouse(
                        mouse,
                        &mut ui,
                        &mut theme,
                        custom_theme.as_ref(),
                        &mut active_custom,
                        &mut user_cycled_theme,
                        terminal_palette.as_ref(),
                        &mut interval_ms,
                        &mut paused,
                        &collector,
                        &state,
                        Instant::now(),
                    );
                    if outcome.quit {
                        break 'main;
                    }
                    if let Some(seq) = ui.pending_osc52.take() {
                        let mut out = io::stdout();
                        let _ = out.write_all(seq.as_bytes()).and_then(|()| out.flush());
                    }
                    if outcome.redraw {
                        sync_inspect_target(&mut ui, &collector, &state);
                        needs_redraw = true;
                    }
                }
                AppEvent::Input(Event::Resize(w, _)) => {
                    term_cols = w;
                    needs_redraw = true;
                    break 'events;
                }
                AppEvent::Input(_) | AppEvent::Telemetry | AppEvent::ThemeSignal => {}
                #[cfg(unix)]
                AppEvent::InputClosed => break 'main,
                AppEvent::InputError(err) => return Err(err.into()),
            }
            next_ev = event_rx.try_recv().ok();
        }
    }

    drop(input_guard);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_key(
    key: KeyEvent,
    ui: &mut UiState,
    theme: &mut Theme,
    custom_theme: Option<&Theme>,
    active_custom: &mut bool,
    user_cycled_theme: &mut bool,
    terminal_palette: Option<&TerminalPalette>,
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

    // Live filter text input mode for env & sockets inside Process Inspector.
    if ui.active_tab == 4 && ui.proc_ui.show_inspector && ui.proc_ui.inspector_filter_active {
        match key.code {
            KeyCode::Esc => ui.proc_ui.reset_inspector_filter(),
            KeyCode::Enter => ui.proc_ui.inspector_filter_active = false,
            KeyCode::Backspace => {
                ui.proc_ui.inspector_filter.pop();
            }
            KeyCode::Char(c) => ui.proc_ui.inspector_filter.push(c),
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

    if key.modifiers.contains(KeyModifiers::CONTROL) {
        match key.code {
            KeyCode::Char('u') => {
                if ui.active_tab == 4 && ui.proc_ui.show_inspector {
                    let step = (ui.proc_ui.inspector_area.height / 2).max(4) as usize;
                    ui.proc_ui.scroll_to_env = false;
                    ui.proc_ui.inspector_scroll = ui.proc_ui.inspector_scroll.saturating_sub(step);
                } else if ui.active_tab == 4 {
                    ui.proc_ui.selected = ui.proc_ui.selected.saturating_sub(10);
                    ui.proc_ui.selected_pid = None;
                } else if ui.active_tab == 2 && ui.gpu_ui.has_processes() {
                    ui.gpu_ui.selected = ui.gpu_ui.selected.saturating_sub(10);
                    ui.gpu_ui.selected_pid = None;
                } else if ui.active_tab == 3 {
                    ui.io_ui.ensure_scrollable_focus();
                    ui.io_ui.scroll_pane(ui.io_ui.focused, -5);
                } else if ui.active_tab == 5 {
                    ui.sensors_scroll = ui.sensors_scroll.saturating_sub(10);
                }
                return false;
            }
            KeyCode::Char('d') => {
                if ui.active_tab == 4 && ui.proc_ui.show_inspector {
                    let step = (ui.proc_ui.inspector_area.height / 2).max(4) as usize;
                    ui.proc_ui.scroll_to_env = false;
                    ui.proc_ui.inspector_scroll = ui.proc_ui.inspector_scroll.saturating_add(step);
                } else if ui.active_tab == 4 {
                    ui.proc_ui.selected = ui.proc_ui.selected.saturating_add(10);
                    ui.proc_ui.selected_pid = None;
                } else if ui.active_tab == 2 && ui.gpu_ui.has_processes() {
                    ui.gpu_ui.selected = ui.gpu_ui.selected.saturating_add(10);
                    ui.gpu_ui.selected_pid = None;
                } else if ui.active_tab == 3 {
                    ui.io_ui.ensure_scrollable_focus();
                    ui.io_ui.scroll_pane(ui.io_ui.focused, 5);
                } else if ui.active_tab == 5 {
                    ui.sensors_scroll = ui.sensors_scroll.saturating_add(10);
                }
                return false;
            }
            _ => {}
        }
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
            *user_cycled_theme = true;
            cycle_theme(theme, custom_theme, active_custom, terminal_palette);
            ui.toast = Some((
                format!("Theme: {}", theme.display_name()),
                Instant::now() + Duration::from_secs(2),
            ));
        }
        KeyCode::Char('I') => {
            ui.irix_mode = !ui.irix_mode;
            let cores = state.logical_cores();
            let msg = if ui.irix_mode {
                format!("CPU% scale: per-core Irix (max {}%)", cores * 100)
            } else {
                "CPU% scale: total CPU (0–100%)".to_string()
            };
            ui.toast = Some((msg, Instant::now() + Duration::from_secs(2)));
        }
        KeyCode::Char('E') => {
            ui.eco_mode = !ui.eco_mode;
            ui.bar_anims.set_instant(ui.eco_mode);
            let msg = if ui.eco_mode {
                format!("Eco mode: on ({interval_ms} ms updates)")
            } else {
                "Eco mode: off (smooth animations)".to_string()
            };
            ui.toast = Some((msg, Instant::now() + Duration::from_secs(2)));
        }
        KeyCode::Char('m') if matches!(ui.active_tab, 0 | 3) => {
            ui.mirrored = !ui.mirrored;
        }
        KeyCode::Char('G') if ui.active_tab == 0 => {
            let _ = cycle_overview_gpu(ui, state, Instant::now());
        }
        KeyCode::Esc if ui.active_tab == 0 && ui.overview_gpu_pin.is_some() => {
            let _ = reset_overview_gpu_pin(ui, Instant::now());
        }
        KeyCode::Char('n') if ui.active_tab == 3 => {
            let msg = match ui.io_ui.cycle_pinned_net() {
                Some(name) => format!("Net wave: {name}"),
                None => "Net wave: All interfaces".to_string(),
            };
            ui.toast = Some((msg, Instant::now() + Duration::from_secs(2)));
        }
        KeyCode::Char('d') if ui.active_tab == 3 => {
            let msg = match ui.io_ui.cycle_pinned_disk() {
                Some(name) => format!("Disk wave: {name}"),
                None => "Disk wave: All devices".to_string(),
            };
            ui.toast = Some((msg, Instant::now() + Duration::from_secs(2)));
        }
        KeyCode::Esc
            if ui.active_tab == 3
                && (ui.io_ui.pinned_net.is_some() || ui.io_ui.pinned_disk.is_some()) =>
        {
            ui.io_ui.pinned_net = None;
            ui.io_ui.pinned_disk = None;
            ui.toast = Some((
                "I/O waves: All devices".to_string(),
                Instant::now() + Duration::from_secs(2),
            ));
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
        KeyCode::Char('R') if ui.active_tab == 2 && ui.gpu_ui.has_processes() => {
            ui.gpu_ui.toggle_sort_order();
        }
        KeyCode::Esc
            if ui.active_tab == 4
                && ui.proc_ui.show_inspector
                && !ui.proc_ui.inspector_filter.is_empty() =>
        {
            ui.proc_ui.reset_inspector_filter();
        }
        KeyCode::Esc | KeyCode::Char('i') | KeyCode::Enter
            if ui.active_tab == 4 && ui.proc_ui.show_inspector =>
        {
            ui.proc_ui.show_inspector = false;
            ui.proc_ui.inspector_scroll = 0;
            ui.proc_ui.reset_env_view();
            ui.proc_ui.reset_inspector_filter();
        }
        KeyCode::Char('/') if ui.active_tab == 4 && ui.proc_ui.show_inspector => {
            ui.proc_ui.inspector_filter_active = true;
        }
        KeyCode::Char(c @ ('y' | 'Y')) if ui.active_tab == 4 && ui.proc_ui.show_inspector => {
            if let Some(procs) = state.snapshot.processes.as_deref() {
                let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
                let rows = build_display_rows(procs, gpus, &ui.proc_ui);
                let sel = ui
                    .proc_ui
                    .selected_pid
                    .and_then(|pid| rows.iter().find(|r| r.proc.pid == pid))
                    .or_else(|| rows.get(ui.proc_ui.selected));
                if let Some(row) = sel {
                    let p = row.proc;
                    let detail = state.inspected_detail.as_ref().filter(|d| {
                        d.pid == p.pid
                            && d.start_id == p.start_id
                            && state
                                .inspected_target
                                .is_none_or(|t| t == (p.pid, p.start_id))
                    });
                    let full = c == 'Y';
                    let text = build_inspector_yank_text(p, detail, full);
                    ui.pending_osc52 = Some(format_osc52_clipboard(&text));
                    let msg = if full {
                        format!("Copied summary for PID {} (OSC 52)", p.pid)
                    } else {
                        format!("Copied command for PID {} (OSC 52)", p.pid)
                    };
                    ui.toast = Some((msg, Instant::now() + Duration::from_secs(2)));
                }
            }
        }
        KeyCode::Char('e') if ui.active_tab == 4 && ui.proc_ui.show_inspector => {
            if ui.proc_ui.show_env {
                ui.proc_ui.reset_env_view();
            } else {
                ui.proc_ui.show_env = true;
                ui.proc_ui.reveal_env_secrets = false;
                ui.proc_ui.scroll_to_env = true;
            }
        }
        KeyCode::Char('v')
            if ui.active_tab == 4 && ui.proc_ui.show_inspector && ui.proc_ui.show_env =>
        {
            ui.proc_ui.reveal_env_secrets = !ui.proc_ui.reveal_env_secrets;
        }
        KeyCode::Esc if ui.active_tab == 4 && !ui.proc_ui.filter.is_empty() => {
            ui.proc_ui.filter.clear();
        }
        KeyCode::Char('/') if ui.active_tab == 4 && !ui.proc_ui.show_inspector => {
            ui.proc_ui.filter_active = true;
        }
        KeyCode::Char('t') if ui.active_tab == 4 && !ui.proc_ui.show_inspector => {
            ui.proc_ui.tree_view = !ui.proc_ui.tree_view;
        }
        KeyCode::Char('z')
            if ui.active_tab == 4
                && !ui.proc_ui.show_inspector
                && ui.proc_ui.tree_view
                && ui.proc_ui.filter.trim().is_empty() =>
        {
            if let Some(procs) = state.snapshot.processes.as_deref() {
                let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
                if let Some((pid, collapsed)) =
                    toggle_collapse_selected(procs, gpus, &mut ui.proc_ui)
                {
                    let verb = if collapsed { "Collapsed" } else { "Expanded" };
                    ui.toast = Some((
                        format!("{verb} PID {pid}"),
                        Instant::now() + Duration::from_secs(2),
                    ));
                }
            }
        }
        KeyCode::Char('Z')
            if ui.active_tab == 4
                && !ui.proc_ui.show_inspector
                && ui.proc_ui.tree_view
                && ui.proc_ui.filter.trim().is_empty() =>
        {
            if let Some(procs) = state.snapshot.processes.as_deref() {
                let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
                let had_collapsed = ui.proc_ui.collapsed_pids.iter().any(|&pid| {
                    procs
                        .iter()
                        .any(|p| p.ppid == pid && p.ppid != p.pid && p.ppid != 0)
                });
                let collapsed = toggle_collapse_all(procs, gpus, &mut ui.proc_ui);
                let msg = if collapsed {
                    "Collapsed all subtrees"
                } else if had_collapsed {
                    "Expanded all subtrees"
                } else {
                    "No collapsible subtrees"
                };
                ui.toast = Some((msg.to_string(), Instant::now() + Duration::from_secs(2)));
            }
        }
        KeyCode::Char('s') | KeyCode::Char('>') if ui.active_tab == 4 => {
            ui.proc_ui.cycle_sort();
        }
        KeyCode::Char('s') | KeyCode::Char('>')
            if ui.active_tab == 2 && ui.gpu_ui.has_processes() =>
        {
            ui.gpu_ui.cycle_sort();
        }
        KeyCode::Char('S') | KeyCode::Char('<') if ui.active_tab == 4 => {
            ui.proc_ui.cycle_sort_prev();
        }
        KeyCode::Char('S') | KeyCode::Char('<')
            if ui.active_tab == 2 && ui.gpu_ui.has_processes() =>
        {
            ui.gpu_ui.cycle_sort_prev();
        }
        KeyCode::Char('c') if ui.active_tab == 4 => {
            ui.proc_ui.select_sort(SortColumn::Cpu);
        }
        KeyCode::Char('g') if ui.active_tab == 4 => {
            ui.proc_ui.select_sort(SortColumn::Gpu);
        }
        KeyCode::Char('M') if ui.active_tab == 4 => {
            ui.proc_ui.select_sort(SortColumn::Memory);
        }
        KeyCode::Char('p') if ui.active_tab == 4 => {
            ui.proc_ui.select_sort(SortColumn::Pid);
        }
        KeyCode::Char('u') if ui.active_tab == 4 => {
            ui.proc_ui.select_sort(SortColumn::User);
        }
        KeyCode::Char('U') if ui.active_tab == 4 => {
            ui.proc_ui.select_sort(SortColumn::Uptime);
        }
        KeyCode::Char('n') if ui.active_tab == 4 => {
            ui.proc_ui.select_sort(SortColumn::Name);
        }
        KeyCode::Char('d') if ui.active_tab == 4 => {
            ui.proc_ui.select_sort(SortColumn::DiskIo);
        }
        KeyCode::Char('i') | KeyCode::Enter if ui.active_tab == 4 => {
            let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
            let has_rows = state
                .snapshot
                .processes
                .as_deref()
                .is_some_and(|p| !build_display_rows(p, gpus, &ui.proc_ui).is_empty());
            if has_rows {
                ui.proc_ui.show_inspector = true;
                ui.proc_ui.inspector_scroll = 0;
            }
        }
        KeyCode::Char('i') | KeyCode::Enter if ui.active_tab == 2 && ui.gpu_ui.has_processes() => {
            let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
            let procs = state.snapshot.processes.as_deref().unwrap_or(&[]);
            if let Some(pid) = selected_gpu_proc_pid(gpus, procs, &state.static_hw.gpus, &ui.gpu_ui)
            {
                let _ = jump_to_process_inspector(ui, collector, state, pid);
            }
        }
        KeyCode::Enter if matches!(ui.active_tab, 0 | 1) => {
            switch_tab(ui, collector, 4);
        }
        KeyCode::Char('K') | KeyCode::Char('x') if ui.active_tab == 4 => {
            if let Some(procs) = state.snapshot.processes.as_deref() {
                let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
                let rows = build_display_rows(procs, gpus, &ui.proc_ui);
                if let Some(row) = rows.get(ui.proc_ui.selected) {
                    ui.proc_ui.signal_modal =
                        Some((row.proc.pid, row.proc.start_id, row.proc.name.clone(), 0));
                }
            }
        }
        KeyCode::Up | KeyCode::Char('k') => {
            if ui.active_tab == 4 && ui.proc_ui.show_inspector {
                ui.proc_ui.scroll_to_env = false;
                ui.proc_ui.inspector_scroll = ui.proc_ui.inspector_scroll.saturating_sub(1);
            } else if ui.active_tab == 4 {
                ui.proc_ui.selected = ui.proc_ui.selected.saturating_sub(1);
                ui.proc_ui.selected_pid = None;
            } else if ui.active_tab == 2 && ui.gpu_ui.has_processes() {
                ui.gpu_ui.selected = ui.gpu_ui.selected.saturating_sub(1);
                ui.gpu_ui.selected_pid = None;
            } else if ui.active_tab == 3 {
                ui.io_ui.ensure_scrollable_focus();
                ui.io_ui.scroll_pane(ui.io_ui.focused, -1);
            } else if ui.active_tab == 5 {
                ui.sensors_scroll = ui.sensors_scroll.saturating_sub(1);
            }
        }
        KeyCode::Down | KeyCode::Char('j') => {
            if ui.active_tab == 4 && ui.proc_ui.show_inspector {
                ui.proc_ui.scroll_to_env = false;
                ui.proc_ui.inspector_scroll = ui.proc_ui.inspector_scroll.saturating_add(1);
            } else if ui.active_tab == 4 {
                ui.proc_ui.selected = ui.proc_ui.selected.saturating_add(1);
                ui.proc_ui.selected_pid = None;
            } else if ui.active_tab == 2 && ui.gpu_ui.has_processes() {
                ui.gpu_ui.selected = ui.gpu_ui.selected.saturating_add(1);
                ui.gpu_ui.selected_pid = None;
            } else if ui.active_tab == 3 {
                ui.io_ui.ensure_scrollable_focus();
                ui.io_ui.scroll_pane(ui.io_ui.focused, 1);
            } else if ui.active_tab == 5 {
                ui.sensors_scroll = ui.sensors_scroll.saturating_add(1);
            }
        }
        KeyCode::Left => {
            if ui.active_tab == 4 && ui.proc_ui.show_inspector {
                step_inspected_process(ui, state, -1);
            } else if ui.active_tab == 4 {
                ui.proc_ui.cycle_sort_prev();
            } else if ui.active_tab == 2 && ui.gpu_ui.has_processes() {
                ui.gpu_ui.cycle_sort_prev();
            } else if ui.active_tab == 3 {
                ui.io_ui.focus_prev();
            }
        }
        KeyCode::Char('[') => {
            if ui.active_tab == 4 && ui.proc_ui.show_inspector {
                step_inspected_process(ui, state, -1);
            } else if ui.active_tab == 3 {
                ui.io_ui.focus_prev();
            }
        }
        KeyCode::Right => {
            if ui.active_tab == 4 && ui.proc_ui.show_inspector {
                step_inspected_process(ui, state, 1);
            } else if ui.active_tab == 4 {
                ui.proc_ui.cycle_sort();
            } else if ui.active_tab == 2 && ui.gpu_ui.has_processes() {
                ui.gpu_ui.cycle_sort();
            } else if ui.active_tab == 3 {
                ui.io_ui.focus_next();
            }
        }
        KeyCode::Char(']') => {
            if ui.active_tab == 4 && ui.proc_ui.show_inspector {
                step_inspected_process(ui, state, 1);
            } else if ui.active_tab == 3 {
                ui.io_ui.focus_next();
            }
        }
        KeyCode::PageUp => {
            if ui.active_tab == 4 && ui.proc_ui.show_inspector {
                let step = ui.proc_ui.inspector_area.height.saturating_sub(2).max(4) as usize;
                ui.proc_ui.scroll_to_env = false;
                ui.proc_ui.inspector_scroll = ui.proc_ui.inspector_scroll.saturating_sub(step);
            } else if ui.active_tab == 4 {
                ui.proc_ui.selected = ui.proc_ui.selected.saturating_sub(10);
                ui.proc_ui.selected_pid = None;
            } else if ui.active_tab == 2 && ui.gpu_ui.has_processes() {
                ui.gpu_ui.selected = ui.gpu_ui.selected.saturating_sub(10);
                ui.gpu_ui.selected_pid = None;
            } else if ui.active_tab == 3 {
                ui.io_ui.ensure_scrollable_focus();
                ui.io_ui.scroll_pane(ui.io_ui.focused, -5);
            } else if ui.active_tab == 5 {
                ui.sensors_scroll = ui.sensors_scroll.saturating_sub(10);
            }
        }
        KeyCode::PageDown => {
            if ui.active_tab == 4 && ui.proc_ui.show_inspector {
                let step = ui.proc_ui.inspector_area.height.saturating_sub(2).max(4) as usize;
                ui.proc_ui.scroll_to_env = false;
                ui.proc_ui.inspector_scroll = ui.proc_ui.inspector_scroll.saturating_add(step);
            } else if ui.active_tab == 4 {
                ui.proc_ui.selected = ui.proc_ui.selected.saturating_add(10);
                ui.proc_ui.selected_pid = None;
            } else if ui.active_tab == 2 && ui.gpu_ui.has_processes() {
                ui.gpu_ui.selected = ui.gpu_ui.selected.saturating_add(10);
                ui.gpu_ui.selected_pid = None;
            } else if ui.active_tab == 3 {
                ui.io_ui.ensure_scrollable_focus();
                ui.io_ui.scroll_pane(ui.io_ui.focused, 5);
            } else if ui.active_tab == 5 {
                ui.sensors_scroll = ui.sensors_scroll.saturating_add(10);
            }
        }
        KeyCode::Home => {
            if ui.active_tab == 4 && ui.proc_ui.show_inspector {
                ui.proc_ui.scroll_to_env = false;
                ui.proc_ui.inspector_scroll = 0;
            } else if ui.active_tab == 4 {
                ui.proc_ui.selected = 0;
                ui.proc_ui.scroll = 0;
                ui.proc_ui.selected_pid = None;
            } else if ui.active_tab == 2 && ui.gpu_ui.has_processes() {
                ui.gpu_ui.selected = 0;
                ui.gpu_ui.scroll = 0;
                ui.gpu_ui.selected_pid = None;
            } else if ui.active_tab == 3 {
                ui.io_ui.ensure_scrollable_focus();
                ui.io_ui.scroll_pane_to(ui.io_ui.focused, 0);
            } else if ui.active_tab == 5 {
                ui.sensors_scroll = 0;
            }
        }
        KeyCode::End => {
            if ui.active_tab == 4 && ui.proc_ui.show_inspector {
                ui.proc_ui.scroll_to_env = false;
                ui.proc_ui.inspector_scroll = usize::MAX;
            } else if ui.active_tab == 4 {
                ui.proc_ui.selected = usize::MAX;
                ui.proc_ui.selected_pid = None;
            } else if ui.active_tab == 2 && ui.gpu_ui.has_processes() {
                ui.gpu_ui.selected = usize::MAX;
                ui.gpu_ui.selected_pid = None;
            } else if ui.active_tab == 3 {
                ui.io_ui.ensure_scrollable_focus();
                ui.io_ui.scroll_pane_to(ui.io_ui.focused, usize::MAX);
            } else if ui.active_tab == 5 {
                ui.sensors_scroll = usize::MAX;
            }
        }
        _ => {}
    }
    false
}

fn step_inspected_process(ui: &mut UiState, state: &TelemetryState, delta: isize) {
    let Some(procs) = state.snapshot.processes.as_deref() else {
        return;
    };
    let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
    let rows = build_display_rows(procs, gpus, &ui.proc_ui);
    if rows.is_empty() {
        return;
    }
    let max_idx = rows.len() - 1;
    let cur = ui
        .proc_ui
        .selected_pid
        .and_then(|pid| rows.iter().position(|r| r.proc.pid == pid))
        .unwrap_or_else(|| ui.proc_ui.selected.min(max_idx));
    let next = if delta < 0 {
        cur.saturating_sub(delta.unsigned_abs())
    } else {
        cur.saturating_add(delta as usize).min(max_idx)
    };
    if next != cur {
        ui.proc_ui.selected = next;
        ui.proc_ui.selected_pid = Some(rows[next].proc.pid);
        ui.proc_ui.inspector_scroll = 0;
        ui.proc_ui.reset_env_view();
        ui.proc_ui.reset_inspector_filter();
    }
}

fn rect_contains(rect: Rect, col: u16, row: u16) -> bool {
    rect.width > 0
        && rect.height > 0
        && col >= rect.x
        && col < rect.right()
        && row >= rect.y
        && row < rect.bottom()
}

#[allow(clippy::too_many_arguments)]
fn handle_mouse(
    mouse: MouseEvent,
    ui: &mut UiState,
    theme: &mut Theme,
    custom_theme: Option<&Theme>,
    active_custom: &mut bool,
    user_cycled_theme: &mut bool,
    terminal_palette: Option<&TerminalPalette>,
    interval_ms: &mut u64,
    paused: &mut bool,
    collector: &CollectorHandle,
    state: &TelemetryState,
    now: Instant,
) -> MouseOutcome {
    let redraw = |changed: bool| MouseOutcome {
        redraw: changed,
        quit: false,
    };

    // Priority 1 — clickable status bar hints and active mode chips.
    let filter_typing = ui.active_tab == 4
        && (ui.proc_ui.filter_active
            || (ui.proc_ui.show_inspector && ui.proc_ui.inspector_filter_active));
    if mouse.kind == MouseEventKind::Down(MouseButton::Left)
        && let Some(code) = ui.status_hitboxes.iter().find_map(|hit| {
            (mouse.row == hit.row && mouse.column >= hit.x_start && mouse.column < hit.x_end)
                .then(|| status_hitbox_key_code(hit.key))
                .flatten()
                .filter(|code| {
                    !filter_typing
                        || matches!(code, KeyCode::Enter | KeyCode::Backspace | KeyCode::Esc)
                })
        })
    {
        ui.last_row_click = None;
        let quit = handle_key(
            KeyEvent::new(code, KeyModifiers::NONE),
            ui,
            theme,
            custom_theme,
            active_custom,
            user_cycled_theme,
            terminal_palette,
            interval_ms,
            paused,
            collector,
            state,
        );
        return MouseOutcome { redraw: true, quit };
    }

    // Priority 2 — active modals consume all remaining mouse events.
    if let Some((pid, start_id, name, sig_idx)) = ui.proc_ui.signal_modal.clone() {
        return match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if rect_contains(ui.proc_ui.signal_list_area, mouse.column, mouse.row) {
                    let next = (mouse.row - ui.proc_ui.signal_list_area.y) as usize;
                    if next < SIGNALS.len() {
                        ui.proc_ui.signal_modal = Some((pid, start_id, name, next));
                        return redraw(true);
                    }
                    redraw(false)
                } else if !rect_contains(ui.proc_ui.signal_modal_area, mouse.column, mouse.row) {
                    ui.proc_ui.signal_modal = None;
                    redraw(true)
                } else {
                    redraw(false)
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                ui.proc_ui.signal_modal = None;
                redraw(true)
            }
            MouseEventKind::ScrollUp => {
                let next = sig_idx.saturating_sub(1);
                ui.proc_ui.signal_modal = Some((pid, start_id, name, next));
                redraw(true)
            }
            MouseEventKind::ScrollDown => {
                let next = (sig_idx + 1).min(SIGNALS.len().saturating_sub(1));
                ui.proc_ui.signal_modal = Some((pid, start_id, name, next));
                redraw(true)
            }
            _ => redraw(false),
        };
    }
    if ui.show_help {
        return match mouse.kind {
            MouseEventKind::Down(MouseButton::Left | MouseButton::Right) => {
                ui.show_help = false;
                redraw(true)
            }
            _ => redraw(false),
        };
    }

    // Priority 3 — top 2-row tab bar clicks and scroll-wheel tab cycling.
    if mouse.row <= 1 {
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                for hit in &ui.tab_hitboxes {
                    if (mouse.row == hit.row || mouse.row == hit.row + 1)
                        && mouse.column >= hit.x_start
                        && mouse.column < hit.x_end
                    {
                        let idx = hit.index;
                        ui.last_row_click = None;
                        switch_tab(ui, collector, idx);
                        return redraw(true);
                    }
                }
            }
            MouseEventKind::ScrollUp => {
                ui.last_row_click = None;
                switch_tab(ui, collector, (ui.active_tab + 5) % 6);
                return redraw(true);
            }
            MouseEventKind::ScrollDown => {
                ui.last_row_click = None;
                switch_tab(ui, collector, (ui.active_tab + 1) % 6);
                return redraw(true);
            }
            _ => {}
        }
    }

    // Priority 4 — per-tab content.
    match mouse.kind {
        MouseEventKind::Down(MouseButton::Left) => match ui.active_tab {
            0 => {
                if rect_contains(ui.overview_ui.gpu_area, mouse.column, mouse.row) {
                    return redraw(cycle_overview_gpu(ui, state, now));
                }
                if rect_contains(ui.overview_ui.top_procs_area, mouse.column, mouse.row) {
                    let row = (mouse.row - ui.overview_ui.top_procs_area.y) as usize;
                    if let Some(&pid) = ui.overview_ui.top_procs_pids.get(row) {
                        ui.last_row_click = None;
                        return redraw(jump_to_process_inspector(ui, collector, state, pid));
                    }
                    return redraw(false);
                }
                if rect_contains(
                    ui.overview_ui.top_procs_header_area,
                    mouse.column,
                    mouse.row,
                ) {
                    ui.last_row_click = None;
                    switch_tab(ui, collector, 4);
                    return redraw(true);
                }
                redraw(false)
            }
            1 => {
                if rect_contains(ui.cpu_ui.top_procs_area, mouse.column, mouse.row) {
                    let row = (mouse.row - ui.cpu_ui.top_procs_area.y) as usize;
                    if let Some(&pid) = ui.cpu_ui.top_procs_pids.get(row) {
                        ui.last_row_click = None;
                        return redraw(jump_to_process_inspector(ui, collector, state, pid));
                    }
                    return redraw(false);
                }
                if rect_contains(ui.cpu_ui.top_procs_header_area, mouse.column, mouse.row) {
                    ui.last_row_click = None;
                    switch_tab(ui, collector, 4);
                    return redraw(true);
                }
                redraw(false)
            }
            2 if ui.gpu_ui.has_processes() => {
                if ui.gpu_ui.header_row > 0 && mouse.row == ui.gpu_ui.header_row {
                    if let Some(col) = gpu_header_click_sort(
                        mouse.column,
                        ui.gpu_ui.table_area.x,
                        ui.gpu_ui.multi_gpu,
                        ui.gpu_ui.show_cpu_col,
                    ) {
                        ui.last_row_click = None;
                        ui.gpu_ui.select_sort(col);
                        return redraw(true);
                    }
                    return redraw(false);
                }
                if rect_contains(ui.gpu_ui.table_area, mouse.column, mouse.row) {
                    let clicked = ui.gpu_ui.scroll + (mouse.row - ui.gpu_ui.table_area.y) as usize;
                    if clicked >= ui.gpu_ui.total_rows {
                        return redraw(false);
                    }
                    let is_double = ui.last_row_click.is_some_and(|(tab, row, at)| {
                        tab == 2
                            && row == clicked
                            && now.saturating_duration_since(at) <= DOUBLE_CLICK_WINDOW
                    });
                    ui.gpu_ui.selected = clicked;
                    ui.gpu_ui.selected_pid = None;
                    if is_double {
                        ui.last_row_click = None;
                        let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
                        let procs = state.snapshot.processes.as_deref().unwrap_or(&[]);
                        if let Some(pid) =
                            selected_gpu_proc_pid(gpus, procs, &state.static_hw.gpus, &ui.gpu_ui)
                        {
                            let _ = jump_to_process_inspector(ui, collector, state, pid);
                        }
                    } else {
                        ui.last_row_click = Some((2, clicked, now));
                    }
                    return redraw(true);
                }
                redraw(false)
            }
            3 => {
                if rect_contains(ui.io_ui.net_header_area, mouse.column, mouse.row) {
                    let msg = match ui.io_ui.cycle_pinned_net() {
                        Some(name) => format!("Net wave: {name}"),
                        None => "Net wave: All interfaces".to_string(),
                    };
                    ui.toast = Some((msg, now + Duration::from_secs(2)));
                    redraw(true)
                } else if rect_contains(ui.io_ui.disk_header_area, mouse.column, mouse.row) {
                    let msg = match ui.io_ui.cycle_pinned_disk() {
                        Some(name) => format!("Disk wave: {name}"),
                        None => "Disk wave: All devices".to_string(),
                    };
                    ui.toast = Some((msg, now + Duration::from_secs(2)));
                    redraw(true)
                } else if rect_contains(ui.io_ui.net_list_area, mouse.column, mouse.row) {
                    ui.io_ui.focused = IoPane::Interfaces;
                    let rel_row = (mouse.row - ui.io_ui.net_list_area.y) as usize;
                    let hit = if !ui.io_ui.net_row_slots.is_empty() {
                        ui.io_ui.net_row_slots.get(rel_row).cloned().flatten()
                    } else {
                        let visible = (ui.io_ui.net_list_area.height / 2).max(1) as usize;
                        let slot = rel_row / 2;
                        if slot < visible {
                            ui.io_ui.net_names.get(ui.io_ui.net_scroll + slot).cloned()
                        } else {
                            None
                        }
                    };
                    if let Some(name) = hit {
                        let msg = match ui.io_ui.toggle_pin_net(name) {
                            Some(n) => format!("Net wave: {n}"),
                            None => "Net wave: All interfaces".to_string(),
                        };
                        ui.toast = Some((msg, now + Duration::from_secs(2)));
                    }
                    redraw(true)
                } else if rect_contains(ui.io_ui.net_area, mouse.column, mouse.row) {
                    ui.io_ui.focused = IoPane::Interfaces;
                    redraw(true)
                } else if rect_contains(ui.io_ui.disk_list_area, mouse.column, mouse.row) {
                    ui.io_ui.focused = IoPane::Devices;
                    let idx =
                        ui.io_ui.disk_scroll + (mouse.row - ui.io_ui.disk_list_area.y) as usize;
                    if let Some(name) = ui.io_ui.disk_names.get(idx).cloned() {
                        let msg = match ui.io_ui.toggle_pin_disk(name) {
                            Some(d) => format!("Disk wave: {d}"),
                            None => "Disk wave: All devices".to_string(),
                        };
                        ui.toast = Some((msg, now + Duration::from_secs(2)));
                    }
                    redraw(true)
                } else if rect_contains(ui.io_ui.disk_area, mouse.column, mouse.row) {
                    ui.io_ui.focused = IoPane::Devices;
                    redraw(true)
                } else if rect_contains(ui.io_ui.fs_area, mouse.column, mouse.row) {
                    ui.io_ui.focused = IoPane::Filesystems;
                    redraw(true)
                } else {
                    redraw(false)
                }
            }
            4 if ui.proc_ui.show_inspector => {
                if rect_contains(ui.proc_ui.inspector_close_area, mouse.column, mouse.row) {
                    ui.proc_ui.show_inspector = false;
                    ui.proc_ui.inspector_scroll = 0;
                    ui.proc_ui.reset_env_view();
                    ui.proc_ui.reset_inspector_filter();
                    return redraw(true);
                }
                if !ui.proc_ui.inspector_filter_active
                    && !ui.proc_ui.inspector_filter.is_empty()
                    && rect_contains(ui.proc_ui.filter_bar_area, mouse.column, mouse.row)
                {
                    ui.proc_ui.reset_inspector_filter();
                    return redraw(true);
                }
                if ui.proc_ui.inspector_env_header_row == Some(mouse.row)
                    && rect_contains(ui.proc_ui.inspector_area, mouse.column, mouse.row)
                {
                    if ui.proc_ui.show_env
                        && ui
                            .proc_ui
                            .inspector_env_reveal_range
                            .is_some_and(|(xs, xe)| mouse.column >= xs && mouse.column < xe)
                    {
                        ui.proc_ui.reveal_env_secrets = !ui.proc_ui.reveal_env_secrets;
                    } else if ui.proc_ui.show_env {
                        ui.proc_ui.reset_env_view();
                    } else {
                        ui.proc_ui.show_env = true;
                        ui.proc_ui.reveal_env_secrets = false;
                        ui.proc_ui.scroll_to_env = true;
                    }
                    return redraw(true);
                }
                if rect_contains(ui.proc_ui.table_area, mouse.column, mouse.row) {
                    let clicked =
                        ui.proc_ui.scroll + (mouse.row - ui.proc_ui.table_area.y) as usize;
                    if let Some(procs) = state.snapshot.processes.as_deref() {
                        let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
                        let rows = build_display_rows(procs, gpus, &ui.proc_ui);
                        if clicked >= rows.len() {
                            return redraw(false);
                        }
                        ui.proc_ui.selected = clicked;
                        ui.proc_ui.selected_pid = Some(rows[clicked].proc.pid);
                    } else {
                        ui.proc_ui.selected = clicked;
                        ui.proc_ui.selected_pid = None;
                    }
                    return redraw(true);
                }
                redraw(false)
            }
            4 => {
                if !ui.proc_ui.filter_active
                    && !ui.proc_ui.filter.is_empty()
                    && rect_contains(ui.proc_ui.filter_bar_area, mouse.column, mouse.row)
                {
                    ui.proc_ui.filter.clear();
                    return redraw(true);
                }
                if mouse.row == ui.proc_ui.header_row {
                    if let Some(col) = header_click_sort(
                        mouse.column,
                        ui.proc_ui.table_area.x,
                        ui.proc_ui.show_gpu_col,
                    ) {
                        ui.last_row_click = None;
                        ui.proc_ui.select_sort(col);
                        return redraw(true);
                    }
                    return redraw(false);
                }
                let area = ui.proc_ui.table_area;
                if area.height > 0 && mouse.row >= area.y && mouse.row < area.bottom() {
                    let clicked = ui.proc_ui.scroll + (mouse.row - area.y) as usize;
                    let procs = state.snapshot.processes.as_deref();
                    let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
                    let rows = procs.map(|p| build_display_rows(p, gpus, &ui.proc_ui));
                    if let Some(ref rows) = rows
                        && clicked >= rows.len()
                    {
                        return redraw(false);
                    }
                    let is_double = ui.last_row_click.is_some_and(|(tab, row, at)| {
                        tab == 4
                            && row == clicked
                            && now.saturating_duration_since(at) <= DOUBLE_CLICK_WINDOW
                    });
                    ui.proc_ui.selected = clicked;
                    ui.proc_ui.selected_pid = rows.as_ref().map(|r| r[clicked].proc.pid);
                    if is_double && rows.as_ref().is_some_and(|r| !r.is_empty()) {
                        ui.last_row_click = None;
                        ui.proc_ui.show_inspector = true;
                        ui.proc_ui.inspector_scroll = 0;
                    } else {
                        ui.last_row_click = Some((4, clicked, now));
                    }
                    return redraw(true);
                }
                redraw(false)
            }
            _ => redraw(false),
        },
        MouseEventKind::Down(MouseButton::Right) => match ui.active_tab {
            0 => {
                if rect_contains(ui.overview_ui.gpu_area, mouse.column, mouse.row) {
                    return redraw(reset_overview_gpu_pin(ui, now));
                }
                if rect_contains(ui.overview_ui.net_header_area, mouse.column, mouse.row)
                    && ui.io_ui.pinned_net.is_some()
                {
                    ui.io_ui.pinned_net = None;
                    ui.toast = Some((
                        "Net wave: All interfaces".to_string(),
                        now + Duration::from_secs(2),
                    ));
                    return redraw(true);
                }
                if rect_contains(ui.overview_ui.disk_header_area, mouse.column, mouse.row)
                    && ui.io_ui.pinned_disk.is_some()
                {
                    ui.io_ui.pinned_disk = None;
                    ui.toast = Some((
                        "Disk wave: All devices".to_string(),
                        now + Duration::from_secs(2),
                    ));
                    return redraw(true);
                }
                redraw(false)
            }
            3 => {
                if (rect_contains(ui.io_ui.net_header_area, mouse.column, mouse.row)
                    || rect_contains(ui.io_ui.net_area, mouse.column, mouse.row))
                    && ui.io_ui.pinned_net.is_some()
                {
                    ui.io_ui.pinned_net = None;
                    ui.toast = Some((
                        "Net wave: All interfaces".to_string(),
                        now + Duration::from_secs(2),
                    ));
                    return redraw(true);
                }
                if (rect_contains(ui.io_ui.disk_header_area, mouse.column, mouse.row)
                    || rect_contains(ui.io_ui.disk_area, mouse.column, mouse.row))
                    && ui.io_ui.pinned_disk.is_some()
                {
                    ui.io_ui.pinned_disk = None;
                    ui.toast = Some((
                        "Disk wave: All devices".to_string(),
                        now + Duration::from_secs(2),
                    ));
                    return redraw(true);
                }
                redraw(false)
            }
            4 if ui.proc_ui.show_inspector => {
                if !ui.proc_ui.inspector_filter.is_empty() {
                    ui.proc_ui.reset_inspector_filter();
                } else {
                    ui.proc_ui.show_inspector = false;
                    ui.proc_ui.inspector_scroll = 0;
                    ui.proc_ui.reset_env_view();
                    ui.proc_ui.reset_inspector_filter();
                }
                redraw(true)
            }
            4 => {
                if !ui.proc_ui.filter.is_empty()
                    && rect_contains(ui.proc_ui.filter_bar_area, mouse.column, mouse.row)
                {
                    ui.proc_ui.filter.clear();
                    ui.proc_ui.filter_active = false;
                    return redraw(true);
                }
                if ui.proc_ui.tree_view
                    && ui.proc_ui.filter.trim().is_empty()
                    && rect_contains(ui.proc_ui.table_area, mouse.column, mouse.row)
                    && let Some(procs) = state.snapshot.processes.as_deref()
                {
                    let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
                    let rows = build_display_rows(procs, gpus, &ui.proc_ui);
                    let clicked =
                        ui.proc_ui.scroll + (mouse.row - ui.proc_ui.table_area.y) as usize;
                    if clicked >= rows.len() {
                        return redraw(false);
                    }
                    let target_idx = if rows[clicked].has_children {
                        Some(clicked)
                    } else {
                        let ppid = rows[clicked].proc.ppid;
                        if ppid != 0 && ppid != rows[clicked].proc.pid {
                            rows.iter()
                                .position(|r| r.proc.pid == ppid && r.has_children)
                        } else {
                            None
                        }
                    };
                    let Some(target_idx) = target_idx else {
                        return redraw(false);
                    };
                    ui.proc_ui.selected = target_idx;
                    ui.proc_ui.selected_pid = Some(rows[target_idx].proc.pid);
                    if let Some((pid, collapsed)) =
                        toggle_collapse_selected(procs, gpus, &mut ui.proc_ui)
                    {
                        let verb = if collapsed { "Collapsed" } else { "Expanded" };
                        ui.toast =
                            Some((format!("{verb} PID {pid}"), now + Duration::from_secs(2)));
                        return redraw(true);
                    }
                }
                redraw(false)
            }
            _ => redraw(false),
        },
        MouseEventKind::ScrollUp => match ui.active_tab {
            2 if ui.gpu_ui.has_processes() => {
                ui.gpu_ui.selected = ui.gpu_ui.selected.saturating_sub(3);
                ui.gpu_ui.selected_pid = None;
                redraw(true)
            }
            3 => {
                if rect_contains(ui.io_ui.net_area, mouse.column, mouse.row) {
                    ui.io_ui.focused = IoPane::Interfaces;
                    ui.io_ui.scroll_pane(IoPane::Interfaces, -1);
                    redraw(true)
                } else if rect_contains(ui.io_ui.disk_area, mouse.column, mouse.row) {
                    ui.io_ui.focused = IoPane::Devices;
                    ui.io_ui.scroll_pane(IoPane::Devices, -2);
                    redraw(true)
                } else if rect_contains(ui.io_ui.fs_area, mouse.column, mouse.row) {
                    ui.io_ui.focused = IoPane::Filesystems;
                    ui.io_ui.scroll_pane(IoPane::Filesystems, -2);
                    redraw(true)
                } else {
                    redraw(false)
                }
            }
            4 if ui.proc_ui.show_inspector => {
                if rect_contains(ui.proc_ui.table_area, mouse.column, mouse.row) {
                    step_inspected_process(ui, state, -1);
                    redraw(true)
                } else if ui.proc_ui.inspector_area.height > 0 {
                    ui.proc_ui.scroll_to_env = false;
                    ui.proc_ui.inspector_scroll = ui.proc_ui.inspector_scroll.saturating_sub(2);
                    redraw(true)
                } else {
                    redraw(false)
                }
            }
            4 => {
                ui.proc_ui.selected = ui.proc_ui.selected.saturating_sub(3);
                ui.proc_ui.selected_pid = None;
                redraw(true)
            }
            5 => {
                ui.sensors_scroll = ui.sensors_scroll.saturating_sub(2);
                redraw(true)
            }
            _ => redraw(false),
        },
        MouseEventKind::ScrollDown => match ui.active_tab {
            2 if ui.gpu_ui.has_processes() => {
                ui.gpu_ui.selected = ui.gpu_ui.selected.saturating_add(3);
                ui.gpu_ui.selected_pid = None;
                redraw(true)
            }
            3 => {
                if rect_contains(ui.io_ui.net_area, mouse.column, mouse.row) {
                    ui.io_ui.focused = IoPane::Interfaces;
                    ui.io_ui.scroll_pane(IoPane::Interfaces, 1);
                    redraw(true)
                } else if rect_contains(ui.io_ui.disk_area, mouse.column, mouse.row) {
                    ui.io_ui.focused = IoPane::Devices;
                    ui.io_ui.scroll_pane(IoPane::Devices, 2);
                    redraw(true)
                } else if rect_contains(ui.io_ui.fs_area, mouse.column, mouse.row) {
                    ui.io_ui.focused = IoPane::Filesystems;
                    ui.io_ui.scroll_pane(IoPane::Filesystems, 2);
                    redraw(true)
                } else {
                    redraw(false)
                }
            }
            4 if ui.proc_ui.show_inspector => {
                if rect_contains(ui.proc_ui.table_area, mouse.column, mouse.row) {
                    step_inspected_process(ui, state, 1);
                    redraw(true)
                } else if ui.proc_ui.inspector_area.height > 0 {
                    ui.proc_ui.scroll_to_env = false;
                    ui.proc_ui.inspector_scroll = ui.proc_ui.inspector_scroll.saturating_add(2);
                    redraw(true)
                } else {
                    redraw(false)
                }
            }
            4 => {
                ui.proc_ui.selected = ui.proc_ui.selected.saturating_add(3);
                ui.proc_ui.selected_pid = None;
                redraw(true)
            }
            5 => {
                ui.sensors_scroll = ui.sensors_scroll.saturating_add(2);
                redraw(true)
            }
            _ => redraw(false),
        },
        _ => redraw(false),
    }
}

fn apply_reloaded_theme(
    theme: &mut Theme,
    custom_theme: &mut Option<Theme>,
    active_custom: &mut bool,
    user_cycled_theme: bool,
    new_resolved: Theme,
    new_custom: Option<Theme>,
    terminal_palette: Option<&TerminalPalette>,
) -> bool {
    let no_color = new_resolved.no_color;
    *custom_theme = new_custom.map(|c| if no_color { c.into_monochrome() } else { c });

    let next_theme = if *active_custom {
        if let Some(ref c) = *custom_theme {
            c.clone()
        } else {
            *active_custom = false;
            Theme::from_id_with_palette(new_resolved.id, terminal_palette, no_color)
        }
    } else if !user_cycled_theme {
        if let Some(ref c) = *custom_theme {
            *active_custom = true;
            c.clone()
        } else {
            Theme::from_id_with_palette(new_resolved.id, terminal_palette, no_color)
        }
    } else if no_color != theme.no_color {
        Theme::from_id_with_palette(theme.id, terminal_palette, no_color)
    } else {
        return false;
    };

    if next_theme != *theme {
        *theme = next_theme;
        true
    } else {
        false
    }
}

fn cycle_theme(
    theme: &mut Theme,
    custom_theme: Option<&Theme>,
    active_custom: &mut bool,
    terminal_palette: Option<&TerminalPalette>,
) {
    let default_id = ThemeId::default();
    let no_color = theme.no_color;
    if *active_custom {
        *active_custom = false;
        *theme = Theme::from_id_with_palette(default_id, terminal_palette, no_color);
    } else {
        let next = theme.id.next();
        if next == default_id
            && let Some(custom) = custom_theme
        {
            *active_custom = true;
            *theme = if no_color {
                custom.clone().into_monochrome()
            } else {
                custom.clone()
            };
        } else {
            *theme = Theme::from_id_with_palette(next, terminal_palette, no_color);
        }
    }
}

fn switch_tab(ui: &mut UiState, collector: &CollectorHandle, idx: usize) {
    let next = idx.min(5);
    if next != 4 {
        ui.proc_ui.filter_active = false;
        ui.proc_ui.show_inspector = false;
        ui.proc_ui.inspector_scroll = 0;
        ui.proc_ui.reset_env_view();
        ui.proc_ui.reset_inspector_filter();
    }
    ui.active_tab = next;
    collector.send(CollectorCommand::SetActiveTab(ui.active_tab));
}

fn sync_inspect_target(ui: &mut UiState, collector: &CollectorHandle, state: &TelemetryState) {
    let desired = if ui.active_tab == 4 && ui.proc_ui.show_inspector {
        state.snapshot.processes.as_deref().and_then(|procs| {
            let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
            let rows = build_display_rows(procs, gpus, &ui.proc_ui);
            if let Some(pid) = ui.proc_ui.selected_pid
                && let Some(r) = rows.iter().find(|r| r.proc.pid == pid)
            {
                return Some((r.proc.pid, r.proc.start_id));
            }
            rows.get(ui.proc_ui.selected.min(rows.len().saturating_sub(1)))
                .map(|r| (r.proc.pid, r.proc.start_id))
        })
    } else {
        None
    };
    if desired != ui.proc_ui.last_inspect_target {
        let prev = ui.proc_ui.last_inspect_target;
        ui.proc_ui.last_inspect_target = desired;
        ui.proc_ui.reset_env_view();
        ui.proc_ui.reset_inspector_filter();
        if prev.is_some() && desired.is_some() {
            ui.proc_ui.inspector_scroll = 0;
        }
        collector.send(CollectorCommand::SetInspectTarget(desired));
    }
    let desired_env = if ui.proc_ui.show_env { desired } else { None };
    if desired_env != ui.proc_ui.last_env_target {
        ui.proc_ui.last_env_target = desired_env;
        collector.send(CollectorCommand::SetEnvTarget(desired_env));
    }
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

    #[test]
    fn cycle_theme_visits_builtins_and_custom_theme() {
        let mut theme = Theme::from_id(ThemeId::default(), false);
        let mut active_custom = false;
        let mut seen = vec![theme.display_name().to_string()];
        for _ in 0..ThemeId::ALL.len() {
            cycle_theme(&mut theme, None, &mut active_custom, None);
            seen.push(theme.display_name().to_string());
        }
        assert_eq!(seen.len(), ThemeId::ALL.len() + 1);
        assert!(seen.contains(&"catppuccin-mocha".to_string()));
        assert_eq!(seen.last().map(String::as_str), Some("none"));

        let custom = Theme::with_overrides(
            Theme::from_id(ThemeId::Nord, false),
            &crate::ui::theme::ColorOverrides {
                name: Some("noctalia".to_string()),
                accent: Some("#123456".to_string()),
                ..Default::default()
            },
            None,
            false,
        )
        .unwrap();
        let mut cur = custom.clone();
        let mut in_custom = true;
        cycle_theme(&mut cur, Some(&custom), &mut in_custom, None);
        assert!(!in_custom);
        assert_eq!(cur.display_name(), "none");
        for _ in 0..ThemeId::ALL.len() {
            cycle_theme(&mut cur, Some(&custom), &mut in_custom, None);
        }
        assert!(in_custom);
        assert_eq!(cur.display_name(), "noctalia");

        // Cycling with a probed terminal palette upgrades `none` to RGB while keeping `ansi` raw.
        let mut pal = TerminalPalette {
            fg: Some((0xf2, 0xf4, 0xf8)),
            bg: Some((0x00, 0x00, 0x00)),
            ansi: [None; 16],
        };
        pal.ansi[4] = Some((0x33, 0xb1, 0xff));
        pal.ansi[6] = Some((0x3d, 0xdb, 0xd9));
        let mut probed = Theme::from_id_with_palette(ThemeId::Everforest, Some(&pal), false);
        let mut in_custom_pal = false;
        cycle_theme(&mut probed, None, &mut in_custom_pal, Some(&pal));
        assert_eq!(probed.id, ThemeId::Ansi);
        assert_eq!(probed.accent, ratatui::style::Color::Cyan);
        assert_eq!(probed.cpu, ratatui::style::Color::Blue);
        cycle_theme(&mut probed, None, &mut in_custom_pal, Some(&pal));
        assert_eq!(probed.id, ThemeId::None);
        assert_eq!(probed.accent, ratatui::style::Color::Rgb(0x3d, 0xdb, 0xd9));
        assert_eq!(probed.cpu, ratatui::style::Color::Rgb(0x33, 0xb1, 0xff));
    }

    #[test]
    fn write_checked_ignores_broken_pipe_and_propagates_other_errors() {
        struct FailWriter {
            write_err: Option<io::ErrorKind>,
            flush_err: Option<io::ErrorKind>,
        }
        impl Write for FailWriter {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                if let Some(kind) = self.write_err {
                    return Err(io::Error::from(kind));
                }
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                if let Some(kind) = self.flush_err {
                    return Err(io::Error::from(kind));
                }
                Ok(())
            }
        }

        let mut ok = Vec::new();
        assert!(write_checked(&mut ok, b"hi\n").unwrap());
        assert_eq!(ok, b"hi\n");

        let mut bp_write = FailWriter {
            write_err: Some(io::ErrorKind::BrokenPipe),
            flush_err: None,
        };
        assert!(!write_checked(&mut bp_write, b"hi\n").unwrap());

        let mut bp_flush = FailWriter {
            write_err: None,
            flush_err: Some(io::ErrorKind::BrokenPipe),
        };
        assert!(!write_checked(&mut bp_flush, b"hi\n").unwrap());

        let mut perm = FailWriter {
            write_err: Some(io::ErrorKind::PermissionDenied),
            flush_err: None,
        };
        assert_eq!(
            write_checked(&mut perm, b"hi\n").unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_pipe_helpers_detect_fifo_and_closed_reader() {
        let mut fds = [0 as libc::c_int; 2];
        // SAFETY: `fds` is a valid 2-element array for `pipe(2)`.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let read_fd = fds[0];
        let write_fd = fds[1];
        assert!(is_fifo_fd(write_fd));
        assert!(!is_pipe_write_end_closed(write_fd));
        // SAFETY: closing our own freshly opened pipe read end.
        unsafe { libc::close(read_fd) };
        assert!(is_pipe_write_end_closed(write_fd));
        // SAFETY: closing our own freshly opened pipe write end.
        unsafe { libc::close(write_fd) };
    }

    #[test]
    fn headless_frame_delay_caps_initial_warmup_and_keeps_interval() {
        assert_eq!(
            headless_frame_delay(Duration::from_millis(5000), 0),
            Duration::from_millis(350)
        );
        assert_eq!(
            headless_frame_delay(Duration::from_millis(200), 0),
            Duration::from_millis(200)
        );
        assert_eq!(
            headless_frame_delay(Duration::from_millis(5000), 1),
            Duration::from_millis(5000)
        );
    }

    fn key_event(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn test_state_with_procs(procs: Vec<retch_sysinfo::ProcessSnapshot>) -> TelemetryState {
        let mut snap = retch_sysinfo::LiveSnapshot::default();
        snap.processes = Some(procs);
        TelemetryState {
            static_hw: Arc::new(StaticHardware::detect()),
            snapshot: snap,
            history: crate::history::TelemetryHistory::new(30),
            scroll: crate::history::GraphScroll::new(Duration::from_secs(1)),
            last_sample_at: Instant::now(),
            sample_interval: Duration::from_secs(1),
            sample_count: 1,
            paused: false,
            inspected_target: None,
            inspected_detail: None,
            inspected_history: crate::collector::InspectedHistory::new(),
            inspected_env_target: None,
            inspected_env: crate::collector::InspectedEnv::Closed,
        }
    }

    fn mk_proc_fixture(pid: u32, name: &str, cpu: f32) -> retch_sysinfo::ProcessSnapshot {
        serde_json::from_value(serde_json::json!({
            "pid": pid, "ppid": 1, "uid": 1000, "user": "alice", "name": name,
            "cmdline": format!("/usr/bin/{name}"), "state": "Running",
            "cpu_pct": cpu, "mem_rss_bytes": 1024, "mem_virt_bytes": 2048,
            "mem_pct": 0.5, "disk_read_bytes_per_sec": null, "disk_write_bytes_per_sec": null,
            "threads": 1, "nice": 0, "uptime_secs": 10, "start_id": pid as u64 * 10
        }))
        .expect("process fixture")
    }

    #[test]
    fn inspector_scrolls_vertically_switches_horizontally_and_sorts() {
        let collector = CollectorHandle::spawn(Duration::from_secs(60), 30, false, false);
        let state = test_state_with_procs(vec![
            mk_proc_fixture(10, "alpha", 50.0),
            mk_proc_fixture(20, "beta", 20.0),
            mk_proc_fixture(30, "gamma", 5.0),
        ]);
        let mut ui = UiState {
            active_tab: 4,
            ..Default::default()
        };
        ui.proc_ui.show_inspector = true;
        ui.proc_ui.inspector_area = Rect::new(0, 5, 120, 12);
        let mut theme = Theme::from_id(ThemeId::default(), false);
        let mut active_custom = false;
        let mut user_cycled_theme = false;
        let mut interval_ms = 1000u64;
        let mut paused = false;

        let mut send = |ui: &mut UiState, code: KeyCode, mods: KeyModifiers| {
            handle_key(
                key_event(code, mods),
                ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
            );
        };

        // Vertical keys scroll inspector without changing selected process.
        send(&mut ui, KeyCode::Down, KeyModifiers::NONE);
        send(&mut ui, KeyCode::Char('j'), KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.inspector_scroll, 2);
        assert_eq!(ui.proc_ui.selected, 0);

        send(&mut ui, KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(ui.proc_ui.inspector_scroll, 8);
        assert_eq!(ui.proc_ui.sort, SortColumn::Cpu);

        send(&mut ui, KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!(ui.proc_ui.inspector_scroll, 2);
        assert_eq!(ui.proc_ui.sort, SortColumn::Cpu);

        send(&mut ui, KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.inspector_scroll, 12);
        send(&mut ui, KeyCode::PageUp, KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.inspector_scroll, 2);
        send(&mut ui, KeyCode::End, KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.inspector_scroll, usize::MAX);
        send(&mut ui, KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.inspector_scroll, 0);

        // Horizontal keys switch process and reset inspector scroll.
        ui.proc_ui.inspector_scroll = 5;
        send(&mut ui, KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.selected, 1);
        assert_eq!(ui.proc_ui.inspector_scroll, 0);

        ui.proc_ui.inspector_scroll = 4;
        send(&mut ui, KeyCode::Char(']'), KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.selected, 2);
        assert_eq!(ui.proc_ui.inspector_scroll, 0);

        send(&mut ui, KeyCode::Char('['), KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.selected, 1);
        send(&mut ui, KeyCode::Left, KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.selected, 0);

        // Sorting works while inspector is open and preserves inspected PID & scroll position.
        ui.proc_ui.selected_pid = Some(10);
        ui.proc_ui.inspector_scroll = 6;
        send(&mut ui, KeyCode::Char('s'), KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.sort, SortColumn::Memory);
        assert_eq!(ui.proc_ui.selected_pid, Some(10));
        assert_eq!(ui.proc_ui.inspector_scroll, 6);
        send(&mut ui, KeyCode::Char('>'), KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.sort, SortColumn::DiskIo);
        send(&mut ui, KeyCode::Char('<'), KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.sort, SortColumn::Memory);
        send(&mut ui, KeyCode::Char('S'), KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.sort, SortColumn::Cpu);
        send(&mut ui, KeyCode::Char('r'), KeyModifiers::NONE);
        assert!(!ui.proc_ui.descending);
        assert_eq!(ui.proc_ui.selected_pid, Some(10));
        assert_eq!(ui.proc_ui.inspector_scroll, 6);
        send(&mut ui, KeyCode::Char('u'), KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.sort, SortColumn::User);
        send(&mut ui, KeyCode::Char('U'), KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.sort, SortColumn::Uptime);
        send(&mut ui, KeyCode::Char('d'), KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.sort, SortColumn::DiskIo);
        assert_eq!(ui.proc_ui.selected_pid, Some(10));
        assert_eq!(ui.proc_ui.inspector_scroll, 6);
    }

    #[test]
    fn inspector_env_toggle_reveal_and_auto_reset() {
        let collector = CollectorHandle::spawn(Duration::from_secs(60), 30, false, false);
        let state = test_state_with_procs(vec![
            mk_proc_fixture(10, "alpha", 50.0),
            mk_proc_fixture(20, "beta", 20.0),
        ]);
        let mut ui = UiState {
            active_tab: 4,
            ..Default::default()
        };
        ui.proc_ui.show_inspector = true;
        let mut theme = Theme::from_id(ThemeId::default(), false);
        let mut active_custom = false;
        let mut user_cycled_theme = false;
        let mut interval_ms = 1000u64;
        let mut paused = false;

        let mut send = |ui: &mut UiState, code: KeyCode| {
            handle_key(
                key_event(code, KeyModifiers::NONE),
                ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
            );
        };

        // `v` is ignored while env viewer is closed.
        send(&mut ui, KeyCode::Char('v'));
        assert!(!ui.proc_ui.show_env);
        assert!(!ui.proc_ui.reveal_env_secrets);

        // `e` opens env viewer masked by default and requests scrolling to it.
        send(&mut ui, KeyCode::Char('e'));
        assert!(ui.proc_ui.show_env);
        assert!(!ui.proc_ui.reveal_env_secrets);
        assert!(ui.proc_ui.scroll_to_env);

        // `v` toggles secret reveal while open.
        send(&mut ui, KeyCode::Char('v'));
        assert!(ui.proc_ui.reveal_env_secrets);

        // Boundary step (no process change) preserves open env viewer and reveal state.
        send(&mut ui, KeyCode::Left);
        assert!(ui.proc_ui.show_env);
        assert!(ui.proc_ui.reveal_env_secrets);

        // Switching process resets env viewer and secret visibility.
        send(&mut ui, KeyCode::Right);
        assert!(!ui.proc_ui.show_env);
        assert!(!ui.proc_ui.reveal_env_secrets);

        // Closing inspector with Esc also resets env viewer.
        send(&mut ui, KeyCode::Char('e'));
        send(&mut ui, KeyCode::Char('v'));
        send(&mut ui, KeyCode::Esc);
        assert!(!ui.proc_ui.show_inspector);
        assert!(!ui.proc_ui.show_env);
        assert!(!ui.proc_ui.reveal_env_secrets);

        // Switching away from tab 4 resets env viewer too.
        ui.proc_ui.show_inspector = true;
        send(&mut ui, KeyCode::Char('e'));
        send(&mut ui, KeyCode::Char('v'));
        send(&mut ui, KeyCode::Char('1'));
        assert_eq!(ui.active_tab, 0);
        assert!(!ui.proc_ui.show_inspector);
        assert!(!ui.proc_ui.show_env);
        assert!(!ui.proc_ui.reveal_env_secrets);
    }

    #[test]
    fn empty_filter_blocks_inspector_and_io_keys_autofocus_overflowing_pane() {
        let collector = CollectorHandle::spawn(Duration::from_secs(60), 30, false, false);
        let state = test_state_with_procs(vec![mk_proc_fixture(10, "alpha", 50.0)]);
        let mut ui = UiState {
            active_tab: 4,
            ..Default::default()
        };
        ui.proc_ui.filter = "no-such-process".to_string();
        let mut theme = Theme::from_id(ThemeId::default(), false);
        let mut active_custom = false;
        let mut user_cycled_theme = false;
        let mut interval_ms = 1000u64;
        let mut paused = false;

        let mut send = |ui: &mut UiState, code: KeyCode, mods: KeyModifiers| {
            handle_key(
                key_event(code, mods),
                ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
            );
        };

        send(&mut ui, KeyCode::Char('i'), KeyModifiers::NONE);
        assert!(!ui.proc_ui.show_inspector);
        send(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        assert!(!ui.proc_ui.show_inspector);

        // Table-view Left/Right step sort column.
        assert_eq!(ui.proc_ui.sort, SortColumn::Cpu);
        send(&mut ui, KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.sort, SortColumn::Memory);
        send(&mut ui, KeyCode::Left, KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.sort, SortColumn::Cpu);

        // Net/Disk auto-focuses the first overflowing pane on scroll and cycles with Left/Right/[/].
        ui.active_tab = 3;
        ui.io_ui.focused = IoPane::Interfaces;
        ui.io_ui.net_overflow = false;
        ui.io_ui.disk_overflow = true;
        ui.io_ui.fs_overflow = true;

        send(&mut ui, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(ui.io_ui.focused, IoPane::Devices);
        assert_eq!(ui.io_ui.disk_scroll, 1);

        send(&mut ui, KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(ui.io_ui.disk_scroll, 6);
        send(&mut ui, KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!(ui.io_ui.disk_scroll, 1);

        send(&mut ui, KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(ui.io_ui.focused, IoPane::Filesystems);
        send(&mut ui, KeyCode::Char(']'), KeyModifiers::NONE);
        assert_eq!(ui.io_ui.focused, IoPane::Interfaces);
        send(&mut ui, KeyCode::Char('['), KeyModifiers::NONE);
        assert_eq!(ui.io_ui.focused, IoPane::Filesystems);
        send(&mut ui, KeyCode::Left, KeyModifiers::NONE);
        assert_eq!(ui.io_ui.focused, IoPane::Devices);

        // `m` only toggles mirrored I/O layout on Overview (0) and Net/Disk (3).
        ui.mirrored = true;
        for tab in [1usize, 2, 4, 5] {
            ui.active_tab = tab;
            send(&mut ui, KeyCode::Char('m'), KeyModifiers::NONE);
            assert!(ui.mirrored, "m should be a no-op on tab {tab}");
        }
        for tab in [0usize, 3] {
            ui.active_tab = tab;
            send(&mut ui, KeyCode::Char('m'), KeyModifiers::NONE);
            assert!(!ui.mirrored, "m should toggle off on tab {tab}");
            send(&mut ui, KeyCode::Char('m'), KeyModifiers::NONE);
            assert!(ui.mirrored, "m should toggle back on for tab {tab}");
        }
    }

    #[test]
    fn gpu_tab_keys_sort_and_jump_to_inspector_and_g_sorts_processes() {
        use crate::ui::views::gpu::GpuProcSort;

        let collector = CollectorHandle::spawn(Duration::from_secs(60), 30, false, false);
        let mut init = mk_proc_fixture(1, "init", 0.5);
        init.ppid = 0;
        let mut state = test_state_with_procs(vec![
            init,
            mk_proc_fixture(100, "alpha", 10.0),
            mk_proc_fixture(200, "beta", 20.0),
        ]);
        let mut gp0 = retch_sysinfo::GpuProcessSnapshot::default();
        gp0.pid = 100;
        gp0.kind = retch_sysinfo::GpuProcessKind::Graphics;
        gp0.util_pct = Some(15.0);
        gp0.mem_bytes = Some(100_000);
        let mut gp1 = retch_sysinfo::GpuProcessSnapshot::default();
        gp1.pid = 200;
        gp1.kind = retch_sysinfo::GpuProcessKind::Compute;
        gp1.util_pct = Some(60.0);
        gp1.mem_bytes = Some(500_000);
        let mut gpu = retch_sysinfo::GpuLiveSnapshot::default();
        gpu.name = "Test GPU".to_string();
        gpu.processes = vec![gp0, gp1];
        state.snapshot.gpus = Some(vec![gpu]);

        let mut ui = UiState {
            active_tab: 2,
            ..Default::default()
        };
        ui.gpu_ui.total_rows = 2;
        ui.proc_ui.filter = "alpha".to_string(); // would hide PID 200 unless cleared on jump

        let mut theme = Theme::from_id(ThemeId::default(), false);
        let mut active_custom = false;
        let mut user_cycled_theme = false;
        let mut interval_ms = 1000u64;
        let mut paused = false;

        let mut send = |ui: &mut UiState, code: KeyCode, mods: KeyModifiers| {
            handle_key(
                key_event(code, mods),
                ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
            );
        };

        // Selection movement on Tab 3.
        send(&mut ui, KeyCode::Char('j'), KeyModifiers::NONE);
        assert_eq!(ui.gpu_ui.selected, 1);
        send(&mut ui, KeyCode::Char('k'), KeyModifiers::NONE);
        assert_eq!(ui.gpu_ui.selected, 0);

        // Sort cycling & reversal on Tab 3.
        assert_eq!(ui.gpu_ui.sort, GpuProcSort::Gpu);
        assert!(ui.gpu_ui.descending);
        send(&mut ui, KeyCode::Char('s'), KeyModifiers::NONE);
        assert_eq!(ui.gpu_ui.sort, GpuProcSort::Vram);
        send(&mut ui, KeyCode::Char('S'), KeyModifiers::NONE);
        assert_eq!(ui.gpu_ui.sort, GpuProcSort::Gpu);
        send(&mut ui, KeyCode::Char('R'), KeyModifiers::NONE);
        assert!(!ui.gpu_ui.descending);
        send(&mut ui, KeyCode::Char('R'), KeyModifiers::NONE);
        assert!(ui.gpu_ui.descending);

        // Enter jumps to Tab 5 inspecting top GPU row (PID 200), clearing filter and unfolding ancestors.
        ui.proc_ui.tree_view = true;
        ui.proc_ui.collapsed_pids.insert(1);
        ui.proc_ui.selected = 0;
        send(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(ui.active_tab, 4);
        assert_eq!(ui.proc_ui.selected_pid, Some(200));
        assert!(ui.proc_ui.show_inspector);
        assert!(ui.proc_ui.filter.is_empty());
        assert!(!ui.proc_ui.collapsed_pids.contains(&1));
        sync_inspect_target(&mut ui, &collector, &state);
        assert_eq!(ui.proc_ui.last_inspect_target, Some((200, 2000)));

        // `g` on Tab 5 selects SortColumn::Gpu and forces show_gpu_col.
        send(&mut ui, KeyCode::Char('g'), KeyModifiers::NONE);
        assert_eq!(ui.proc_ui.sort, SortColumn::Gpu);
        assert!(ui.proc_ui.show_gpu_col);
    }

    #[test]
    fn net_list_click_ignores_odd_trailing_blank_row() {
        let collector = CollectorHandle::spawn(Duration::from_secs(60), 30, false, false);
        let mut ui = UiState {
            active_tab: 3,
            io_ui: crate::ui::views::io::IoUiState {
                net_list_area: Rect::new(0, 10, 40, 5), // odd height: 2 visible slots (rows 10..14), blank row 14
                net_area: Rect::new(0, 9, 40, 6),
                net_names: vec!["eth0".to_string(), "eth1".to_string(), "eth2".to_string()],
                net_scroll: 0,
                ..Default::default()
            },
            ..Default::default()
        };

        let state = test_state_with_procs(Vec::new());
        let mut theme = Theme::from_id(ThemeId::default(), false);
        let mut active_custom = false;
        let mut user_cycled_theme = false;
        let mut interval_ms = 1000u64;
        let mut paused = false;
        let now = Instant::now();

        let click = |row: u16| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 5,
            row,
            modifiers: KeyModifiers::NONE,
        };

        // Clicking trailing blank row focuses Interfaces without pinning hidden `eth2`.
        assert!(
            handle_mouse(
                click(14),
                &mut ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
                now,
            )
            .redraw
        );
        assert_eq!(ui.io_ui.focused, IoPane::Interfaces);
        assert_eq!(ui.io_ui.pinned_net, None);

        // Clicking row 12 (slot 1) toggles pinning for `eth1`.
        assert!(
            handle_mouse(
                click(12),
                &mut ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
                now,
            )
            .redraw
        );
        assert_eq!(ui.io_ui.pinned_net.as_deref(), Some("eth1"));
    }

    #[test]
    fn net_list_click_maps_three_row_wifi_and_trailing_blank_slots() {
        let collector = CollectorHandle::spawn(Duration::from_secs(60), 30, false, false);
        let mut ui = UiState {
            active_tab: 3,
            io_ui: crate::ui::views::io::IoUiState {
                net_list_area: Rect::new(0, 10, 50, 6),
                net_area: Rect::new(0, 9, 50, 7),
                net_names: vec!["wlan0".to_string(), "eth0".to_string()],
                net_row_slots: vec![
                    Some("wlan0".to_string()),
                    Some("wlan0".to_string()),
                    Some("wlan0".to_string()),
                    Some("eth0".to_string()),
                    Some("eth0".to_string()),
                    None,
                ],
                net_scroll: 0,
                ..Default::default()
            },
            ..Default::default()
        };

        let state = test_state_with_procs(Vec::new());
        let mut theme = Theme::from_id(ThemeId::default(), false);
        let mut active_custom = false;
        let mut user_cycled_theme = false;
        let mut interval_ms = 1000u64;
        let mut paused = false;
        let now = Instant::now();

        let mut click = |ui: &mut UiState, row: u16| {
            handle_mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: 8,
                    row,
                    modifiers: KeyModifiers::NONE,
                },
                ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
                now,
            )
            .redraw
        };

        // Rows 10, 11, 12 all belong to the 3-line Wi-Fi entry `wlan0`.
        assert!(click(&mut ui, 10));
        assert_eq!(ui.io_ui.pinned_net.as_deref(), Some("wlan0"));
        assert!(click(&mut ui, 11));
        assert_eq!(ui.io_ui.pinned_net, None);
        assert!(click(&mut ui, 12));
        assert_eq!(ui.io_ui.pinned_net.as_deref(), Some("wlan0"));

        // Rows 13 and 14 belong to the 2-line wired entry `eth0`.
        assert!(click(&mut ui, 13));
        assert_eq!(ui.io_ui.pinned_net.as_deref(), Some("eth0"));
        assert!(click(&mut ui, 14));
        assert_eq!(ui.io_ui.pinned_net, None);

        // Trailing blank row 15 leaves pin unchanged while focusing Interfaces.
        assert!(click(&mut ui, 15));
        assert_eq!(ui.io_ui.focused, IoPane::Interfaces);
        assert_eq!(ui.io_ui.pinned_net, None);
    }

    #[test]
    fn inspector_filter_osc52_and_tree_fold_keys_work() {
        let collector = CollectorHandle::spawn(Duration::from_secs(60), 30, false, false);
        let mut parent = mk_proc_fixture(100, "parent", 50.0);
        parent.cmdline = "/usr/bin/parent --flag".to_string();
        let mut child = mk_proc_fixture(101, "child", 10.0);
        child.ppid = 100;
        let state = test_state_with_procs(vec![parent, child]);
        let mut ui = UiState {
            active_tab: 4,
            ..Default::default()
        };
        ui.proc_ui.tree_view = true;
        let mut theme = Theme::from_id(ThemeId::default(), false);
        let mut active_custom = false;
        let mut user_cycled_theme = false;
        let mut interval_ms = 1000u64;
        let mut paused = false;

        let mut send = |ui: &mut UiState, code: KeyCode| {
            handle_key(
                key_event(code, KeyModifiers::NONE),
                ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
            );
        };

        // `z` collapses selected parent, `Z` expands all then collapses all in tree view.
        send(&mut ui, KeyCode::Char('z'));
        assert!(ui.proc_ui.collapsed_pids.contains(&100));
        send(&mut ui, KeyCode::Char('Z'));
        assert!(ui.proc_ui.collapsed_pids.is_empty());
        send(&mut ui, KeyCode::Char('Z'));
        assert!(ui.proc_ui.collapsed_pids.contains(&100));
        ui.proc_ui.collapsed_pids.clear();

        // Enter Inspector, filter via `/`, keep with Enter, clear on first Esc, close on second Esc.
        ui.proc_ui.show_inspector = true;
        ui.proc_ui.selected_pid = Some(100);
        send(&mut ui, KeyCode::Char('/'));
        assert!(ui.proc_ui.inspector_filter_active);
        send(&mut ui, KeyCode::Char('8'));
        send(&mut ui, KeyCode::Char('0'));
        send(&mut ui, KeyCode::Enter);
        assert!(!ui.proc_ui.inspector_filter_active);
        assert_eq!(ui.proc_ui.inspector_filter, "80");

        // `y` and `Y` queue OSC 52 clipboard payloads with toast feedback.
        send(&mut ui, KeyCode::Char('y'));
        let seq_cmd = ui.pending_osc52.take().expect("OSC 52 cmd payload");
        assert_eq!(seq_cmd, format_osc52_clipboard("/usr/bin/parent --flag"));
        assert!(ui.toast.is_some());

        send(&mut ui, KeyCode::Char('Y'));
        let seq_sum = ui.pending_osc52.take().expect("OSC 52 summary payload");
        assert!(seq_sum.starts_with("\x1b]52;c;") && seq_sum.ends_with('\x07'));

        // First Esc clears filter without closing Inspector; second Esc closes Inspector.
        send(&mut ui, KeyCode::Esc);
        assert!(ui.proc_ui.show_inspector);
        assert!(ui.proc_ui.inspector_filter.is_empty());

        // Switching process via `]` also clears any kept inspector filter.
        ui.proc_ui.inspector_filter = "tcp".to_string();
        send(&mut ui, KeyCode::Char(']'));
        assert_eq!(ui.proc_ui.selected_pid, Some(101));
        assert!(ui.proc_ui.inspector_filter.is_empty());

        send(&mut ui, KeyCode::Esc);
        assert!(!ui.proc_ui.show_inspector);
    }

    #[test]
    fn apply_reloaded_theme_handles_updates_removal_creation_and_manual_cycle() {
        let mk_custom = |hex: &str| {
            Theme::with_overrides(
                Theme::from_id(ThemeId::None, false),
                &crate::ui::theme::ColorOverrides {
                    name: Some("noctalia".to_string()),
                    accent: Some(hex.to_string()),
                    ..Default::default()
                },
                None,
                false,
            )
            .unwrap()
        };

        let mut pal = TerminalPalette {
            fg: Some((0xf2, 0xf4, 0xf8)),
            bg: Some((0x00, 0x00, 0x00)),
            ansi: [None; 16],
        };
        pal.ansi[6] = Some((0x3d, 0xdb, 0xd9));

        // 1. Active custom theme updates when colors change and ignores identical reloads.
        let c1 = mk_custom("#112233");
        let c2 = mk_custom("#44aa88");
        let mut theme = c1.clone();
        let mut custom = Some(c1.clone());
        let mut active = true;
        assert!(!apply_reloaded_theme(
            &mut theme,
            &mut custom,
            &mut active,
            false,
            c1.clone(),
            Some(c1),
            Some(&pal),
        ));
        assert!(apply_reloaded_theme(
            &mut theme,
            &mut custom,
            &mut active,
            false,
            c2.clone(),
            Some(c2.clone()),
            Some(&pal),
        ));
        assert_eq!(theme.accent, ratatui::style::Color::Rgb(0x44, 0xaa, 0x88));

        // 2. Removing the custom theme falls back to `none` with the probed terminal palette.
        assert!(apply_reloaded_theme(
            &mut theme,
            &mut custom,
            &mut active,
            false,
            Theme::from_id(ThemeId::None, false),
            None,
            Some(&pal),
        ));
        assert!(!active);
        assert!(custom.is_none());
        assert_eq!(theme.id, ThemeId::None);
        assert_eq!(theme.accent, ratatui::style::Color::Rgb(0x3d, 0xdb, 0xd9));

        // 3. Creating a custom theme after startup upgrades `none` automatically when not cycled.
        assert!(apply_reloaded_theme(
            &mut theme,
            &mut custom,
            &mut active,
            false,
            c2.clone(),
            Some(c2.clone()),
            Some(&pal),
        ));
        assert!(active);
        assert_eq!(theme.accent, ratatui::style::Color::Rgb(0x44, 0xaa, 0x88));

        // 4. Manual `T` preset preview is never hijacked, while `custom_theme` refreshes silently.
        let c3 = mk_custom("#ff8800");
        let mut preview = Theme::from_id(ThemeId::Nord, false);
        let mut preview_custom = Some(c2);
        let mut preview_active = false;
        assert!(!apply_reloaded_theme(
            &mut preview,
            &mut preview_custom,
            &mut preview_active,
            true,
            c3.clone(),
            Some(c3.clone()),
            Some(&pal),
        ));
        assert_eq!(preview.id, ThemeId::Nord);
        assert!(!preview_active);
        assert_eq!(
            preview_custom.as_ref().unwrap().accent,
            ratatui::style::Color::Rgb(0xff, 0x88, 0x00)
        );

        // 5. Config `no_color` toggles apply live to both active custom themes and manual previews.
        let c3_mono = c3.clone().into_monochrome();
        let mut nc_theme = c3.clone();
        let mut nc_custom = Some(c3.clone());
        let mut nc_active = true;
        assert!(apply_reloaded_theme(
            &mut nc_theme,
            &mut nc_custom,
            &mut nc_active,
            false,
            c3_mono.clone(),
            Some(c3_mono),
            Some(&pal),
        ));
        assert!(nc_theme.no_color);
        assert!(nc_custom.as_ref().unwrap().no_color);
        assert!(apply_reloaded_theme(
            &mut nc_theme,
            &mut nc_custom,
            &mut nc_active,
            false,
            c3.clone(),
            Some(c3.clone()),
            Some(&pal),
        ));
        assert!(!nc_theme.no_color);
        assert!(!nc_custom.as_ref().unwrap().no_color);

        let mut nc_preview = Theme::from_id(ThemeId::Nord, false);
        let mut nc_preview_custom = Some(c3.clone());
        let mut nc_preview_active = false;
        assert!(apply_reloaded_theme(
            &mut nc_preview,
            &mut nc_preview_custom,
            &mut nc_preview_active,
            true,
            Theme::from_id(ThemeId::None, true),
            None,
            Some(&pal),
        ));
        assert_eq!(nc_preview.id, ThemeId::Nord);
        assert!(nc_preview.no_color);
        assert!(apply_reloaded_theme(
            &mut nc_preview,
            &mut nc_preview_custom,
            &mut nc_preview_active,
            true,
            Theme::from_id(ThemeId::None, false),
            None,
            Some(&pal),
        ));
        assert_eq!(nc_preview.id, ThemeId::Nord);
        assert!(!nc_preview.no_color);
    }

    #[test]
    fn wave_redraw_interval_paces_to_braille_velocity_and_clamps() {
        // Overview 160-col (80-col half-wave = 160 dots) over span=117 at 1000ms -> clamps at 125ms.
        assert_eq!(
            wave_redraw_interval(0, 160, 120, 1000, false),
            Duration::from_millis(125)
        );
        // Full-width CPU 160-col (320 dots) over span=117 at 1000ms -> ~91ms.
        assert_eq!(
            wave_redraw_interval(1, 160, 120, 1000, false),
            Duration::from_millis(91)
        );
        // Fast 200ms sampling clamps at 50ms.
        assert_eq!(
            wave_redraw_interval(0, 160, 120, 200, false),
            Duration::from_millis(50)
        );
        // Active scale transition always uses 50ms.
        assert_eq!(
            wave_redraw_interval(0, 160, 120, 1000, true),
            Duration::from_millis(50)
        );
    }

    #[test]
    fn compute_wait_timeout_blocks_when_idle_and_picks_earliest_deadline() {
        let now = Instant::now();
        let last_draw = now - Duration::from_millis(10);

        // Fully idle: block indefinitely.
        assert_eq!(
            compute_wait_timeout(now, last_draw, false, None, None, None),
            None
        );

        // Bar animation overrides slower wave interval.
        assert_eq!(
            compute_wait_timeout(
                now,
                last_draw,
                true,
                Some(Duration::from_millis(125)),
                None,
                None
            ),
            Some(Duration::from_millis(23))
        );

        // Wave interval alone.
        assert_eq!(
            compute_wait_timeout(
                now,
                last_draw,
                false,
                Some(Duration::from_millis(125)),
                None,
                None
            ),
            Some(Duration::from_millis(115))
        );

        // Toast deadline wins when earlier than wave interval.
        assert_eq!(
            compute_wait_timeout(
                now,
                last_draw,
                false,
                Some(Duration::from_millis(125)),
                Some(now + Duration::from_millis(60)),
                Some(now + Duration::from_millis(80)),
            ),
            Some(Duration::from_millis(60))
        );

        // Theme debounce deadline wins when earliest.
        assert_eq!(
            compute_wait_timeout(
                now,
                last_draw,
                false,
                None,
                Some(now + Duration::from_secs(2)),
                Some(now + Duration::from_millis(45)),
            ),
            Some(Duration::from_millis(45))
        );
    }

    #[test]
    fn irix_key_toggles_cpu_scale_with_toast_and_respects_filter_input() {
        let collector = CollectorHandle::spawn(Duration::from_secs(60), 30, false, false);
        let mut state = test_state_with_procs(vec![mk_proc_fixture(10, "worker", 287.0)]);
        Arc::make_mut(&mut state.static_hw)
            .cpu_topology
            .logical_cores = 12;
        let mut ui = UiState {
            active_tab: 4,
            ..Default::default()
        };
        let mut theme = Theme::from_id(ThemeId::default(), false);
        let mut active_custom = false;
        let mut user_cycled_theme = false;
        let mut interval_ms = 1000u64;
        let mut paused = false;

        let mut send = |ui: &mut UiState, code: KeyCode, mods: KeyModifiers| {
            handle_key(
                key_event(code, mods),
                ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
            );
        };

        assert!(!ui.irix_mode);
        send(&mut ui, KeyCode::Char('I'), KeyModifiers::SHIFT);
        assert!(ui.irix_mode);
        assert_eq!(
            ui.toast.as_ref().map(|(m, _)| m.as_str()),
            Some("CPU% scale: per-core Irix (max 1200%)")
        );

        // Typing 'I' while filter input is active appends to filter rather than toggling Irix.
        ui.proc_ui.filter_active = true;
        send(&mut ui, KeyCode::Char('I'), KeyModifiers::SHIFT);
        assert!(ui.irix_mode);
        assert_eq!(ui.proc_ui.filter, "I");

        ui.proc_ui.filter_active = false;
        send(&mut ui, KeyCode::Char('I'), KeyModifiers::SHIFT);
        assert!(!ui.irix_mode);
        assert_eq!(
            ui.toast.as_ref().map(|(m, _)| m.as_str()),
            Some("CPU% scale: total CPU (0–100%)")
        );
    }

    #[test]
    fn enable_button_mouse_capture_omits_hover_motion_tracking() {
        use crossterm::Command;

        let mut seq = String::new();
        EnableButtonMouseCapture.write_ansi(&mut seq).unwrap();
        assert_eq!(seq, "\x1b[?1000h\x1b[?1006h");
        assert!(!seq.contains("1002"));
        assert!(!seq.contains("1003"));
        #[cfg(windows)]
        assert!(!EnableButtonMouseCapture.is_ansi_code_supported());
    }

    #[test]
    fn eco_mode_disables_all_inter_sample_animation_timers() {
        let mut state = test_state_with_procs(Vec::new());
        let t0 = Instant::now();
        state.scroll.record_sample(t0, Duration::from_secs(1));
        state
            .scroll
            .record_sample(t0 + Duration::from_millis(500), Duration::from_secs(1));
        state.history.net_tx_ceil.update_peak_at(5_000.0, t0);

        let now = t0 + Duration::from_millis(600);
        let mut ui = UiState {
            active_tab: 0,
            eco_mode: false,
            ..Default::default()
        };
        let _ = ui.bar_anims.sample("cpu.total", 10.0, t0);
        let _ = ui.bar_anims.sample("cpu.total", 90.0, now);

        let (bar_on, wave_on) = active_animation_schedule(&ui, &state, 120, 1000, now);
        assert!(bar_on);
        assert!(wave_on.is_some());
        assert!(
            compute_wait_timeout(now, now, bar_on, wave_on, None, None).is_some(),
            "smooth mode must schedule animation timers"
        );

        ui.eco_mode = true;
        let (bar_eco, wave_eco) = active_animation_schedule(&ui, &state, 120, 1000, now);
        assert!(!bar_eco);
        assert_eq!(wave_eco, None);
        assert_eq!(
            compute_wait_timeout(now, now, bar_eco, wave_eco, None, None),
            None,
            "eco mode must block indefinitely between samples"
        );
    }

    #[test]
    fn eco_key_toggles_eco_mode_settles_bars_and_respects_filter_input() {
        let collector = CollectorHandle::spawn(Duration::from_secs(60), 30, false, false);
        let state = test_state_with_procs(vec![mk_proc_fixture(10, "worker", 50.0)]);
        let mut ui = UiState {
            active_tab: 4,
            ..Default::default()
        };
        let mut theme = Theme::from_id(ThemeId::default(), false);
        let mut active_custom = false;
        let mut user_cycled_theme = false;
        let mut interval_ms = 1000u64;
        let mut paused = false;

        let mut send = |ui: &mut UiState, code: KeyCode, mods: KeyModifiers| {
            handle_key(
                key_event(code, mods),
                ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
            );
        };

        let t0 = Instant::now();
        let _ = ui.bar_anims.sample("cpu.total", 10.0, t0);
        let _ = ui
            .bar_anims
            .sample("cpu.total", 90.0, t0 + Duration::from_millis(50));
        assert!(ui.bar_anims.has_active(t0 + Duration::from_millis(50)));

        assert!(!ui.eco_mode);
        send(&mut ui, KeyCode::Char('E'), KeyModifiers::SHIFT);
        assert!(ui.eco_mode);
        assert!(!ui.bar_anims.has_active(t0 + Duration::from_millis(50)));
        let msg_on = ui.toast.as_ref().map(|(m, _)| m.as_str()).unwrap();
        assert_eq!(msg_on, "Eco mode: on (1000 ms updates)");
        assert!(msg_on.chars().count() <= 40);

        // Typing 'E' while table or inspector filter input is active appends 'E' instead of toggling.
        ui.proc_ui.filter_active = true;
        send(&mut ui, KeyCode::Char('E'), KeyModifiers::SHIFT);
        assert!(ui.eco_mode);
        assert_eq!(ui.proc_ui.filter, "E");
        ui.proc_ui.filter_active = false;

        ui.proc_ui.show_inspector = true;
        ui.proc_ui.inspector_filter_active = true;
        send(&mut ui, KeyCode::Char('E'), KeyModifiers::SHIFT);
        assert!(ui.eco_mode);
        assert_eq!(ui.proc_ui.inspector_filter, "E");
        ui.proc_ui.inspector_filter_active = false;
        ui.proc_ui.show_inspector = false;

        send(&mut ui, KeyCode::Char('E'), KeyModifiers::SHIFT);
        assert!(!ui.eco_mode);
        let msg_off = ui.toast.as_ref().map(|(m, _)| m.as_str()).unwrap();
        assert_eq!(msg_off, "Eco mode: off (smooth animations)");
        assert!(msg_off.chars().count() <= 40);
    }

    #[cfg(unix)]
    #[test]
    fn tty_hung_up_detects_closed_pipe_peer() {
        let (rd, wr) = create_wake_pipe().expect("pipe");
        assert!(!tty_hung_up(rd));
        // SAFETY: closes the owned write end of the test pipe.
        unsafe {
            libc::close(wr);
        }
        assert!(tty_hung_up(rd));
        // SAFETY: closes the owned read end of the test pipe.
        unsafe {
            libc::close(rd);
        }
    }

    #[cfg(windows)]
    #[test]
    fn win_stop_event_wakes_wait_for_multiple_objects() {
        // SAFETY: creates a manual-reset unsignaled anonymous event for the test.
        let ev = unsafe { win_input::CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null()) };
        assert!(!ev.is_null() && ev != win_input::INVALID_HANDLE_VALUE);
        let handles = [ev];
        // SAFETY: polls the valid event handle with a 0 ms timeout.
        assert_ne!(
            unsafe { win_input::WaitForMultipleObjects(1, handles.as_ptr(), 0, 0) },
            win_input::WAIT_OBJECT_0
        );
        // SAFETY: signals the valid event handle and waits for it to report signaled.
        assert_ne!(unsafe { win_input::SetEvent(ev) }, 0);
        assert_eq!(
            unsafe { win_input::WaitForMultipleObjects(1, handles.as_ptr(), 0, 100) },
            win_input::WAIT_OBJECT_0
        );
        // SAFETY: closes the owned event handle created above.
        unsafe {
            let _ = win_input::CloseHandle(ev);
        }
    }

    #[test]
    fn terminal_title_push_set_and_restore_sequences() {
        use crossterm::Command;

        assert_eq!(format_terminal_title(0), "tach:Overview");
        assert_eq!(format_terminal_title(1), "tach:CPU");
        assert_eq!(format_terminal_title(2), "tach:GPU/NPU");
        assert_eq!(format_terminal_title(3), "tach:Net/Disk");
        assert_eq!(format_terminal_title(4), "tach:Processes");
        assert_eq!(format_terminal_title(5), "tach:Sensors");
        assert_eq!(format_terminal_title(99), "tach");

        let mut push_ansi = String::new();
        PushTerminalTitle.write_ansi(&mut push_ansi).unwrap();
        assert_eq!(push_ansi, "\x1b[22;0t");

        let initial_title = format_terminal_title(0);
        let mut set_ansi = String::new();
        SetTitle(&initial_title).write_ansi(&mut set_ansi).unwrap();
        assert_eq!(set_ansi, "\x1b]0;tach:Overview\x07");

        let mut pop_ansi = String::new();
        PopTerminalTitle.write_ansi(&mut pop_ansi).unwrap();
        assert_eq!(pop_ansi, "\x1b[23;0t");

        #[cfg(unix)]
        {
            use std::sync::atomic::{AtomicBool, Ordering};

            let mut enter_buf = Vec::new();
            let pushed = AtomicBool::new(false);
            write_enter_terminal(&mut enter_buf, "tach:Overview", &pushed).unwrap();
            assert!(pushed.load(Ordering::Acquire));
            assert_eq!(enter_buf, b"\x1b[?1049h\x1b[22;0t\x1b]0;tach:Overview\x07");

            struct FailOnWrite {
                fail_on: usize,
                writes: usize,
            }

            impl Write for FailOnWrite {
                fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                    self.writes += 1;
                    if self.writes == self.fail_on {
                        return Err(io::Error::new(io::ErrorKind::BrokenPipe, "fail"));
                    }
                    Ok(buf.len())
                }

                fn flush(&mut self) -> io::Result<()> {
                    Ok(())
                }
            }

            let pushed_first_fail = AtomicBool::new(false);
            let mut fail_first = FailOnWrite {
                fail_on: 1,
                writes: 0,
            };
            assert!(
                write_enter_terminal(&mut fail_first, "tach:Overview", &pushed_first_fail).is_err()
            );
            assert!(!pushed_first_fail.load(Ordering::Acquire));

            let pushed_second_fail = AtomicBool::new(false);
            let mut fail_second = FailOnWrite {
                fail_on: 2,
                writes: 0,
            };
            assert!(
                write_enter_terminal(&mut fail_second, "tach:Overview", &pushed_second_fail)
                    .is_err()
            );
            assert!(pushed_second_fail.load(Ordering::Acquire));

            let mut switch_buf = Vec::new();
            write_terminal_title(&mut switch_buf, "tach:Processes").unwrap();
            assert_eq!(switch_buf, b"\x1b]0;tach:Processes\x07");

            let mut restore_with_pop = Vec::new();
            write_restore_terminal(&mut restore_with_pop, true).unwrap();
            let restore_with_pop = String::from_utf8(restore_with_pop).unwrap();
            assert!(restore_with_pop.contains(std::str::from_utf8(SYNC_END).unwrap()));
            let pop_idx = restore_with_pop
                .find("\x1b[23;0t")
                .expect("expected pop-title sequence");
            let leave_idx = restore_with_pop
                .find("\x1b[?1049l")
                .expect("expected leave-alt-screen sequence");
            assert!(pop_idx < leave_idx);
            assert!(restore_with_pop.contains("\x1b[?25h"));

            let mut restore_without_pop = Vec::new();
            write_restore_terminal(&mut restore_without_pop, false).unwrap();
            let restore_without_pop = String::from_utf8(restore_without_pop).unwrap();
            assert!(restore_without_pop.contains(std::str::from_utf8(SYNC_END).unwrap()));
            assert!(!restore_without_pop.contains("\x1b[23;0t"));
            assert!(restore_without_pop.contains("\x1b[?1049l"));
            assert!(restore_without_pop.contains("\x1b[?25h"));
        }

        #[cfg(windows)]
        {
            if let Some(buf) = read_win_console_title() {
                assert_eq!(buf.last(), Some(&0));
            }
        }
    }

    #[test]
    fn overview_gpu_click_cycles_and_right_click_resets_and_top_procs_click_inspects() {
        let collector = CollectorHandle::spawn(Duration::from_secs(60), 30, false, false);
        let mut g0 = retch_sysinfo::GpuLiveSnapshot::default();
        g0.card_id = Some("card0".to_string());
        g0.name = "Intel Iris".to_string();
        g0.util_pct = Some(10);
        let mut g1 = retch_sysinfo::GpuLiveSnapshot::default();
        g1.card_id = Some("card1".to_string());
        g1.name = "RTX Test".to_string();
        g1.util_pct = Some(0);

        let mut state = test_state_with_procs(vec![
            mk_proc_fixture(100, "alpha", 50.0),
            mk_proc_fixture(200, "beta", 20.0),
        ]);
        state.snapshot.gpus = Some(vec![g0.clone(), g1]);

        let mut ui = UiState {
            active_tab: 0,
            overview_ui: crate::ui::views::dashboard::OverviewUiState {
                gpu_area: Rect::new(60, 10, 50, 8),
                net_header_area: Rect::new(0, 18, 60, 1),
                disk_header_area: Rect::new(61, 18, 59, 1),
                top_procs_header_area: Rect::new(0, 26, 120, 1),
                top_procs_area: Rect::new(0, 28, 120, 4),
                top_procs_pids: vec![100, 200],
            },
            io_ui: crate::ui::views::io::IoUiState {
                pinned_net: Some("eth0".to_string()),
                pinned_disk: Some("nvme0n1".to_string()),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut theme = Theme::from_id(ThemeId::default(), false);
        let mut active_custom = false;
        let mut user_cycled_theme = false;
        let mut interval_ms = 1000u64;
        let mut paused = false;
        let now = Instant::now();

        let mut send_mouse = |ui: &mut UiState, kind: MouseEventKind, col: u16, row: u16| {
            handle_mouse(
                MouseEvent {
                    kind,
                    column: col,
                    row,
                    modifiers: KeyModifiers::NONE,
                },
                ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
                now,
            )
        };

        // Multi-GPU left-click pins next GPU and sets toast; second cycles back to Auto.
        assert!(send_mouse(&mut ui, MouseEventKind::Down(MouseButton::Left), 70, 12).redraw);
        assert_eq!(ui.overview_gpu_pin.as_deref(), Some("card1"));
        assert!(ui.toast.is_some());
        // Right-click resets GPU pin immediately.
        assert!(send_mouse(&mut ui, MouseEventKind::Down(MouseButton::Right), 70, 12).redraw);
        assert_eq!(ui.overview_gpu_pin, None);

        // Right-click Net/Disk wave headers on Overview unpin them.
        assert!(send_mouse(&mut ui, MouseEventKind::Down(MouseButton::Right), 10, 18).redraw);
        assert_eq!(ui.io_ui.pinned_net, None);
        assert!(send_mouse(&mut ui, MouseEventKind::Down(MouseButton::Right), 70, 18).redraw);
        assert_eq!(ui.io_ui.pinned_disk, None);

        // Single-GPU left-click is a no-op.
        let mut single_state = test_state_with_procs(Vec::new());
        single_state.snapshot.gpus = Some(vec![g0]);
        assert!(
            !handle_mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: 70,
                    row: 12,
                    modifiers: KeyModifiers::NONE,
                },
                &mut ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &single_state,
                now,
            )
            .redraw
        );

        // Clicking Top Processes row on Overview opens Inspector (clearing blocking filter and
        // disabling active filter input mode).
        ui.proc_ui.filter = "alpha".to_string();
        ui.proc_ui.filter_active = true;
        assert!(
            handle_mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: 5,
                    row: 29,
                    modifiers: KeyModifiers::NONE,
                },
                &mut ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
                now,
            )
            .redraw
        );
        assert_eq!(ui.active_tab, 4);
        assert!(ui.proc_ui.show_inspector);
        assert_eq!(ui.proc_ui.selected_pid, Some(200));
        assert!(ui.proc_ui.filter.is_empty());
        assert!(!ui.proc_ui.filter_active);

        // Switching away from Processes clears active filter input mode.
        ui.proc_ui.filter_active = true;
        switch_tab(&mut ui, &collector, 0);
        assert!(!ui.proc_ui.filter_active);

        // Clicking a stale Top Processes row whose PID exited is a no-op.
        ui.proc_ui.show_inspector = false;
        ui.overview_ui.top_procs_pids = vec![999_999, 200];
        assert!(
            !handle_mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: 5,
                    row: 28,
                    modifiers: KeyModifiers::NONE,
                },
                &mut ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
                now,
            )
            .redraw
        );
        assert_eq!(ui.active_tab, 0);
        assert!(!ui.proc_ui.show_inspector);
        ui.overview_ui.top_procs_pids = vec![100, 200];

        // Clicking Top Processes header on Overview jumps to Processes table.
        ui.active_tab = 0;
        ui.proc_ui.show_inspector = false;
        assert!(
            handle_mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: 5,
                    row: 26,
                    modifiers: KeyModifiers::NONE,
                },
                &mut ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
                now,
            )
            .redraw
        );
        assert_eq!(ui.active_tab, 4);
        assert!(!ui.proc_ui.show_inspector);

        // Same behaviors on CPU tab (1).
        ui.active_tab = 1;
        ui.cpu_ui = crate::ui::views::cpu::CpuUiState {
            top_procs_header_area: Rect::new(0, 20, 120, 1),
            top_procs_area: Rect::new(0, 22, 120, 3),
            top_procs_pids: vec![100, 200],
        };
        assert!(
            handle_mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: 5,
                    row: 23,
                    modifiers: KeyModifiers::NONE,
                },
                &mut ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
                now,
            )
            .redraw
        );
        assert_eq!(ui.active_tab, 4);
        assert!(ui.proc_ui.show_inspector);
        assert_eq!(ui.proc_ui.selected_pid, Some(200));

        ui.active_tab = 1;
        ui.proc_ui.show_inspector = false;
        assert!(
            handle_mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: 5,
                    row: 20,
                    modifiers: KeyModifiers::NONE,
                },
                &mut ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
                now,
            )
            .redraw
        );
        assert_eq!(ui.active_tab, 4);
        assert!(!ui.proc_ui.show_inspector);
    }

    #[test]
    fn gpu_scroll_regression_and_double_click_inspect_and_io_wave_headers() {
        let collector = CollectorHandle::spawn(Duration::from_secs(60), 30, false, false);
        let mut gp0 = retch_sysinfo::GpuProcessSnapshot::default();
        gp0.pid = 100;
        gp0.util_pct = Some(50.0);
        let mut gp1 = retch_sysinfo::GpuProcessSnapshot::default();
        gp1.pid = 200;
        gp1.util_pct = Some(25.0);
        let mut gpu = retch_sysinfo::GpuLiveSnapshot::default();
        gpu.name = "Test GPU".to_string();
        gpu.processes = vec![gp0, gp1];

        let mut state = test_state_with_procs(vec![
            mk_proc_fixture(100, "alpha", 40.0),
            mk_proc_fixture(200, "beta", 20.0),
        ]);
        state.snapshot.gpus = Some(vec![gpu]);

        let mut ui = UiState {
            active_tab: 2,
            gpu_ui: crate::ui::views::gpu::GpuUiState {
                header_row: 15,
                table_area: Rect::new(0, 16, 120, 6),
                total_rows: 2,
                visible_rows: 6,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut theme = Theme::from_id(ThemeId::default(), false);
        let mut active_custom = false;
        let mut user_cycled_theme = false;
        let mut interval_ms = 1000u64;
        let mut paused = false;
        let t0 = Instant::now();

        let mut send_at =
            |ui: &mut UiState, kind: MouseEventKind, col: u16, row: u16, at: Instant| {
                handle_mouse(
                    MouseEvent {
                        kind,
                        column: col,
                        row,
                        modifiers: KeyModifiers::NONE,
                    },
                    ui,
                    &mut theme,
                    None,
                    &mut active_custom,
                    &mut user_cycled_theme,
                    None,
                    &mut interval_ms,
                    &mut paused,
                    &collector,
                    &state,
                    at,
                )
            };

        // Wheel scroll adjusts selected by +/-3 even over table rows (fixes copy-paste bug).
        assert!(send_at(&mut ui, MouseEventKind::ScrollDown, 5, 16, t0).redraw);
        assert_eq!(ui.gpu_ui.selected, 3);
        assert!(send_at(&mut ui, MouseEventKind::ScrollUp, 5, 16, t0).redraw);
        assert_eq!(ui.gpu_ui.selected, 0);

        // Single click selects; second click within DOUBLE_CLICK_WINDOW opens Inspector.
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 5, 17, t0).redraw);
        assert_eq!(ui.gpu_ui.selected, 1);
        assert_eq!(ui.active_tab, 2);
        assert!(
            send_at(
                &mut ui,
                MouseEventKind::Down(MouseButton::Left),
                5,
                17,
                t0 + Duration::from_millis(200),
            )
            .redraw
        );
        assert_eq!(ui.active_tab, 4);
        assert!(ui.proc_ui.show_inspector);
        assert_eq!(ui.proc_ui.selected_pid, Some(200));

        // Tab 3 Net/Disk wave header left-click cycles pin, right-click unpins.
        ui.active_tab = 3;
        ui.io_ui = crate::ui::views::io::IoUiState {
            net_header_area: Rect::new(0, 2, 60, 1),
            disk_header_area: Rect::new(61, 2, 59, 1),
            net_names: vec!["eth0".to_string(), "wlan0".to_string()],
            disk_names: vec!["nvme0n1".to_string(), "sda".to_string()],
            ..Default::default()
        };
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 5, 2, t0).redraw);
        assert_eq!(ui.io_ui.pinned_net.as_deref(), Some("eth0"));
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 65, 2, t0).redraw);
        assert_eq!(ui.io_ui.pinned_disk.as_deref(), Some("nvme0n1"));
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Right), 5, 2, t0).redraw);
        assert_eq!(ui.io_ui.pinned_net, None);
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Right), 65, 2, t0).redraw);
        assert_eq!(ui.io_ui.pinned_disk, None);
    }

    #[test]
    fn processes_inspector_modal_tabbar_and_statusbar_mouse_actions() {
        let collector = CollectorHandle::spawn(Duration::from_secs(60), 30, false, false);
        let mut parent = mk_proc_fixture(100, "parent", 50.0);
        parent.ppid = 0;
        let mut child = mk_proc_fixture(101, "child", 10.0);
        child.ppid = 100;
        let state = test_state_with_procs(vec![parent, child]);

        let mut ui = UiState {
            active_tab: 4,
            ..Default::default()
        };
        ui.proc_ui.tree_view = true;
        ui.proc_ui.table_area = Rect::new(0, 5, 120, 10);
        let mut theme = Theme::from_id(ThemeId::default(), false);
        let mut active_custom = false;
        let mut user_cycled_theme = false;
        let mut interval_ms = 1000u64;
        let mut paused = false;
        let t0 = Instant::now();

        let mut send_at =
            |ui: &mut UiState, kind: MouseEventKind, col: u16, row: u16, at: Instant| {
                handle_mouse(
                    MouseEvent {
                        kind,
                        column: col,
                        row,
                        modifiers: KeyModifiers::NONE,
                    },
                    ui,
                    &mut theme,
                    None,
                    &mut active_custom,
                    &mut user_cycled_theme,
                    None,
                    &mut interval_ms,
                    &mut paused,
                    &collector,
                    &state,
                    at,
                )
            };

        // Right-clicking a child leaf folds its visible parent branch (100), then expands back.
        ui.proc_ui.selected = 1;
        ui.proc_ui.selected_pid = Some(101);
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Right), 10, 6, t0).redraw);
        assert!(ui.proc_ui.collapsed_pids.contains(&100));
        assert_eq!(ui.proc_ui.selected, 0);
        assert_eq!(ui.proc_ui.selected_pid, Some(100));
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Right), 10, 5, t0).redraw);
        assert!(ui.proc_ui.collapsed_pids.is_empty());

        // Right-click collapses and expands parent row in tree view.
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Right), 10, 5, t0).redraw);
        assert!(ui.proc_ui.collapsed_pids.contains(&100));
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Right), 10, 5, t0).redraw);
        assert!(ui.proc_ui.collapsed_pids.is_empty());

        // Clicking a kept filter bar clears it.
        ui.proc_ui.filter = "parent".to_string();
        ui.proc_ui.filter_active = false;
        ui.proc_ui.filter_bar_area = Rect::new(0, 3, 120, 1);
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 5, 3, t0).redraw);
        assert!(ui.proc_ui.filter.is_empty());

        // Double-click row opens Process Inspector.
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 5, 6, t0).redraw);
        assert!(!ui.proc_ui.show_inspector);
        assert!(
            send_at(
                &mut ui,
                MouseEventKind::Down(MouseButton::Left),
                5,
                6,
                t0 + Duration::from_millis(150),
            )
            .redraw
        );
        assert!(ui.proc_ui.show_inspector);
        assert_eq!(ui.proc_ui.selected_pid, Some(101));

        // Continuity strip scroll clamps at bounds without wiping env/filter state.
        ui.proc_ui.table_area = Rect::new(0, 3, 120, 2);
        ui.proc_ui.inspector_area = Rect::new(0, 7, 120, 20);
        ui.proc_ui.show_env = true;
        ui.proc_ui.reveal_env_secrets = true;
        assert!(send_at(&mut ui, MouseEventKind::ScrollDown, 5, 3, t0).redraw);
        assert!(ui.proc_ui.show_env);
        assert!(ui.proc_ui.reveal_env_secrets);
        assert!(send_at(&mut ui, MouseEventKind::ScrollUp, 5, 3, t0).redraw);
        assert_eq!(ui.proc_ui.selected_pid, Some(100));
        assert!(!ui.proc_ui.show_env);

        // Clicking Environment heading expands; clicking `v reveal` range toggles reveal;
        // clicking heading outside range collapses.
        ui.proc_ui.inspector_env_header_row = Some(10);
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 4, 10, t0).redraw);
        assert!(ui.proc_ui.show_env);
        assert!(!ui.proc_ui.reveal_env_secrets);
        ui.proc_ui.inspector_env_reveal_range = Some((36, 44));
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 38, 10, t0).redraw);
        assert!(ui.proc_ui.reveal_env_secrets);
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 4, 10, t0).redraw);
        assert!(!ui.proc_ui.show_env);

        // Right-click clears inspector filter first, then closes Inspector; `[Esc/i]` click closes too.
        ui.proc_ui.inspector_filter = "tcp".to_string();
        assert!(
            send_at(
                &mut ui,
                MouseEventKind::Down(MouseButton::Right),
                20,
                12,
                t0
            )
            .redraw
        );
        assert!(ui.proc_ui.show_inspector);
        assert!(ui.proc_ui.inspector_filter.is_empty());
        assert!(
            send_at(
                &mut ui,
                MouseEventKind::Down(MouseButton::Right),
                20,
                12,
                t0
            )
            .redraw
        );
        assert!(!ui.proc_ui.show_inspector);

        ui.proc_ui.show_inspector = true;
        ui.proc_ui.inspector_close_area = Rect::new(113, 6, 7, 1);
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 115, 6, t0).redraw);
        assert!(!ui.proc_ui.show_inspector);

        // Tab bar row 1 click and scroll-wheel tab cycling.
        ui.tab_hitboxes = vec![crate::ui::widgets::chrome::TabHitbox {
            index: 2,
            x_start: 20,
            x_end: 29,
            row: 0,
        }];
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 22, 1, t0).redraw);
        assert_eq!(ui.active_tab, 2);
        assert!(send_at(&mut ui, MouseEventKind::ScrollDown, 40, 0, t0).redraw);
        assert_eq!(ui.active_tab, 3);
        assert!(send_at(&mut ui, MouseEventKind::ScrollUp, 40, 0, t0).redraw);
        assert_eq!(ui.active_tab, 2);

        // Signal modal swallows tab clicks, selects rows, cycles with wheel, and cancels outside/right-click.
        ui.proc_ui.signal_modal = Some((100, 10000, "parent".to_string(), 0));
        ui.proc_ui.signal_modal_area = Rect::new(30, 10, 50, 11);
        ui.proc_ui.signal_list_area = Rect::new(31, 11, 48, 6);
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 35, 13, t0).redraw);
        assert_eq!(ui.proc_ui.signal_modal.as_ref().map(|m| m.3), Some(2));
        assert!(send_at(&mut ui, MouseEventKind::ScrollDown, 35, 13, t0).redraw);
        assert_eq!(ui.proc_ui.signal_modal.as_ref().map(|m| m.3), Some(3));
        assert!(send_at(&mut ui, MouseEventKind::ScrollUp, 35, 13, t0).redraw);
        assert_eq!(ui.proc_ui.signal_modal.as_ref().map(|m| m.3), Some(2));
        // Clicking tab bar coordinate outside modal cancels modal without switching tabs.
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 22, 0, t0).redraw);
        assert!(ui.proc_ui.signal_modal.is_none());
        assert_eq!(ui.active_tab, 2);
        // Right-click also cancels modal.
        ui.proc_ui.signal_modal = Some((100, 10000, "parent".to_string(), 0));
        assert!(
            send_at(
                &mut ui,
                MouseEventKind::Down(MouseButton::Right),
                35,
                13,
                t0
            )
            .redraw
        );
        assert!(ui.proc_ui.signal_modal.is_none());

        // Help modal swallows scroll and dismisses on click.
        ui.show_help = true;
        assert!(!send_at(&mut ui, MouseEventKind::ScrollDown, 40, 12, t0).redraw);
        assert!(ui.show_help);
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 40, 12, t0).redraw);
        assert!(!ui.show_help);

        // Status bar hitboxes trigger Pause, Mirror, ECO chip, Help, and Quit.
        ui.active_tab = 0;
        ui.mirrored = true;
        ui.eco_mode = false;
        ui.status_hitboxes = vec![
            crate::ui::widgets::chrome::StatusBarHitbox {
                key: "Space",
                x_start: 1,
                x_end: 14,
                row: 35,
            },
            crate::ui::widgets::chrome::StatusBarHitbox {
                key: "m",
                x_start: 16,
                x_end: 26,
                row: 35,
            },
            crate::ui::widgets::chrome::StatusBarHitbox {
                key: "ECO",
                x_start: 90,
                x_end: 95,
                row: 35,
            },
            crate::ui::widgets::chrome::StatusBarHitbox {
                key: "?",
                x_start: 100,
                x_end: 108,
                row: 35,
            },
            crate::ui::widgets::chrome::StatusBarHitbox {
                key: "q",
                x_start: 110,
                x_end: 118,
                row: 35,
            },
        ];
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 5, 35, t0).redraw);
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 20, 35, t0).redraw);
        assert!(!ui.mirrored);
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 92, 35, t0).redraw);
        assert!(ui.eco_mode);
        assert!(
            send_at(
                &mut ui,
                MouseEventKind::Down(MouseButton::Left),
                104,
                35,
                t0
            )
            .redraw
        );
        assert!(ui.show_help);
        let quit_out = send_at(
            &mut ui,
            MouseEventKind::Down(MouseButton::Left),
            114,
            35,
            t0,
        );
        // With Help open, clicking `[q] Quit` dispatches `q` which closes Help instead of quitting.
        assert!(quit_out.redraw && !quit_out.quit);
        assert!(!ui.show_help);
        let quit_real = send_at(
            &mut ui,
            MouseEventKind::Down(MouseButton::Left),
            114,
            35,
            t0,
        );
        assert!(quit_real.redraw && quit_real.quit);

        // While typing a table or inspector filter on tab 4, clicking mode chips is ignored
        // (never typing into the filter), while Esc hint still clears it.
        ui.active_tab = 4;
        ui.irix_mode = true;
        ui.eco_mode = false;
        ui.proc_ui.show_inspector = false;
        ui.proc_ui.filter = "fire".to_string();
        ui.proc_ui.filter_active = true;
        ui.status_hitboxes = vec![
            crate::ui::widgets::chrome::StatusBarHitbox {
                key: "Esc",
                x_start: 1,
                x_end: 12,
                row: 35,
            },
            crate::ui::widgets::chrome::StatusBarHitbox {
                key: "IRIX",
                x_start: 80,
                x_end: 86,
                row: 35,
            },
            crate::ui::widgets::chrome::StatusBarHitbox {
                key: "ECO",
                x_start: 90,
                x_end: 95,
                row: 35,
            },
        ];
        assert!(!send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 82, 35, t0).redraw);
        assert_eq!(ui.proc_ui.filter, "fire");
        assert!(ui.irix_mode);
        assert!(!send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 92, 35, t0).redraw);
        assert_eq!(ui.proc_ui.filter, "fire");
        assert!(!ui.eco_mode);

        ui.proc_ui.filter.clear();
        ui.proc_ui.filter_active = false;
        ui.proc_ui.show_inspector = true;
        ui.proc_ui.inspector_filter = "tcp".to_string();
        ui.proc_ui.inspector_filter_active = true;
        assert!(!send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 82, 35, t0).redraw);
        assert_eq!(ui.proc_ui.inspector_filter, "tcp");
        assert!(ui.irix_mode);
        assert!(send_at(&mut ui, MouseEventKind::Down(MouseButton::Left), 5, 35, t0).redraw);
        assert!(ui.proc_ui.inspector_filter.is_empty());
        assert!(!ui.proc_ui.inspector_filter_active);
        assert!(paused);
    }

    #[test]
    fn tree_right_click_folds_sub_branches_and_leaf_parents() {
        let collector = CollectorHandle::spawn(Duration::from_secs(60), 30, false, false);
        let mut root = mk_proc_fixture(1, "root", 80.0);
        root.ppid = 0;
        let mut branch = mk_proc_fixture(100, "branch", 40.0);
        branch.ppid = 1;
        let mut leaf = mk_proc_fixture(101, "leaf", 10.0);
        leaf.ppid = 100;
        let mut orphan = mk_proc_fixture(200, "orphan", 5.0);
        orphan.ppid = 0;
        let state = test_state_with_procs(vec![root, branch, leaf, orphan]);

        let mut ui = UiState {
            active_tab: 4,
            ..Default::default()
        };
        ui.proc_ui.tree_view = true;
        ui.proc_ui.table_area = Rect::new(0, 5, 120, 10);
        // Display rows order (CPU desc): 0=root(1), 1=branch(100), 2=leaf(101), 3=orphan(200)
        let mut theme = Theme::from_id(ThemeId::default(), false);
        let mut active_custom = false;
        let mut user_cycled_theme = false;
        let mut interval_ms = 1000u64;
        let mut paused = false;
        let t0 = Instant::now();

        let mut rclick = |ui: &mut UiState, row: u16| {
            handle_mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Right),
                    column: 12,
                    row,
                    modifiers: KeyModifiers::NONE,
                },
                ui,
                &mut theme,
                None,
                &mut active_custom,
                &mut user_cycled_theme,
                None,
                &mut interval_ms,
                &mut paused,
                &collector,
                &state,
                t0,
            )
        };

        // Right-clicking childless orphan root (row 8) is a no-op without mutating selection.
        ui.proc_ui.selected = 0;
        ui.proc_ui.selected_pid = Some(1);
        assert!(!rclick(&mut ui, 8).redraw);
        assert_eq!(ui.proc_ui.selected, 0);
        assert_eq!(ui.proc_ui.selected_pid, Some(1));

        // Right-clicking sub-branch parent (row 6, PID 100) collapses only PID 100, then expands.
        assert!(rclick(&mut ui, 6).redraw);
        assert!(ui.proc_ui.collapsed_pids.contains(&100));
        assert!(!ui.proc_ui.collapsed_pids.contains(&1));
        assert_eq!(
            ui.toast.as_ref().map(|(m, _)| m.as_str()),
            Some("Collapsed PID 100")
        );
        assert!(rclick(&mut ui, 6).redraw);
        assert!(ui.proc_ui.collapsed_pids.is_empty());
        assert_eq!(
            ui.toast.as_ref().map(|(m, _)| m.as_str()),
            Some("Expanded PID 100")
        );

        // Right-clicking leaf under sub-branch (row 7, PID 101) folds its parent branch (PID 100).
        ui.proc_ui.selected = 2;
        ui.proc_ui.selected_pid = Some(101);
        assert!(rclick(&mut ui, 7).redraw);
        assert!(ui.proc_ui.collapsed_pids.contains(&100));
        assert!(!ui.proc_ui.collapsed_pids.contains(&1));
        assert_eq!(ui.proc_ui.selected, 1);
        assert_eq!(ui.proc_ui.selected_pid, Some(100));
        assert_eq!(
            ui.toast.as_ref().map(|(m, _)| m.as_str()),
            Some("Collapsed PID 100")
        );
        assert!(rclick(&mut ui, 6).redraw);
        assert!(ui.proc_ui.collapsed_pids.is_empty());

        // Right-clicking root (row 5, PID 1) collapses and re-expands root.
        assert!(rclick(&mut ui, 5).redraw);
        assert!(ui.proc_ui.collapsed_pids.contains(&1));
        assert!(rclick(&mut ui, 5).redraw);
        assert!(ui.proc_ui.collapsed_pids.is_empty());
    }
}

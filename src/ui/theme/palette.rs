// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! OSC 4/10/11 terminal palette probing for automatic truecolor ramps in the `none` theme.

use ratatui::style::Color;

/// Queried 24-bit RGB terminal palette (default fg/bg plus ANSI indices `0..16`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TerminalPalette {
    /// Default foreground color returned by OSC 10.
    pub fg: Option<(u8, u8, u8)>,
    /// Default background color returned by OSC 11.
    pub bg: Option<(u8, u8, u8)>,
    /// Palette slots `0..16` returned by OSC 4.
    pub ansi: [Option<(u8, u8, u8)>; 16],
}

impl TerminalPalette {
    /// Returns `true` when no foreground, background, or ANSI palette slot was captured.
    pub fn is_empty(&self) -> bool {
        self.fg.is_none() && self.bg.is_none() && self.ansi.iter().all(Option::is_none)
    }

    /// Resolves a named 16-color ANSI [`Color`] to its probed [`Color::Rgb`] value, if known.
    pub fn resolve_ansi(&self, color: Color) -> Color {
        let idx = match color {
            Color::Black => 0,
            Color::Red => 1,
            Color::Green => 2,
            Color::Yellow => 3,
            Color::Blue => 4,
            Color::Magenta => 5,
            Color::Cyan => 6,
            Color::Gray => 7,
            Color::DarkGray => 8,
            Color::LightRed => 9,
            Color::LightGreen => 10,
            Color::LightYellow => 11,
            Color::LightBlue => 12,
            Color::LightMagenta => 13,
            Color::LightCyan => 14,
            Color::White => 15,
            other => return other,
        };
        match self.ansi[idx] {
            Some((r, g, b)) => Color::Rgb(r, g, b),
            None => color,
        }
    }
}

/// Returns `true` when terminal environment variables indicate 24-bit truecolor support.
pub fn env_supports_truecolor(
    term: Option<&str>,
    colorterm: Option<&str>,
    term_program: Option<&str>,
    wt_session: Option<&str>,
) -> bool {
    let term_norm = term.map(|s| s.trim().to_ascii_lowercase());
    let prog_norm = term_program.map(|s| s.trim().to_ascii_lowercase());
    let colorterm_norm = colorterm.map(|s| s.trim().to_ascii_lowercase());

    if matches!(
        term_norm.as_deref(),
        Some("dumb" | "linux" | "cons25" | "vt100" | "vt220")
    ) {
        return false;
    }
    // macOS Terminal.app answers OSC 4/10/11 queries but does not render 24-bit RGB escapes.
    if prog_norm.as_deref() == Some("apple_terminal") {
        return false;
    }
    if matches!(colorterm_norm.as_deref(), Some("truecolor" | "24bit")) {
        return true;
    }
    if wt_session.is_some_and(|s| !s.trim().is_empty()) {
        return true;
    }
    if let Some(t) = term_norm.as_deref()
        && (t.contains("direct")
            || [
                "foot",
                "rio",
                "kitty",
                "xterm-kitty",
                "ghostty",
                "xterm-ghostty",
                "wezterm",
                "alacritty",
            ]
            .iter()
            .any(|prefix| t.starts_with(prefix)))
    {
        return true;
    }
    matches!(
        prog_norm.as_deref(),
        Some(
            "wezterm"
                | "iterm.app"
                | "ghostty"
                | "rio"
                | "alacritty"
                | "kitty"
                | "vscode"
                | "hyper"
                | "tabby"
                | "mintty"
        )
    )
}

/// Returns `true` when running inside a terminal multiplexer (`tmux`, `screen`, or `zellij`).
///
/// Multiplexers may reply to DA1 locally before forwarding OSC 4/10/11 replies from the outer
/// terminal, so probing is skipped inside them to keep startup input clean.
pub fn env_in_multiplexer(
    term: Option<&str>,
    tmux: Option<&str>,
    sty: Option<&str>,
    zellij: Option<&str>,
) -> bool {
    if [tmux, sty, zellij]
        .into_iter()
        .any(|var| var.is_some_and(|s| !s.trim().is_empty()))
    {
        return true;
    }
    term.map(|s| s.trim().to_ascii_lowercase())
        .is_some_and(|t| t.starts_with("tmux") || t.starts_with("screen"))
}

#[cfg(any(unix, windows, test))]
fn ends_with_da1(buf: &[u8]) -> bool {
    let Some(mut idx) = buf.len().checked_sub(1) else {
        return false;
    };
    if buf[idx] != b'c' {
        return false;
    }
    while idx > 0 && (buf[idx - 1].is_ascii_digit() || buf[idx - 1] == b';') {
        idx -= 1;
    }
    buf[..idx].ends_with(b"\x1b[?")
}

fn parse_channel(hex: &str) -> Option<u8> {
    if hex.is_empty() || hex.len() > 4 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let val = u16::from_str_radix(hex, 16).ok()?;
    let byte = match hex.len() {
        1 => val * 0x11,
        2 => val,
        3 => val >> 4,
        4 => val >> 8,
        _ => return None,
    };
    Some(byte as u8)
}

/// Parses an XParseColor / OSC color specification (`rgb:`, `rgba:`, `#RRGGBB`, or `#RRRRGGGGBBBB`).
pub fn parse_osc_color(spec: &str) -> Option<(u8, u8, u8)> {
    let s = spec.trim();
    if s.is_empty() {
        return None;
    }

    if let Some(hex) = s.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return match hex.len() {
            6 => Some((
                u8::from_str_radix(&hex[0..2], 16).ok()?,
                u8::from_str_radix(&hex[2..4], 16).ok()?,
                u8::from_str_radix(&hex[4..6], 16).ok()?,
            )),
            12 => Some((
                u8::from_str_radix(&hex[0..2], 16).ok()?,
                u8::from_str_radix(&hex[4..6], 16).ok()?,
                u8::from_str_radix(&hex[8..10], 16).ok()?,
            )),
            _ => None,
        };
    }

    let lower = s.to_ascii_lowercase();
    let (rest, expected_parts) = if let Some(r) = lower.strip_prefix("rgb:") {
        (r, 3)
    } else {
        (lower.strip_prefix("rgba:")?, 4)
    };

    let parts: Vec<&str> = rest.split('/').collect();
    if parts.len() != expected_parts {
        return None;
    }
    if expected_parts == 4 && parse_channel(parts[3]).is_none() {
        return None;
    }
    Some((
        parse_channel(parts[0])?,
        parse_channel(parts[1])?,
        parse_channel(parts[2])?,
    ))
}

fn apply_osc_payload(payload: &[u8], palette: &mut TerminalPalette) {
    let Ok(text) = std::str::from_utf8(payload) else {
        return;
    };
    let mut parts = text.split(';');
    let Some(code) = parts.next() else {
        return;
    };
    match code.trim() {
        "10" => {
            if let Some(spec) = parts.next()
                && let Some(rgb) = parse_osc_color(spec)
            {
                palette.fg = Some(rgb);
            }
        }
        "11" => {
            if let Some(spec) = parts.next()
                && let Some(rgb) = parse_osc_color(spec)
            {
                palette.bg = Some(rgb);
            }
        }
        "4" => {
            while let (Some(idx_s), Some(spec)) = (parts.next(), parts.next()) {
                if let Ok(idx) = idx_s.trim().parse::<usize>()
                    && idx < 16
                    && let Some(rgb) = parse_osc_color(spec)
                {
                    palette.ansi[idx] = Some(rgb);
                }
            }
        }
        _ => {}
    }
}

/// Parses OSC 4/10/11 color replies and detects whether a DA1 sentinel (`\x1b[?...c`) arrived.
pub fn parse_osc_palette_responses(bytes: &[u8]) -> (TerminalPalette, bool) {
    let mut palette = TerminalPalette::default();
    let mut saw_da1 = false;
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] != 0x1b || i + 1 >= bytes.len() {
            i += 1;
            continue;
        }
        match bytes[i + 1] {
            b']' => {
                let start = i + 2;
                let mut j = start;
                let mut ended = false;
                while j < bytes.len() {
                    if bytes[j] == 0x07 {
                        apply_osc_payload(&bytes[start..j], &mut palette);
                        i = j + 1;
                        ended = true;
                        break;
                    }
                    if bytes[j] == 0x1b && j + 1 < bytes.len() {
                        if bytes[j + 1] == b'\\' {
                            apply_osc_payload(&bytes[start..j], &mut palette);
                            i = j + 2;
                            ended = true;
                            break;
                        }
                        if bytes[j + 1] == b']' {
                            // Unterminated OSC superseded by a new OSC introducer.
                            i = j;
                            ended = true;
                            break;
                        }
                    }
                    j += 1;
                }
                if !ended {
                    break;
                }
            }
            b'[' if i + 2 < bytes.len() && bytes[i + 2] == b'?' => {
                let mut j = i + 3;
                while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b';') {
                    j += 1;
                }
                if j >= bytes.len() {
                    break;
                }
                if bytes[j] == b'c' {
                    saw_da1 = true;
                    i = j + 1;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }

    (palette, saw_da1)
}

#[cfg(any(unix, windows, test))]
fn build_osc_palette_query() -> String {
    let mut query = String::with_capacity(256);
    query.push_str("\x1b]10;?\x1b\\\x1b]11;?\x1b\\");
    for idx in 0..16 {
        use std::fmt::Write as _;
        let _ = write!(query, "\x1b]4;{idx};?\x1b\\");
    }
    query.push_str("\x1b[c");
    query
}

#[cfg(any(windows, test))]
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct WinKeyEventRecord {
    key_down: i32,
    repeat_count: u16,
    virtual_key_code: u16,
    virtual_scan_code: u16,
    unicode_char: u16,
    control_key_state: u32,
}

#[cfg(any(windows, test))]
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct WinInputRecord {
    event_type: u16,
    _pad: u16,
    key: WinKeyEventRecord,
}

#[cfg(any(windows, test))]
fn extract_win_vt_input_bytes(
    event_type: u16,
    key_down: i32,
    repeat_count: u16,
    unicode_char: u16,
) -> Option<(u8, usize)> {
    const KEY_EVENT: u16 = 0x0001;
    if event_type == KEY_EVENT && key_down != 0 && unicode_char != 0 && unicode_char <= 0x7F {
        Some((unicode_char as u8, usize::from(repeat_count.max(1))))
    } else {
        None
    }
}

/// Probes the active terminal's default fg/bg and ANSI 0..15 palette via OSC 4/10/11 + DA1.
///
/// Must be called after entering raw mode and before enabling mouse capture or polling events.
/// Reads one byte at a time so probing stops on the exact terminating `c` of DA1 without
/// consuming queued startup keypresses, waits up to the full 200 ms deadline, and flushes unread
/// stdin (`tcflush`) only when DA1 was not seen so late/partial replies never leak into input.
/// Returns `None` on non-truecolor terminals, inside multiplexers (`tmux`/`screen`/`zellij`), on
/// non-Unix targets, on non-TTY stdio, or on timeouts.
#[cfg(unix)]
pub fn probe_terminal_palette() -> Option<TerminalPalette> {
    use std::io::Write;
    use std::time::{Duration, Instant};

    let term = std::env::var("TERM").ok();
    let colorterm = std::env::var("COLORTERM").ok();
    let term_program = std::env::var("TERM_PROGRAM").ok();
    let wt_session = std::env::var("WT_SESSION").ok();
    let tmux = std::env::var("TMUX").ok();
    let sty = std::env::var("STY").ok();
    let zellij = std::env::var("ZELLIJ")
        .ok()
        .or_else(|| std::env::var("ZELLIJ_SESSION_NAME").ok());
    if !env_supports_truecolor(
        term.as_deref(),
        colorterm.as_deref(),
        term_program.as_deref(),
        wt_session.as_deref(),
    ) || env_in_multiplexer(
        term.as_deref(),
        tmux.as_deref(),
        sty.as_deref(),
        zellij.as_deref(),
    ) {
        return None;
    }

    // SAFETY: `isatty` performs no dereferences and only inspects integer file descriptors.
    if unsafe { libc::isatty(libc::STDIN_FILENO) != 1 || libc::isatty(libc::STDOUT_FILENO) != 1 } {
        return None;
    }

    let query = build_osc_palette_query();

    let mut stdout = std::io::stdout();
    if stdout.write_all(query.as_bytes()).is_err() || stdout.flush().is_err() {
        return None;
    }

    const MAX_BUF: usize = 4096;
    const PROBE_TIMEOUT_MS: u64 = 200;
    let deadline = Instant::now() + Duration::from_millis(PROBE_TIMEOUT_MS);
    let mut buf = Vec::with_capacity(512);
    let mut saw_da1 = false;

    while buf.len() < MAX_BUF {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let remaining_ms = deadline
            .saturating_duration_since(now)
            .as_millis()
            .min(i32::MAX as u128) as i32;
        let timeout_ms = remaining_ms.max(1);

        let mut pfd = libc::pollfd {
            fd: libc::STDIN_FILENO,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` points to a valid single-element stack `pollfd` for open stdin.
        let ready = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if ready < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if ready == 0 {
            if Instant::now() >= deadline {
                break;
            }
            continue;
        }
        if (pfd.revents & libc::POLLIN) == 0 {
            break;
        }

        // Read one byte at a time so we stop on DA1's final `c` without swallowing trailing keys.
        let mut byte = 0u8;
        // SAFETY: `byte` is valid writable 1-byte stack memory.
        let n = unsafe { libc::read(libc::STDIN_FILENO, (&mut byte as *mut u8).cast(), 1) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if n == 0 {
            break;
        }
        buf.push(byte);
        if ends_with_da1(&buf) {
            saw_da1 = true;
            break;
        }
    }

    if !saw_da1 {
        // SAFETY: `tcflush` only operates on the open tty stdin file descriptor.
        unsafe {
            libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH);
        }
    }

    let (palette, _) = parse_osc_palette_responses(&buf);
    (!palette.is_empty()).then_some(palette)
}

/// Probes the active Windows Terminal / ConPTY palette via OSC 4/10/11 + DA1 using VT console modes.
#[cfg(windows)]
pub fn probe_terminal_palette() -> Option<TerminalPalette> {
    use std::ffi::c_void;
    use std::io::Write;
    use std::time::{Duration, Instant};

    const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
    const ENABLE_VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;
    const WAIT_OBJECT_0: u32 = 0;

    #[link(name = "kernel32")]
    // SAFETY: Win32 kernel32 console FFI signatures match the Windows SDK ABI.
    unsafe extern "system" {
        fn GetStdHandle(n_std_handle: u32) -> *mut c_void;
        fn GetConsoleMode(handle: *mut c_void, lp_mode: *mut u32) -> i32;
        fn SetConsoleMode(handle: *mut c_void, dw_mode: u32) -> i32;
        fn WaitForSingleObject(handle: *mut c_void, dw_milliseconds: u32) -> u32;
        fn ReadConsoleInputW(
            console_input: *mut c_void,
            lp_buffer: *mut WinInputRecord,
            n_length: u32,
            lp_number_of_events_read: *mut u32,
        ) -> i32;
        fn FlushConsoleInputBuffer(console_input: *mut c_void) -> i32;
    }

    struct ConsoleModeGuard {
        in_handle: *mut c_void,
        out_handle: *mut c_void,
        orig_in_mode: u32,
        orig_out_mode: u32,
    }

    impl Drop for ConsoleModeGuard {
        fn drop(&mut self) {
            // SAFETY: restores the console modes captured from these live standard handles.
            unsafe {
                let _ = SetConsoleMode(self.in_handle, self.orig_in_mode);
                let _ = SetConsoleMode(self.out_handle, self.orig_out_mode);
            }
        }
    }

    let term = std::env::var("TERM").ok();
    let colorterm = std::env::var("COLORTERM").ok();
    let term_program = std::env::var("TERM_PROGRAM").ok();
    let wt_session = std::env::var("WT_SESSION").ok();
    let tmux = std::env::var("TMUX").ok();
    let sty = std::env::var("STY").ok();
    let zellij = std::env::var("ZELLIJ")
        .ok()
        .or_else(|| std::env::var("ZELLIJ_SESSION_NAME").ok());
    if !env_supports_truecolor(
        term.as_deref(),
        colorterm.as_deref(),
        term_program.as_deref(),
        wt_session.as_deref(),
    ) || env_in_multiplexer(
        term.as_deref(),
        tmux.as_deref(),
        sty.as_deref(),
        zellij.as_deref(),
    ) {
        return None;
    }

    // SAFETY: `GetStdHandle` accepts constant standard handle selectors.
    let (in_handle, out_handle) = unsafe {
        (
            GetStdHandle(STD_INPUT_HANDLE),
            GetStdHandle(STD_OUTPUT_HANDLE),
        )
    };
    if in_handle.is_null()
        || in_handle == INVALID_HANDLE_VALUE
        || out_handle.is_null()
        || out_handle == INVALID_HANDLE_VALUE
    {
        return None;
    }

    let mut orig_in_mode = 0u32;
    let mut orig_out_mode = 0u32;
    // SAFETY: `GetConsoleMode` returns 0 cleanly when stdin or stdout is redirected/piped.
    if unsafe { GetConsoleMode(in_handle, &mut orig_in_mode) } == 0
        || unsafe { GetConsoleMode(out_handle, &mut orig_out_mode) } == 0
    {
        return None;
    }

    let _mode_guard = ConsoleModeGuard {
        in_handle,
        out_handle,
        orig_in_mode,
        orig_out_mode,
    };
    let desired_out = orig_out_mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
    let desired_in = orig_in_mode | ENABLE_VIRTUAL_TERMINAL_INPUT;
    // SAFETY: enables VT processing/input on verified console handles; restored by `_mode_guard`.
    if (desired_out != orig_out_mode && unsafe { SetConsoleMode(out_handle, desired_out) } == 0)
        || (desired_in != orig_in_mode && unsafe { SetConsoleMode(in_handle, desired_in) } == 0)
    {
        return None;
    }

    let query = build_osc_palette_query();
    let mut stdout = std::io::stdout();
    if stdout.write_all(query.as_bytes()).is_err() || stdout.flush().is_err() {
        return None;
    }

    const MAX_BUF: usize = 4096;
    const PROBE_TIMEOUT_MS: u64 = 200;
    let deadline = Instant::now() + Duration::from_millis(PROBE_TIMEOUT_MS);
    let mut buf = Vec::with_capacity(512);
    let mut saw_da1 = false;

    'read: while buf.len() < MAX_BUF {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let remaining_ms = deadline
            .saturating_duration_since(now)
            .as_millis()
            .min(u32::MAX as u128) as u32;
        // SAFETY: `in_handle` is a valid console input handle.
        let wait = unsafe { WaitForSingleObject(in_handle, remaining_ms.max(1)) };
        if wait != WAIT_OBJECT_0 {
            break;
        }

        let mut rec = WinInputRecord::default();
        let mut read = 0u32;
        // SAFETY: `rec` holds 1 writable `INPUT_RECORD` struct matching Win32 ABI.
        if unsafe { ReadConsoleInputW(in_handle, &mut rec, 1, &mut read) } == 0 || read == 0 {
            break;
        }
        if let Some((byte, count)) = extract_win_vt_input_bytes(
            rec.event_type,
            rec.key.key_down,
            rec.key.repeat_count,
            rec.key.unicode_char,
        ) {
            for _ in 0..count {
                if buf.len() >= MAX_BUF {
                    break 'read;
                }
                buf.push(byte);
                if ends_with_da1(&buf) {
                    saw_da1 = true;
                    break 'read;
                }
            }
        }
    }

    if !saw_da1 {
        // SAFETY: flushes unread partial/late OSC replies so they never leak into crossterm.
        unsafe {
            let _ = FlushConsoleInputBuffer(in_handle);
        }
    }

    let (palette, _) = parse_osc_palette_responses(&buf);
    (!palette.is_empty()).then_some(palette)
}

/// Stub returning `None` on targets without Unix tty or Windows console VT probing.
#[cfg(not(any(unix, windows)))]
pub fn probe_terminal_palette() -> Option<TerminalPalette> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_osc_color_handles_all_supported_formats_and_rejects_invalid() {
        assert_eq!(parse_osc_color("rgb:f/0/a"), Some((0xff, 0x00, 0xaa)));
        assert_eq!(parse_osc_color("rgb:1e/1e/2e"), Some((0x1e, 0x1e, 0x2e)));
        assert_eq!(parse_osc_color("rgb:89a/b4f/f0c"), Some((0x89, 0xb4, 0xf0)));
        assert_eq!(
            parse_osc_color("RGB:f2f2/f4f4/f8f8"),
            Some((0xf2, 0xf4, 0xf8))
        );
        assert_eq!(
            parse_osc_color("rgba:3333/b1b1/ffff/eeee"),
            Some((0x33, 0xb1, 0xff))
        );
        assert_eq!(parse_osc_color("#42be65"), Some((0x42, 0xbe, 0x65)));
        assert_eq!(parse_osc_color("#ee1253349656"), Some((0xee, 0x53, 0x96)));

        assert_eq!(parse_osc_color(""), None);
        assert_eq!(parse_osc_color("rgb:12/34"), None);
        assert_eq!(parse_osc_color("rgba:12/34/56"), None);
        assert_eq!(parse_osc_color("rgba:12/34/56/zz"), None);
        assert_eq!(parse_osc_color("rgb:12345/00/00"), None);
        assert_eq!(parse_osc_color("#fff"), None);
        assert_eq!(parse_osc_color("#12345g"), None);
        assert_eq!(parse_osc_color("unknown"), None);
    }

    #[test]
    fn parse_osc_palette_responses_supports_bel_st_chained_and_partial() {
        let raw = concat!(
            "\x1b]10;rgb:f2f2/f4f4/f8f8\x07",
            "\x1b]11;rgb:0000/0000/0000\x1b\\",
            "\x1b]4;0;rgb:2626/2626/2626;4;rgb:3333/b1b1/ffff;15;#ffffff\x1b\\",
            "\x1b]4;6;rgb:3d/db/d9\x07",
            "\x1b]4;99;rgb:ff/00/00\x07",
            "\x1b[?62;22c",
        );
        let (pal, saw_da1) = parse_osc_palette_responses(raw.as_bytes());
        assert!(saw_da1);
        assert_eq!(pal.fg, Some((0xf2, 0xf4, 0xf8)));
        assert_eq!(pal.bg, Some((0x00, 0x00, 0x00)));
        assert_eq!(pal.ansi[0], Some((0x26, 0x26, 0x26)));
        assert_eq!(pal.ansi[4], Some((0x33, 0xb1, 0xff)));
        assert_eq!(pal.ansi[6], Some((0x3d, 0xdb, 0xd9)));
        assert_eq!(pal.ansi[15], Some((0xff, 0xff, 0xff)));
        assert_eq!(pal.ansi[1], None);
        assert_eq!(pal.resolve_ansi(Color::Blue), Color::Rgb(0x33, 0xb1, 0xff));
        assert_eq!(pal.resolve_ansi(Color::Red), Color::Red);
        assert_eq!(pal.resolve_ansi(Color::Reset), Color::Reset);

        // Partial, non-UTF-8, and truncated inputs never panic.
        let garbage = b"\x1b]11;rgb:11/22/33\x07\x1b]10;\xff\xfe\x07\x1b]4;1;rgb:aa/bb/cc";
        let (partial, da1) = parse_osc_palette_responses(garbage);
        assert!(!da1);
        assert_eq!(partial.bg, Some((0x11, 0x22, 0x33)));
        assert_eq!(partial.fg, None);
        assert_eq!(partial.ansi[1], None);

        // Superseded unterminated OSC still parses the subsequent OSC and DA1.
        let superseded = b"\x1b]10;rgb:01/02\x1b]10;rgb:aa/bb/cc\x07\x1b[?1;2c";
        let (recovered, da1_rec) = parse_osc_palette_responses(superseded);
        assert!(da1_rec);
        assert_eq!(recovered.fg, Some((0xaa, 0xbb, 0xcc)));
    }

    #[test]
    fn env_supports_truecolor_filters_terminals_accurately() {
        assert!(env_supports_truecolor(
            Some("xterm-256color"),
            Some("truecolor"),
            None,
            None
        ));
        assert!(env_supports_truecolor(None, Some("24BIT"), None, None));
        assert!(env_supports_truecolor(Some("foot"), None, None, None));
        assert!(env_supports_truecolor(Some("rio"), None, None, None));
        assert!(env_supports_truecolor(
            Some("xterm-kitty"),
            None,
            None,
            None
        ));
        assert!(env_supports_truecolor(
            Some("xterm-direct"),
            None,
            None,
            None
        ));
        assert!(env_supports_truecolor(
            Some("xterm-256color"),
            None,
            Some("iTerm.app"),
            None
        ));
        assert!(env_supports_truecolor(
            Some("xterm-256color"),
            None,
            None,
            Some("guid-123")
        ));

        assert!(!env_supports_truecolor(
            Some("dumb"),
            Some("truecolor"),
            None,
            None
        ));
        assert!(!env_supports_truecolor(
            Some("linux"),
            Some("truecolor"),
            None,
            None
        ));
        assert!(!env_supports_truecolor(
            Some("xterm-256color"),
            Some("truecolor"),
            Some("Apple_Terminal"),
            None
        ));
        assert!(!env_supports_truecolor(
            Some("xterm-256color"),
            None,
            None,
            None
        ));
        assert!(!env_supports_truecolor(None, None, None, None));
    }

    #[test]
    fn env_in_multiplexer_detects_tmux_screen_and_zellij() {
        assert!(env_in_multiplexer(
            Some("xterm-256color"),
            Some("/tmp/tmux-1000/default,123,0"),
            None,
            None
        ));
        assert!(env_in_multiplexer(
            Some("xterm-256color"),
            None,
            Some("1234.pts-0"),
            None
        ));
        assert!(env_in_multiplexer(
            Some("xterm-256color"),
            None,
            None,
            Some("0")
        ));
        assert!(env_in_multiplexer(Some("tmux-256color"), None, None, None));
        assert!(env_in_multiplexer(
            Some("SCREEN-256color"),
            None,
            None,
            None
        ));
        assert!(!env_in_multiplexer(
            Some("foot"),
            Some("  "),
            None,
            Some("")
        ));
        assert!(!env_in_multiplexer(Some("rio"), None, None, None));
        assert!(!env_in_multiplexer(
            Some("xterm-256color"),
            None,
            None,
            None
        ));
    }

    #[test]
    fn ends_with_da1_matches_only_complete_trailing_da1() {
        assert!(ends_with_da1(b"\x1b[?62;22c"));
        assert!(ends_with_da1(b"\x1b[?c"));
        assert!(ends_with_da1(b"\x1b]10;rgb:11/22/33\x07\x1b[?1;2c"));

        assert!(!ends_with_da1(b""));
        assert!(!ends_with_da1(b"c"));
        assert!(!ends_with_da1(b"\x1b[?62;22"));
        assert!(!ends_with_da1(b"\x1b]10;rgb:11/22/cc"));
        assert!(!ends_with_da1(b"\x1b]10;1c"));
        assert!(!ends_with_da1(b"\x1b[?62;22cq"));
    }

    #[test]
    fn build_osc_palette_query_requests_osc10_osc11_osc4_and_da1() {
        let q = build_osc_palette_query();
        assert!(q.starts_with("\x1b]10;?\x1b\\\x1b]11;?\x1b\\"));
        for idx in 0..16 {
            assert!(q.contains(&format!("\x1b]4;{idx};?\x1b\\")));
        }
        assert!(q.ends_with("\x1b[c"));
    }

    #[test]
    fn win_input_record_layout_and_vt_byte_extraction() {
        assert_eq!(std::mem::size_of::<WinKeyEventRecord>(), 16);
        assert_eq!(std::mem::size_of::<WinInputRecord>(), 20);
        assert_eq!(std::mem::offset_of!(WinInputRecord, event_type), 0);
        assert_eq!(std::mem::offset_of!(WinInputRecord, key), 4);
        assert_eq!(std::mem::offset_of!(WinKeyEventRecord, key_down), 0);
        assert_eq!(std::mem::offset_of!(WinKeyEventRecord, repeat_count), 4);
        assert_eq!(std::mem::offset_of!(WinKeyEventRecord, unicode_char), 10);

        assert_eq!(
            extract_win_vt_input_bytes(0x0001, 1, 1, u16::from(b'\x1b')),
            Some((0x1b, 1))
        );
        assert_eq!(
            extract_win_vt_input_bytes(0x0001, 1, 0, u16::from(b'c')),
            Some((b'c', 1))
        );
        assert_eq!(
            extract_win_vt_input_bytes(0x0001, 1, 3, u16::from(b'0')),
            Some((b'0', 3))
        );
        assert_eq!(
            extract_win_vt_input_bytes(0x0001, 0, 1, u16::from(b'c')),
            None
        );
        assert_eq!(
            extract_win_vt_input_bytes(0x0002, 1, 1, u16::from(b'c')),
            None
        );
        assert_eq!(extract_win_vt_input_bytes(0x0001, 1, 1, 0), None);
        assert_eq!(extract_win_vt_input_bytes(0x0001, 1, 1, 0x0080), None);
    }
}

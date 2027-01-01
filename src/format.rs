// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Compact human-readable numeric formatters for TUI labels and axes.

/// Formats a byte count using binary IEC units (`B`, `KiB`, `MiB`, `GiB`, `TiB`).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= 1024.0 && idx < UNITS.len() - 1 {
        val /= 1024.0;
        idx += 1;
    }
    if val >= 100.0 {
        format!("{val:.0} {}", UNITS[idx])
    } else if val >= 10.0 {
        format!("{val:.1} {}", UNITS[idx])
    } else {
        format!("{val:.2} {}", UNITS[idx])
    }
}

/// Formats a byte count concisely for tight columns (`4.2G`, `512M`, `12K`, `0B`).
pub fn format_bytes_compact(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    if bytes < 1024 {
        return format!("{bytes}B");
    }
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= 1024.0 && idx < UNITS.len() - 1 {
        val /= 1024.0;
        idx += 1;
    }
    if val >= 100.0 {
        format!("{val:.0}{}", UNITS[idx])
    } else {
        format!("{val:.1}{}", UNITS[idx])
    }
}

/// Formats a byte-per-second throughput rate (`12.4 MiB/s`).
pub fn format_rate(bps: f64) -> String {
    if !bps.is_finite() || bps <= 0.0 {
        return "0 B/s".to_string();
    }
    format!("{}/s", format_bytes(bps.round() as u64))
}

/// Formats a byte-per-second throughput rate compactly for graph axes (`12M/s`).
pub fn format_rate_compact(bps: f64) -> String {
    if !bps.is_finite() || bps <= 0.0 {
        return "0B/s".to_string();
    }
    format!("{}/s", format_bytes_compact(bps.round() as u64))
}

/// Formats a byte-per-second network rate in SI bits/sec (`bps`, `Kbps`, `Mbps`, `Gbps`, `Tbps`).
pub fn format_bit_rate(bytes_per_sec: f64) -> String {
    const UNITS: [&str; 4] = ["Kbps", "Mbps", "Gbps", "Tbps"];
    if !bytes_per_sec.is_finite() || bytes_per_sec <= 0.0 {
        return "0 bps".to_string();
    }
    let bits = bytes_per_sec * 8.0;
    if bits < 999.5 {
        return format!("{bits:.0} bps");
    }
    let mut val = bits / 1000.0;
    let mut idx = 0usize;
    while val >= 999.5 && idx < UNITS.len() - 1 {
        val /= 1000.0;
        idx += 1;
    }
    if val >= 100.0 {
        format!("{val:.0} {}", UNITS[idx])
    } else if val >= 10.0 {
        format!("{val:.1} {}", UNITS[idx])
    } else {
        format!("{val:.2} {}", UNITS[idx])
    }
}

/// Formats a byte-per-second network rate compactly in SI bits/sec (`<= 7` chars for graph axes).
pub fn format_bit_rate_compact(bytes_per_sec: f64) -> String {
    const UNITS: [&str; 4] = ["Kbps", "Mbps", "Gbps", "Tbps"];
    if !bytes_per_sec.is_finite() || bytes_per_sec <= 0.0 {
        return "0bps".to_string();
    }
    let bits = bytes_per_sec * 8.0;
    if bits < 999.5 {
        return format!("{bits:.0}bps");
    }
    let mut val = bits / 1000.0;
    let mut idx = 0usize;
    while val >= 999.5 && idx < UNITS.len() - 1 {
        val /= 1000.0;
        idx += 1;
    }
    if val >= 9.95 {
        format!("{val:.0}{}", UNITS[idx])
    } else {
        format!("{val:.1}{}", UNITS[idx])
    }
}

/// Formats cumulative CPU execution time given in milliseconds (`420ms`, `12.4s`, `1m 23.4s`, `2h 04m`).
pub fn format_cpu_time_ms(ms: u64) -> String {
    if ms < 1_000 {
        return format!("{ms}ms");
    }
    let total_secs = ms as f64 / 1_000.0;
    if total_secs < 60.0 {
        return format!("{total_secs:.1}s");
    }
    let whole_secs = ms / 1_000;
    if whole_secs < 3_600 {
        let mins = whole_secs / 60;
        let rem_secs = (ms % 60_000) as f64 / 1_000.0;
        return format!("{mins}m {rem_secs:04.1}s");
    }
    let hours = whole_secs / 3_600;
    let mins = (whole_secs % 3_600) / 60;
    format!("{hours}h {mins:02}m")
}

/// Formats large integer counts compactly (`820`, `12.4K`, `1.25M`, `3.40G`).
pub fn format_count(n: u64) -> String {
    if n < 1_000 {
        return n.to_string();
    }
    const UNITS: [&str; 3] = ["K", "M", "G"];
    let mut val = n as f64 / 1_000.0;
    let mut idx = 0usize;
    while val >= 999.5 && idx < UNITS.len() - 1 {
        val /= 1_000.0;
        idx += 1;
    }
    if val >= 100.0 {
        format!("{val:.0}{}", UNITS[idx])
    } else if val >= 10.0 {
        format!("{val:.1}{}", UNITS[idx])
    } else {
        format!("{val:.2}{}", UNITS[idx])
    }
}

/// Formats a TCP round-trip time given in microseconds (`42µs`, `7.3ms`, `59ms`, `1.25s`).
pub fn format_rtt_us(us: u32) -> String {
    if us < 1_000 {
        format!("{us}µs")
    } else if us < 10_000 {
        format!("{:.1}ms", f64::from(us) / 1_000.0)
    } else if us < 1_000_000 {
        format!("{:.0}ms", f64::from(us) / 1_000.0)
    } else {
        format!("{:.2}s", f64::from(us) / 1_000_000.0)
    }
}

/// Formats a duration in seconds (`3d 04:12:05` or `04:12:05`).
pub fn format_duration(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    let s = secs % 60;
    if days > 0 {
        format!("{days}d {hours:02}:{mins:02}:{s:02}")
    } else if hours > 0 {
        format!("{hours:02}:{mins:02}:{s:02}")
    } else {
        format!("{mins:02}:{s:02}")
    }
}

/// Formats a duration compactly for fixed-width table columns (`<= 8` characters).
pub fn format_duration_compact(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    let s = secs % 60;
    if days >= 1_000 {
        let raw = format!("{days}d");
        truncate_ellipsis(&raw, 8)
    } else if days > 0 {
        format!("{days}d {hours:02}h")
    } else if hours > 0 {
        format!("{hours:02}:{mins:02}:{s:02}")
    } else {
        format!("{mins:02}:{s:02}")
    }
}

/// Computes the full visible graph time horizon in seconds from ring capacity and interval.
pub fn graph_horizon_secs(capacity: usize, interval: std::time::Duration) -> u64 {
    (capacity as f64 * interval.as_secs_f64()).round().max(1.0) as u64
}

/// Formats a graph X-axis horizon duration as a rounded, readable label (`2 min`, `1 min`, `30s`).
pub fn format_horizon_label(secs: u64) -> String {
    if secs == 0 {
        return "0s".to_string();
    }
    if secs >= 3_600 {
        return format!("{}h", (secs + 1_800) / 3_600);
    }
    if secs >= 60 {
        if secs.is_multiple_of(60) {
            return format!("{} min", secs / 60);
        }
        if secs < 300 {
            let half_mins = (secs + 15) / 30;
            return if half_mins.is_multiple_of(2) {
                format!("{} min", half_mins / 2)
            } else if half_mins == 1 {
                "30s".to_string()
            } else {
                format!("{}.5 min", half_mins / 2)
            };
        }
        return format!("{} min", (secs + 30) / 60);
    }
    if secs >= 55 {
        return "1 min".to_string();
    }
    if secs >= 15 {
        return format!("{}s", ((secs + 2) / 5) * 5);
    }
    format!("{}s", secs.max(1))
}

/// Formats a clock frequency in MHz (`4.25 GHz` or `800 MHz`).
pub fn format_freq_mhz(mhz: u64) -> String {
    if mhz >= 1_000 {
        format!("{:.2} GHz", mhz as f64 / 1_000.0)
    } else {
        format!("{mhz} MHz")
    }
}

/// Formats power draw in watts (`14.2 W` or `118 W`).
pub fn format_watts(watts: f64) -> String {
    if !watts.is_finite() || watts < 0.0 {
        return "--".to_string();
    }
    if watts >= 100.0 {
        format!("{watts:.0} W")
    } else {
        format!("{watts:.1} W")
    }
}

/// Formats a temperature in degrees Celsius (`54.2°C`).
pub fn format_temp(temp_c: f32) -> String {
    if !temp_c.is_finite() {
        return "--".to_string();
    }
    format!("{temp_c:.0}°C")
}

/// Formats a percentage cleanly (`38.4%`).
pub fn format_pct(pct: f32) -> String {
    if !pct.is_finite() {
        return "0.0%".to_string();
    }
    format!("{pct:.1}%")
}

/// Formats a percentage compactly for 6-character table columns (`38.4%`, `1200%`).
pub fn format_pct_col(pct: f32) -> String {
    let val = if pct.is_finite() && pct >= 0.0 {
        pct
    } else {
        0.0
    };
    if val >= 999.95 {
        truncate_ellipsis(&format!("{val:.0}%"), 6)
    } else {
        format!("{val:.1}%")
    }
}

/// Normalizes a raw per-core (Irix) process CPU percentage to `0.0..=100.0` of total CPU capacity.
pub fn proc_cpu_total_pct(raw_pct: f32, logical_cores: usize) -> f32 {
    if !raw_pct.is_finite() || raw_pct <= 0.0 {
        return 0.0;
    }
    let cores = logical_cores.max(1) as f32;
    (raw_pct / cores).clamp(0.0, 100.0)
}

/// Scales a raw per-core (Irix) process CPU percentage according to the active display mode.
///
/// When `irix_mode` is `false` (default Solaris mode), returns `0.0..=100.0` of total CPU capacity.
/// When `irix_mode` is `true`, preserves the raw per-core percentage (`0.0..=N*100%`).
pub fn scale_proc_cpu_pct(raw_pct: f32, logical_cores: usize, irix_mode: bool) -> f32 {
    if !raw_pct.is_finite() || raw_pct <= 0.0 {
        return 0.0;
    }
    if irix_mode {
        raw_pct
    } else {
        proc_cpu_total_pct(raw_pct, logical_cores)
    }
}

/// Converts a raw per-core (Irix) process CPU percentage to logical core equivalents (`287.0% -> 2.87`).
pub fn proc_cpu_cores_used(raw_pct: f32) -> f32 {
    if !raw_pct.is_finite() || raw_pct <= 0.0 {
        return 0.0;
    }
    raw_pct / 100.0
}

/// Formats a logical-core-equivalent count compactly (`2.87`, `0.96`, `12.5`).
pub fn format_cores_eq(cores_used: f32) -> String {
    let val = if cores_used.is_finite() && cores_used >= 0.0 {
        cores_used
    } else {
        0.0
    };
    if val >= 9.995 {
        format!("{val:.1}")
    } else {
        format!("{val:.2}")
    }
}

/// Formats PSI 10s/60s/300s moving averages as a compact triplet (`0.0/0.2/0.3%`).
pub fn format_psi_triplet(avg: &retch_sysinfo::PsiAverages) -> String {
    let clean = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
    format!(
        "{:.1}/{:.1}/{:.1}%",
        clean(avg.avg10),
        clean(avg.avg60),
        clean(avg.avg300)
    )
}

/// Formats the 10-second PSI moving average compactly (`0.4%`).
pub fn format_psi_short(avg: &retch_sysinfo::PsiAverages) -> String {
    let v = if avg.avg10.is_finite() {
        avg.avg10.max(0.0)
    } else {
        0.0
    };
    format!("{v:.1}%")
}

/// Formats a battery charging state into a clean human-readable label.
pub fn format_battery_state(state: retch_sysinfo::BatteryState) -> &'static str {
    match state {
        retch_sysinfo::BatteryState::Charging => "Charging",
        retch_sysinfo::BatteryState::Discharging => "Discharging",
        retch_sysinfo::BatteryState::Full => "Full",
        retch_sysinfo::BatteryState::NotCharging => "Not charging",
        _ => "Unknown",
    }
}

/// Replaces ASCII/Unicode control characters with spaces so untrusted text cannot inject ANSI escapes.
pub fn sanitize_terminal_text(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// Formats a network link speed in Mbps for compact `{:>6}` columns (`100M`, `2402M`, `10G`, `11.5G`).
pub fn format_link_speed_mbps(mbps: u64) -> String {
    if mbps >= 10_000 {
        if mbps.is_multiple_of(1_000) {
            format!("{}G", mbps / 1_000)
        } else {
            format!("{:.1}G", mbps as f64 / 1_000.0)
        }
    } else {
        format!("{mbps}M")
    }
}

/// Formats a Wi-Fi PHY bitrate in Mbps concisely (`2402M`, `866M`, `6.5M`, `11.5G`).
/// Returns an empty string for non-finite or non-positive values.
pub fn format_wifi_rate_short(mbps: f64) -> String {
    if !mbps.is_finite() || mbps <= 0.0 {
        return String::new();
    }
    if mbps >= 10_000.0 {
        format!("{:.1}G", mbps / 1_000.0)
    } else if mbps >= 10.0 {
        format!("{mbps:.0}M")
    } else {
        format!("{mbps:.1}M")
    }
}

/// Maps a Wi-Fi PHY standard string (e.g. `802.11ax`) to a short generation label (`Wi-Fi 6`/`6E`).
pub fn format_wifi_standard(phy: &str, freq_mhz: Option<u32>) -> &str {
    match phy {
        "802.11be" => "Wi-Fi 7",
        "802.11ax" => {
            if freq_mhz.is_some_and(|f| f >= 5900) {
                "Wi-Fi 6E"
            } else {
                "Wi-Fi 6"
            }
        }
        "802.11ac" => "Wi-Fi 5",
        "802.11n" => "Wi-Fi 4",
        other => other,
    }
}

/// Formats a Wi-Fi frequency band label (`2.4GHz`, `5GHz`, `6GHz`) when in a known band.
pub fn format_wifi_band_label(freq_mhz: u32) -> Option<&'static str> {
    match freq_mhz {
        2400..=2500 => Some("2.4GHz"),
        4900..=5900 => Some("5GHz"),
        5925..=7125 => Some("6GHz"),
        _ => None,
    }
}

/// Formats Wi-Fi band, channel, and channel width concisely (e.g. `5GHz ch149 160MHz`).
pub fn format_wifi_band_short(
    freq_mhz: Option<u32>,
    channel: Option<u32>,
    width_mhz: Option<u16>,
) -> Option<String> {
    let mut parts = Vec::with_capacity(3);
    if let Some(band) = freq_mhz.and_then(format_wifi_band_label) {
        parts.push(band.to_string());
    }
    if let Some(ch) = channel {
        parts.push(format!("ch{ch}"));
    }
    if let Some(w) = width_mhz {
        parts.push(format!("{w}MHz"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

/// Truncates `text` to at most `max_chars` Unicode scalar values, appending `…` if cut.
pub fn truncate_ellipsis(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let mut out: String = text.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

/// Encodes raw bytes using standard RFC 4648 base64 with `=` padding.
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Wraps UTF-8 text (capped at 65,536 bytes on a char boundary) in an OSC 52 clipboard escape sequence.
pub fn format_osc52_clipboard(text: &str) -> String {
    const MAX_OSC52_BYTES: usize = 65_536;
    let end = if text.len() <= MAX_OSC52_BYTES {
        text.len()
    } else {
        let mut idx = MAX_OSC52_BYTES;
        while idx > 0 && !text.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
    };
    format!("\x1b]52;c;{}\x07", encode_base64(&text.as_bytes()[..end]))
}

/// Renders the newest `width` samples as an inline Unicode block sparkline (`▁`..`█`).
pub fn render_inline_sparkline(
    samples: &[f64],
    min_val: f64,
    max_val: f64,
    width: usize,
) -> String {
    const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    if width == 0 || samples.is_empty() {
        return String::new();
    }
    let start = samples.len().saturating_sub(width);
    let lo = if min_val.is_finite() { min_val } else { 0.0 };
    let hi = if max_val.is_finite() && max_val > lo {
        max_val
    } else {
        lo
    };
    let span = hi - lo;
    let mut out = String::with_capacity((samples.len() - start) * 3);
    for &raw in &samples[start..] {
        let v = if raw.is_finite() { raw } else { lo };
        let norm = if span > 0.0 {
            ((v - lo) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let idx = ((norm * 7.0).round() as usize).min(7);
        out.push(BARS[idx]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatters_handle_zero_and_scaling() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(2048), "2.00 KiB");
        assert_eq!(format_bytes_compact(5 * 1024 * 1024), "5.0M");
        assert_eq!(format_rate(f64::NAN), "0 B/s");
        assert_eq!(format_rate_compact(0.0), "0B/s");
        assert_eq!(format_duration(90_061), "1d 01:01:01");
        assert_eq!(format_freq_mhz(4250), "4.25 GHz");
        assert_eq!(format_freq_mhz(800), "800 MHz");
        assert_eq!(format_watts(12.34), "12.3 W");
        assert_eq!(format_temp(67.8), "68°C");
        assert_eq!(truncate_ellipsis("abcdef", 4), "abc…");
        assert_eq!(
            graph_horizon_secs(120, std::time::Duration::from_secs(1)),
            120
        );
        assert_eq!(format_horizon_label(120), "2 min");
        assert_eq!(format_horizon_label(117), "2 min");
        assert_eq!(format_horizon_label(60), "1 min");
        assert_eq!(format_horizon_label(58), "1 min");
        assert_eq!(format_horizon_label(30), "30s");
        assert_eq!(format_horizon_label(90), "1.5 min");
        assert_eq!(format_horizon_label(240), "4 min");
        assert_eq!(format_horizon_label(3_600), "1h");
    }

    #[test]
    fn format_duration_compact_stays_within_eight_chars() {
        for (secs, expected) in [
            (0, "00:00"),
            (42, "00:42"),
            (3_599, "59:59"),
            (3_600, "01:00:00"),
            (28_229, "07:50:29"),
            (86_399, "23:59:59"),
            (86_400, "1d 00h"),
            (90_061, "1d 01h"),
            (514_317, "5d 22h"),
            (999 * 86_400 + 23 * 3_600, "999d 23h"),
            (1_000 * 86_400, "1000d"),
        ] {
            let formatted = format_duration_compact(secs);
            assert_eq!(formatted, expected, "secs={secs}");
            assert!(formatted.chars().count() <= 8, "secs={secs}: {formatted:?}");
        }
        assert!(format_duration_compact(u64::MAX).chars().count() <= 8);
    }

    #[test]
    fn format_battery_state_covers_all_variants() {
        use retch_sysinfo::BatteryState;
        assert_eq!(format_battery_state(BatteryState::Charging), "Charging");
        assert_eq!(
            format_battery_state(BatteryState::Discharging),
            "Discharging"
        );
        assert_eq!(format_battery_state(BatteryState::Full), "Full");
        assert_eq!(
            format_battery_state(BatteryState::NotCharging),
            "Not charging"
        );
        assert_eq!(format_battery_state(BatteryState::Unknown), "Unknown");
    }

    #[test]
    fn format_bit_rate_scales_si_and_keeps_compact_within_axis_width() {
        assert_eq!(format_bit_rate(0.0), "0 bps");
        assert_eq!(format_bit_rate(-10.0), "0 bps");
        assert_eq!(format_bit_rate(f64::NAN), "0 bps");
        assert_eq!(format_bit_rate(100.0), "800 bps");
        assert_eq!(format_bit_rate(999.4 / 8.0), "999 bps");
        assert_eq!(format_bit_rate(999.5 / 8.0), "1.00 Kbps");
        assert_eq!(format_bit_rate(125_000.0), "1.00 Mbps");
        assert_eq!(format_bit_rate(1_550_000.0), "12.4 Mbps");
        assert_eq!(format_bit_rate(999_499.0 / 8.0), "999 Kbps");
        assert_eq!(format_bit_rate(999_500.0 / 8.0), "1.00 Mbps");
        assert_eq!(format_bit_rate(999_950.0 / 8.0), "1.00 Mbps");
        assert_eq!(format_bit_rate(125_000_000.0), "1.00 Gbps");

        assert_eq!(format_bit_rate_compact(0.0), "0bps");
        assert_eq!(format_bit_rate_compact(-1.0), "0bps");
        assert_eq!(format_bit_rate_compact(f64::INFINITY), "0bps");
        assert_eq!(format_bit_rate_compact(999.4 / 8.0), "999bps");
        assert_eq!(format_bit_rate_compact(999.5 / 8.0), "1.0Kbps");
        assert_eq!(format_bit_rate_compact(9_950.0 / 8.0), "10Kbps");
        assert_eq!(format_bit_rate_compact(999_500.0 / 8.0), "1.0Mbps");
        assert_eq!(format_bit_rate_compact(125_000_000.0), "1.0Gbps");
        for bytes in [
            0.0,
            1.0,
            100.0,
            124.9,
            125.0,
            1_240.0,
            1_245.0,
            12_499.0,
            124_900.0,
            124_950.0,
            125_000.0,
            1_550_000.0,
            125_000_000.0,
            125_000_000_000.0,
        ] {
            let s = format_bit_rate_compact(bytes);
            assert!(
                s.chars().count() <= 7,
                "format_bit_rate_compact({bytes}) = {s:?} exceeds 7 chars"
            );
        }
    }

    #[test]
    fn format_cpu_time_and_count_scale_cleanly() {
        assert_eq!(format_cpu_time_ms(0), "0ms");
        assert_eq!(format_cpu_time_ms(420), "420ms");
        assert_eq!(format_cpu_time_ms(12_400), "12.4s");
        assert_eq!(format_cpu_time_ms(83_400), "1m 23.4s");
        assert_eq!(format_cpu_time_ms(7_440_000), "2h 04m");

        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(820), "820");
        assert_eq!(format_count(12_400), "12.4K");
        assert_eq!(format_count(999_499), "999K");
        assert_eq!(format_count(999_500), "1.00M");
        assert_eq!(format_count(1_250_000), "1.25M");
        assert_eq!(format_count(3_400_000_000), "3.40G");
    }

    #[test]
    fn format_psi_helpers_sanitize_and_format() {
        let mut zero = retch_sysinfo::PsiAverages::default();
        assert_eq!(format_psi_short(&zero), "0.0%");
        assert_eq!(format_psi_triplet(&zero), "0.0/0.0/0.0%");

        zero.avg10 = 1.24;
        zero.avg60 = 0.17;
        zero.avg300 = 12.66;
        assert_eq!(format_psi_short(&zero), "1.2%");
        assert_eq!(format_psi_triplet(&zero), "1.2/0.2/12.7%");

        zero.avg10 = f32::NAN;
        zero.avg60 = -2.0;
        zero.avg300 = f32::INFINITY;
        assert_eq!(format_psi_short(&zero), "0.0%");
        assert_eq!(format_psi_triplet(&zero), "0.0/0.0/0.0%");
    }

    #[test]
    fn encode_base64_and_osc52_match_rfc4648_and_cap_utf8() {
        for (input, expected) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(encode_base64(input.as_bytes()), expected);
        }
        assert_eq!(format_osc52_clipboard("hello"), "\x1b]52;c;aGVsbG8=\x07");

        // Cap lands strictly on a valid UTF-8 boundary (3-byte char straddling 65,536).
        let mut s = "a".repeat(65_535);
        s.push('€'); // bytes 65535..65538
        s.push('z');
        let seq = format_osc52_clipboard(&s);
        let prefix = "\x1b]52;c;";
        assert!(seq.starts_with(prefix) && seq.ends_with('\x07'));
        let b64 = &seq[prefix.len()..seq.len() - 1];
        assert_eq!(b64, encode_base64(&vec![b'a'; 65_535]));
    }

    #[test]
    fn render_inline_sparkline_scales_clamps_and_slices_newest() {
        assert_eq!(render_inline_sparkline(&[], 0.0, 100.0, 8), "");
        assert_eq!(render_inline_sparkline(&[10.0, 20.0], 0.0, 100.0, 0), "");
        assert_eq!(
            render_inline_sparkline(&[0.0, 50.0, 100.0], 0.0, 100.0, 8),
            "▁▅█"
        );
        assert_eq!(
            render_inline_sparkline(&[0.0, f64::NAN, 30.0, 100.0], 0.0, 100.0, 3),
            "▁▃█"
        );
        assert_eq!(render_inline_sparkline(&[5.0, 5.0], 5.0, 5.0, 4), "▁▁");
    }

    #[test]
    fn process_cpu_scaling_and_formatting_helpers_normalize_cleanly() {
        // 287% raw on 12 logical cores -> 23.916...% total CPU, 2.87 cores.
        assert!((proc_cpu_total_pct(287.0, 12) - (287.0 / 12.0)).abs() < 1e-4);
        assert!((scale_proc_cpu_pct(287.0, 12, false) - (287.0 / 12.0)).abs() < 1e-4);
        assert!((scale_proc_cpu_pct(287.0, 12, true) - 287.0).abs() < 1e-4);
        assert!((proc_cpu_cores_used(287.0) - 2.87).abs() < 1e-4);
        assert_eq!(format_cores_eq(2.87), "2.87");
        assert_eq!(format_cores_eq(0.96), "0.96");
        assert_eq!(format_cores_eq(12.54), "12.5");
        assert_eq!(format_cores_eq(f32::NAN), "0.00");

        // Clamping, zero-core guard, and non-finite inputs.
        assert_eq!(proc_cpu_total_pct(1500.0, 12), 100.0);
        assert_eq!(proc_cpu_total_pct(50.0, 0), 50.0);
        assert_eq!(proc_cpu_total_pct(f32::NAN, 12), 0.0);
        assert_eq!(proc_cpu_total_pct(-5.0, 12), 0.0);
        assert_eq!(scale_proc_cpu_pct(f32::INFINITY, 12, true), 0.0);
        assert_eq!(format_pct_col(23.916), "23.9%");
        assert_eq!(format_pct_col(1200.0), "1200%");
        assert_eq!(format_pct_col(-1.0), "0.0%");
    }

    #[test]
    fn format_rtt_us_scales_across_units() {
        assert_eq!(format_rtt_us(42), "42µs");
        assert_eq!(format_rtt_us(7_300), "7.3ms");
        assert_eq!(format_rtt_us(59_000), "59ms");
        assert_eq!(format_rtt_us(1_250_000), "1.25s");
    }

    #[test]
    fn wifi_formatters_and_sanitizer_handle_edge_cases() {
        assert_eq!(
            sanitize_terminal_text("Test\x1b[31m\n\r\tSSID"),
            "Test [31m   SSID"
        );

        for (mbps, expected) in [
            (100, "100M"),
            (866, "866M"),
            (1_000, "1000M"),
            (2_402, "2402M"),
            (5_764, "5764M"),
            (10_000, "10G"),
            (11_500, "11.5G"),
            (25_000, "25G"),
            (100_000, "100G"),
        ] {
            let s = format_link_speed_mbps(mbps);
            assert_eq!(s, expected, "mbps={mbps}");
            assert!(s.chars().count() <= 6, "mbps={mbps}: {s:?}");
        }

        assert_eq!(format_wifi_rate_short(f64::NAN), "");
        assert_eq!(format_wifi_rate_short(0.0), "");
        assert_eq!(format_wifi_rate_short(-5.0), "");
        assert_eq!(format_wifi_rate_short(1.0), "1.0M");
        assert_eq!(format_wifi_rate_short(6.5), "6.5M");
        assert_eq!(format_wifi_rate_short(72.2), "72M");
        assert_eq!(format_wifi_rate_short(866.7), "867M");
        assert_eq!(format_wifi_rate_short(2402.0), "2402M");
        assert_eq!(format_wifi_rate_short(10_500.0), "10.5G");

        assert_eq!(format_wifi_standard("802.11be", Some(6135)), "Wi-Fi 7");
        assert_eq!(format_wifi_standard("802.11ax", Some(5745)), "Wi-Fi 6");
        assert_eq!(format_wifi_standard("802.11ax", Some(5955)), "Wi-Fi 6E");
        assert_eq!(format_wifi_standard("802.11ax", None), "Wi-Fi 6");
        assert_eq!(format_wifi_standard("802.11ac", Some(5180)), "Wi-Fi 5");
        assert_eq!(format_wifi_standard("802.11n", Some(2437)), "Wi-Fi 4");
        assert_eq!(format_wifi_standard("802.11g", Some(2412)), "802.11g");

        assert_eq!(
            format_wifi_band_short(Some(5745), Some(149), Some(160)),
            Some("5GHz ch149 160MHz".to_string())
        );
        assert_eq!(
            format_wifi_band_short(Some(6135), Some(37), Some(320)),
            Some("6GHz ch37 320MHz".to_string())
        );
        assert_eq!(
            format_wifi_band_short(Some(2437), Some(6), None),
            Some("2.4GHz ch6".to_string())
        );
        assert_eq!(
            format_wifi_band_short(None, Some(149), None),
            Some("ch149".to_string())
        );
        assert_eq!(format_wifi_band_short(None, None, None), None);
        assert_eq!(format_wifi_band_short(Some(900), None, None), None);
    }
}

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
    }
}

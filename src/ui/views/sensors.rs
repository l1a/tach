// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Grouped Sensors tab (`6`): thermal readings with sparklines, fan RPM glow bars, power & battery.

use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Widget;

use crate::collector::TelemetryState;
use crate::format::{
    format_battery_state, format_duration, format_pct, format_temp, format_watts, truncate_ellipsis,
};
use crate::ui::theme::Theme;
use crate::ui::widgets::chrome::draw_section_header;
use crate::ui::widgets::glow_bar::{BarAnimations, GlowBar};

const SPARK_CHARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// Formats a temperature row label, avoiding duplicate `chip label` output when both match.
pub(crate) fn format_sensor_label(chip: &str, label: &str) -> String {
    if chip.is_empty() || chip.eq_ignore_ascii_case(label) {
        format!("  {:<29}", truncate_ellipsis(label, 29))
    } else if label.is_empty() {
        format!("  {:<29}", truncate_ellipsis(chip, 29))
    } else {
        format!(
            "  {:<12} {:<16}",
            truncate_ellipsis(chip, 12),
            truncate_ellipsis(label, 16)
        )
    }
}

/// Returns a meaningful high-temperature threshold, filtering out non-Linux session peaks.
pub(crate) fn effective_high_limit(t: &retch_sysinfo::TempReading) -> Option<f32> {
    let h = t.high_c?;
    if !h.is_finite() || h < 55.0 {
        return None;
    }
    // Non-Linux `sysinfo::Components` populates `chip == label` and maps session peak to `high_c`
    // without a critical threshold; reject it so normal readings never appear overheated.
    if t.crit_c.is_none() && !t.chip.is_empty() && t.chip.eq_ignore_ascii_case(&t.label) {
        return None;
    }
    Some(h)
}

/// Renders the `6 Sensors` deep-dive view.
pub fn render(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    scroll: &mut usize,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    if area.width < 16 || area.height < 6 {
        return;
    }
    let halves = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
        .split(area);

    let Some(ref sensors) = state.snapshot.sensors else {
        draw_section_header(
            buf,
            Rect::new(area.x, area.y, area.width, 1),
            "Sensors",
            "waiting…",
            theme.warn,
            theme,
        );
        return;
    };

    // Left: temperatures grouped by category with inline sparklines.
    let temp_area = Rect::new(
        halves[0].x,
        halves[0].y + 1,
        halves[0].width,
        halves[0].height.saturating_sub(1),
    );
    let mut last_cat = None;
    let mut rows: Vec<(bool, String, Option<&retch_sysinfo::TempReading>)> = Vec::new();
    for t in &sensors.temperatures {
        if last_cat != Some(t.category) {
            rows.push((true, format!("{:?}", t.category), None));
            last_cat = Some(t.category);
        }
        rows.push((false, format!("{}:{}", t.chip, t.label), Some(t)));
    }
    let visible = temp_area.height as usize;
    let max_scroll = rows.len().saturating_sub(visible);
    *scroll = (*scroll).min(max_scroll);
    let start = *scroll;
    let temp_metric = if max_scroll > 0 {
        format!(
            "{} sensors  {}–{}/{}",
            sensors.temperatures.len(),
            start + 1,
            (start + visible).min(rows.len()),
            rows.len()
        )
    } else {
        format!("{} sensors", sensors.temperatures.len())
    };
    draw_section_header(
        buf,
        Rect::new(halves[0].x, halves[0].y, halves[0].width, 1),
        "Temperatures",
        &temp_metric,
        theme.warn,
        theme,
    );
    for (offset, (is_hdr, key, reading)) in rows.iter().skip(start).enumerate() {
        let y = temp_area.y + offset as u16;
        if y >= temp_area.bottom() {
            break;
        }
        if *is_hdr {
            buf.set_string(
                temp_area.x + 1,
                y,
                format!("▸ {key}"),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            );
            continue;
        }
        let Some(t) = reading else { continue };
        let high_lim = effective_high_limit(t);
        let temp_color = if t.crit_c.is_some_and(|c| t.temp_c >= c) || t.temp_c >= 90.0 {
            theme.crit
        } else if high_lim.is_some_and(|h| t.temp_c >= h) || t.temp_c >= 75.0 {
            theme.warn
        } else {
            theme.good
        };
        let label = format_sensor_label(&t.chip, &t.label);
        buf.set_string(temp_area.x, y, &label, Style::default().fg(theme.fg_muted));
        let temp_s = format!("{:>5}", format_temp(t.temp_c));
        let tx = temp_area.x + 31;
        if tx + 5 <= temp_area.right() {
            buf.set_string(
                tx,
                y,
                &temp_s,
                Style::default().fg(temp_color).add_modifier(Modifier::BOLD),
            );
        }
        let sp_x = tx + 6;
        let sp_w = temp_area.right().saturating_sub(sp_x + 12) as usize;
        if sp_w >= 4 {
            let spark = state
                .history
                .sensor_temps
                .get(key)
                .map(|s| render_sparkline(&s.to_vec(), 20.0, 100.0, sp_w))
                .unwrap_or_default();
            buf.set_string(sp_x, y, &spark, Style::default().fg(temp_color));
        }
        if temp_area.width >= 54 && (high_lim.is_some() || t.crit_c.is_some()) {
            let lim = format!(
                "{}/{}",
                high_lim.map(format_temp).unwrap_or_else(|| "-".to_string()),
                t.crit_c.map(format_temp).unwrap_or_else(|| "-".to_string())
            );
            let lx = temp_area
                .right()
                .saturating_sub(lim.chars().count() as u16 + 1);
            buf.set_string(lx, y, &lim, Style::default().fg(theme.fg_dim));
        }
    }

    // Right column: Fans, Power Draw, Battery.
    let r_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length((sensors.fans.len() as u16).clamp(2, 8)),
            Constraint::Length(1),
            Constraint::Min(4),
            Constraint::Length(if state.snapshot.battery.is_some() {
                5
            } else {
                0
            }),
        ])
        .split(halves[1]);

    draw_section_header(
        buf,
        r_chunks[0],
        "Fans",
        &format!("{}", sensors.fans.len()),
        theme.accent,
        theme,
    );
    if sensors.fans.is_empty() {
        buf.set_string(
            r_chunks[1].x + 2,
            r_chunks[1].y,
            "No fan sensors exposed",
            Style::default().fg(theme.fg_dim),
        );
    } else {
        for (i, fan) in sensors
            .fans
            .iter()
            .take(r_chunks[1].height as usize)
            .enumerate()
        {
            let y = r_chunks[1].y + i as u16;
            let max_rpm = fan.max_rpm.unwrap_or(6_000).max(1_000);
            let pct = (fan.rpm as f32 / max_rpm as f32 * 100.0).clamp(0.0, 100.0);
            let anim_v = anims.sample(&format!("fan.{}.{}", fan.chip, fan.label), pct, now);
            let lbl = format!(" {:<14} ", truncate_ellipsis(&fan.label, 14));
            let val = format!("{:>5} RPM", fan.rpm);
            buf.set_string(r_chunks[1].x, y, &lbl, Style::default().fg(theme.fg));
            let bar_x = r_chunks[1].x + lbl.chars().count() as u16;
            let bar_w = r_chunks[1]
                .right()
                .saturating_sub(bar_x + val.len() as u16 + 1);
            if bar_w > 0 {
                GlowBar {
                    pct: anim_v,
                    ramp: theme.accent_ramp,
                    track_style: Style::default().fg(theme.rule),
                    no_color: theme.no_color,
                }
                .render(Rect::new(bar_x, y, bar_w, 1), buf);
            }
            buf.set_string(
                bar_x + bar_w + 1,
                y,
                &val,
                Style::default().fg(theme.fg_muted),
            );
        }
    }

    draw_section_header(
        buf,
        r_chunks[2],
        "Power",
        &format!("{} rails", sensors.power.len()),
        theme.good,
        theme,
    );
    if sensors.power.is_empty() {
        if r_chunks[3].height >= 1 {
            buf.set_string(
                r_chunks[3].x + 2,
                r_chunks[3].y,
                "No power sensors exposed",
                Style::default().fg(theme.fg_dim),
            );
        }
    } else {
        for (i, p) in sensors
            .power
            .iter()
            .take(r_chunks[3].height as usize)
            .enumerate()
        {
            let y = r_chunks[3].y + i as u16;
            let left = format!(
                " {:<16} {:<12}",
                truncate_ellipsis(&p.source, 16),
                truncate_ellipsis(&p.label, 12)
            );
            let right = format_watts(p.watts);
            buf.set_string(r_chunks[3].x, y, &left, Style::default().fg(theme.fg));
            let rx = r_chunks[3]
                .right()
                .saturating_sub(right.chars().count() as u16 + 1);
            buf.set_string(
                rx,
                y,
                &right,
                Style::default().fg(theme.good).add_modifier(Modifier::BOLD),
            );
        }
    }

    if let Some(ref bat) = state.snapshot.battery {
        let b_area = r_chunks[4];
        if b_area.height >= 4 {
            let pct_anim = anims.sample("battery.pct", bat.percentage, now);
            let (bat_accent, bat_ramp) = if pct_anim < 20.0 {
                (theme.crit, theme.crit_ramp)
            } else if pct_anim < 40.0 {
                (theme.warn, theme.warn_ramp)
            } else {
                (theme.good, theme.good_ramp)
            };
            draw_section_header(
                buf,
                Rect::new(b_area.x, b_area.y, b_area.width, 1),
                "Battery",
                format_battery_state(bat.state),
                bat_accent,
                theme,
            );
            GlowBar {
                pct: pct_anim,
                ramp: bat_ramp,
                track_style: Style::default().fg(theme.rule),
                no_color: theme.no_color,
            }
            .render(
                Rect::new(
                    b_area.x + 1,
                    b_area.y + 1,
                    b_area.width.saturating_sub(9),
                    1,
                ),
                buf,
            );
            buf.set_string(
                b_area.right().saturating_sub(7),
                b_area.y + 1,
                format_pct(pct_anim),
                Style::default().fg(theme.fg),
            );
            let mut line1_parts = Vec::new();
            if let Some(w) = bat.power_watts {
                line1_parts.push(format_watts(f64::from(w)));
            }
            if let Some(v) = bat.voltage_v {
                line1_parts.push(format!("{v:.2} V"));
            }
            if let Some(secs) = bat.time_remaining_secs {
                line1_parts.push(format!("ETA {}", format_duration(secs)));
            }
            let mut line2_parts = Vec::new();
            if let Some(h) = bat.health_pct {
                line2_parts.push(format!("health {}", format_pct(h)));
            }
            if let Some(c) = bat.cycle_count {
                line2_parts.push(format!("cycles {c}"));
            }
            if !line1_parts.is_empty() {
                buf.set_string(
                    b_area.x,
                    b_area.y + 2,
                    format!(" {}", line1_parts.join("  ")),
                    Style::default().fg(theme.fg_muted),
                );
            }
            if !line2_parts.is_empty() {
                buf.set_string(
                    b_area.x,
                    b_area.y + 3,
                    format!(" {}", line2_parts.join("  ")),
                    Style::default().fg(theme.fg_dim),
                );
            }
        }
    }
}

fn render_sparkline(samples: &[f64], min: f64, max: f64, width: usize) -> String {
    if samples.is_empty() || width == 0 {
        return String::new();
    }
    let slice = if samples.len() > width {
        &samples[samples.len() - width..]
    } else {
        samples
    };
    let span = (max - min).max(1.0);
    slice
        .iter()
        .map(|&v| {
            let norm = ((v - min) / span).clamp(0.0, 1.0);
            let idx = (norm * 7.0).round() as usize;
            SPARK_CHARS[idx.min(7)]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_sensor_label_deduplicates_matching_chip_and_label() {
        let linux = format_sensor_label("coretemp", "Core 0");
        assert_eq!(linux.chars().count(), 31);
        assert!(linux.contains("coretemp") && linux.contains("Core 0"));

        let mac = format_sensor_label("gas gauge battery", "gas gauge battery");
        assert_eq!(mac.chars().count(), 31);
        assert_eq!(mac.matches("gas gauge battery").count(), 1);

        let empty_chip = format_sensor_label("", "PMU tdie1");
        assert_eq!(empty_chip.matches("PMU tdie1").count(), 1);

        let empty_label = format_sensor_label("acpitz", "");
        assert_eq!(empty_label.matches("acpitz").count(), 1);
    }

    #[test]
    fn effective_high_limit_filters_session_peaks_and_keeps_thresholds() {
        let mut mac_cool = retch_sysinfo::TempReading::default();
        mac_cool.chip = "gas gauge battery".to_string();
        mac_cool.label = "gas gauge battery".to_string();
        mac_cool.temp_c = 23.8;
        mac_cool.high_c = Some(23.8);
        assert_eq!(effective_high_limit(&mac_cool), None);

        let mut mac_hot_peak = retch_sysinfo::TempReading::default();
        mac_hot_peak.chip = "PMU tdie1".to_string();
        mac_hot_peak.label = "PMU tdie1".to_string();
        mac_hot_peak.temp_c = 68.0;
        mac_hot_peak.high_c = Some(72.0);
        assert_eq!(effective_high_limit(&mac_hot_peak), None);

        let mut linux_cpu = retch_sysinfo::TempReading::default();
        linux_cpu.chip = "coretemp".to_string();
        linux_cpu.label = "Core 0".to_string();
        linux_cpu.temp_c = 82.0;
        linux_cpu.high_c = Some(80.0);
        linux_cpu.crit_c = Some(100.0);
        assert_eq!(effective_high_limit(&linux_cpu), Some(80.0));

        let mut linux_no_crit = retch_sysinfo::TempReading::default();
        linux_no_crit.chip = "k10temp".to_string();
        linux_no_crit.label = "Tctl".to_string();
        linux_no_crit.high_c = Some(95.0);
        assert_eq!(effective_high_limit(&linux_no_crit), Some(95.0));

        let mut low_threshold = retch_sysinfo::TempReading::default();
        low_threshold.chip = "nvme".to_string();
        low_threshold.label = "Composite".to_string();
        low_threshold.high_c = Some(50.0);
        assert_eq!(effective_high_limit(&low_threshold), None);
    }
}

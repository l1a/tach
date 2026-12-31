// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Detailed CPU tab (`2`): aggregate breakdown wave, scheduler stats, and full per-core matrix.

use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Widget;

use crate::collector::TelemetryState;
use crate::format::{
    format_duration, format_freq_mhz, format_pct, format_watts, truncate_ellipsis,
};
use crate::ui::build_psi_header_spans;
use crate::ui::theme::Theme;
use crate::ui::views::dashboard::render_top_procs_table;
use crate::ui::widgets::braille_wave::BrailleWavePanel;
use crate::ui::widgets::chrome::{draw_section_header, draw_section_header_full};
use crate::ui::widgets::core_grid::render_core_grid;
use crate::ui::widgets::glow_bar::{BarAnimations, GlowBar};

/// Splits the lower `2 CPU` region into `(cores_h, procs_h)` so `Top Processes` appears
/// only when every logical core fits unclipped plus a 1-row visual gap and `>= 5` rows.
pub(crate) fn cpu_cores_and_procs_heights(
    remaining_h: u16,
    width: u16,
    core_count: usize,
) -> (u16, u16) {
    let max_cols = (width / 21).max(1) as usize;
    let min_core_rows = if core_count == 0 {
        0
    } else {
        core_count.div_ceil(max_cols) as u16
    };
    let required_for_procs = min_core_rows.saturating_add(1).saturating_add(5);
    if remaining_h < required_for_procs {
        return (remaining_h, 0);
    }
    let avail_procs = remaining_h - min_core_rows - 1;
    let procs_h = avail_procs.min(10);
    let cores_h = remaining_h - procs_h - 1;
    (cores_h, procs_h)
}

type BreakdownItem = (
    &'static str,
    &'static str,
    f32,
    ratatui::style::Color,
    crate::ui::theme::GradientRamp,
);

/// Builds OS-accurate CPU breakdown columns without dead zero rows for unsupported counters.
fn cpu_breakdown_columns(
    usage: &retch_sysinfo::CpuUsage,
    theme: &Theme,
) -> (Vec<BreakdownItem>, Vec<BreakdownItem>) {
    if usage.iowait_pct.is_some() || usage.steal_pct.is_some() {
        let user_total =
            (usage.user_pct.unwrap_or(0.0) + usage.nice_pct.unwrap_or(0.0)).clamp(0.0, 100.0);
        let irq_total =
            (usage.irq_pct.unwrap_or(0.0) + usage.softirq_pct.unwrap_or(0.0)).clamp(0.0, 100.0);
        (
            vec![
                (
                    "User  ",
                    "cpu.bd.user",
                    user_total,
                    theme.cpu,
                    theme.cpu_ramp,
                ),
                (
                    "System",
                    "cpu.bd.sys",
                    usage.system_pct.unwrap_or(0.0),
                    theme.cpu_sys,
                    theme.cpu_sys_ramp,
                ),
                (
                    "IOWait",
                    "cpu.bd.io",
                    usage.iowait_pct.unwrap_or(0.0),
                    theme.cpu_iowait,
                    theme.cpu_iowait_ramp,
                ),
            ],
            vec![
                ("IRQ   ", "cpu.bd.irq", irq_total, theme.gpu, theme.gpu_ramp),
                (
                    "Steal ",
                    "cpu.bd.steal",
                    usage.steal_pct.unwrap_or(0.0),
                    theme.crit,
                    theme.crit_ramp,
                ),
                (
                    "Idle  ",
                    "cpu.bd.idle",
                    usage.idle_pct,
                    theme.good,
                    theme.good_ramp,
                ),
            ],
        )
    } else if usage.irq_pct.is_some() || usage.softirq_pct.is_some() {
        let user_total =
            (usage.user_pct.unwrap_or(0.0) + usage.nice_pct.unwrap_or(0.0)).clamp(0.0, 100.0);
        let irq_total =
            (usage.irq_pct.unwrap_or(0.0) + usage.softirq_pct.unwrap_or(0.0)).clamp(0.0, 100.0);
        (
            vec![
                (
                    "User  ",
                    "cpu.bd.user",
                    user_total,
                    theme.cpu,
                    theme.cpu_ramp,
                ),
                (
                    "System",
                    "cpu.bd.sys",
                    usage.system_pct.unwrap_or(0.0),
                    theme.cpu_sys,
                    theme.cpu_sys_ramp,
                ),
            ],
            vec![
                ("IRQ   ", "cpu.bd.irq", irq_total, theme.gpu, theme.gpu_ramp),
                (
                    "Idle  ",
                    "cpu.bd.idle",
                    usage.idle_pct,
                    theme.good,
                    theme.good_ramp,
                ),
            ],
        )
    } else if usage.user_pct.is_some() || usage.system_pct.is_some() || usage.nice_pct.is_some() {
        if let Some(nice) = usage.nice_pct {
            (
                vec![
                    (
                        "User  ",
                        "cpu.bd.user",
                        usage.user_pct.unwrap_or(0.0),
                        theme.cpu,
                        theme.cpu_ramp,
                    ),
                    ("Nice  ", "cpu.bd.nice", nice, theme.warn, theme.warn_ramp),
                ],
                vec![
                    (
                        "System",
                        "cpu.bd.sys",
                        usage.system_pct.unwrap_or(0.0),
                        theme.cpu_sys,
                        theme.cpu_sys_ramp,
                    ),
                    (
                        "Idle  ",
                        "cpu.bd.idle",
                        usage.idle_pct,
                        theme.good,
                        theme.good_ramp,
                    ),
                ],
            )
        } else {
            (
                vec![
                    (
                        "User  ",
                        "cpu.bd.user",
                        usage.user_pct.unwrap_or(0.0),
                        theme.cpu,
                        theme.cpu_ramp,
                    ),
                    (
                        "System",
                        "cpu.bd.sys",
                        usage.system_pct.unwrap_or(0.0),
                        theme.cpu_sys,
                        theme.cpu_sys_ramp,
                    ),
                ],
                vec![(
                    "Idle  ",
                    "cpu.bd.idle",
                    usage.idle_pct,
                    theme.good,
                    theme.good_ramp,
                )],
            )
        }
    } else {
        (
            vec![(
                "Busy  ",
                "cpu.bd.busy",
                usage.total_pct,
                theme.cpu,
                theme.cpu_ramp,
            )],
            vec![(
                "Idle  ",
                "cpu.bd.idle",
                usage.idle_pct,
                theme.good,
                theme.good_ramp,
            )],
        )
    }
}

/// Builds the `CPU` section header title (`"CPU"` or `"CPU <brand>"`), dynamically truncating
/// or omitting the processor model name so live metrics and right-aligned PSI never clip.
pub(crate) fn format_cpu_section_title(
    brand: &str,
    area_width: u16,
    metrics_w: usize,
    right_w: usize,
) -> String {
    let brand = brand.trim();
    if brand.is_empty() {
        return "CPU".to_string();
    }
    const MIN_BRAND_CHARS: usize = 8;
    const BASE_PREFIX_W: usize = 5; // "▎ CPU"
    const RULE_RESERVE: usize = 2; // " ─"
    let metrics_gap = if metrics_w > 0 { 2 } else { 0 };
    let right_reserve = if right_w > 0 { right_w + 1 } else { 0 };
    let fixed = BASE_PREFIX_W + metrics_gap + metrics_w + right_reserve + RULE_RESERVE;
    // Reserve 1 column for the space between "CPU" and the brand name.
    let budget = usize::from(area_width).saturating_sub(fixed + 1);
    let brand_len = brand.chars().count();
    if budget == 0 || (brand_len > budget && budget < MIN_BRAND_CHARS) {
        return "CPU".to_string();
    }
    format!("CPU {}", truncate_ellipsis(brand, budget))
}

/// Interactive hitboxes recorded during `2 CPU` rendering for mouse actions.
#[derive(Debug, Default, Clone)]
pub struct CpuUiState {
    pub top_procs_header_area: Rect,
    pub top_procs_area: Rect,
    pub top_procs_pids: Vec<u32>,
}

/// Renders the `2 CPU` deep-dive view.
#[allow(clippy::too_many_arguments)]
pub fn render(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    scroll_frac: f64,
    irix_mode: bool,
    cpu_ui: &mut CpuUiState,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    *cpu_ui = CpuUiState::default();
    if area.width < 10 || area.height < 6 {
        return;
    }
    let bd_cols = state
        .snapshot
        .cpu
        .as_ref()
        .map(|cpu| cpu_breakdown_columns(&cpu.total, theme));
    let bd_rows = bd_cols
        .as_ref()
        .map(|(left, right)| left.len().max(right.len()) as u16)
        .unwrap_or(3);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length((area.height / 3).clamp(5, 12)),
            Constraint::Length(1),
            Constraint::Length(bd_rows.saturating_add(1)),
            Constraint::Length(1),
            Constraint::Min(4),
        ])
        .split(area);

    let Some(ref cpu) = state.snapshot.cpu else {
        let title = format_cpu_section_title(
            &state.static_hw.cpu_brand,
            chunks[0].width,
            "waiting…".chars().count(),
            0,
        );
        draw_section_header(buf, chunks[0], &title, "waiting…", theme.cpu, theme);
        return;
    };

    let metric = match cpu.avg_freq_mhz {
        Some(mhz) => format!(
            "{}  {}  {}c/{}t  up {}",
            format_pct(cpu.total.total_pct),
            format_freq_mhz(mhz),
            state.static_hw.cpu_topology.physical_cores.unwrap_or(0),
            cpu.cores.len(),
            format_duration(state.snapshot.uptime_secs)
        ),
        None => format!(
            "{}  {}c/{}t  up {}",
            format_pct(cpu.total.total_pct),
            state.static_hw.cpu_topology.physical_cores.unwrap_or(0),
            cpu.cores.len(),
            format_duration(state.snapshot.uptime_secs)
        ),
    };
    let cpu_title = format_cpu_section_title(
        &state.static_hw.cpu_brand,
        chunks[0].width,
        metric.chars().count(),
        0,
    );
    draw_section_header(buf, chunks[0], &cpu_title, &metric, theme.cpu, theme);

    let cpu_samples = state.history.cpu_total.to_vec();
    let horizon = Some(crate::format::graph_horizon_secs(
        state.history.capacity(),
        state.sample_interval,
    ));
    BrailleWavePanel {
        samples: &cpu_samples,
        window: state.history.capacity(),
        max_val: 100.0,
        scroll_frac,
        ramp: theme.cpu_ramp,
        label_max: "100%".to_string(),
        label_mid: "50%".to_string(),
        label_mid_style: None,
        label_min: "0%".to_string(),
        min_label_width: 0,
        horizon_secs: horizon,
        axis_style: Style::default().fg(theme.fg_dim),
        no_color: theme.no_color,
    }
    .render(chunks[1], buf);

    // Breakdown bars + load/power telemetry.
    let cpu_power = state.snapshot.sensors.as_ref().and_then(|s| {
        s.power
            .iter()
            .find(|p| {
                p.source.contains("rapl")
                    || p.label.to_ascii_lowercase().contains("package")
                    || p.label.to_ascii_lowercase().contains("ppt")
            })
            .map(|p| format_watts(p.watts))
    });

    let mut bd_parts = Vec::new();
    if let Some([a, b, c]) = state.snapshot.load_avg {
        bd_parts.push(format!("load {a:.2} {b:.2} {c:.2}"));
    }
    if let Some(p) = cpu_power {
        bd_parts.push(format!("pwr {p}"));
    }
    if let (Some(p), Some(e)) = (
        state.static_hw.cpu_topology.p_cores,
        state.static_hw.cpu_topology.e_cores,
    ) && p > 0
        && e > 0
    {
        bd_parts.push(format!("topo P:{p} E:{e}"));
    }
    if let (Some(cs), Some(ir)) = (cpu.context_switches_per_sec, cpu.interrupts_per_sec) {
        bd_parts.push(format!("cs {cs:.0}/s irq {ir:.0}/s"));
    }
    if let Some(r) = cpu.procs_running {
        bd_parts.push(format!("run {r}"));
    }
    let bd_header = bd_parts.join("  ");
    let bd_left: Vec<(&str, ratatui::style::Color)> = if bd_header.is_empty() {
        Vec::new()
    } else {
        vec![(bd_header.as_str(), theme.accent)]
    };
    let bd_right_owned = state
        .snapshot
        .pressure
        .as_ref()
        .and_then(|p| p.cpu.as_ref())
        .map(|p| build_psi_header_spans(&p.some, chunks[2].width >= 64, theme))
        .unwrap_or_default();
    let bd_right: Vec<(&str, ratatui::style::Color)> = bd_right_owned
        .iter()
        .map(|(s, c)| (s.as_str(), *c))
        .collect();
    draw_section_header_full(
        buf,
        chunks[2],
        "Breakdown",
        &bd_left,
        &bd_right,
        theme.accent,
        theme,
    );

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(chunks[3]);
    let (left_items, right_items) =
        bd_cols.unwrap_or_else(|| cpu_breakdown_columns(&cpu.total, theme));
    draw_breakdown_col(buf, cols[0], &left_items, anims, now, theme);
    draw_breakdown_col(buf, cols[1], &right_items, anims, now, theme);

    let cores_metric = if cpu.cores.is_empty() {
        String::new()
    } else {
        format!("{} logical", cpu.cores.len())
    };
    draw_section_header(buf, chunks[4], "Cores", &cores_metric, theme.cpu, theme);
    let (cores_h, procs_h) =
        cpu_cores_and_procs_heights(chunks[5].height, chunks[5].width, cpu.cores.len());
    let cores_area = Rect::new(chunks[5].x, chunks[5].y, chunks[5].width, cores_h);
    render_core_grid(buf, cores_area, &cpu.cores, true, anims, now, theme);
    if procs_h >= 5 {
        let procs = state.snapshot.processes.as_deref().unwrap_or(&[]);
        let procs_area = Rect::new(
            chunks[5].x,
            chunks[5].y + cores_h + 1,
            chunks[5].width,
            procs_h,
        );
        let metric = format!("{} active  Enter: Processes", procs.len());
        let (header_area, rows_area, pids) = render_top_procs_table(
            buf,
            procs_area,
            procs,
            state.logical_cores(),
            irix_mode,
            &metric,
            theme,
        );
        cpu_ui.top_procs_header_area = header_area;
        cpu_ui.top_procs_area = rows_area;
        cpu_ui.top_procs_pids = pids;
    }
}

fn draw_breakdown_col(
    buf: &mut Buffer,
    area: Rect,
    items: &[BreakdownItem],
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    if area.width < 16 {
        return;
    }
    for (row, (label, key, val, color, ramp)) in items.iter().enumerate() {
        let y = area.y + row as u16;
        if y >= area.bottom() {
            break;
        }
        let anim_v = anims.sample(key, *val, now);
        buf.set_string(
            area.x + 1,
            y,
            label,
            Style::default().fg(*color).add_modifier(Modifier::BOLD),
        );
        let pct_str = format!("{:>5.1}%", anim_v);
        let bar_x = area.x + 8;
        let bar_w = area
            .right()
            .saturating_sub(bar_x + pct_str.len() as u16 + 2);
        if bar_w > 0 {
            GlowBar {
                pct: anim_v,
                ramp: *ramp,
                track_style: Style::default().fg(theme.rule),
                no_color: theme.no_color,
            }
            .render(Rect::new(bar_x, y, bar_w, 1), buf);
        }
        buf.set_string(
            bar_x + bar_w + 1,
            y,
            &pct_str,
            Style::default().fg(theme.fg),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_cores_and_procs_heights_fits_unclipped_cores_before_procs() {
        // 80x24 leaves ~7 rows for chunks[5]; 16 cores across 3 cols need 6 rows -> omit Top Procs.
        assert_eq!(cpu_cores_and_procs_heights(7, 80, 16), (7, 0));
        // 120x36 leaves ~17 rows; 16 cores across 5 cols need 4 rows -> show capped 10-row table.
        assert_eq!(cpu_cores_and_procs_heights(17, 120, 16), (6, 10));
        // 120x36 with 64 cores across 5 cols needs 13 rows -> omit (13 + 1 + 5 = 19 > 17).
        assert_eq!(cpu_cores_and_procs_heights(17, 120, 64), (17, 0));
        // 200x55 leaves ~34 rows; 32 cores across 9 cols need 4 rows -> show capped 10-row table.
        assert_eq!(cpu_cores_and_procs_heights(34, 200, 32), (23, 10));
        // Zero cores still needs gap + 5 rows.
        assert_eq!(cpu_cores_and_procs_heights(5, 100, 0), (5, 0));
        assert_eq!(cpu_cores_and_procs_heights(6, 100, 0), (0, 5));
    }

    #[test]
    fn format_cpu_section_title_adapts_to_width_metrics_and_psi() {
        let intel = "13th Gen Intel(R) Core(TM) i7-1360P";
        // Empty or whitespace-only brand falls back to bare "CPU".
        assert_eq!(format_cpu_section_title("", 120, 59, 8), "CPU");
        assert_eq!(format_cpu_section_title("   ", 120, 59, 8), "CPU");

        // 120-col Overview with Linux metrics (59) + PSI (8): budget = 42 -> full 35-char brand.
        assert_eq!(
            format_cpu_section_title(intel, 120, 59, 8),
            "CPU 13th Gen Intel(R) Core(TM) i7-1360P"
        );

        // 120-col Overview with 45-char brand truncates cleanly to 42 chars with ellipsis.
        let long_brand = "AMD Ryzen AI Max+ PRO 395 w/ Radeon 8060S GPU";
        assert_eq!(long_brand.chars().count(), 45);
        let trunc_120 = format_cpu_section_title(long_brand, 120, 59, 8);
        assert!(trunc_120.ends_with('…'), "{trunc_120:?}");
        assert_eq!(trunc_120.chars().count(), 4 + 42, "{trunc_120:?}");

        // 80-col Overview with Linux metrics (59) + PSI (8): budget = 2 -> omits long brand.
        assert_eq!(format_cpu_section_title(intel, 80, 59, 8), "CPU");

        // 80-col Overview with very short brand fitting tight budget keeps it.
        assert_eq!(format_cpu_section_title("M4", 80, 59, 8), "CPU M4");

        // 80-col Overview on macOS (no PSI, metrics_w = 53): budget = 17 -> full "Apple M4 Max".
        assert_eq!(
            format_cpu_section_title("Apple M4 Max", 80, 53, 0),
            "CPU Apple M4 Max"
        );

        // 80-col 2 CPU (metrics_w = 37, no PSI): budget = 33 -> truncates cleanly with ellipsis.
        let trunc_80 = format_cpu_section_title(intel, 80, 37, 0);
        assert!(trunc_80.starts_with("CPU 13th Gen"), "{trunc_80:?}");
        assert!(trunc_80.ends_with('…'), "{trunc_80:?}");
        assert_eq!(trunc_80.chars().count(), 4 + 33, "{trunc_80:?}");
    }
}

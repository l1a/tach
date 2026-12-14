// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Detailed CPU tab (`2`): aggregate breakdown wave, scheduler stats, and full per-core matrix.

use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Widget;

use crate::collector::TelemetryState;
use crate::format::{format_duration, format_freq_mhz, format_pct, format_watts};
use crate::ui::theme::Theme;
use crate::ui::widgets::braille_wave::BrailleWavePanel;
use crate::ui::widgets::chrome::draw_section_header;
use crate::ui::widgets::core_grid::render_core_grid;
use crate::ui::widgets::glow_bar::{BarAnimations, GlowBar};

/// Renders the `2 CPU` deep-dive view.
pub fn render(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    scroll_frac: f64,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    if area.width < 10 || area.height < 6 {
        return;
    }
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length((area.height / 3).clamp(5, 12)),
            Constraint::Length(1),
            Constraint::Length(4),
            Constraint::Length(1),
            Constraint::Min(4),
        ])
        .split(area);

    let Some(ref cpu) = state.snapshot.cpu else {
        draw_section_header(buf, chunks[0], "CPU", "waiting…", theme.cpu, theme);
        return;
    };

    let freq_str = cpu
        .avg_freq_mhz
        .map(format_freq_mhz)
        .unwrap_or_else(|| "--".to_string());
    let metric = format!(
        "{}  {}  {}c/{}t  up {}",
        format_pct(cpu.total.total_pct),
        freq_str,
        state.static_hw.cpu_topology.physical_cores.unwrap_or(0),
        cpu.cores.len(),
        format_duration(state.snapshot.uptime_secs)
    );
    draw_section_header(buf, chunks[0], "CPU", &metric, theme.cpu, theme);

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
        horizon_secs: horizon,
        axis_style: Style::default().fg(theme.fg_dim),
        no_color: theme.no_color,
    }
    .render(chunks[1], buf);

    // Breakdown bars + load/power telemetry.
    let cpu_power = state
        .snapshot
        .sensors
        .as_ref()
        .and_then(|s| {
            s.power
                .iter()
                .find(|p| {
                    p.source.contains("rapl")
                        || p.label.to_ascii_lowercase().contains("package")
                        || p.label.to_ascii_lowercase().contains("ppt")
                })
                .map(|p| p.watts)
        })
        .map(format_watts)
        .unwrap_or_else(|| "--".to_string());

    let load_str = match state.snapshot.load_avg {
        Some([a, b, c]) => format!("{a:.2} {b:.2} {c:.2}"),
        None => "--".to_string(),
    };
    let sched_str = match (cpu.context_switches_per_sec, cpu.interrupts_per_sec) {
        (Some(cs), Some(ir)) => format!("  cs {:.0}/s irq {:.0}/s", cs, ir),
        _ => String::new(),
    };
    let run_str = cpu
        .procs_running
        .map(|r| format!("  run {r}"))
        .unwrap_or_default();
    let topo_str = match (
        state.static_hw.cpu_topology.p_cores,
        state.static_hw.cpu_topology.e_cores,
    ) {
        (Some(p), Some(e)) if p > 0 && e > 0 => format!("  topo P:{p} E:{e}"),
        _ => String::new(),
    };
    let bd_header = format!("load {load_str}  pwr {cpu_power}{topo_str}{sched_str}{run_str}");
    draw_section_header(buf, chunks[2], "Breakdown", &bd_header, theme.accent, theme);

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(chunks[3]);
    let left_items = [
        (
            "User  ",
            "cpu.bd.user",
            cpu.total.user_pct,
            theme.cpu,
            theme.cpu_ramp,
        ),
        (
            "System",
            "cpu.bd.sys",
            cpu.total.system_pct,
            theme.cpu_sys,
            theme.cpu_sys_ramp,
        ),
        (
            "IOWait",
            "cpu.bd.io",
            cpu.total.iowait_pct,
            theme.cpu_iowait,
            theme.cpu_iowait_ramp,
        ),
    ];
    let right_items = [
        (
            "IRQ   ",
            "cpu.bd.irq",
            cpu.total.irq_pct,
            theme.gpu,
            theme.gpu_ramp,
        ),
        (
            "Steal ",
            "cpu.bd.steal",
            cpu.total.steal_pct,
            theme.crit,
            theme.crit_ramp,
        ),
        (
            "Idle  ",
            "cpu.bd.idle",
            cpu.total.idle_pct,
            theme.good,
            theme.good_ramp,
        ),
    ];
    draw_breakdown_col(buf, cols[0], &left_items, anims, now, theme);
    draw_breakdown_col(buf, cols[1], &right_items, anims, now, theme);

    let model = if state.static_hw.cpu_brand.is_empty() {
        "Logical Cores"
    } else {
        state.static_hw.cpu_brand.as_str()
    };
    draw_section_header(buf, chunks[4], "Cores", model, theme.cpu, theme);
    render_core_grid(buf, chunks[5], &cpu.cores, true, anims, now, theme);
}

fn draw_breakdown_col(
    buf: &mut Buffer,
    area: Rect,
    items: &[(
        &str,
        &str,
        f32,
        ratatui::style::Color,
        crate::ui::theme::GradientRamp,
    )],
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

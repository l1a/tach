// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Detailed GPU tab (`3`): per-GPU utilization/VRAM waves, clocks, power, D3cold, NPU & Battery.

use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Widget;

use crate::collector::TelemetryState;
use crate::format::{
    format_bytes, format_duration, format_freq_mhz, format_pct, format_temp, format_watts,
};
use crate::ui::theme::Theme;
use crate::ui::widgets::braille_wave::BrailleWavePanel;
use crate::ui::widgets::chrome::draw_section_header;
use crate::ui::widgets::glow_bar::{BarAnimations, GlowBar};

/// Renders the `3 GPU` deep-dive view.
pub fn render(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    scroll_frac: f64,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    if area.width < 12 || area.height < 6 {
        return;
    }

    let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
    let has_footer = state.snapshot.battery.is_some() || !state.static_hw.npus.is_empty();
    let footer_h = if has_footer { 4u16 } else { 0u16 };
    let main_area = Rect {
        height: area.height.saturating_sub(footer_h),
        ..area
    };

    if gpus.is_empty() {
        draw_section_header(
            buf,
            Rect::new(area.x, area.y, area.width, 1),
            "GPU",
            "none detected",
            theme.gpu,
            theme,
        );
        buf.set_string(
            area.x + 2,
            area.y + 2,
            "No live GPU telemetry reported on this host.",
            Style::default().fg(theme.fg_muted),
        );
    } else {
        let count = gpus.len().min(3);
        let slot_h = (main_area.height / count as u16).max(6);
        for (i, gpu) in gpus.iter().take(count).enumerate() {
            let y = main_area.y + i as u16 * slot_h;
            let h = slot_h.min(main_area.bottom().saturating_sub(y));
            if h < 4 {
                break;
            }
            let slot = Rect::new(main_area.x, y, main_area.width, h);
            render_gpu_card(buf, slot, i, gpu, state, scroll_frac, anims, now, theme);
        }
    }

    if has_footer {
        let f_area = Rect::new(area.x, main_area.bottom(), area.width, footer_h);
        draw_section_header(
            buf,
            Rect::new(f_area.x, f_area.y, f_area.width, 1),
            "Accelerators & Power",
            "",
            theme.accent,
            theme,
        );
        let mut row = f_area.y + 1;
        if !state.static_hw.npus.is_empty() {
            buf.set_string(
                f_area.x + 2,
                row,
                format!("NPU: {}", state.static_hw.npus.join(", ")),
                Style::default().fg(theme.fg),
            );
            row += 1;
        }
        if let Some(ref bat) = state.snapshot.battery {
            let pwr = bat
                .power_watts
                .map(|w| format_watts(f64::from(w)))
                .unwrap_or_else(|| "--".to_string());
            let eta = bat
                .time_remaining_secs
                .map(format_duration)
                .unwrap_or_else(|| "--".to_string());
            let cyc = bat
                .cycle_count
                .map(|c| format!("{c} cycles"))
                .unwrap_or_else(|| "--".to_string());
            let health = bat
                .health_pct
                .map(format_pct)
                .unwrap_or_else(|| "--".to_string());
            let line = format!(
                "BAT: {:>5.1}% ({:?})  {}  ETA {}  health {}  {}",
                bat.percentage, bat.state, pwr, eta, health, cyc
            );
            buf.set_string(f_area.x + 2, row, &line, Style::default().fg(theme.good));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_gpu_card(
    buf: &mut Buffer,
    area: Rect,
    idx: usize,
    gpu: &retch_sysinfo::GpuLiveSnapshot,
    state: &TelemetryState,
    scroll_frac: f64,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    let badge = if gpu.suspended {
        "[D3cold] ".to_string()
    } else {
        String::new()
    };
    let temp = gpu
        .temp_c
        .map(format_temp)
        .unwrap_or_else(|| "--".to_string());
    let pwr = gpu
        .power_watts
        .map(|w| format_watts(f64::from(w)))
        .unwrap_or_else(|| "--".to_string());
    let right = format!(
        "{badge}{}  {}  {}",
        gpu.vendor.as_deref().unwrap_or(""),
        temp,
        pwr
    );
    draw_section_header(
        buf,
        Rect::new(area.x, area.y, area.width, 1),
        &format!("GPU {idx}: {}", gpu.name),
        &right,
        if gpu.suspended {
            theme.fg_dim
        } else {
            theme.gpu
        },
        theme,
    );

    let body = Rect::new(
        area.x,
        area.y + 1,
        area.width,
        area.height.saturating_sub(1),
    );
    if body.height < 2 {
        return;
    }

    let key = format!("{idx}:{}", gpu.name);
    let util_hist = state
        .history
        .gpu_util
        .get(&key)
        .map(|s| s.to_vec())
        .unwrap_or_default();
    let vram_hist = state
        .history
        .gpu_vram_pct
        .get(&key)
        .map(|s| s.to_vec())
        .unwrap_or_default();

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(38),
            Constraint::Percentage(38),
            Constraint::Percentage(24),
        ])
        .split(body);

    BrailleWavePanel {
        samples: &util_hist,
        max_val: 100.0,
        scroll_frac,
        ramp: theme.gpu_ramp,
        label_max: "100%".to_string(),
        label_mid: "Util".to_string(),
        label_min: "0%".to_string(),
        horizon_secs: None,
        axis_style: Style::default().fg(theme.fg_dim),
        no_color: theme.no_color,
    }
    .render(cols[0], buf);

    BrailleWavePanel {
        samples: &vram_hist,
        max_val: 100.0,
        scroll_frac,
        ramp: theme.cpu_ramp,
        label_max: "100%".to_string(),
        label_mid: "VRAM".to_string(),
        label_min: "0%".to_string(),
        horizon_secs: None,
        axis_style: Style::default().fg(theme.fg_dim),
        no_color: theme.no_color,
    }
    .render(cols[1], buf);

    let info = cols[2];
    let mut y = info.y;
    let util_v = gpu.util_pct.map(|v| v as f32).unwrap_or(0.0);
    let util_anim = anims.sample(&format!("gpu.{idx}.util"), util_v, now);
    put_bar_row(
        buf,
        info.x + 1,
        y,
        info.width.saturating_sub(2),
        "Util",
        util_anim,
        theme.gpu_ramp,
        theme,
    );
    y += 1;

    if y < info.bottom() {
        let vram_v = gpu.mem_util_pct.map(|v| v as f32).unwrap_or(0.0);
        let vram_anim = anims.sample(&format!("gpu.{idx}.vram"), vram_v, now);
        put_bar_row(
            buf,
            info.x + 1,
            y,
            info.width.saturating_sub(2),
            "VRAM",
            vram_anim,
            theme.cpu_ramp,
            theme,
        );
        y += 1;
    }

    if y < info.bottom() {
        let mem_line = match (gpu.vram_used_bytes, gpu.vram_total_bytes) {
            (Some(u), Some(t)) => format!("{} / {}", format_bytes(u), format_bytes(t)),
            (None, Some(t)) => format!("total {}", format_bytes(t)),
            _ => "VRAM: --".to_string(),
        };
        buf.set_string(
            info.x + 1,
            y,
            &mem_line,
            Style::default().fg(theme.fg_muted),
        );
        y += 1;
    }
    if y < info.bottom() {
        let core_clk = gpu
            .clock_mhz
            .map(|m| format_freq_mhz(u64::from(m)))
            .unwrap_or_else(|| "--".to_string());
        let mem_clk = gpu
            .mem_clock_mhz
            .map(|m| format_freq_mhz(u64::from(m)))
            .unwrap_or_else(|| "--".to_string());
        buf.set_string(
            info.x + 1,
            y,
            format!("clk {core_clk} / {mem_clk}"),
            Style::default().fg(theme.fg_dim),
        );
        y += 1;
    }
    if y < info.bottom() {
        let extra = match (gpu.mem_bus_util_pct, gpu.fan_rpm) {
            (Some(bus), Some(rpm)) => Some(format!("bus {bus}%  fan {rpm} RPM")),
            (Some(bus), None) => Some(format!("mem bus {bus}%")),
            (None, Some(rpm)) => Some(format!("fan {rpm} RPM")),
            (None, None) => None,
        };
        if let Some(text) = extra {
            buf.set_string(info.x + 1, y, &text, Style::default().fg(theme.fg_dim));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn put_bar_row(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    w: u16,
    label: &str,
    pct: f32,
    ramp: crate::ui::theme::GradientRamp,
    theme: &Theme,
) {
    if w < 10 {
        return;
    }
    let val = format!("{pct:>4.0}%");
    let lbl = format!("{label:<4} ");
    let bar_w = w.saturating_sub(lbl.len() as u16 + val.len() as u16);
    buf.set_string(
        x,
        y,
        &lbl,
        Style::default()
            .fg(theme.fg_muted)
            .add_modifier(Modifier::BOLD),
    );
    if bar_w > 0 {
        GlowBar {
            pct,
            ramp,
            track_style: Style::default().fg(theme.rule),
            no_color: theme.no_color,
        }
        .render(Rect::new(x + lbl.len() as u16, y, bar_w, 1), buf);
    }
    buf.set_string(
        x + lbl.len() as u16 + bar_w,
        y,
        &val,
        Style::default().fg(theme.fg),
    );
}

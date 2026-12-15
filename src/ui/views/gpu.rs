// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Detailed GPU/NPU tab (`3`): per-GPU utilization/VRAM waves, per-engine breakdown, live NPU
//! utilization wave, clocks, power, D3cold, and Battery telemetry.

use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Widget;
use retch_sysinfo::{GpuEngineKind, NpuLiveSnapshot};

use crate::collector::TelemetryState;
use crate::format::{
    format_battery_state, format_bytes, format_bytes_compact, format_duration, format_freq_mhz,
    format_pct, format_temp, format_watts, graph_horizon_secs, truncate_ellipsis,
};
use crate::history::{effective_gpu_util_pct, gpu_series_key};
use crate::ui::theme::{GradientRamp, Theme};
use crate::ui::widgets::braille_wave::BrailleWavePanel;
use crate::ui::widgets::chrome::draw_section_header;
use crate::ui::widgets::glow_bar::{BarAnimations, GlowBar};

/// Lightweight internal view row mapped from `retch_sysinfo::GpuEngineSnapshot`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EngineRow<'a> {
    pub name: &'a str,
    pub kind: GpuEngineKind,
    pub util_pct: f32,
}

pub(crate) fn engine_ramp(kind: GpuEngineKind, theme: &Theme) -> GradientRamp {
    match kind {
        GpuEngineKind::Graphics | GpuEngineKind::Tiler => theme.gpu_ramp,
        GpuEngineKind::Compute => theme.accent_ramp,
        GpuEngineKind::Copy => theme.disk_r_ramp,
        GpuEngineKind::Video | GpuEngineKind::VideoDecode => theme.net_rx_ramp,
        GpuEngineKind::VideoEncode | GpuEngineKind::VideoEnhance | GpuEngineKind::Jpeg => {
            theme.net_tx_ramp
        }
        _ => theme.good_ramp,
    }
}

/// Renders the `3 GPU/NPU` deep-dive view.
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
    let live_npus = state.snapshot.npus.as_deref().unwrap_or(&[]);
    let has_static_npu = live_npus.is_empty() && !state.static_hw.npus.is_empty();
    let bat_h = if state.snapshot.battery.is_some() {
        2u16
    } else {
        0u16
    };
    let avail = area.height.saturating_sub(bat_h);
    let npu_h = if !live_npus.is_empty() {
        if gpus.is_empty() {
            avail.saturating_sub(3).max(5).min(avail)
        } else {
            (avail / 3).clamp(5, 9).min(avail.saturating_sub(5))
        }
    } else if has_static_npu {
        2u16.min(avail.saturating_sub(4))
    } else {
        0u16
    };
    let gpu_h = area.height.saturating_sub(bat_h + npu_h);
    let gpu_area = Rect::new(area.x, area.y, area.width, gpu_h);

    if gpus.is_empty() {
        if gpu_area.height >= 1 {
            draw_section_header(
                buf,
                Rect::new(gpu_area.x, gpu_area.y, gpu_area.width, 1),
                "GPU",
                "none detected",
                theme.gpu,
                theme,
            );
        }
        if gpu_area.height >= 3 {
            buf.set_string(
                gpu_area.x + 2,
                gpu_area.y + 2,
                truncate_ellipsis(
                    "No live GPU telemetry reported on this host.",
                    gpu_area.width.saturating_sub(3) as usize,
                ),
                Style::default().fg(theme.fg_muted),
            );
        }
    } else {
        let count = gpus.len().min(3);
        let slot_h = (gpu_area.height / count as u16).max(5);
        for (i, gpu) in gpus.iter().take(count).enumerate() {
            let y = gpu_area.y + i as u16 * slot_h;
            let h = slot_h.min(gpu_area.bottom().saturating_sub(y));
            if h < 4 {
                break;
            }
            let slot = Rect::new(gpu_area.x, y, gpu_area.width, h);
            render_gpu_card(buf, slot, i, gpu, state, scroll_frac, anims, now, theme);
        }
    }

    let npu_area = Rect::new(area.x, gpu_area.bottom(), area.width, npu_h);
    if !live_npus.is_empty() && npu_area.height >= 2 {
        render_npu_section(
            buf,
            npu_area,
            live_npus,
            state,
            scroll_frac,
            anims,
            now,
            theme,
        );
    } else if has_static_npu && npu_area.height >= 2 {
        draw_section_header(
            buf,
            Rect::new(npu_area.x, npu_area.y, npu_area.width, 1),
            "NPU",
            "no live counter",
            theme.fg_dim,
            theme,
        );
        buf.set_string(
            npu_area.x + 2,
            npu_area.y + 1,
            truncate_ellipsis(
                &state.static_hw.npus.join(", "),
                npu_area.width.saturating_sub(3) as usize,
            ),
            Style::default().fg(theme.fg_muted),
        );
    }

    if let Some(ref bat) = state.snapshot.battery
        && bat_h >= 2
    {
        let b_area = Rect::new(area.x, npu_area.bottom(), area.width, bat_h);
        let bat_color = if bat.percentage < 15.0 {
            theme.crit
        } else if bat.percentage < 30.0 {
            theme.warn
        } else {
            theme.good
        };
        draw_section_header(
            buf,
            Rect::new(b_area.x, b_area.y, b_area.width, 1),
            "Battery",
            "",
            bat_color,
            theme,
        );
        let mut bat_parts = vec![format!(
            "BAT: {:>5.1}% ({})",
            bat.percentage,
            format_battery_state(bat.state)
        )];
        if let Some(w) = bat.power_watts {
            bat_parts.push(format_watts(f64::from(w)));
        }
        if let Some(secs) = bat.time_remaining_secs {
            bat_parts.push(format!("ETA {}", format_duration(secs)));
        }
        if let Some(h) = bat.health_pct {
            bat_parts.push(format!("health {}", format_pct(h)));
        }
        if let Some(c) = bat.cycle_count {
            bat_parts.push(format!("{c} cycles"));
        }
        let line = bat_parts.join("  ");
        let style = if theme.no_color {
            Style::default()
        } else {
            Style::default().fg(bat_color)
        };
        buf.set_string(
            b_area.x + 2,
            b_area.y + 1,
            truncate_ellipsis(&line, b_area.width.saturating_sub(3) as usize),
            style,
        );
    }
}

/// Merges previously observed engines with the latest snapshot so the engines section keeps a
/// stable layout across runtime-suspend and `fdinfo` warm-up ticks.
pub(crate) fn resolve_gpu_engines<'a>(
    gpu: &'a retch_sysinfo::GpuLiveSnapshot,
    known: &'a [(String, GpuEngineKind)],
) -> Vec<EngineRow<'a>> {
    let mut rows: Vec<EngineRow<'a>> = Vec::with_capacity(known.len().max(gpu.engines.len()));
    for (name, kind) in known {
        let util_pct = if gpu.suspended {
            0.0
        } else {
            gpu.engines
                .iter()
                .find(|e| e.kind == *kind && e.name == *name)
                .map(|e| e.util_pct)
                .unwrap_or(0.0)
        };
        rows.push(EngineRow {
            name: name.as_str(),
            kind: *kind,
            util_pct,
        });
    }
    for e in &gpu.engines {
        if !rows.iter().any(|r| r.kind == e.kind && r.name == e.name) {
            rows.push(EngineRow {
                name: e.name.as_str(),
                kind: e.kind,
                util_pct: if gpu.suspended { 0.0 } else { e.util_pct },
            });
        }
    }
    rows.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.name.cmp(b.name)));
    rows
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
    let mut right_parts = Vec::new();
    if gpu.suspended {
        right_parts.push("[D3cold]".to_string());
    }
    if let Some(vendor) = gpu.vendor.as_deref().filter(|v| !v.is_empty()) {
        right_parts.push(vendor.to_string());
    }
    if let Some(t) = gpu.temp_c {
        right_parts.push(format_temp(t));
    }
    if let Some(w) = gpu.power_watts {
        right_parts.push(format_watts(f64::from(w)));
    }
    let right = right_parts.join("  ");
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

    let key = gpu_series_key(idx, &gpu.name);
    let known = state
        .history
        .gpu_known_engines
        .get(&key)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let engine_rows = resolve_gpu_engines(gpu, known);
    let (engine_h, inline_engines) = if engine_rows.is_empty() {
        (0u16, false)
    } else {
        let eng_cols = if body.width >= 108 {
            3usize
        } else if body.width >= 56 {
            2usize
        } else {
            1usize
        };
        let needed_rows = engine_rows.len().div_ceil(eng_cols).min(3) as u16;
        if body.height >= needed_rows + 5 {
            (1 + needed_rows, false)
        } else if body.height >= 5 {
            (1, true)
        } else {
            (0, false)
        }
    };

    let top_body = Rect::new(
        body.x,
        body.y,
        body.width,
        body.height.saturating_sub(engine_h),
    );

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

    let has_vram_pct = gpu.mem_util_pct.is_some()
        || (gpu.vram_used_bytes.is_some() && gpu.vram_total_bytes.is_some())
        || state.history.gpu_has_vram_pct.contains(&key);
    let (util_area, vram_area, info) = if has_vram_pct {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(38),
                Constraint::Percentage(38),
                Constraint::Percentage(24),
            ])
            .split(top_body);
        (cols[0], Some(cols[1]), cols[2])
    } else {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(76), Constraint::Percentage(24)])
            .split(top_body);
        (cols[0], None, cols[1])
    };
    let horizon = (top_body.height >= 4)
        .then(|| graph_horizon_secs(state.history.capacity(), state.sample_interval));

    BrailleWavePanel {
        samples: &util_hist,
        window: state.history.capacity(),
        max_val: 100.0,
        scroll_frac,
        ramp: theme.gpu_ramp,
        label_max: "100%".to_string(),
        label_mid: "Util".to_string(),
        label_mid_style: (!theme.no_color)
            .then(|| Style::default().fg(theme.gpu).add_modifier(Modifier::BOLD)),
        label_min: "0%".to_string(),
        horizon_secs: horizon,
        axis_style: Style::default().fg(theme.fg_dim),
        no_color: theme.no_color,
    }
    .render(util_area, buf);

    if let Some(va) = vram_area {
        BrailleWavePanel {
            samples: &vram_hist,
            window: state.history.capacity(),
            max_val: 100.0,
            scroll_frac,
            ramp: theme.vram_ramp,
            label_max: "100%".to_string(),
            label_mid: "VRAM".to_string(),
            label_mid_style: (!theme.no_color)
                .then(|| Style::default().fg(theme.vram).add_modifier(Modifier::BOLD)),
            label_min: "0%".to_string(),
            horizon_secs: horizon,
            axis_style: Style::default().fg(theme.fg_dim),
            no_color: theme.no_color,
        }
        .render(va, buf);
    }

    let mut y = info.y;
    let util_v = effective_gpu_util_pct(gpu).unwrap_or(0.0);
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

    if has_vram_pct && y < info.bottom() {
        let vram_v = gpu.mem_util_pct.map(|v| v as f32).unwrap_or(0.0);
        let vram_anim = anims.sample(&format!("gpu.{idx}.vram"), vram_v, now);
        put_bar_row(
            buf,
            info.x + 1,
            y,
            info.width.saturating_sub(2),
            "VRAM",
            vram_anim,
            theme.vram_ramp,
            theme,
        );
        y += 1;
    }

    let static_gpu = state.static_hw.gpus.iter().find(|s| s.name == gpu.name);
    if y < info.bottom() {
        let is_integrated = static_gpu.and_then(|s| s.gpu_type.as_deref()) == Some("Integrated");
        let mem_line = match (gpu.vram_used_bytes, gpu.vram_total_bytes) {
            (Some(u), Some(t)) => Some(format!("{} / {}", format_bytes(u), format_bytes(t))),
            (Some(u), None) => Some(format!("VRAM {}", format_bytes(u))),
            (None, Some(t)) => Some(format!("total {}", format_bytes(t))),
            (None, None) if is_integrated => Some("shared memory".to_string()),
            (None, None) => None,
        };
        if let Some(text) = mem_line {
            buf.set_string(
                info.x + 1,
                y,
                truncate_ellipsis(&text, info.width.saturating_sub(2) as usize),
                Style::default().fg(theme.fg_muted),
            );
            y += 1;
        }
    }
    if y < info.bottom() {
        let clk_line = match (gpu.clock_mhz, gpu.mem_clock_mhz) {
            (Some(c), Some(m)) => Some(format!(
                "clk {} / {}",
                format_freq_mhz(u64::from(c)),
                format_freq_mhz(u64::from(m))
            )),
            (Some(c), None) => Some(format!("clk {}", format_freq_mhz(u64::from(c)))),
            (None, Some(m)) => Some(format!("mem clk {}", format_freq_mhz(u64::from(m)))),
            (None, None) => static_gpu
                .and_then(|s| s.clock_mhz)
                .map(|c| format!("max clk {}", format_freq_mhz(u64::from(c)))),
        };
        if let Some(text) = clk_line {
            buf.set_string(
                info.x + 1,
                y,
                truncate_ellipsis(&text, info.width.saturating_sub(2) as usize),
                Style::default().fg(theme.fg_dim),
            );
            y += 1;
        }
    }
    if y < info.bottom()
        && let Some(cores) = static_gpu.and_then(|s| s.cores)
    {
        buf.set_string(
            info.x + 1,
            y,
            truncate_ellipsis(
                &format!("{cores} cores"),
                info.width.saturating_sub(2) as usize,
            ),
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
            buf.set_string(
                info.x + 1,
                y,
                truncate_ellipsis(&text, info.width.saturating_sub(2) as usize),
                Style::default().fg(theme.fg_dim),
            );
            y += 1;
        }
    }
    if gpu.suspended && y < info.bottom() {
        buf.set_string(
            info.x + 1,
            y,
            truncate_ellipsis("runtime-suspended", info.width.saturating_sub(2) as usize),
            Style::default().fg(theme.fg_dim),
        );
    }

    if engine_h > 0 {
        let engine_area = Rect::new(body.x, top_body.bottom(), body.width, engine_h);
        if inline_engines {
            render_gpu_engines_inline(buf, engine_area, &engine_rows, gpu.suspended, theme);
        } else {
            render_gpu_engines(
                buf,
                engine_area,
                idx,
                &engine_rows,
                gpu.suspended,
                anims,
                now,
                theme,
            );
        }
    }
}

/// Renders the multi-column animated GPU engine grid with a subtle divider row.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_gpu_engines(
    buf: &mut Buffer,
    area: Rect,
    gpu_idx: usize,
    engines: &[EngineRow<'_>],
    suspended: bool,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    if area.width < 12 || area.height < 2 || engines.is_empty() {
        return;
    }
    let y0 = area.y;
    let label = " Engines ";
    buf.set_string(area.x, y0, label, Style::default().fg(theme.fg_dim));
    let rule_style = Style::default().fg(theme.rule);
    for x in (area.x + label.chars().count() as u16)..area.right() {
        buf[(x, y0)].set_char('─').set_style(rule_style);
    }

    let eng_cols = if area.width >= 108 {
        3usize
    } else if area.width >= 56 {
        2usize
    } else {
        1usize
    };
    let rows_avail = area.height.saturating_sub(1) as usize;
    let max_engines = rows_avail.saturating_mul(eng_cols);
    let col_w = area.width / eng_cols as u16;

    for (e_idx, eng) in engines.iter().take(max_engines).enumerate() {
        let row = e_idx / eng_cols;
        let col = e_idx % eng_cols;
        let x = area.x + col as u16 * col_w + 1;
        let y = area.y + 1 + row as u16;
        let w = if col + 1 == eng_cols {
            area.right().saturating_sub(x + 1)
        } else {
            col_w.saturating_sub(2)
        };
        if w < 10 || y >= area.bottom() {
            continue;
        }
        let ramp = engine_ramp(eng.kind, theme);
        let target = if suspended { 0.0 } else { eng.util_pct };
        let anim_v = anims.sample(&format!("gpu.{gpu_idx}.eng.{e_idx}"), target, now);
        let short = truncate_ellipsis(eng.name, 8);
        put_engine_bar_row(buf, x, y, w, &short, anim_v, ramp, suspended, theme);
    }
}

fn render_gpu_engines_inline(
    buf: &mut Buffer,
    area: Rect,
    engines: &[EngineRow<'_>],
    suspended: bool,
    theme: &Theme,
) {
    if area.width < 12 || area.height == 0 || engines.is_empty() {
        return;
    }
    let y = area.y;
    let mut x = area.x;
    let dim = Style::default().fg(theme.fg_dim);
    let lead = " Engines  ";
    buf.set_string(x, y, lead, dim);
    x = x.saturating_add(lead.chars().count() as u16);

    for (i, eng) in engines.iter().enumerate() {
        if x + 6 >= area.right() {
            break;
        }
        if i > 0 {
            buf.set_string(x, y, "  ", dim);
            x = x.saturating_add(2);
        }
        let ramp = engine_ramp(eng.kind, theme);
        let text = format!(
            "{} {:.0}%",
            truncate_ellipsis(eng.name, 8),
            if suspended { 0.0 } else { eng.util_pct }
        );
        let avail = area.right().saturating_sub(x) as usize;
        let clipped = truncate_ellipsis(&text, avail);
        let style = if suspended {
            dim
        } else if theme.no_color {
            Style::default()
        } else {
            Style::default().fg(ramp.at(0.0))
        };
        buf.set_string(x, y, &clipped, style);
        x = x.saturating_add(clipped.chars().count() as u16);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_npu_section(
    buf: &mut Buffer,
    area: Rect,
    npus: &[NpuLiveSnapshot],
    state: &TelemetryState,
    scroll_frac: f64,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    let count = npus.len().min(2);
    let slot_h = (area.height / count as u16).max(2);
    for (i, npu) in npus.iter().take(count).enumerate() {
        let y = area.y + i as u16 * slot_h;
        let h = slot_h.min(area.bottom().saturating_sub(y));
        if h < 2 {
            break;
        }
        render_npu_card(
            buf,
            Rect::new(area.x, y, area.width, h),
            i,
            npu,
            state,
            scroll_frac,
            anims,
            now,
            theme,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_npu_card(
    buf: &mut Buffer,
    area: Rect,
    idx: usize,
    npu: &NpuLiveSnapshot,
    state: &TelemetryState,
    scroll_frac: f64,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    let right = if npu.suspended {
        "[suspended]".to_string()
    } else {
        let mut parts = Vec::new();
        if let Some(u) = npu.util_pct {
            parts.push(format!("{u}%"));
        }
        if let Some(f) = npu.freq_mhz {
            parts.push(format_freq_mhz(f));
        }
        if let Some(m) = npu.mem_used_bytes.filter(|&b| b > 0) {
            parts.push(format_bytes_compact(m));
        }
        parts.join("  ")
    };
    draw_section_header(
        buf,
        Rect::new(area.x, area.y, area.width, 1),
        &format!("NPU {idx}: {}", npu.name),
        &right,
        if npu.suspended {
            theme.fg_dim
        } else {
            theme.accent
        },
        theme,
    );

    let body = Rect::new(
        area.x,
        area.y + 1,
        area.width,
        area.height.saturating_sub(1),
    );
    if body.height == 0 {
        return;
    }

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(76), Constraint::Percentage(24)])
        .split(body);

    let key = format!("{idx}:{}", npu.name);
    let hist = state
        .history
        .npu_util
        .get(&key)
        .map(|s| s.to_vec())
        .unwrap_or_default();
    let horizon = (cols[0].height >= 4)
        .then(|| graph_horizon_secs(state.history.capacity(), state.sample_interval));

    BrailleWavePanel {
        samples: &hist,
        window: state.history.capacity(),
        max_val: 100.0,
        scroll_frac,
        ramp: theme.accent_ramp,
        label_max: "100%".to_string(),
        label_mid: "NPU".to_string(),
        label_mid_style: (!theme.no_color).then(|| {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        }),
        label_min: "0%".to_string(),
        horizon_secs: horizon,
        axis_style: Style::default().fg(theme.fg_dim),
        no_color: theme.no_color,
    }
    .render(cols[0], buf);

    let info = cols[1];
    let mut y = info.y;
    let util_v = npu.util_pct.map(|v| v as f32).unwrap_or(0.0);
    let util_anim = anims.sample(&format!("npu.{idx}.util"), util_v, now);
    put_bar_row(
        buf,
        info.x + 1,
        y,
        info.width.saturating_sub(2),
        "Util",
        util_anim,
        theme.accent_ramp,
        theme,
    );
    y += 1;

    if y < info.bottom() && npu.suspended {
        buf.set_string(
            info.x + 1,
            y,
            truncate_ellipsis("runtime-suspended", info.width.saturating_sub(2) as usize),
            Style::default().fg(theme.fg_dim),
        );
        y += 1;
    }
    if y < info.bottom()
        && let Some(freq) = npu.freq_mhz
    {
        buf.set_string(
            info.x + 1,
            y,
            truncate_ellipsis(
                &format!("clk {}", format_freq_mhz(freq)),
                info.width.saturating_sub(2) as usize,
            ),
            Style::default().fg(theme.fg_dim),
        );
        y += 1;
    }
    if y < info.bottom()
        && let Some(mem) = npu.mem_used_bytes.filter(|&b| b > 0)
    {
        buf.set_string(
            info.x + 1,
            y,
            truncate_ellipsis(
                &format!("mem {}", format_bytes(mem)),
                info.width.saturating_sub(2) as usize,
            ),
            Style::default().fg(theme.fg_muted),
        );
        y += 1;
    }
    if y < info.bottom()
        && let Some(dev) = npu.device_id.as_deref()
    {
        buf.set_string(
            info.x + 1,
            y,
            truncate_ellipsis(&format!("dev {dev}"), info.width.saturating_sub(2) as usize),
            Style::default().fg(theme.fg_dim),
        );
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
    ramp: GradientRamp,
    theme: &Theme,
) {
    if w < 10 {
        return;
    }
    let val = format!(" {pct:>3.0}%");
    let lbl = format!("{label:<4} ");
    let bar_w = w.saturating_sub(lbl.len() as u16 + val.len() as u16);
    let lbl_style = if theme.no_color {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(ramp.at(0.0))
            .add_modifier(Modifier::BOLD)
    };
    buf.set_string(x, y, &lbl, lbl_style);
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

#[allow(clippy::too_many_arguments)]
fn put_engine_bar_row(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    w: u16,
    label: &str,
    pct: f32,
    ramp: GradientRamp,
    suspended: bool,
    theme: &Theme,
) {
    if w < 10 {
        return;
    }
    let val = format!(" {pct:>3.0}%");
    let lbl = format!("{label:<8} ");
    let lbl_w = lbl.chars().count() as u16;
    let bar_w = w.saturating_sub(lbl_w + val.len() as u16);
    let lbl_style = if suspended {
        Style::default().fg(theme.fg_dim)
    } else if theme.no_color {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(ramp.at(0.0))
            .add_modifier(Modifier::BOLD)
    };
    let val_style = if suspended {
        Style::default().fg(theme.fg_dim)
    } else {
        Style::default().fg(theme.fg)
    };
    buf.set_string(x, y, &lbl, lbl_style);
    if bar_w > 0 {
        GlowBar {
            pct,
            ramp,
            track_style: Style::default().fg(theme.rule),
            no_color: theme.no_color,
        }
        .render(Rect::new(x + lbl_w, y, bar_w, 1), buf);
    }
    buf.set_string(x + lbl_w + bar_w, y, &val, val_style);
}

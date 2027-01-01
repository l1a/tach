// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Unified `btop`-class Overview dashboard (`1`).

use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;

use crate::collector::TelemetryState;
use crate::format::{
    format_bit_rate, format_bit_rate_compact, format_bytes, format_bytes_compact, format_duration,
    format_freq_mhz, format_pct, format_pct_col, format_rate, format_rate_compact, format_temp,
    format_watts, proc_cpu_total_pct, scale_proc_cpu_pct, truncate_ellipsis,
};
use crate::history::{effective_gpu_util_pct, gpu_identity_key};
use crate::ui::theme::Theme;
use crate::ui::views::cpu::format_cpu_section_title;
use crate::ui::views::gpu::{
    EngineRow, engine_ramp, gpu_suspended_badge, is_integrated_gpu, resolve_gpu_engines,
};
use crate::ui::widgets::braille_wave::{
    BrailleWavePanel, DUAL_WAVE_LABEL_CHARS, DualWavePanel, RateUnit,
};
use crate::ui::widgets::chrome::{draw_section_header, draw_section_header_full};
use crate::ui::widgets::core_grid::render_core_grid;
use crate::ui::widgets::glow_bar::{BarAnimations, GlowBar};
use crate::ui::widgets::mem_bar::{SegmentedMemBar, memory_segments};
use crate::ui::{build_psi_header_spans, build_wifi_header_spans, select_header_wifi};

/// Interactive hitboxes recorded during `1 Overview` rendering for mouse actions.
#[derive(Debug, Default, Clone)]
pub struct OverviewUiState {
    pub gpu_area: Rect,
    pub net_header_area: Rect,
    pub disk_header_area: Rect,
    pub top_procs_header_area: Rect,
    pub top_procs_area: Rect,
    pub top_procs_pids: Vec<u32>,
}

/// Renders the `1 Overview` unified dashboard.
#[allow(clippy::too_many_arguments)]
pub fn render(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    scroll_frac: f64,
    mirrored: bool,
    irix_mode: bool,
    eco_mode: bool,
    overview_gpu_pin: Option<&str>,
    overview_gpu: &mut OverviewGpuState,
    overview_ui: &mut OverviewUiState,
    pinned_net: Option<&str>,
    pinned_disk: Option<&str>,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    *overview_ui = OverviewUiState::default();
    if area.width < 16 || area.height < 12 {
        buf.set_string(
            area.x,
            area.y,
            "Terminal too small for Overview (resize >= 16x12)",
            Style::default().fg(theme.fg_muted),
        );
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage(31), // CPU wave + core grid
            Constraint::Percentage(21), // Memory/ZRAM + GPU
            Constraint::Percentage(24), // Mirrored Net + Disk waves
            Constraint::Min(5),         // Top processes
        ])
        .split(area);

    render_cpu_band(buf, rows[0], state, scroll_frac, anims, now, theme);
    render_mem_gpu_band(
        buf,
        rows[1],
        state,
        scroll_frac,
        overview_gpu_pin,
        overview_gpu,
        overview_ui,
        anims,
        now,
        theme,
    );
    render_io_band(
        buf,
        rows[2],
        state,
        scroll_frac,
        mirrored,
        eco_mode,
        overview_ui,
        pinned_net,
        pinned_disk,
        now,
        theme,
    );
    render_top_procs_band(buf, rows[3], state, irix_mode, overview_ui, theme);
}

fn render_cpu_band(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    scroll_frac: f64,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    if area.height < 3 {
        return;
    }
    let header_area = Rect::new(area.x, area.y, area.width, 1);
    let body = Rect::new(area.x, area.y + 1, area.width, area.height - 1);

    let Some(ref cpu) = state.snapshot.cpu else {
        let cpu_title = format_cpu_section_title(
            &state.static_hw.cpu_brand,
            header_area.width,
            "waiting…".chars().count(),
            0,
        );
        draw_section_header(buf, header_area, &cpu_title, "waiting…", theme.cpu, theme);
        return;
    };

    let cpu_lead = match cpu.avg_freq_mhz {
        Some(mhz) => format!(
            "{}  {}",
            format_pct(cpu.total.total_pct),
            format_freq_mhz(mhz)
        ),
        None => format_pct(cpu.total.total_pct),
    };
    let mut bd_parts: Vec<(String, ratatui::style::Color)> = Vec::with_capacity(3);
    if cpu.total.user_pct.is_some() || cpu.total.nice_pct.is_some() {
        let usr = (cpu.total.user_pct.unwrap_or(0.0) + cpu.total.nice_pct.unwrap_or(0.0))
            .clamp(0.0, 100.0);
        bd_parts.push((format!("usr {usr:.0}%"), theme.cpu));
    }
    if let Some(sys) = cpu.total.system_pct {
        bd_parts.push((format!("sys {sys:.0}%"), theme.cpu_sys));
    }
    if let Some(io) = cpu.total.iowait_pct {
        bd_parts.push((format!("io {io:.0}%"), theme.cpu_iowait));
    } else if cpu.total.irq_pct.is_some() || cpu.total.softirq_pct.is_some() {
        let irq = (cpu.total.irq_pct.unwrap_or(0.0) + cpu.total.softirq_pct.unwrap_or(0.0))
            .clamp(0.0, 100.0);
        bd_parts.push((format!("irq {irq:.0}%"), theme.gpu));
    }
    let cpu_load = state
        .snapshot
        .load_avg
        .map(|[a, b, c]| format!("  load {a:.2} {b:.2} {c:.2}"))
        .unwrap_or_default();
    let cpu_right_owned = state
        .snapshot
        .pressure
        .as_ref()
        .and_then(|p| p.cpu.as_ref())
        .map(|p| build_psi_header_spans(&p.some, false, theme))
        .unwrap_or_default();
    let mut cpu_spans: Vec<(&str, ratatui::style::Color)> = vec![(cpu_lead.as_str(), theme.cpu)];
    if !bd_parts.is_empty() {
        cpu_spans.push(("  ", theme.fg_muted));
        for (i, (text, color)) in bd_parts.iter().enumerate() {
            if i > 0 {
                cpu_spans.push((" ", theme.fg_muted));
            }
            cpu_spans.push((text.as_str(), *color));
        }
    }
    if !cpu_load.is_empty() {
        cpu_spans.push((cpu_load.as_str(), theme.fg_muted));
    }
    let cpu_right: Vec<(&str, ratatui::style::Color)> = cpu_right_owned
        .iter()
        .map(|(s, c)| (s.as_str(), *c))
        .collect();
    let metrics_w: usize = cpu_spans.iter().map(|(s, _)| s.chars().count()).sum();
    let right_w: usize = cpu_right.iter().map(|(s, _)| s.chars().count()).sum();
    let cpu_title = format_cpu_section_title(
        &state.static_hw.cpu_brand,
        header_area.width,
        metrics_w,
        right_w,
    );
    draw_section_header_full(
        buf,
        header_area,
        &cpu_title,
        &cpu_spans,
        &cpu_right,
        theme.cpu,
        theme,
    );

    let cols = if body.width >= 68 {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(body)
    } else {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(100), Constraint::Length(0)])
            .split(body)
    };

    let cpu_hist = state.history.cpu_total.to_vec();
    let horizon = Some(crate::format::graph_horizon_secs(
        state.history.capacity(),
        state.sample_interval,
    ));
    BrailleWavePanel {
        samples: &cpu_hist,
        window: state.history.capacity(),
        max_val: 100.0,
        scroll_frac,
        ramp: theme.cpu_ramp,
        label_max: "100%".to_string(),
        label_mid: "50%".to_string(),
        label_mid_style: None,
        label_min: "0%".to_string(),
        min_label_width: DUAL_WAVE_LABEL_CHARS,
        horizon_secs: horizon,
        axis_style: Style::default().fg(theme.fg_dim),
        no_color: theme.no_color,
    }
    .render(cols[0], buf);

    if cols[1].width > 12 {
        let grid_area = Rect::new(
            cols[1].x + 1,
            cols[1].y,
            cols[1].width.saturating_sub(1),
            cols[1].height,
        );
        render_core_grid(buf, grid_area, &cpu.cores, false, anims, now, theme);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_mem_gpu_band(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    scroll_frac: f64,
    overview_gpu_pin: Option<&str>,
    overview_gpu: &mut OverviewGpuState,
    overview_ui: &mut OverviewUiState,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(area);

    // Memory panel.
    let m_area = cols[0];
    if let Some(ref mem) = state.snapshot.memory {
        let pct = if mem.total_bytes > 0 {
            (mem.used_bytes as f64 / mem.total_bytes as f64 * 100.0) as f32
        } else {
            0.0
        };
        let mem_right_owned = state
            .snapshot
            .pressure
            .as_ref()
            .and_then(|p| p.memory.as_ref())
            .map(|p| build_psi_header_spans(&p.some, false, theme))
            .unwrap_or_default();
        let psi_w: usize = mem_right_owned.iter().map(|(s, _)| s.chars().count()).sum();
        let full_metric = format!(
            "{} / {} ({})",
            format_bytes(mem.used_bytes),
            format_bytes(mem.total_bytes),
            format_pct(pct)
        );
        let metric = if psi_w > 0
            && 2 + "Memory".len() + 2 + full_metric.chars().count() + 2 + psi_w
                > usize::from(m_area.width)
        {
            format!(
                "{} / {} ({:.0}%)",
                format_bytes_compact(mem.used_bytes),
                format_bytes_compact(mem.total_bytes),
                pct
            )
        } else {
            full_metric
        };
        let mem_spans = vec![(metric.as_str(), theme.mem_active)];
        let mem_right: Vec<(&str, ratatui::style::Color)> = mem_right_owned
            .iter()
            .map(|(s, c)| (s.as_str(), *c))
            .collect();
        draw_section_header_full(
            buf,
            Rect::new(m_area.x, m_area.y, m_area.width, 1),
            "Memory",
            &mem_spans,
            &mem_right,
            theme.mem_active,
            theme,
        );
        let axis_style = Style::default().fg(theme.fg_dim);
        let can_wrap_legend = m_area.height >= 5;
        let use_rail = m_area.width >= 22 && (m_area.width >= 48 || can_wrap_legend);
        let axis_x = m_area.x + DUAL_WAVE_LABEL_CHARS;
        let content_x = axis_x + 1;
        let content_w = m_area.width.saturating_sub(DUAL_WAVE_LABEL_CHARS + 1);
        let legend_w = if use_rail { content_w } else { m_area.width };
        let legend_max_rows = if can_wrap_legend { 2 } else { 1 };
        let legend_lines = build_memory_legend_lines(mem, legend_w, legend_max_rows, theme);
        let legend_rows = legend_lines.len() as u16;
        let bar_y = m_area.y + 1;
        let (legend_y, swap_y) = if legend_rows >= 2 {
            if m_area.height >= 7 {
                (m_area.y + 3, m_area.y + 6)
            } else if m_area.height >= 6 {
                (m_area.y + 3, m_area.y + 5)
            } else {
                (m_area.y + 2, m_area.y + 4)
            }
        } else {
            let ly = if m_area.height >= 5 {
                m_area.y + 3
            } else {
                m_area.y + 2
            };
            let sy = if m_area.height >= 6 {
                m_area.y + 5
            } else if m_area.height >= 5 {
                m_area.y + 4
            } else {
                m_area.y + 3
            };
            (ly, sy)
        };
        if use_rail && bar_y < m_area.bottom() {
            let rail_end = swap_y.min(m_area.bottom().saturating_sub(1));
            for y in bar_y..=rail_end {
                buf[(axis_x, y)].set_char('│').set_style(axis_style);
            }
        }
        if bar_y < m_area.bottom() {
            if use_rail {
                draw_overview_rail_label(
                    buf,
                    m_area.x,
                    bar_y,
                    "RAM",
                    Style::default().fg(theme.fg_muted),
                    axis_style,
                );
                SegmentedMemBar { mem, theme }.render(
                    Rect::new(content_x, bar_y, content_w.saturating_sub(1), 1),
                    buf,
                );
            } else {
                SegmentedMemBar { mem, theme }.render(
                    Rect::new(m_area.x + 1, bar_y, m_area.width.saturating_sub(2), 1),
                    buf,
                );
            }
        }
        let legend_x = if use_rail { content_x } else { m_area.x };
        for (idx, line) in legend_lines.iter().enumerate() {
            let y = legend_y + idx as u16;
            if y < m_area.bottom() {
                buf.set_line(legend_x, y, line, legend_w);
            }
        }
        if swap_y < m_area.bottom() {
            let swap_pct = if mem.swap_total_bytes > 0 {
                (mem.swap_used_bytes as f64 / mem.swap_total_bytes as f64 * 100.0) as f32
            } else {
                0.0
            };
            let anim_sw = anims.sample("mem.swap", swap_pct, now);
            let zram_badge = mem
                .zram
                .first()
                .filter(|z| z.compression_ratio > 0.0)
                .map(|z| format!("  ZRAM {:.1}×", z.compression_ratio))
                .unwrap_or_default();
            let sw_tail = format!(
                " {}/{}{zram_badge}",
                format_bytes_compact(mem.swap_used_bytes),
                format_bytes_compact(mem.swap_total_bytes)
            );
            let bar_x = if use_rail {
                draw_overview_rail_label(
                    buf,
                    m_area.x,
                    swap_y,
                    "Swap",
                    Style::default().fg(theme.fg_muted),
                    axis_style,
                );
                content_x
            } else {
                let sw_lbl = " Swap ";
                buf.set_string(
                    m_area.x,
                    swap_y,
                    sw_lbl,
                    Style::default().fg(theme.fg_muted),
                );
                m_area.x + sw_lbl.len() as u16
            };
            let bar_w = m_area
                .right()
                .saturating_sub(bar_x + sw_tail.chars().count() as u16 + 1);
            if bar_w >= 4 {
                GlowBar {
                    pct: anim_sw,
                    ramp: theme.mem_zram_ramp,
                    track_style: Style::default().fg(theme.rule),
                    no_color: theme.no_color,
                }
                .render(Rect::new(bar_x, swap_y, bar_w, 1), buf);
                buf.set_string(
                    bar_x + bar_w,
                    swap_y,
                    &sw_tail,
                    Style::default().fg(theme.mem_zram),
                );
            } else {
                buf.set_string(
                    bar_x,
                    swap_y,
                    truncate_ellipsis(&sw_tail, m_area.right().saturating_sub(bar_x) as usize),
                    Style::default().fg(theme.mem_zram),
                );
            }
        }
    }

    // GPU panel.
    let g_area = Rect::new(
        cols[1].x + 1,
        cols[1].y,
        cols[1].width.saturating_sub(1),
        cols[1].height,
    );
    if g_area.width < 12 || g_area.height < 2 {
        return;
    }
    let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
    if let Some((gpu_idx, gpu, is_pinned)) = overview_gpu.resolve(
        gpus,
        &state.static_hw.gpus,
        overview_gpu_pin,
        state.paused,
        now,
    ) {
        overview_ui.gpu_area = g_area;
        let key = gpu_identity_key(gpu_idx, gpu.card_id.as_deref(), &gpu.name);
        let known = state
            .history
            .gpu_known_engines
            .get(&key)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let state_tag = if gpu.suspended {
            gpu_suspended_badge(gpu, &state.static_hw.gpus).to_string()
        } else {
            format_gpu_overview_metrics(gpu, !known.is_empty())
        };
        let gpu_title = if is_pinned {
            format!("GPU [pin] {}", truncate_ellipsis(&gpu.name, 14))
        } else {
            format!("GPU {}", truncate_ellipsis(&gpu.name, 18))
        };
        draw_section_header(
            buf,
            Rect::new(g_area.x, g_area.y, g_area.width, 1),
            &gpu_title,
            &state_tag,
            if gpu.suspended {
                theme.fg_dim
            } else {
                theme.gpu
            },
            theme,
        );
        let util_hist = state
            .history
            .gpu_util
            .get(&key)
            .map(|s| s.to_vec())
            .unwrap_or_default();
        let has_vram_pct = gpu.mem_util_pct.is_some()
            || (gpu.vram_used_bytes.is_some() && gpu.vram_total_bytes.is_some())
            || state.history.gpu_has_vram_pct.contains(&key);
        let show_vram_row =
            has_vram_pct || gpu.vram_used_bytes.is_some() || gpu.vram_total_bytes.is_some();
        if show_vram_row {
            let vram_y = g_area.y + 1;
            let vram_lbl_style = if theme.no_color {
                Style::default()
            } else {
                Style::default().fg(theme.vram)
            };
            let axis_style = Style::default().fg(theme.fg_dim);
            let use_rail = g_area.width >= 22;
            let bx = if use_rail {
                draw_overview_rail_label(buf, g_area.x, vram_y, "VRAM", vram_lbl_style, axis_style);
                g_area.x + DUAL_WAVE_LABEL_CHARS + 1
            } else {
                let vram_lbl = " VRAM ";
                buf.set_string(g_area.x, vram_y, vram_lbl, vram_lbl_style);
                g_area.x + vram_lbl.len() as u16
            };
            if has_vram_pct {
                let vram_pct = gpu.mem_util_pct.map(|v| v as f32).unwrap_or(0.0);
                let vram_anim = anims.sample(&format!("ov.gpu.{key}.vram"), vram_pct, now);
                let vram_tail = match (gpu.vram_used_bytes, gpu.vram_total_bytes) {
                    (Some(u), Some(t)) => {
                        format!(" {}/{}", format_bytes_compact(u), format_bytes_compact(t))
                    }
                    _ => format!(" {}", format_pct(vram_anim)),
                };
                let bw = g_area
                    .right()
                    .saturating_sub(bx + vram_tail.chars().count() as u16 + 1);
                if bw >= 4 {
                    GlowBar {
                        pct: vram_anim,
                        ramp: theme.vram_ramp,
                        track_style: Style::default().fg(theme.rule),
                        no_color: theme.no_color,
                    }
                    .render(Rect::new(bx, vram_y, bw, 1), buf);
                    buf.set_string(
                        bx + bw,
                        vram_y,
                        &vram_tail,
                        Style::default().fg(theme.fg_dim),
                    );
                } else {
                    buf.set_string(
                        bx,
                        vram_y,
                        truncate_ellipsis(&vram_tail, g_area.right().saturating_sub(bx) as usize),
                        Style::default().fg(theme.fg_dim),
                    );
                }
            } else {
                let vram_text = match (gpu.vram_used_bytes, gpu.vram_total_bytes) {
                    (Some(u), None) => format_bytes(u),
                    (None, Some(t)) => format!("total {}", format_bytes(t)),
                    _ => String::new(),
                };
                let tx = if use_rail { bx + 1 } else { bx };
                buf.set_string(
                    tx,
                    vram_y,
                    truncate_ellipsis(&vram_text, g_area.right().saturating_sub(tx) as usize),
                    Style::default().fg(theme.fg_dim),
                );
            }
        }
        let vram_h = u16::from(show_vram_row);
        let engine_rows = resolve_gpu_engines(gpu, known);
        let show_engines = !engine_rows.is_empty() && g_area.height >= 4 + vram_h;
        let engine_h = u16::from(show_engines);
        let wave_y = g_area.y + 1 + vram_h;
        let wave_h = g_area.height.saturating_sub(1 + vram_h + engine_h);
        if wave_h >= 1 {
            BrailleWavePanel {
                samples: &util_hist,
                window: state.history.capacity(),
                max_val: 100.0,
                scroll_frac,
                ramp: theme.gpu_ramp,
                label_max: "100%".to_string(),
                label_mid: "".to_string(),
                label_mid_style: None,
                label_min: "0%".to_string(),
                min_label_width: DUAL_WAVE_LABEL_CHARS,
                horizon_secs: None,
                axis_style: Style::default().fg(theme.fg_dim),
                no_color: theme.no_color,
            }
            .render(Rect::new(g_area.x, wave_y, g_area.width, wave_h), buf);
        }
        if show_engines {
            render_overview_gpu_engines(
                buf,
                Rect::new(g_area.x, g_area.bottom() - 1, g_area.width, 1),
                &engine_rows,
                gpu.suspended,
                theme,
            );
        }
    } else {
        draw_section_header(
            buf,
            Rect::new(g_area.x, g_area.y, g_area.width, 1),
            "GPU",
            "none",
            theme.fg_dim,
            theme,
        );
    }
}

fn build_memory_legend_lines(
    mem: &retch_sysinfo::MemorySnapshot,
    width: u16,
    max_rows: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let muted = Style::default().fg(theme.fg_muted);
    let swatch = |color| {
        if theme.no_color {
            Style::default()
        } else {
            Style::default().fg(color)
        }
    };
    let segs = memory_segments(mem, theme);
    let max_w = usize::from(width);
    let formatted: Vec<_> = segs
        .iter()
        .map(|s| {
            (
                s.label,
                s.short_label,
                format_bytes_compact(s.bytes),
                s.color,
            )
        })
        .collect();
    if formatted.is_empty() {
        return Vec::new();
    }

    let entry_width =
        |lbl: &str, slbl: &str, sz: &str, after_swatch: usize, short: bool| -> usize {
            1 + after_swatch + if short { slbl.len() } else { lbl.len() } + 1 + sz.chars().count()
        };
    let tier_len = |lead: usize, space_after_swatch: usize, sep: usize, short: bool| -> usize {
        let body: usize = formatted
            .iter()
            .map(|(lbl, slbl, sz, _)| entry_width(lbl, slbl, sz, space_after_swatch, short))
            .sum();
        lead + body + sep * formatted.len().saturating_sub(1)
    };
    let build_single_line = |lead: &'static str,
                             after_swatch: &'static str,
                             sep: &'static str,
                             use_short: bool|
     -> Line<'static> {
        let mut spans = Vec::with_capacity(formatted.len() * 3 + 1);
        if !lead.is_empty() {
            spans.push(Span::styled(lead, muted));
        }
        for (i, (lbl, slbl, sz, color)) in formatted.iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled(sep, muted));
            }
            spans.push(Span::styled("■", swatch(*color)));
            let name = if use_short { slbl } else { lbl };
            spans.push(Span::styled(format!("{after_swatch}{name} {sz}"), muted));
        }
        Line::from(spans)
    };

    if tier_len(1, 1, 2, false) <= max_w {
        return vec![build_single_line(" ", " ", "  ", false)];
    }
    if tier_len(1, 1, 1, false) <= max_w {
        return vec![build_single_line(" ", " ", " ", false)];
    }

    if max_rows >= 2 && formatted.len() > 2 {
        let split = formatted.len().div_ceil(2);
        let top = &formatted[..split];
        let bot = &formatted[split..];
        let grid_metrics = |lead: usize, after_swatch: usize, col_gap: usize, short: bool| {
            let col_widths: Vec<usize> = (0..split)
                .map(|c| {
                    let tw = entry_width(top[c].0, top[c].1, &top[c].2, after_swatch, short);
                    let bw = bot
                        .get(c)
                        .map_or(0, |b| entry_width(b.0, b.1, &b.2, after_swatch, short));
                    tw.max(bw)
                })
                .collect();
            let total = lead + col_widths.iter().sum::<usize>() + col_gap * split.saturating_sub(1);
            (col_widths, total)
        };
        let (lead, after_swatch, col_gap, use_short, col_widths) = [
            (" ", " ", 2usize, false),
            (" ", " ", 1usize, false),
            (" ", " ", 1usize, true),
            (" ", "", 1usize, true),
        ]
        .into_iter()
        .find_map(|(lead, after_sw, gap, short)| {
            let (cw, total) = grid_metrics(lead.len(), after_sw.len(), gap, short);
            (total <= max_w).then_some((lead, after_sw, gap, short, cw))
        })
        .unwrap_or_else(|| {
            let (cw, _) = grid_metrics(1, 0, 1, true);
            (" ", "", 1usize, true, cw)
        });

        let build_grid_row =
            |row: &[(&'static str, &'static str, String, ratatui::style::Color)]| {
                let mut spans = Vec::with_capacity(row.len() * 3 + 1);
                if !lead.is_empty() {
                    spans.push(Span::styled(lead, muted));
                }
                for (c, (lbl, slbl, sz, color)) in row.iter().enumerate() {
                    spans.push(Span::styled("■", swatch(*color)));
                    let name = if use_short { slbl } else { lbl };
                    spans.push(Span::styled(format!("{after_swatch}{name} {sz}"), muted));
                    if c + 1 < row.len() {
                        let ew = entry_width(lbl, slbl, sz, after_swatch.len(), use_short);
                        let pad = col_widths[c].saturating_sub(ew) + col_gap;
                        spans.push(Span::styled(" ".repeat(pad), muted));
                    }
                }
                Line::from(spans)
            };
        return vec![build_grid_row(top), build_grid_row(bot)];
    }

    if tier_len(1, 0, 1, true) <= max_w {
        vec![build_single_line(" ", "", " ", true)]
    } else {
        vec![build_single_line("", "", " ", true)]
    }
}

/// Dwell time a non-urgent challenger must stay ahead before `Auto` switches GPUs.
pub(crate) const OVERVIEW_GPU_DWELL: Duration = Duration::from_secs(6);
const OVERVIEW_GPU_TAKEOVER_UTIL: f32 = 15.0;
const OVERVIEW_GPU_TAKEOVER_MARGIN: f32 = 15.0;
const OVERVIEW_GPU_DWELL_BUSY_MARGIN: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum OverviewGpuTier {
    SuspendedIdle,
    SuspendedIntegrated,
    ActiveIdle,
    SuspendedIntegratedWithProcs,
    ActiveWithProcs,
    Busy,
}

fn overview_gpu_tier(
    gpu: &retch_sysinfo::GpuLiveSnapshot,
    static_gpus: &[retch_sysinfo::GpuInfo],
) -> OverviewGpuTier {
    if gpu.suspended {
        if is_integrated_gpu(gpu, static_gpus) {
            if !gpu.processes.is_empty() {
                OverviewGpuTier::SuspendedIntegratedWithProcs
            } else {
                OverviewGpuTier::SuspendedIntegrated
            }
        } else {
            OverviewGpuTier::SuspendedIdle
        }
    } else {
        let util = effective_gpu_util_pct(gpu).unwrap_or(0.0);
        if util >= 1.0 {
            OverviewGpuTier::Busy
        } else if !gpu.processes.is_empty() {
            OverviewGpuTier::ActiveWithProcs
        } else {
            OverviewGpuTier::ActiveIdle
        }
    }
}

fn find_gpu_by_key<'a>(
    gpus: &'a [retch_sysinfo::GpuLiveSnapshot],
    target_key: &str,
) -> Option<(usize, &'a retch_sysinfo::GpuLiveSnapshot)> {
    gpus.iter()
        .enumerate()
        .find(|(idx, g)| gpu_identity_key(*idx, g.card_id.as_deref(), &g.name) == target_key)
}

fn gpu_pin_token(idx: usize, gpus: &[retch_sysinfo::GpuLiveSnapshot]) -> String {
    if let Some(id) = gpus[idx]
        .card_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && id.parse::<usize>().is_err()
        && gpus
            .iter()
            .filter(|g| {
                g.card_id
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|other| other.eq_ignore_ascii_case(id))
            })
            .count()
            == 1
    {
        return id.to_string();
    }
    idx.to_string()
}

fn within_busy_deadband(
    current: &retch_sysinfo::GpuLiveSnapshot,
    challenger: &retch_sysinfo::GpuLiveSnapshot,
    static_gpus: &[retch_sysinfo::GpuInfo],
) -> bool {
    if overview_gpu_tier(current, static_gpus) != OverviewGpuTier::Busy
        || overview_gpu_tier(challenger, static_gpus) != OverviewGpuTier::Busy
    {
        return false;
    }
    let cur_util = effective_gpu_util_pct(current).unwrap_or(0.0);
    let chal_util = effective_gpu_util_pct(challenger).unwrap_or(0.0);
    chal_util < cur_util + OVERVIEW_GPU_DWELL_BUSY_MARGIN
}

fn should_take_over_immediately(
    current: &retch_sysinfo::GpuLiveSnapshot,
    challenger: &retch_sysinfo::GpuLiveSnapshot,
    static_gpus: &[retch_sysinfo::GpuInfo],
) -> bool {
    let cur_tier = overview_gpu_tier(current, static_gpus);
    let chal_tier = overview_gpu_tier(challenger, static_gpus);
    let cur_has_no_workload = matches!(
        cur_tier,
        OverviewGpuTier::SuspendedIdle
            | OverviewGpuTier::SuspendedIntegrated
            | OverviewGpuTier::ActiveIdle
    );
    let chal_has_active_workload = matches!(
        chal_tier,
        OverviewGpuTier::ActiveWithProcs | OverviewGpuTier::Busy
    );
    if cur_has_no_workload && chal_has_active_workload {
        return true;
    }
    if chal_tier == OverviewGpuTier::Busy {
        let cur_util = effective_gpu_util_pct(current).unwrap_or(0.0);
        let chal_util = effective_gpu_util_pct(challenger).unwrap_or(0.0);
        return chal_util >= OVERVIEW_GPU_TAKEOVER_UTIL
            && chal_util >= cur_util + OVERVIEW_GPU_TAKEOVER_MARGIN;
    }
    false
}

/// Sticky auto-selection and `G`-key pin-cycle state for the `1 Overview` GPU panel.
#[derive(Debug, Default, Clone)]
pub struct OverviewGpuState {
    auto_key: Option<String>,
    pending_challenger: Option<(String, Instant)>,
    pin_cycle_start: Option<String>,
}

impl OverviewGpuState {
    /// Clears sticky auto-selection, pending dwell state, and `G` pin-cycle tracking.
    pub fn reset_all(&mut self) {
        self.auto_key = None;
        self.pending_challenger = None;
        self.pin_cycle_start = None;
    }

    pub(crate) fn resolve<'a>(
        &mut self,
        gpus: &'a [retch_sysinfo::GpuLiveSnapshot],
        static_gpus: &[retch_sysinfo::GpuInfo],
        pin: Option<&str>,
        paused: bool,
        now: Instant,
    ) -> Option<(usize, &'a retch_sysinfo::GpuLiveSnapshot, bool)> {
        if let Some((idx, gpu)) = match_pinned_overview_gpu(gpus, pin) {
            self.pending_challenger = None;
            return Some((idx, gpu, true));
        }
        self.resolve_auto(gpus, static_gpus, paused, now)
            .map(|(idx, gpu)| (idx, gpu, false))
    }

    fn resolve_auto<'a>(
        &mut self,
        gpus: &'a [retch_sysinfo::GpuLiveSnapshot],
        static_gpus: &[retch_sysinfo::GpuInfo],
        paused: bool,
        now: Instant,
    ) -> Option<(usize, &'a retch_sysinfo::GpuLiveSnapshot)> {
        let (best_idx, best_gpu) = select_overview_gpu(gpus, static_gpus)?;
        let best_key = gpu_identity_key(best_idx, best_gpu.card_id.as_deref(), &best_gpu.name);
        let Some((cur_idx, cur_gpu)) = self
            .auto_key
            .as_deref()
            .and_then(|key| find_gpu_by_key(gpus, key))
        else {
            self.auto_key = Some(best_key);
            self.pending_challenger = None;
            return Some((best_idx, best_gpu));
        };
        if paused {
            return Some((cur_idx, cur_gpu));
        }
        let cur_key = gpu_identity_key(cur_idx, cur_gpu.card_id.as_deref(), &cur_gpu.name);
        if best_key == cur_key || within_busy_deadband(cur_gpu, best_gpu, static_gpus) {
            self.pending_challenger = None;
            return Some((cur_idx, cur_gpu));
        }
        if should_take_over_immediately(cur_gpu, best_gpu, static_gpus) {
            self.auto_key = Some(best_key);
            self.pending_challenger = None;
            return Some((best_idx, best_gpu));
        }
        match &self.pending_challenger {
            Some((key, since)) if key == &best_key => {
                if now.saturating_duration_since(*since) >= OVERVIEW_GPU_DWELL {
                    self.auto_key = Some(best_key);
                    self.pending_challenger = None;
                    return Some((best_idx, best_gpu));
                }
            }
            _ => {
                self.pending_challenger = Some((best_key, now));
            }
        }
        Some((cur_idx, cur_gpu))
    }

    fn current_displayed<'a>(
        &self,
        gpus: &'a [retch_sysinfo::GpuLiveSnapshot],
        static_gpus: &[retch_sysinfo::GpuInfo],
        pin: Option<&str>,
    ) -> Option<(usize, &'a retch_sysinfo::GpuLiveSnapshot, bool)> {
        if let Some((idx, gpu)) = match_pinned_overview_gpu(gpus, pin) {
            return Some((idx, gpu, true));
        }
        if let Some((idx, gpu)) = self
            .auto_key
            .as_deref()
            .and_then(|key| find_gpu_by_key(gpus, key))
        {
            return Some((idx, gpu, false));
        }
        select_overview_gpu(gpus, static_gpus).map(|(idx, gpu)| (idx, gpu, false))
    }

    pub(crate) fn cycle_pin(
        &mut self,
        gpus: &[retch_sysinfo::GpuLiveSnapshot],
        static_gpus: &[retch_sysinfo::GpuInfo],
        current_pin: Option<&str>,
    ) -> Option<(usize, String)> {
        if gpus.len() <= 1 {
            return None;
        }
        match self.current_displayed(gpus, static_gpus, current_pin) {
            Some((cur_idx, cur_gpu, true)) => {
                let cur_key = gpu_identity_key(cur_idx, cur_gpu.card_id.as_deref(), &cur_gpu.name);
                let start_valid = self
                    .pin_cycle_start
                    .as_deref()
                    .is_some_and(|key| find_gpu_by_key(gpus, key).is_some());
                if !start_valid {
                    self.pin_cycle_start = Some(cur_key);
                }
                let next_idx = (cur_idx + 1) % gpus.len();
                let next_gpu = &gpus[next_idx];
                let next_key =
                    gpu_identity_key(next_idx, next_gpu.card_id.as_deref(), &next_gpu.name);
                if self.pin_cycle_start.as_deref() == Some(next_key.as_str()) {
                    self.reset_all();
                    None
                } else {
                    self.pending_challenger = None;
                    Some((next_idx, gpu_pin_token(next_idx, gpus)))
                }
            }
            Some((cur_idx, _, false)) => {
                let next_idx = (cur_idx + 1) % gpus.len();
                let next_gpu = &gpus[next_idx];
                let next_key =
                    gpu_identity_key(next_idx, next_gpu.card_id.as_deref(), &next_gpu.name);
                self.pin_cycle_start = Some(next_key);
                self.pending_challenger = None;
                Some((next_idx, gpu_pin_token(next_idx, gpus)))
            }
            None => None,
        }
    }
}

/// Selects the most informative GPU to feature on `1 Overview` on multi-GPU hosts.
///
/// Ranks adapters by workload tier (`Busy` >= 1%, `ActiveWithProcs`,
/// `SuspendedIntegratedWithProcs`, `ActiveIdle`, `SuspendedIntegrated`, `SuspendedIdle`),
/// then utilization or process count, falling back to the lowest index so idle layouts stay stable.
pub(crate) fn select_overview_gpu<'a>(
    gpus: &'a [retch_sysinfo::GpuLiveSnapshot],
    static_gpus: &[retch_sysinfo::GpuInfo],
) -> Option<(usize, &'a retch_sysinfo::GpuLiveSnapshot)> {
    gpus.iter().enumerate().max_by(|(ia, a), (ib, b)| {
        let key = |g: &retch_sysinfo::GpuLiveSnapshot| {
            let tier = overview_gpu_tier(g, static_gpus);
            let primary = match tier {
                OverviewGpuTier::Busy => effective_gpu_util_pct(g).unwrap_or(0.0).round() as u32,
                OverviewGpuTier::ActiveWithProcs
                | OverviewGpuTier::SuspendedIntegratedWithProcs => g.processes.len() as u32,
                _ => 0,
            };
            let secondary = if tier == OverviewGpuTier::Busy {
                g.processes.len() as u32
            } else {
                0
            };
            (tier, primary, secondary)
        };
        key(a).cmp(&key(b)).then_with(|| ib.cmp(ia))
    })
}

fn match_pinned_overview_gpu<'a>(
    gpus: &'a [retch_sysinfo::GpuLiveSnapshot],
    pin: Option<&str>,
) -> Option<(usize, &'a retch_sysinfo::GpuLiveSnapshot)> {
    let raw = pin.map(str::trim).filter(|s| !s.is_empty())?;
    if let Ok(idx) = raw.parse::<usize>()
        && let Some(gpu) = gpus.get(idx)
    {
        return Some((idx, gpu));
    }
    if let Some((idx, gpu)) = gpus.iter().enumerate().find(|(_, g)| {
        g.card_id
            .as_deref()
            .is_some_and(|c| c.trim().eq_ignore_ascii_case(raw))
    }) {
        return Some((idx, gpu));
    }
    let lower = raw.to_ascii_lowercase();
    gpus.iter()
        .enumerate()
        .find(|(_, g)| g.name.to_ascii_lowercase().contains(&lower))
}

/// Selects the pinned GPU on `1 Overview` (by index, `card_id`, or name substring),
/// falling back to [`select_overview_gpu`] when unpinned or unmatched.
#[cfg(test)]
pub(crate) fn resolve_overview_gpu<'a>(
    gpus: &'a [retch_sysinfo::GpuLiveSnapshot],
    static_gpus: &[retch_sysinfo::GpuInfo],
    pin: Option<&str>,
) -> Option<(usize, &'a retch_sysinfo::GpuLiveSnapshot, bool)> {
    if let Some((idx, gpu)) = match_pinned_overview_gpu(gpus, pin) {
        return Some((idx, gpu, true));
    }
    select_overview_gpu(gpus, static_gpus).map(|(idx, gpu)| (idx, gpu, false))
}

fn format_gpu_overview_metrics(
    gpu: &retch_sysinfo::GpuLiveSnapshot,
    has_known_engines: bool,
) -> String {
    let mut parts = Vec::new();
    if let Some(u) = effective_gpu_util_pct(gpu).or_else(|| has_known_engines.then_some(0.0)) {
        parts.push(format_pct(u));
    }
    if let Some(t) = gpu.temp_c {
        parts.push(format_temp(t));
    }
    if let Some(w) = gpu.power_watts {
        parts.push(format_watts(f64::from(w)));
    }
    if gpu.temp_c.is_none()
        && gpu.power_watts.is_none()
        && let Some(clk) = gpu.clock_mhz
    {
        parts.push(format_freq_mhz(u64::from(clk)));
    }
    parts.join("  ")
}

fn compact_engine_name(name: &str) -> String {
    match name {
        "Compute" => "Comp".to_string(),
        "Graphics" => "GFX".to_string(),
        "VideoEnhance" => "VEn".to_string(),
        "VideoDecode" | "Decoder" => "Dec".to_string(),
        "VideoEncode" | "Encoder" => "Enc".to_string(),
        "Render/3D" => "3D".to_string(),
        "Renderer" => "Render".to_string(),
        "Blitter" => "Blit".to_string(),
        other => truncate_ellipsis(other, 6),
    }
}

fn draw_overview_rail_label(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    label: &str,
    label_style: Style,
    axis_style: Style,
) {
    let width = usize::from(DUAL_WAVE_LABEL_CHARS);
    let trimmed: String = label.chars().take(width).collect();
    let pad = width.saturating_sub(trimmed.chars().count()) as u16;
    buf.set_string(x + pad, y, &trimmed, label_style);
    buf[(x + DUAL_WAVE_LABEL_CHARS, y)]
        .set_char('│')
        .set_style(axis_style);
}

/// Renders a compact single-line GPU engine summary beneath the Overview GPU wave.
pub(crate) fn render_overview_gpu_engines(
    buf: &mut Buffer,
    area: Rect,
    engines: &[EngineRow<'_>],
    suspended: bool,
    theme: &Theme,
) {
    if area.width < 12 || area.height == 0 || engines.is_empty() {
        return;
    }
    let dim = Style::default().fg(theme.fg_dim);
    let y = area.y;
    let mut x = if area.width >= 22 {
        draw_overview_rail_label(buf, area.x, y, "Eng", dim, dim);
        let start = area.x + DUAL_WAVE_LABEL_CHARS + 1;
        buf[(start, y)].set_char(' ').set_style(dim);
        start.saturating_add(1)
    } else {
        let lead = " Eng ";
        buf.set_string(area.x, y, lead, dim);
        area.x.saturating_add(lead.chars().count() as u16)
    };

    for (i, eng) in engines.iter().enumerate() {
        let sep = if i > 0 { " · " } else { "" };
        let label = compact_engine_name(eng.name);
        let pct = format!(" {:.0}%", eng.util_pct.clamp(0.0, 100.0));
        let sep_w = sep.chars().count() as u16;
        let lbl_w = label.chars().count() as u16;
        let pct_w = pct.chars().count() as u16;
        let total_w = sep_w + lbl_w + pct_w;
        let avail = area.right().saturating_sub(x);
        if i > 0 && total_w > avail {
            break;
        }
        let lbl_style = if suspended {
            dim
        } else if theme.no_color {
            Style::default()
        } else {
            Style::default().fg(engine_ramp(eng.kind, theme).at(0.0))
        };
        let pct_style = if !suspended && eng.util_pct >= 0.5 {
            Style::default().fg(theme.fg)
        } else {
            dim
        };
        if i == 0 && total_w > avail {
            let combined = format!("{label}{pct}");
            buf.set_string(
                x,
                y,
                truncate_ellipsis(&combined, usize::from(avail)),
                lbl_style,
            );
            break;
        }
        if !sep.is_empty() {
            buf.set_string(x, y, sep, dim);
            x = x.saturating_add(sep_w);
        }
        buf.set_string(x, y, &label, lbl_style);
        x = x.saturating_add(lbl_w);
        buf.set_string(x, y, &pct, pct_style);
        x = x.saturating_add(pct_w);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_io_band(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    scroll_frac: f64,
    mirrored: bool,
    eco_mode: bool,
    overview_ui: &mut OverviewUiState,
    pinned_net: Option<&str>,
    pinned_disk: Option<&str>,
    now: Instant,
    theme: &Theme,
) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(area);

    let horizon = Some(crate::format::graph_horizon_secs(
        state.history.capacity(),
        state.sample_interval,
    ));
    let net_series = if eco_mode {
        state.history.net_series_snapped(pinned_net)
    } else {
        state.history.net_series(pinned_net, now)
    };
    let tx_full = format!("↑ {}", format_bit_rate(net_series.upper_now));
    let rx_full = format!("↓ {}", format_bit_rate(net_series.lower_now));
    let net_title = match net_series.pinned_name {
        Some(ref name) => format!("Net [{}]", truncate_ellipsis(name, 10)),
        None => "Net".to_string(),
    };
    let net_header_area = Rect::new(cols[0].x, cols[0].y, cols[0].width, 1);
    overview_ui.net_header_area = net_header_area;
    let wifi_iface = state
        .snapshot
        .net_io
        .as_deref()
        .and_then(|nets| select_header_wifi(nets, net_series.pinned_name.as_deref()));
    let header_w = usize::from(net_header_area.width);
    let full_left_w = 2
        + net_title.chars().count()
        + 2
        + tx_full.chars().count()
        + 2
        + rx_full.chars().count()
        + 3;
    let (tx_str, rx_str, sep, net_right_owned) = if let Some(iface) = wifi_iface {
        let full_right =
            build_wifi_header_spans(iface, header_w.saturating_sub(full_left_w), theme);
        if !full_right.is_empty() {
            (tx_full, rx_full, "  ", full_right)
        } else {
            let tx_compact = format!("↑ {}", format_bit_rate_compact(net_series.upper_now));
            let rx_compact = format!("↓ {}", format_bit_rate_compact(net_series.lower_now));
            let compact_left_w = 2
                + net_title.chars().count()
                + 2
                + tx_compact.chars().count()
                + 1
                + rx_compact.chars().count()
                + 3;
            let compact_right =
                build_wifi_header_spans(iface, header_w.saturating_sub(compact_left_w), theme);
            if !compact_right.is_empty() {
                (tx_compact, rx_compact, " ", compact_right)
            } else {
                (tx_full, rx_full, "  ", Vec::new())
            }
        }
    } else {
        (tx_full, rx_full, "  ", Vec::new())
    };
    let net_right: Vec<(&str, ratatui::style::Color)> = net_right_owned
        .iter()
        .map(|(s, c)| (s.as_str(), *c))
        .collect();
    draw_section_header_full(
        buf,
        net_header_area,
        &net_title,
        &[
            (&tx_str, theme.net_tx),
            (sep, theme.fg_muted),
            (&rx_str, theme.net_rx),
        ],
        &net_right,
        theme.net_tx,
        theme,
    );
    if cols[0].height >= 2 {
        DualWavePanel {
            upper: &net_series.upper,
            lower: &net_series.lower,
            window: state.history.capacity(),
            upper_max: net_series.upper_max,
            lower_max: net_series.lower_max,
            upper_tag: "TX",
            lower_tag: "RX",
            upper_ramp: theme.net_tx_ramp,
            lower_ramp: theme.net_rx_ramp,
            scroll_frac,
            mirrored,
            rate_unit: RateUnit::BitsPerSec,
            horizon_secs: horizon,
            axis_style: Style::default().fg(theme.fg_dim),
            divider_style: Style::default().fg(theme.rule),
            no_color: theme.no_color,
        }
        .render(
            Rect::new(cols[0].x, cols[0].y + 1, cols[0].width, cols[0].height - 1),
            buf,
        );
    }

    let d_area = Rect::new(
        cols[1].x + 1,
        cols[1].y,
        cols[1].width.saturating_sub(1),
        cols[1].height,
    );
    let disk_series = if eco_mode {
        state.history.disk_series_snapped(pinned_disk)
    } else {
        state.history.disk_series(pinned_disk, now)
    };
    let disk_title = match disk_series.pinned_name {
        Some(ref name) => format!("Disk [{}]", truncate_ellipsis(name, 10)),
        None => "Disk".to_string(),
    };
    let disk_right_owned = state
        .snapshot
        .pressure
        .as_ref()
        .and_then(|p| p.io.as_ref())
        .map(|p| build_psi_header_spans(&p.some, false, theme))
        .unwrap_or_default();
    let psi_w: usize = disk_right_owned
        .iter()
        .map(|(s, _)| s.chars().count())
        .sum();
    let r_full = format!("R {}", format_rate(disk_series.upper_now));
    let w_full = format!("W {}", format_rate(disk_series.lower_now));
    let (r_str, w_str, sep) = if psi_w > 0
        && 2 + disk_title.chars().count()
            + 2
            + r_full.chars().count()
            + 2
            + w_full.chars().count()
            + 2
            + psi_w
            > usize::from(d_area.width)
    {
        (
            format!("R {}", format_rate_compact(disk_series.upper_now)),
            format!("W {}", format_rate_compact(disk_series.lower_now)),
            " ",
        )
    } else {
        (r_full, w_full, "  ")
    };
    let disk_spans = vec![
        (r_str.as_str(), theme.disk_r),
        (sep, theme.fg_muted),
        (w_str.as_str(), theme.disk_w),
    ];
    let disk_right: Vec<(&str, ratatui::style::Color)> = disk_right_owned
        .iter()
        .map(|(s, c)| (s.as_str(), *c))
        .collect();
    let disk_header_area = Rect::new(d_area.x, d_area.y, d_area.width, 1);
    overview_ui.disk_header_area = disk_header_area;
    draw_section_header_full(
        buf,
        disk_header_area,
        &disk_title,
        &disk_spans,
        &disk_right,
        theme.disk_r,
        theme,
    );
    if d_area.height >= 2 {
        DualWavePanel {
            upper: &disk_series.upper,
            lower: &disk_series.lower,
            window: state.history.capacity(),
            upper_max: disk_series.upper_max,
            lower_max: disk_series.lower_max,
            upper_tag: "READ",
            lower_tag: "WRITE",
            upper_ramp: theme.disk_r_ramp,
            lower_ramp: theme.disk_w_ramp,
            scroll_frac,
            mirrored,
            rate_unit: RateUnit::BytesPerSec,
            horizon_secs: horizon,
            axis_style: Style::default().fg(theme.fg_dim),
            divider_style: Style::default().fg(theme.rule),
            no_color: theme.no_color,
        }
        .render(
            Rect::new(d_area.x, d_area.y + 1, d_area.width, d_area.height - 1),
            buf,
        );
    }
}

fn render_top_procs_band(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    irix_mode: bool,
    overview_ui: &mut OverviewUiState,
    theme: &Theme,
) {
    let procs = state.snapshot.processes.as_deref().unwrap_or(&[]);
    let metric = format!(
        "{} active  up {}",
        procs.len(),
        format_duration(state.snapshot.uptime_secs)
    );
    let (header_area, rows_area, pids) = render_top_procs_table(
        buf,
        area,
        procs,
        state.logical_cores(),
        irix_mode,
        &metric,
        theme,
    );
    overview_ui.top_procs_header_area = header_area;
    overview_ui.top_procs_area = rows_area;
    overview_ui.top_procs_pids = pids;
}

/// Renders the shared compact `Top Processes` table used by `1 Overview` and `2 CPU`.
/// Returns `(header_area, rows_area, displayed_pids)`.
pub(crate) fn render_top_procs_table(
    buf: &mut Buffer,
    area: Rect,
    procs: &[retch_sysinfo::ProcessSnapshot],
    logical_cores: usize,
    irix_mode: bool,
    metric: &str,
    theme: &Theme,
) -> (Rect, Rect, Vec<u32>) {
    let header_area = Rect::new(area.x, area.y, area.width, 1);
    draw_section_header(
        buf,
        header_area,
        "Top Processes",
        metric,
        theme.accent,
        theme,
    );
    if area.height < 2 {
        return (header_area, Rect::default(), Vec::new());
    }
    let hdr = format!(
        " {:>7} {:<10} {:>6} {:>6} {:>6}  {}",
        "PID", "USER", "CPU%", "MEM%", "RSS", "COMMAND"
    );
    buf.set_string(
        area.x,
        area.y + 1,
        truncate_ellipsis(&hdr, area.width as usize),
        Style::default()
            .fg(theme.fg_dim)
            .add_modifier(Modifier::BOLD),
    );
    if area.height < 3 {
        return (header_area, Rect::default(), Vec::new());
    }
    let rows_area = Rect::new(area.x, area.y + 2, area.width, area.height - 2);
    let mut displayed_pids = Vec::with_capacity(rows_area.height as usize);
    for (i, p) in procs.iter().take(rows_area.height as usize).enumerate() {
        let y = rows_area.y + i as u16;
        displayed_pids.push(p.pid);
        let cmd = if p.cmdline.is_empty() {
            &p.name
        } else {
            &p.cmdline
        };
        let cpu_display = scale_proc_cpu_pct(p.cpu_pct, logical_cores, irix_mode);
        let line = format!(
            " {:>7} {:<10} {:>6} {:>6} {:>6}  {}",
            p.pid,
            truncate_ellipsis(&p.user, 10),
            format_pct_col(cpu_display),
            format_pct_col(p.mem_pct),
            format_bytes_compact(p.mem_rss_bytes),
            cmd
        );
        let style = if proc_cpu_total_pct(p.cpu_pct, logical_cores) >= 50.0 && !theme.no_color {
            Style::default().fg(theme.warn)
        } else {
            Style::default().fg(theme.fg)
        };
        buf.set_string(
            area.x,
            y,
            truncate_ellipsis(&line, area.width as usize),
            style,
        );
    }
    (header_area, rows_area, displayed_pids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use retch_sysinfo::{GpuInfo, GpuLiveSnapshot, GpuProcessSnapshot};

    fn mk_static(name: &str, gpu_type: &str) -> GpuInfo {
        let mut info = GpuInfo::default();
        info.name = name.to_string();
        info.gpu_type = Some(gpu_type.to_string());
        info
    }

    fn mk_gpu_card(
        card_id: Option<&str>,
        name: &str,
        suspended: bool,
        util_pct: Option<u32>,
        proc_count: usize,
    ) -> GpuLiveSnapshot {
        let mut g = mk_gpu(name, suspended, util_pct, proc_count);
        g.card_id = card_id.map(str::to_string);
        g
    }

    fn mk_gpu(
        name: &str,
        suspended: bool,
        util_pct: Option<u32>,
        proc_count: usize,
    ) -> GpuLiveSnapshot {
        let mut g = GpuLiveSnapshot::default();
        g.name = name.to_string();
        g.suspended = suspended;
        g.util_pct = util_pct;
        g.processes = (0..proc_count)
            .map(|i| {
                let mut p = GpuProcessSnapshot::default();
                p.pid = 100 + i as u32;
                p
            })
            .collect();
        g
    }

    #[test]
    fn select_overview_gpu_ranks_active_busy_and_process_adapters() {
        // 1. Empty -> None; single GPU -> Some((0, ...)).
        assert!(select_overview_gpu(&[], &[]).is_none());
        let single = [mk_gpu("Solo", false, Some(0), 0)];
        assert_eq!(select_overview_gpu(&single, &[]).map(|(i, _)| i), Some(0));

        // 2. Suspended card0 + active card1 -> picks 1.
        let case2 = [
            mk_gpu("Card0", true, None, 0),
            mk_gpu("Card1", false, Some(0), 0),
        ];
        assert_eq!(select_overview_gpu(&case2, &[]).map(|(i, _)| i), Some(1));

        // 3. Active idle card0 (0 procs) + active idle card1 (with processes) -> picks 1.
        let case3 = [
            mk_gpu("Card0", false, Some(0), 0),
            mk_gpu("Card1", false, Some(0), 2),
        ];
        assert_eq!(select_overview_gpu(&case3, &[]).map(|(i, _)| i), Some(1));

        // 4. Active heavy card0 (82%, 1 proc) + light card1 (2%, 5 procs) -> picks 0.
        let case4 = [
            mk_gpu("Card0", false, Some(82), 1),
            mk_gpu("Card1", false, Some(2), 5),
        ];
        assert_eq!(select_overview_gpu(&case4, &[]).map(|(i, _)| i), Some(0));

        // 5. Active busy card0 (50%, 0 procs) + light card1 (1%, 1 proc) -> picks 0.
        let case5 = [
            mk_gpu("Card0", false, Some(50), 0),
            mk_gpu("Card1", false, Some(1), 1),
        ];
        assert_eq!(select_overview_gpu(&case5, &[]).map(|(i, _)| i), Some(0));

        // 6. Both active, idle < 1%, 0 procs -> picks 0.
        let case6 = [
            mk_gpu("Card0", false, Some(0), 0),
            mk_gpu("Card1", false, Some(0), 0),
        ];
        assert_eq!(select_overview_gpu(&case6, &[]).map(|(i, _)| i), Some(0));

        // 7. Both suspended (untyped) -> picks 0.
        let case7 = [
            mk_gpu("Card0", true, None, 0),
            mk_gpu("Card1", true, None, 0),
        ];
        assert_eq!(select_overview_gpu(&case7, &[]).map(|(i, _)| i), Some(0));
    }

    #[test]
    fn select_overview_gpu_favors_suspended_igpu_with_clients_over_idle_dgpu() {
        let static_gpus = [
            mk_static("Discrete GPU", "Discrete"),
            mk_static("Integrated GPU", "Integrated"),
        ];

        // Runtime-suspended iGPU with preserved clients beats awake idle dGPU at card0.
        let awake_idle_dgpu = [
            mk_gpu_card(Some("card0"), "Discrete GPU", false, Some(0), 0),
            mk_gpu_card(Some("card1"), "Integrated GPU", true, None, 4),
        ];
        assert_eq!(
            select_overview_gpu(&awake_idle_dgpu, &static_gpus).map(|(i, _)| i),
            Some(1)
        );

        // Runtime-suspended iGPU with preserved clients beats D3cold dGPU at card0.
        let d3cold_dgpu = [
            mk_gpu_card(Some("card0"), "Discrete GPU", true, None, 0),
            mk_gpu_card(Some("card1"), "Integrated GPU", true, None, 2),
        ];
        assert_eq!(
            select_overview_gpu(&d3cold_dgpu, &static_gpus).map(|(i, _)| i),
            Some(1)
        );

        // Suspended discrete GPU never gets preserved-client credit.
        let suspended_dgpu_procs = [
            mk_gpu_card(Some("card0"), "Discrete GPU", true, None, 5),
            mk_gpu_card(Some("card1"), "Integrated GPU", false, Some(0), 0),
        ];
        assert_eq!(
            select_overview_gpu(&suspended_dgpu_procs, &static_gpus).map(|(i, _)| i),
            Some(1)
        );

        // Dual-suspended hybrid with no clients prefers integrated over D3cold discrete.
        let dual_suspended = [
            mk_gpu_card(Some("card0"), "Discrete GPU", true, None, 0),
            mk_gpu_card(Some("card1"), "Integrated GPU", true, None, 0),
        ];
        assert_eq!(
            select_overview_gpu(&dual_suspended, &static_gpus).map(|(i, _)| i),
            Some(1)
        );

        // Discrete GPU waking with active utilization or processes beats suspended iGPU.
        let busy_dgpu = [
            mk_gpu_card(Some("card0"), "Discrete GPU", false, Some(2), 0),
            mk_gpu_card(Some("card1"), "Integrated GPU", true, None, 4),
        ];
        assert_eq!(
            select_overview_gpu(&busy_dgpu, &static_gpus).map(|(i, _)| i),
            Some(0)
        );
        let proc_dgpu = [
            mk_gpu_card(Some("card0"), "Discrete GPU", false, Some(0), 1),
            mk_gpu_card(Some("card1"), "Integrated GPU", true, None, 4),
        ];
        assert_eq!(
            select_overview_gpu(&proc_dgpu, &static_gpus).map(|(i, _)| i),
            Some(0)
        );
    }

    #[test]
    fn resolve_overview_gpu_pins_by_index_card_id_or_name_and_falls_back() {
        let mut g0 = mk_gpu("Integrated GPU", false, Some(25), 2);
        g0.card_id = Some("card0".to_string());
        let mut g1 = mk_gpu("Discrete GPU", true, None, 0);
        g1.card_id = Some(" card1 ".to_string());
        let gpus = [g0, g1];

        assert_eq!(
            resolve_overview_gpu(&gpus, &[], None).map(|(i, _, p)| (i, p)),
            Some((0, false))
        );
        assert_eq!(
            resolve_overview_gpu(&gpus, &[], Some("1")).map(|(i, _, p)| (i, p)),
            Some((1, true))
        );
        assert_eq!(
            resolve_overview_gpu(&gpus, &[], Some("CARD1")).map(|(i, _, p)| (i, p)),
            Some((1, true))
        );
        assert_eq!(
            resolve_overview_gpu(&gpus, &[], Some("discrete")).map(|(i, _, p)| (i, p)),
            Some((1, true))
        );
        assert_eq!(
            resolve_overview_gpu(&gpus, &[], Some("nonexistent")).map(|(i, _, p)| (i, p)),
            Some((0, false))
        );
        assert!(resolve_overview_gpu(&[], &[], Some("0")).is_none());
    }

    #[test]
    fn overview_gpu_state_applies_dwell_hysteresis_and_immediate_takeover() {
        let t0 = Instant::now();
        let static_gpus = [
            mk_static("Discrete GPU", "Discrete"),
            mk_static("Integrated GPU", "Integrated"),
        ];
        let mut state = OverviewGpuState::default();

        // Start on integrated GPU at 22%.
        let initial = [
            mk_gpu_card(Some("card0"), "Discrete GPU", false, Some(0), 0),
            mk_gpu_card(Some("card1"), "Integrated GPU", false, Some(22), 2),
        ];
        assert_eq!(
            state
                .resolve(&initial, &static_gpus, None, false, t0)
                .map(|(i, _, p)| (i, p)),
            Some((1, false))
        );

        // Busy-vs-busy lead inside the +10% deadband never switches even past dwell.
        let within_deadband = [
            mk_gpu_card(Some("card0"), "Discrete GPU", false, Some(30), 1),
            mk_gpu_card(Some("card1"), "Integrated GPU", false, Some(22), 2),
        ];
        assert_eq!(
            state
                .resolve(&within_deadband, &static_gpus, None, false, t0)
                .map(|(i, _, _)| i),
            Some(1)
        );
        assert_eq!(
            state
                .resolve(
                    &within_deadband,
                    &static_gpus,
                    None,
                    false,
                    t0 + OVERVIEW_GPU_DWELL + Duration::from_secs(2)
                )
                .map(|(i, _, _)| i),
            Some(1)
        );

        // Moderate busy-vs-busy lead (+12%: >= 10% deadband, < 15% takeover) waits for dwell.
        let moderate_lead = [
            mk_gpu_card(Some("card0"), "Discrete GPU", false, Some(34), 1),
            mk_gpu_card(Some("card1"), "Integrated GPU", false, Some(22), 2),
        ];
        assert_eq!(
            state
                .resolve(&moderate_lead, &static_gpus, None, false, t0)
                .map(|(i, _, _)| i),
            Some(1)
        );
        assert_eq!(
            state
                .resolve(
                    &moderate_lead,
                    &static_gpus,
                    None,
                    false,
                    t0 + OVERVIEW_GPU_DWELL - Duration::from_millis(100)
                )
                .map(|(i, _, _)| i),
            Some(1)
        );

        // Returning within the busy deadband resets the dwell timer.
        assert_eq!(
            state
                .resolve(
                    &within_deadband,
                    &static_gpus,
                    None,
                    false,
                    t0 + OVERVIEW_GPU_DWELL - Duration::from_millis(50)
                )
                .map(|(i, _, _)| i),
            Some(1)
        );
        let t_retry = t0 + OVERVIEW_GPU_DWELL;
        assert_eq!(
            state
                .resolve(&moderate_lead, &static_gpus, None, false, t_retry)
                .map(|(i, _, _)| i),
            Some(1)
        );
        // Paused state freezes selection even past dwell.
        assert_eq!(
            state
                .resolve(
                    &moderate_lead,
                    &static_gpus,
                    None,
                    true,
                    t_retry + OVERVIEW_GPU_DWELL + Duration::from_secs(2)
                )
                .map(|(i, _, _)| i),
            Some(1)
        );
        // Once unpaused and dwell has elapsed, switch occurs.
        assert_eq!(
            state
                .resolve(
                    &moderate_lead,
                    &static_gpus,
                    None,
                    false,
                    t_retry + OVERVIEW_GPU_DWELL
                )
                .map(|(i, _, _)| i),
            Some(0)
        );

        // Immediate takeover requires >= 15% util and >= current + 15%.
        let busy_jump = [
            mk_gpu_card(Some("card0"), "Discrete GPU", false, Some(10), 1),
            mk_gpu_card(Some("card1"), "Integrated GPU", false, Some(26), 2),
        ];
        assert_eq!(
            state
                .resolve(
                    &busy_jump,
                    &static_gpus,
                    None,
                    false,
                    t_retry + OVERVIEW_GPU_DWELL
                )
                .map(|(i, _, _)| i),
            Some(1)
        );

        // Against ActiveWithProcs (0%), a 12% challenger waits for dwell; 18% takes over immediately.
        let mut proc_state = OverviewGpuState::default();
        let active_procs = [
            mk_gpu_card(Some("card0"), "Discrete GPU", false, Some(0), 0),
            mk_gpu_card(Some("card1"), "Integrated GPU", false, Some(0), 2),
        ];
        assert_eq!(
            proc_state
                .resolve(&active_procs, &static_gpus, None, false, t0)
                .map(|(i, _, _)| i),
            Some(1)
        );
        let below_takeover = [
            mk_gpu_card(Some("card0"), "Discrete GPU", false, Some(12), 1),
            mk_gpu_card(Some("card1"), "Integrated GPU", false, Some(0), 2),
        ];
        assert_eq!(
            proc_state
                .resolve(&below_takeover, &static_gpus, None, false, t0)
                .map(|(i, _, _)| i),
            Some(1)
        );
        let above_takeover = [
            mk_gpu_card(Some("card0"), "Discrete GPU", false, Some(18), 1),
            mk_gpu_card(Some("card1"), "Integrated GPU", false, Some(0), 2),
        ];
        assert_eq!(
            proc_state
                .resolve(&above_takeover, &static_gpus, None, false, t0)
                .map(|(i, _, _)| i),
            Some(0)
        );

        // Immediate takeover from no-workload adapter when challenger wakes with active work.
        let mut idle_state = OverviewGpuState::default();
        let all_idle = [
            mk_gpu_card(Some("card0"), "Discrete GPU", true, None, 0),
            mk_gpu_card(Some("card1"), "Integrated GPU", false, Some(0), 0),
        ];
        assert_eq!(
            idle_state
                .resolve(&all_idle, &static_gpus, None, false, t0)
                .map(|(i, _, _)| i),
            Some(1)
        );
        let dgpu_wakes = [
            mk_gpu_card(Some("card0"), "Discrete GPU", false, Some(0), 1),
            mk_gpu_card(Some("card1"), "Integrated GPU", false, Some(0), 0),
        ];
        assert_eq!(
            idle_state
                .resolve(&dgpu_wakes, &static_gpus, None, false, t0)
                .map(|(i, _, _)| i),
            Some(0)
        );

        // Non-urgent idle challenger waits for dwell when current is suspended integrated.
        let mut susp_state = OverviewGpuState::default();
        let dual_susp = [
            mk_gpu_card(Some("card0"), "Discrete GPU", true, None, 0),
            mk_gpu_card(Some("card1"), "Integrated GPU", true, None, 0),
        ];
        assert_eq!(
            susp_state
                .resolve(&dual_susp, &static_gpus, None, false, t0)
                .map(|(i, _, _)| i),
            Some(1)
        );
        let dgpu_awake_idle = [
            mk_gpu_card(Some("card0"), "Discrete GPU", false, Some(0), 0),
            mk_gpu_card(Some("card1"), "Integrated GPU", true, None, 0),
        ];
        assert_eq!(
            susp_state
                .resolve(&dgpu_awake_idle, &static_gpus, None, false, t0)
                .map(|(i, _, _)| i),
            Some(1)
        );
        assert_eq!(
            susp_state
                .resolve(
                    &dgpu_awake_idle,
                    &static_gpus,
                    None,
                    false,
                    t0 + OVERVIEW_GPU_DWELL
                )
                .map(|(i, _, _)| i),
            Some(0)
        );

        // Disappearing current GPU switches immediately.
        let remaining_only = [mk_gpu_card(Some("card1"), "Integrated GPU", true, None, 0)];
        assert_eq!(
            susp_state
                .resolve(&remaining_only, &static_gpus, None, false, t0)
                .map(|(i, _, _)| i),
            Some(0)
        );

        // Manual pin overrides auto and clears pending challenger; reset_all restores fresh pick.
        assert_eq!(
            state
                .resolve(&initial, &static_gpus, Some("card0"), false, t0)
                .map(|(i, _, p)| (i, p)),
            Some((0, true))
        );
        state.reset_all();
        assert_eq!(
            state
                .resolve(&initial, &static_gpus, None, false, t0)
                .map(|(i, _, p)| (i, p)),
            Some((1, false))
        );
    }

    #[test]
    fn overview_gpu_cycle_pin_uses_card_id_starts_at_next_and_handles_edge_cases() {
        let static_gpus = [
            mk_static("Discrete GPU", "Discrete"),
            mk_static("Integrated GPU", "Integrated"),
            mk_static("External GPU", "Discrete"),
        ];
        let gpus2 = [
            mk_gpu_card(Some("card0"), "Discrete GPU", false, Some(0), 0),
            mk_gpu_card(Some("card1"), "Integrated GPU", false, Some(10), 2),
        ];

        // 2-GPU cycle starting from Auto on [1]: card0 -> card1 -> Auto.
        let mut st = OverviewGpuState::default();
        assert_eq!(
            st.cycle_pin(&gpus2, &static_gpus, None),
            Some((0, "card0".to_string()))
        );
        assert_eq!(
            st.cycle_pin(&gpus2, &static_gpus, Some("card0")),
            Some((1, "card1".to_string()))
        );
        assert_eq!(st.cycle_pin(&gpus2, &static_gpus, Some("card1")), None);

        // 2-GPU cycle starting from Auto on [0]: card1 -> card0 -> Auto.
        let gpus2_zero = [
            mk_gpu_card(Some("card0"), "Discrete GPU", false, Some(20), 1),
            mk_gpu_card(Some("card1"), "Integrated GPU", false, Some(0), 0),
        ];
        let mut st0 = OverviewGpuState::default();
        assert_eq!(
            st0.cycle_pin(&gpus2_zero, &static_gpus, None),
            Some((1, "card1".to_string()))
        );
        assert_eq!(
            st0.cycle_pin(&gpus2_zero, &static_gpus, Some("card1")),
            Some((0, "card0".to_string()))
        );
        assert_eq!(
            st0.cycle_pin(&gpus2_zero, &static_gpus, Some("card0")),
            None
        );

        // 3-GPU cycle starting from Auto on [1]: card2 -> card0 -> card1 -> Auto.
        let gpus3 = [
            mk_gpu_card(Some("card0"), "Discrete GPU", false, Some(0), 0),
            mk_gpu_card(Some("card1"), "Integrated GPU", false, Some(10), 2),
            mk_gpu_card(Some("card2"), "External GPU", false, Some(0), 0),
        ];
        let mut st3 = OverviewGpuState::default();
        assert_eq!(
            st3.cycle_pin(&gpus3, &static_gpus, None),
            Some((2, "card2".to_string()))
        );
        assert_eq!(
            st3.cycle_pin(&gpus3, &static_gpus, Some("card2")),
            Some((0, "card0".to_string()))
        );
        assert_eq!(
            st3.cycle_pin(&gpus3, &static_gpus, Some("card0")),
            Some((1, "card1".to_string()))
        );
        assert_eq!(st3.cycle_pin(&gpus3, &static_gpus, Some("card1")), None);

        // Config-pinned start (pin_cycle_start = None) visits other GPU then Auto.
        let mut st_cfg = OverviewGpuState::default();
        assert_eq!(
            st_cfg.cycle_pin(&gpus2, &static_gpus, Some("card1")),
            Some((0, "card0".to_string()))
        );
        assert_eq!(st_cfg.cycle_pin(&gpus2, &static_gpus, Some("card0")), None);

        // Numeric, empty, None, and duplicate card_ids fall back to index strings.
        let fallback_gpus = [
            mk_gpu_card(None, "GPU A", false, Some(0), 0),
            mk_gpu_card(Some(" "), "GPU B", false, Some(0), 0),
            mk_gpu_card(Some("2"), "GPU C", false, Some(0), 0),
            mk_gpu_card(Some("dup"), "GPU D", false, Some(0), 0),
            mk_gpu_card(Some("DUP"), "GPU E", false, Some(0), 0),
        ];
        for i in 0..fallback_gpus.len() {
            assert_eq!(gpu_pin_token(i, &fallback_gpus), i.to_string());
        }

        // Hot-unplug of cycle origin mid-cycle terminates cleanly.
        let mut st_unplug = OverviewGpuState::default();
        assert_eq!(
            st_unplug.cycle_pin(&gpus3, &static_gpus, None),
            Some((2, "card2".to_string()))
        );
        assert_eq!(
            st_unplug.cycle_pin(&gpus3, &static_gpus, Some("card2")),
            Some((0, "card0".to_string()))
        );
        assert_eq!(
            st_unplug.cycle_pin(&gpus2, &static_gpus, Some("card0")),
            Some((1, "card1".to_string()))
        );
        assert_eq!(
            st_unplug.cycle_pin(&gpus2, &static_gpus, Some("card1")),
            None
        );

        // Single GPU returns None.
        let mut st_single = OverviewGpuState::default();
        assert_eq!(st_single.cycle_pin(&gpus2[..1], &static_gpus, None), None);
    }
}

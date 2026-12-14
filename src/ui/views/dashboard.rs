// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Unified `btop`-class Overview dashboard (`1`).

use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Widget;

use crate::collector::TelemetryState;
use crate::format::{
    format_bytes, format_bytes_compact, format_duration, format_freq_mhz, format_pct, format_rate,
    format_temp, format_watts, truncate_ellipsis,
};
use crate::ui::theme::Theme;
use crate::ui::widgets::braille_wave::{BrailleWavePanel, DualWavePanel};
use crate::ui::widgets::chrome::draw_section_header;
use crate::ui::widgets::core_grid::render_core_grid;
use crate::ui::widgets::glow_bar::{BarAnimations, GlowBar};
use crate::ui::widgets::mem_bar::SegmentedMemBar;

/// Renders the `1 Overview` unified dashboard.
#[allow(clippy::too_many_arguments)]
pub fn render(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    scroll_frac: f64,
    mirrored: bool,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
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
    render_mem_gpu_band(buf, rows[1], state, scroll_frac, anims, now, theme);
    render_io_band(buf, rows[2], state, scroll_frac, mirrored, theme);
    render_top_procs_band(buf, rows[3], state, theme);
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
        draw_section_header(buf, header_area, "CPU", "waiting…", theme.cpu, theme);
        return;
    };

    let freq = cpu
        .avg_freq_mhz
        .map(format_freq_mhz)
        .unwrap_or_else(|| "--".to_string());
    let load_str = match state.snapshot.load_avg {
        Some([a, b, c]) => format!("{a:.2} {b:.2} {c:.2}"),
        None => "--".to_string(),
    };
    let metric = format!(
        "{}  {}  usr {:.0}% sys {:.0}% io {:.0}%  load {load_str}",
        format_pct(cpu.total.total_pct),
        freq,
        cpu.total.user_pct,
        cpu.total.system_pct,
        cpu.total.iowait_pct
    );
    draw_section_header(buf, header_area, "CPU", &metric, theme.cpu, theme);

    let cols = if body.width >= 68 {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
            .split(body)
    } else {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(100), Constraint::Length(0)])
            .split(body)
    };

    let cpu_hist = state.history.cpu_total.to_vec();
    let horizon = Some(
        (state.history.capacity() as f64 * state.sample_interval.as_secs_f64()).round() as u64,
    );
    BrailleWavePanel {
        samples: &cpu_hist,
        max_val: 100.0,
        scroll_frac,
        ramp: theme.cpu_ramp,
        label_max: "100%".to_string(),
        label_mid: "50%".to_string(),
        label_min: "0%".to_string(),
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

fn render_mem_gpu_band(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    scroll_frac: f64,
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
        let metric = format!(
            "{} / {} ({})",
            format_bytes(mem.used_bytes),
            format_bytes(mem.total_bytes),
            format_pct(pct)
        );
        draw_section_header(
            buf,
            Rect::new(m_area.x, m_area.y, m_area.width, 1),
            "Memory",
            &metric,
            theme.mem_active,
            theme,
        );
        if m_area.height >= 2 {
            SegmentedMemBar { mem, theme }.render(
                Rect::new(
                    m_area.x + 1,
                    m_area.y + 1,
                    m_area.width.saturating_sub(2),
                    1,
                ),
                buf,
            );
        }
        if m_area.height >= 3 {
            let legend = format!(
                " ■ act {}  ■ buf {}  ▓ cache {}  ▒ slab {}",
                format_bytes_compact(mem.used_bytes),
                format_bytes_compact(mem.buffers_bytes),
                format_bytes_compact(mem.cached_bytes),
                format_bytes_compact(mem.slab_reclaimable_bytes)
            );
            buf.set_string(
                m_area.x,
                m_area.y + 2,
                truncate_ellipsis(&legend, m_area.width as usize),
                Style::default().fg(theme.fg_muted),
            );
        }
        if m_area.height >= 4 {
            let swap_pct = if mem.swap_total_bytes > 0 {
                (mem.swap_used_bytes as f64 / mem.swap_total_bytes as f64 * 100.0) as f32
            } else {
                0.0
            };
            let anim_sw = anims.sample("mem.swap", swap_pct, now);
            let sw_lbl = " Swap ";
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
            buf.set_string(
                m_area.x,
                m_area.y + 3,
                sw_lbl,
                Style::default().fg(theme.fg_muted),
            );
            let bar_x = m_area.x + sw_lbl.len() as u16;
            let bar_w = m_area
                .right()
                .saturating_sub(bar_x + sw_tail.chars().count() as u16 + 1);
            if bar_w >= 4 {
                GlowBar {
                    pct: anim_sw,
                    ramp: theme.net_rx_ramp,
                    track_style: Style::default().fg(theme.rule),
                    no_color: theme.no_color,
                }
                .render(Rect::new(bar_x, m_area.y + 3, bar_w, 1), buf);
                buf.set_string(
                    bar_x + bar_w,
                    m_area.y + 3,
                    &sw_tail,
                    Style::default().fg(theme.mem_zram),
                );
            } else {
                buf.set_string(
                    bar_x,
                    m_area.y + 3,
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
    if let Some(gpu) = gpus.first() {
        let state_tag = if gpu.suspended {
            "[D3cold]".to_string()
        } else {
            format!(
                "{}  {}  {}",
                gpu.util_pct
                    .map(|v| format_pct(v as f32))
                    .unwrap_or_else(|| "--".to_string()),
                gpu.temp_c
                    .map(format_temp)
                    .unwrap_or_else(|| "--".to_string()),
                gpu.power_watts
                    .map(|w| format_watts(f64::from(w)))
                    .unwrap_or_else(|| "--".to_string())
            )
        };
        draw_section_header(
            buf,
            Rect::new(g_area.x, g_area.y, g_area.width, 1),
            &format!("GPU {}", truncate_ellipsis(&gpu.name, 18)),
            &state_tag,
            if gpu.suspended {
                theme.fg_dim
            } else {
                theme.gpu
            },
            theme,
        );
        let key = format!("0:{}", gpu.name);
        let util_hist = state
            .history
            .gpu_util
            .get(&key)
            .map(|s| s.to_vec())
            .unwrap_or_default();
        let wave_h = g_area.height.saturating_sub(2);
        if wave_h >= 1 {
            BrailleWavePanel {
                samples: &util_hist,
                max_val: 100.0,
                scroll_frac,
                ramp: theme.gpu_ramp,
                label_max: "100%".to_string(),
                label_mid: "".to_string(),
                label_min: "0%".to_string(),
                horizon_secs: None,
                axis_style: Style::default().fg(theme.fg_dim),
                no_color: theme.no_color,
            }
            .render(Rect::new(g_area.x, g_area.y + 1, g_area.width, wave_h), buf);
        }
        let vram_y = g_area.bottom().saturating_sub(1);
        let vram_pct = gpu.mem_util_pct.map(|v| v as f32).unwrap_or(0.0);
        let vram_anim = anims.sample("ov.gpu0.vram", vram_pct, now);
        let vram_lbl = " VRAM ";
        let vram_tail = match (gpu.vram_used_bytes, gpu.vram_total_bytes) {
            (Some(u), Some(t)) => {
                format!(" {}/{}", format_bytes_compact(u), format_bytes_compact(t))
            }
            _ => format!(" {}", format_pct(vram_anim)),
        };
        buf.set_string(
            g_area.x,
            vram_y,
            vram_lbl,
            Style::default().fg(theme.fg_muted),
        );
        let bx = g_area.x + vram_lbl.len() as u16;
        let bw = g_area
            .right()
            .saturating_sub(bx + vram_tail.chars().count() as u16 + 1);
        if bw >= 4 {
            GlowBar {
                pct: vram_anim,
                ramp: theme.gpu_ramp,
                track_style: Style::default().fg(theme.rule),
                no_color: theme.no_color,
            }
            .render(Rect::new(bx, vram_y, bw, 1), buf);
            buf.set_string(
                bx + bw,
                vram_y,
                &vram_tail,
                Style::default().fg(theme.fg_muted),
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

fn render_io_band(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    scroll_frac: f64,
    mirrored: bool,
    theme: &Theme,
) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(area);

    let rx_now = state.history.net_rx_total.latest().unwrap_or(0.0);
    let tx_now = state.history.net_tx_total.latest().unwrap_or(0.0);
    draw_section_header(
        buf,
        Rect::new(cols[0].x, cols[0].y, cols[0].width, 1),
        "Net",
        &format!("↓ {}  ↑ {}", format_rate(rx_now), format_rate(tx_now)),
        theme.net_rx,
        theme,
    );
    if cols[0].height >= 2 {
        DualWavePanel {
            upper: &state.history.net_rx_total.to_vec(),
            lower: &state.history.net_tx_total.to_vec(),
            upper_max: state.history.net_rx_ceil.value(),
            lower_max: state.history.net_tx_ceil.value(),
            upper_tag: "RX",
            lower_tag: "TX",
            upper_ramp: theme.net_rx_ramp,
            lower_ramp: theme.net_tx_ramp,
            scroll_frac,
            mirrored,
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
    let r_now = state.history.disk_read_total.latest().unwrap_or(0.0);
    let w_now = state.history.disk_write_total.latest().unwrap_or(0.0);
    draw_section_header(
        buf,
        Rect::new(d_area.x, d_area.y, d_area.width, 1),
        "Disk",
        &format!("R {}  W {}", format_rate(r_now), format_rate(w_now)),
        theme.disk_r,
        theme,
    );
    if d_area.height >= 2 {
        DualWavePanel {
            upper: &state.history.disk_read_total.to_vec(),
            lower: &state.history.disk_write_total.to_vec(),
            upper_max: state.history.disk_read_ceil.value(),
            lower_max: state.history.disk_write_ceil.value(),
            upper_tag: "READ",
            lower_tag: "WRITE",
            upper_ramp: theme.disk_r_ramp,
            lower_ramp: theme.disk_w_ramp,
            scroll_frac,
            mirrored,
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

fn render_top_procs_band(buf: &mut Buffer, area: Rect, state: &TelemetryState, theme: &Theme) {
    let procs = state.snapshot.processes.as_deref().unwrap_or(&[]);
    draw_section_header(
        buf,
        Rect::new(area.x, area.y, area.width, 1),
        "Top Processes",
        &format!(
            "{} active  up {}",
            procs.len(),
            format_duration(state.snapshot.uptime_secs)
        ),
        theme.accent,
        theme,
    );
    if area.height < 2 {
        return;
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
    for (i, p) in procs
        .iter()
        .take(area.height.saturating_sub(2) as usize)
        .enumerate()
    {
        let y = area.y + 2 + i as u16;
        let cmd = if p.cmdline.is_empty() {
            &p.name
        } else {
            &p.cmdline
        };
        let line = format!(
            " {:>7} {:<10} {:>5.1}% {:>5.1}% {:>6}  {}",
            p.pid,
            truncate_ellipsis(&p.user, 10),
            p.cpu_pct,
            p.mem_pct,
            format_bytes_compact(p.mem_rss_bytes),
            cmd
        );
        let style = if p.cpu_pct >= 50.0 && !theme.no_color {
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
}

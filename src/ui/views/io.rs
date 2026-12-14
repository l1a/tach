// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Detailed Disk & Network tab (`4`): per-device mirrored R/W, filesystems, per-interface RX/TX.

use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Widget;

use crate::collector::TelemetryState;
use crate::format::{format_bytes, format_pct, format_rate, truncate_ellipsis};
use crate::ui::theme::Theme;
use crate::ui::widgets::braille_wave::DualWavePanel;
use crate::ui::widgets::chrome::draw_section_header;
use crate::ui::widgets::glow_bar::{BarAnimations, GlowBar};

/// Renders the `4 Disk/Net` deep-dive view.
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
    if area.width < 16 || area.height < 10 {
        return;
    }
    let halves = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(area);

    render_disk_side(
        buf,
        halves[0],
        state,
        scroll_frac,
        mirrored,
        anims,
        now,
        theme,
    );
    render_net_side(buf, halves[1], state, scroll_frac, mirrored, theme);
}

#[allow(clippy::too_many_arguments)]
fn render_disk_side(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    scroll_frac: f64,
    mirrored: bool,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length((area.height / 3).clamp(5, 10)),
            Constraint::Length(1),
            Constraint::Length((area.height / 4).clamp(3, 8)),
            Constraint::Length(1),
            Constraint::Min(3),
        ])
        .split(area);

    let r_now = state.history.disk_read_total.latest().unwrap_or(0.0);
    let w_now = state.history.disk_write_total.latest().unwrap_or(0.0);
    draw_section_header(
        buf,
        chunks[0],
        "Disk I/O",
        &format!("R {}  W {}", format_rate(r_now), format_rate(w_now)),
        theme.disk_r,
        theme,
    );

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
    .render(chunks[1], buf);

    draw_section_header(
        buf,
        chunks[2],
        "Devices",
        "IOPS / Busy",
        theme.disk_w,
        theme,
    );
    if let Some(ref disks) = state.snapshot.disk_io {
        for (i, d) in disks.iter().take(chunks[3].height as usize).enumerate() {
            let y = chunks[3].y + i as u16;
            let iops = match (d.read_iops, d.write_iops) {
                (Some(r), Some(w)) => format!("{:>4.0}/{:<4.0} ", r, w),
                _ => "  --/--   ".to_string(),
            };
            let busy = d.busy_pct.unwrap_or(0.0);
            let busy_anim = anims.sample(&format!("disk.{}.busy", d.device), busy, now);
            let prefix = format!(
                " {:<10} R {:>8} W {:>8} {iops}",
                truncate_ellipsis(&d.device, 10),
                format_rate(d.read_bytes_per_sec),
                format_rate(d.write_bytes_per_sec)
            );
            let avail = chunks[3].width as usize;
            let clipped = truncate_ellipsis(&prefix, avail);
            buf.set_string(chunks[3].x, y, &clipped, Style::default().fg(theme.fg));
            if chunks[3].width > 54 {
                let bx = chunks[3].right().saturating_sub(13);
                GlowBar {
                    pct: busy_anim,
                    ramp: if busy_anim > 80.0 {
                        theme.temp_ramp
                    } else {
                        theme.disk_r_ramp
                    },
                    track_style: Style::default().fg(theme.rule),
                    no_color: theme.no_color,
                }
                .render(Rect::new(bx, y, 7, 1), buf);
                buf.set_string(
                    bx + 8,
                    y,
                    format!("{busy_anim:>3.0}%"),
                    Style::default().fg(theme.fg_muted),
                );
            }
        }
    }

    draw_section_header(buf, chunks[4], "Filesystems", "", theme.accent, theme);
    if let Some(ref fses) = state.snapshot.filesystems {
        for (i, fs) in fses.iter().take(chunks[5].height as usize).enumerate() {
            let y = chunks[5].y + i as u16;
            let pct_anim = anims.sample(&format!("fs.{}", fs.mount_point), fs.usage_pct, now);
            let mp = truncate_ellipsis(&fs.mount_point, 14);
            let size = format!(
                "{}/{}",
                format_bytes(fs.used_bytes),
                format_bytes(fs.total_bytes)
            );
            let head = format!(" {mp:<14} {:<6} ", truncate_ellipsis(&fs.fs_type, 6));
            buf.set_string(chunks[5].x, y, &head, Style::default().fg(theme.fg));
            let tail = format!(" {} {size}", format_pct(pct_anim));
            let bar_x = chunks[5].x + head.chars().count() as u16;
            let bar_w = chunks[5]
                .right()
                .saturating_sub(bar_x + tail.chars().count() as u16 + 1);
            if bar_w >= 4 {
                GlowBar {
                    pct: pct_anim,
                    ramp: if pct_anim >= 90.0 {
                        theme.temp_ramp
                    } else {
                        theme.mem_ramp
                    },
                    track_style: Style::default().fg(theme.rule),
                    no_color: theme.no_color,
                }
                .render(Rect::new(bar_x, y, bar_w, 1), buf);
                buf.set_string(bar_x + bar_w, y, &tail, Style::default().fg(theme.fg_muted));
            } else {
                buf.set_string(
                    bar_x,
                    y,
                    truncate_ellipsis(&tail, chunks[5].right().saturating_sub(bar_x) as usize),
                    Style::default().fg(theme.fg_muted),
                );
            }
        }
    }
}

fn render_net_side(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    scroll_frac: f64,
    mirrored: bool,
    theme: &Theme,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length((area.height / 3).clamp(5, 10)),
            Constraint::Length(1),
            Constraint::Min(4),
        ])
        .split(area);

    let rx_now = state.history.net_rx_total.latest().unwrap_or(0.0);
    let tx_now = state.history.net_tx_total.latest().unwrap_or(0.0);
    draw_section_header(
        buf,
        chunks[0],
        "Network",
        &format!("↓ {}  ↑ {}", format_rate(rx_now), format_rate(tx_now)),
        theme.net_rx,
        theme,
    );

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
    .render(chunks[1], buf);

    draw_section_header(
        buf,
        chunks[2],
        "Interfaces",
        "State / Rate / Packets",
        theme.net_tx,
        theme,
    );

    if let Some(ref nets) = state.snapshot.net_io {
        let mut y = chunks[3].y;
        for iface in nets {
            if y >= chunks[3].bottom() {
                break;
            }
            let badge = if iface.is_active {
                "● UP"
            } else if iface.is_up {
                "○ UP"
            } else {
                "· DN"
            };
            let badge_style = if iface.is_active {
                Style::default().fg(theme.good).add_modifier(Modifier::BOLD)
            } else if iface.is_up {
                Style::default().fg(theme.fg_muted)
            } else {
                Style::default().fg(theme.fg_dim)
            };
            let speed = iface
                .link_speed_mbps
                .map(|m| format!("{m}M"))
                .unwrap_or_else(|| "--".to_string());
            buf.set_string(chunks[3].x + 1, y, badge, badge_style);
            let line = format!(
                " {:<12} {:>6}  ↓ {:>9}  ↑ {:>9}",
                truncate_ellipsis(&iface.interface, 12),
                speed,
                format_rate(iface.rx_bytes_per_sec),
                format_rate(iface.tx_bytes_per_sec)
            );
            buf.set_string(
                chunks[3].x + 5,
                y,
                truncate_ellipsis(&line, chunks[3].width.saturating_sub(6) as usize),
                Style::default().fg(theme.fg),
            );
            y += 1;
            if y < chunks[3].bottom() {
                let pps = match (iface.rx_packets_per_sec, iface.tx_packets_per_sec) {
                    (Some(r), Some(t)) => format!("pkt {r:.0}/{t:.0} pps"),
                    _ => "pkt --".to_string(),
                };
                let errs = match (iface.rx_errors, iface.tx_errors) {
                    (Some(r), Some(t)) => format!("err {r}/{t}"),
                    _ => "err --".to_string(),
                };
                let tot = format!(
                    "tot ↓{} ↑{}",
                    format_bytes(iface.rx_total_bytes),
                    format_bytes(iface.tx_total_bytes)
                );
                let sub = format!("      {pps}  {errs}  {tot}");
                buf.set_string(
                    chunks[3].x + 1,
                    y,
                    truncate_ellipsis(&sub, chunks[3].width.saturating_sub(2) as usize),
                    Style::default().fg(theme.fg_dim),
                );
                y += 1;
            }
        }
    }
}

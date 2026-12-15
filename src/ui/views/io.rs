// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Detailed Disk & Network tab (`4`): per-device mirrored R/W, filesystems, per-interface RX/TX.

use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;

use crate::collector::TelemetryState;
use crate::format::{format_bytes, format_pct, format_rate, truncate_ellipsis};
use crate::ui::theme::Theme;
use crate::ui::widgets::braille_wave::DualWavePanel;
use crate::ui::widgets::chrome::{draw_section_header, draw_section_header_spans};
use crate::ui::widgets::glow_bar::{BarAnimations, GlowBar};

/// Filters redundant APFS `/System/Volumes/Data` duplicate mounts when `/` mirrors the same volume.
pub(crate) fn visible_filesystems(
    fses: &[retch_sysinfo::FilesystemSnapshot],
) -> Vec<&retch_sysinfo::FilesystemSnapshot> {
    let root = fses.iter().find(|fs| fs.mount_point == "/");
    fses.iter()
        .filter(|fs| {
            if fs.mount_point != "/System/Volumes/Data" {
                return true;
            }
            let Some(r) = root else {
                return true;
            };
            let same_apfs = r.fs_type.eq_ignore_ascii_case("apfs")
                && fs.fs_type.eq_ignore_ascii_case("apfs")
                && r.total_bytes == fs.total_bytes;
            let same_dev = r.device.is_empty() || fs.device.is_empty() || r.device == fs.device;
            !(same_apfs && same_dev)
        })
        .collect()
}

/// Orders network interfaces so active and traffic-bearing links appear before idle virtual ones.
pub(crate) fn ordered_net_interfaces(
    nets: &[retch_sysinfo::NetIoSnapshot],
) -> Vec<&retch_sysinfo::NetIoSnapshot> {
    fn sort_key(iface: &retch_sysinfo::NetIoSnapshot) -> (bool, bool, bool, bool, bool, &str) {
        let has_rx = iface.rx_total_bytes > 0 || iface.rx_bytes_per_sec > 0.0;
        let has_tx = iface.tx_total_bytes > 0 || iface.tx_bytes_per_sec > 0.0;
        let has_both = has_rx && has_tx;
        let has_any = has_rx || has_tx;
        (
            !iface.is_active,
            !(iface.is_up && has_any),
            !has_both,
            iface.link_speed_mbps.is_none(),
            !iface.is_up,
            iface.interface.as_str(),
        )
    }
    let mut ordered: Vec<&retch_sysinfo::NetIoSnapshot> = nets.iter().collect();
    ordered.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));
    ordered
}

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
    render_net_side(buf, halves[1], state, scroll_frac, mirrored, now, theme);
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
    let r_str = format!("R {}", format_rate(r_now));
    let w_str = format!("W {}", format_rate(w_now));
    draw_section_header_spans(
        buf,
        chunks[0],
        "Disk I/O",
        &[
            (&r_str, theme.disk_r),
            ("  ", theme.fg_muted),
            (&w_str, theme.disk_w),
        ],
        theme.disk_r,
        theme,
    );

    let horizon = Some(crate::format::graph_horizon_secs(
        state.history.capacity(),
        state.sample_interval,
    ));
    DualWavePanel {
        upper: &state.history.disk_read_total.to_vec(),
        lower: &state.history.disk_write_total.to_vec(),
        window: state.history.capacity(),
        upper_max: state
            .history
            .disk_read_ceil
            .ceiling_with_peak_at(state.history.disk_read_total.max(), now),
        lower_max: state
            .history
            .disk_write_ceil
            .ceiling_with_peak_at(state.history.disk_write_total.max(), now),
        upper_tag: "READ",
        lower_tag: "WRITE",
        upper_ramp: theme.disk_r_ramp,
        lower_ramp: theme.disk_w_ramp,
        scroll_frac,
        mirrored,
        horizon_secs: horizon,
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
                _ => "          ".to_string(),
            };
            let has_busy = d.busy_pct.is_some();
            let avail = if has_busy && chunks[3].width > 54 {
                chunks[3].width.saturating_sub(14)
            } else {
                chunks[3].width
            };
            let line = Line::from(vec![
                Span::styled(
                    format!(" {:<10} ", truncate_ellipsis(&d.device, 10)),
                    Style::default().fg(theme.fg),
                ),
                Span::styled(
                    format!("R {:>8}", format_rate(d.read_bytes_per_sec)),
                    Style::default().fg(theme.disk_r),
                ),
                Span::styled(" ", Style::default().fg(theme.fg_muted)),
                Span::styled(
                    format!("W {:>8}", format_rate(d.write_bytes_per_sec)),
                    Style::default().fg(theme.disk_w),
                ),
                Span::styled(format!(" {iops}"), Style::default().fg(theme.fg_muted)),
            ]);
            buf.set_line(chunks[3].x, y, &line, avail);
            if let Some(busy) = d.busy_pct
                && chunks[3].width > 54
            {
                let busy_anim = anims.sample(&format!("disk.{}.busy", d.device), busy, now);
                let bx = chunks[3].right().saturating_sub(13);
                GlowBar {
                    pct: busy_anim,
                    ramp: if busy_anim > 80.0 {
                        theme.crit_ramp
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
        for (i, fs) in visible_filesystems(fses)
            .into_iter()
            .take(chunks[5].height as usize)
            .enumerate()
        {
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
                        theme.crit_ramp
                    } else if pct_anim >= 75.0 {
                        theme.warn_ramp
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
    now: Instant,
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

    let horizon = Some(crate::format::graph_horizon_secs(
        state.history.capacity(),
        state.sample_interval,
    ));
    let rx_now = state.history.net_rx_total.latest().unwrap_or(0.0);
    let tx_now = state.history.net_tx_total.latest().unwrap_or(0.0);
    let tx_str = format!("↑ {}", format_rate(tx_now));
    let rx_str = format!("↓ {}", format_rate(rx_now));
    draw_section_header_spans(
        buf,
        chunks[0],
        "Network",
        &[
            (&tx_str, theme.net_tx),
            ("  ", theme.fg_muted),
            (&rx_str, theme.net_rx),
        ],
        theme.net_tx,
        theme,
    );

    DualWavePanel {
        upper: &state.history.net_tx_total.to_vec(),
        lower: &state.history.net_rx_total.to_vec(),
        window: state.history.capacity(),
        upper_max: state
            .history
            .net_tx_ceil
            .ceiling_with_peak_at(state.history.net_tx_total.max(), now),
        lower_max: state
            .history
            .net_rx_ceil
            .ceiling_with_peak_at(state.history.net_rx_total.max(), now),
        upper_tag: "TX",
        lower_tag: "RX",
        upper_ramp: theme.net_tx_ramp,
        lower_ramp: theme.net_rx_ramp,
        scroll_frac,
        mirrored,
        horizon_secs: horizon,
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
        for iface in ordered_net_interfaces(nets) {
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
                .unwrap_or_default();
            buf.set_string(chunks[3].x + 1, y, badge, badge_style);
            let line = Line::from(vec![
                Span::styled(
                    format!(
                        " {:<12} {:>6}  ",
                        truncate_ellipsis(&iface.interface, 12),
                        speed
                    ),
                    Style::default().fg(theme.fg),
                ),
                Span::styled(
                    format!("↓ {:>9}", format_rate(iface.rx_bytes_per_sec)),
                    Style::default().fg(theme.net_rx),
                ),
                Span::styled("  ", Style::default().fg(theme.fg_muted)),
                Span::styled(
                    format!("↑ {:>9}", format_rate(iface.tx_bytes_per_sec)),
                    Style::default().fg(theme.net_tx),
                ),
            ]);
            buf.set_line(chunks[3].x + 5, y, &line, chunks[3].width.saturating_sub(6));
            y += 1;
            if y < chunks[3].bottom() {
                let mut sub_parts = Vec::new();
                if let (Some(r), Some(t)) = (iface.rx_packets_per_sec, iface.tx_packets_per_sec) {
                    sub_parts.push(format!("pkt {r:.0}/{t:.0} pps"));
                }
                if let (Some(r), Some(t)) = (iface.rx_errors, iface.tx_errors) {
                    sub_parts.push(format!("err {r}/{t}"));
                }
                sub_parts.push(format!(
                    "tot ↓{} ↑{}",
                    format_bytes(iface.rx_total_bytes),
                    format_bytes(iface.tx_total_bytes)
                ));
                let sub = format!("      {}", sub_parts.join("  "));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_fs(
        mount: &str,
        device: &str,
        fs_type: &str,
        total: u64,
    ) -> retch_sysinfo::FilesystemSnapshot {
        let mut fs = retch_sysinfo::FilesystemSnapshot::default();
        fs.mount_point = mount.to_string();
        fs.device = device.to_string();
        fs.fs_type = fs_type.to_string();
        fs.total_bytes = total;
        fs
    }

    fn mk_net(
        name: &str,
        is_up: bool,
        is_active: bool,
        speed: Option<u64>,
        rx_tot: u64,
        tx_tot: u64,
    ) -> retch_sysinfo::NetIoSnapshot {
        let mut n = retch_sysinfo::NetIoSnapshot::default();
        n.interface = name.to_string();
        n.is_up = is_up;
        n.is_active = is_active;
        n.link_speed_mbps = speed;
        n.rx_total_bytes = rx_tot;
        n.tx_total_bytes = tx_tot;
        n
    }

    #[test]
    fn visible_filesystems_deduplicates_matching_apfs_data_volume() {
        let fses = vec![
            mk_fs("/", "Macintosh HD", "apfs", 1_000_000),
            mk_fs("/System/Volumes/Data", "Macintosh HD", "apfs", 1_000_000),
            mk_fs("/Volumes/External", "External", "apfs", 2_000_000),
        ];
        let mounts: Vec<&str> = visible_filesystems(&fses)
            .into_iter()
            .map(|f| f.mount_point.as_str())
            .collect();
        assert_eq!(mounts, vec!["/", "/Volumes/External"]);

        // Non-matching device or size keeps `/System/Volumes/Data`.
        let distinct = vec![
            mk_fs("/", "Root", "apfs", 1_000_000),
            mk_fs("/System/Volumes/Data", "Data", "apfs", 1_000_000),
        ];
        assert_eq!(visible_filesystems(&distinct).len(), 2);

        let diff_size = vec![
            mk_fs("/", "Disk", "apfs", 1_000_000),
            mk_fs("/System/Volumes/Data", "Disk", "apfs", 2_000_000),
        ];
        assert_eq!(visible_filesystems(&diff_size).len(), 2);
    }

    #[test]
    fn ordered_net_interfaces_prioritizes_active_and_traffic_links() {
        let nets = vec![
            mk_net("gif0", false, false, None, 0, 0),
            mk_net("anpi0", true, false, None, 0, 0),
            mk_net("awdl0", true, false, None, 0, 1_024),
            mk_net("utun100", true, false, None, 5_000, 10_000),
            mk_net("en0", true, false, Some(240), 100_000, 50_000),
            mk_net("en9", true, true, Some(1000), 400_000, 300_000),
        ];
        let names: Vec<&str> = ordered_net_interfaces(&nets)
            .into_iter()
            .map(|n| n.interface.as_str())
            .collect();
        assert_eq!(
            names,
            vec!["en9", "en0", "utun100", "awdl0", "anpi0", "gif0"]
        );
    }
}

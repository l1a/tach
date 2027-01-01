// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Detailed Network & Disk tab (`4`): per-interface mirrored TX/RX, per-device R/W, filesystems.

use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;

use crate::collector::TelemetryState;
use crate::format::{
    format_bit_rate, format_bit_rate_compact, format_bytes, format_link_speed_mbps, format_pct,
    format_rate, format_rate_compact, format_wifi_band_label, format_wifi_band_short,
    format_wifi_rate_short, format_wifi_standard, sanitize_terminal_text, truncate_ellipsis,
};
use crate::ui::theme::Theme;
use crate::ui::widgets::braille_wave::{DualWavePanel, RateUnit};
use crate::ui::widgets::chrome::{
    draw_section_header, draw_section_header_full, draw_vertical_scrollbar, format_scroll_badge,
};
use crate::ui::widgets::glow_bar::{BarAnimations, GlowBar};
use crate::ui::{
    build_psi_header_spans, build_wifi_header_spans, format_wifi_signal_full, select_header_wifi,
    wifi_signal_color,
};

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

fn net_entry_height(iface: &retch_sysinfo::NetIoSnapshot) -> usize {
    if iface.wifi.is_some() { 3 } else { 2 }
}

fn net_window_count(
    nets: &[&retch_sysinfo::NetIoSnapshot],
    start: usize,
    avail_rows: usize,
) -> usize {
    if start >= nets.len() || avail_rows == 0 {
        return 0;
    }
    let mut used = 0usize;
    let mut count = 0usize;
    for iface in &nets[start..] {
        let h = net_entry_height(iface);
        if count > 0 && used + h > avail_rows {
            break;
        }
        used += h;
        count += 1;
        if used >= avail_rows {
            break;
        }
    }
    count
}

fn net_max_scroll_offset(nets: &[&retch_sysinfo::NetIoSnapshot], avail_rows: usize) -> usize {
    if nets.is_empty() || avail_rows == 0 {
        return 0;
    }
    let mut used = 0usize;
    let mut start = nets.len();
    for (idx, iface) in nets.iter().enumerate().rev() {
        let h = net_entry_height(iface);
        if start < nets.len() && used + h > avail_rows {
            break;
        }
        used += h;
        start = idx;
    }
    start.min(nets.len().saturating_sub(1))
}

/// Selectable scrollable panes on the `4 Net/Disk` tab.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IoPane {
    #[default]
    Interfaces,
    Devices,
    Filesystems,
}

impl IoPane {
    /// Advances focus to the next pane (`Interfaces -> Devices -> Filesystems`).
    pub const fn next(self) -> Self {
        match self {
            Self::Interfaces => Self::Devices,
            Self::Devices => Self::Filesystems,
            Self::Filesystems => Self::Interfaces,
        }
    }

    /// Moves focus to the previous pane (`Interfaces -> Filesystems -> Devices`).
    pub const fn prev(self) -> Self {
        match self {
            Self::Interfaces => Self::Filesystems,
            Self::Devices => Self::Interfaces,
            Self::Filesystems => Self::Devices,
        }
    }
}

/// Interactive scroll offsets, focus state, and hitboxes for the `4 Net/Disk` tab.
#[derive(Debug, Clone, Default)]
pub struct IoUiState {
    pub focused: IoPane,
    pub pinned_net: Option<String>,
    pub pinned_disk: Option<String>,
    pub net_scroll: usize,
    pub disk_scroll: usize,
    pub fs_scroll: usize,
    pub net_header_area: Rect,
    pub disk_header_area: Rect,
    pub net_area: Rect,
    pub disk_area: Rect,
    pub fs_area: Rect,
    pub net_list_area: Rect,
    pub disk_list_area: Rect,
    pub net_names: Vec<String>,
    pub net_row_slots: Vec<Option<String>>,
    pub disk_names: Vec<String>,
    pub net_overflow: bool,
    pub disk_overflow: bool,
    pub fs_overflow: bool,
}

impl IoUiState {
    /// Advances keyboard scroll focus to the next pane.
    pub fn focus_next(&mut self) {
        self.focused = self.focused.next();
    }

    /// Moves keyboard scroll focus to the previous pane.
    pub fn focus_prev(&mut self) {
        self.focused = self.focused.prev();
    }

    /// Cycles the pinned network interface across visible interfaces and back to aggregate (`None`).
    pub fn cycle_pinned_net(&mut self) -> Option<&str> {
        self.pinned_net = cycle_pin_name(self.pinned_net.as_deref(), &self.net_names);
        self.pinned_net.as_deref()
    }

    /// Cycles the pinned disk device across visible devices and back to aggregate (`None`).
    pub fn cycle_pinned_disk(&mut self) -> Option<&str> {
        self.pinned_disk = cycle_pin_name(self.pinned_disk.as_deref(), &self.disk_names);
        self.pinned_disk.as_deref()
    }

    /// Toggles pinning of a specific network interface name.
    pub fn toggle_pin_net(&mut self, name: String) -> Option<&str> {
        if self.pinned_net.as_deref() == Some(name.as_str()) {
            self.pinned_net = None;
        } else {
            self.pinned_net = Some(name);
        }
        self.pinned_net.as_deref()
    }

    /// Toggles pinning of a specific disk device name.
    pub fn toggle_pin_disk(&mut self, name: String) -> Option<&str> {
        if self.pinned_disk.as_deref() == Some(name.as_str()) {
            self.pinned_disk = None;
        } else {
            self.pinned_disk = Some(name);
        }
        self.pinned_disk.as_deref()
    }

    /// Counts how many `Net/Disk` panes currently have off-screen rows.
    pub fn overflow_count(&self) -> usize {
        usize::from(self.net_overflow)
            + usize::from(self.disk_overflow)
            + usize::from(self.fs_overflow)
    }

    /// Returns whether the currently focused pane has off-screen rows.
    pub fn focused_overflows(&self) -> bool {
        match self.focused {
            IoPane::Interfaces => self.net_overflow,
            IoPane::Devices => self.disk_overflow,
            IoPane::Filesystems => self.fs_overflow,
        }
    }

    /// Moves focus to the first overflowing pane when the focused pane already fits.
    pub fn ensure_scrollable_focus(&mut self) {
        if self.focused_overflows() {
            return;
        }
        if self.net_overflow {
            self.focused = IoPane::Interfaces;
        } else if self.disk_overflow {
            self.focused = IoPane::Devices;
        } else if self.fs_overflow {
            self.focused = IoPane::Filesystems;
        }
    }

    /// Adjusts `pane`'s scroll offset by signed `delta` with saturating arithmetic.
    pub fn scroll_pane(&mut self, pane: IoPane, delta: isize) {
        let slot = self.scroll_slot_mut(pane);
        if delta < 0 {
            *slot = slot.saturating_sub(delta.unsigned_abs());
        } else {
            *slot = slot.saturating_add(delta as usize);
        }
    }

    /// Sets `pane`'s scroll offset directly (clamped during render).
    pub fn scroll_pane_to(&mut self, pane: IoPane, pos: usize) {
        *self.scroll_slot_mut(pane) = pos;
    }

    fn scroll_slot_mut(&mut self, pane: IoPane) -> &mut usize {
        match pane {
            IoPane::Interfaces => &mut self.net_scroll,
            IoPane::Devices => &mut self.disk_scroll,
            IoPane::Filesystems => &mut self.fs_scroll,
        }
    }
}

fn cycle_pin_name(current: Option<&str>, names: &[String]) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    match current.and_then(|cur| names.iter().position(|n| n == cur)) {
        None => Some(names[0].clone()),
        Some(idx) if idx + 1 < names.len() => Some(names[idx + 1].clone()),
        Some(_) => None,
    }
}

/// Renders the `4 Net/Disk` deep-dive view (Network left, Disk right, matching `1 Overview`).
#[allow(clippy::too_many_arguments)]
pub fn render(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    scroll_frac: f64,
    mirrored: bool,
    eco_mode: bool,
    io_ui: &mut IoUiState,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    if area.width < 16 || area.height < 10 {
        io_ui.net_header_area = Rect::default();
        io_ui.disk_header_area = Rect::default();
        io_ui.net_area = Rect::default();
        io_ui.disk_area = Rect::default();
        io_ui.fs_area = Rect::default();
        io_ui.net_list_area = Rect::default();
        io_ui.disk_list_area = Rect::default();
        io_ui.net_names.clear();
        io_ui.net_row_slots.clear();
        io_ui.disk_names.clear();
        io_ui.net_overflow = false;
        io_ui.disk_overflow = false;
        io_ui.fs_overflow = false;
        return;
    }
    let halves = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(area);

    let d_area = Rect::new(
        halves[1].x + 1,
        halves[1].y,
        halves[1].width.saturating_sub(1),
        halves[1].height,
    );

    // Precompute overflow flags across all three scrollable panes so header focus dots agree.
    let net_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length((halves[0].height / 3).clamp(5, 10)),
            Constraint::Length(1),
            Constraint::Min(4),
        ])
        .split(halves[0]);
    let disk_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length((d_area.height / 3).clamp(5, 10)),
            Constraint::Length(1),
            Constraint::Length((d_area.height / 4).clamp(3, 8)),
            Constraint::Length(1),
            Constraint::Min(3),
        ])
        .split(d_area);

    let net_ordered = state
        .snapshot
        .net_io
        .as_deref()
        .map(ordered_net_interfaces)
        .unwrap_or_default();
    let net_avail_rows = usize::from(net_chunks[3].height);
    let net_total_rows: usize = net_ordered.iter().map(|n| net_entry_height(n)).sum();
    let net_max_scroll = net_max_scroll_offset(&net_ordered, net_avail_rows);
    io_ui.net_scroll = io_ui.net_scroll.min(net_max_scroll);
    let net_visible = net_window_count(&net_ordered, io_ui.net_scroll, net_avail_rows).max(1);
    let net_row_offset = if io_ui.net_scroll >= net_max_scroll {
        net_total_rows.saturating_sub(net_avail_rows)
    } else {
        net_ordered
            .iter()
            .take(io_ui.net_scroll)
            .map(|n| net_entry_height(n))
            .sum()
    };
    let net_scrollbar = (net_row_offset, net_avail_rows, net_total_rows);
    io_ui.net_overflow = net_max_scroll > 0;
    io_ui.net_area = Rect::new(
        net_chunks[2].x,
        net_chunks[2].y,
        net_chunks[2].width,
        net_chunks[2].height + net_chunks[3].height,
    );
    io_ui.net_list_area = net_chunks[3];
    io_ui.net_names = net_ordered.iter().map(|n| n.interface.clone()).collect();

    let disks = state.snapshot.disk_io.as_deref().unwrap_or(&[]);
    let disk_visible = disk_chunks[3].height as usize;
    let disk_max_scroll = disks.len().saturating_sub(disk_visible);
    io_ui.disk_scroll = io_ui.disk_scroll.min(disk_max_scroll);
    io_ui.disk_overflow = disk_max_scroll > 0;
    io_ui.disk_area = Rect::new(
        disk_chunks[2].x,
        disk_chunks[2].y,
        disk_chunks[2].width,
        disk_chunks[2].height + disk_chunks[3].height,
    );
    io_ui.disk_list_area = disk_chunks[3];
    io_ui.disk_names = disks.iter().map(|d| d.device.clone()).collect();

    let fses = state.snapshot.filesystems.as_deref().unwrap_or(&[]);
    let fs_visible = disk_chunks[5].height as usize;
    let fs_max_scroll = fses.len().saturating_sub(fs_visible);
    io_ui.fs_scroll = io_ui.fs_scroll.min(fs_max_scroll);
    io_ui.fs_overflow = fs_max_scroll > 0;
    io_ui.fs_area = Rect::new(
        disk_chunks[4].x,
        disk_chunks[4].y,
        disk_chunks[4].width,
        disk_chunks[4].height + disk_chunks[5].height,
    );

    io_ui.net_header_area = net_chunks[0];
    io_ui.disk_header_area = disk_chunks[0];
    let multi_overflow = io_ui.overflow_count() > 1;
    render_net_side(
        buf,
        &net_chunks,
        &net_ordered,
        net_visible,
        net_scrollbar,
        state,
        scroll_frac,
        mirrored,
        eco_mode,
        io_ui,
        multi_overflow,
        now,
        theme,
    );
    render_disk_side(
        buf,
        &disk_chunks,
        disks,
        disk_visible,
        fses,
        fs_visible,
        state,
        scroll_frac,
        mirrored,
        eco_mode,
        io_ui,
        multi_overflow,
        anims,
        now,
        theme,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_io_pane_header(
    buf: &mut Buffer,
    header_area: Rect,
    title: &str,
    subtitle: &str,
    accent: ratatui::style::Color,
    offset: usize,
    visible: usize,
    total: usize,
    is_focused: bool,
    multi_overflow: bool,
    theme: &Theme,
) {
    let Some(badge) = format_scroll_badge(offset, visible, total) else {
        draw_section_header(buf, header_area, title, subtitle, accent, theme);
        return;
    };
    let focused_dot = multi_overflow && is_focused;
    let right_w = usize::from(focused_dot) * 2 + badge.chars().count();
    let keep_subtitle = !subtitle.is_empty()
        && 2 + title.chars().count() + 2 + subtitle.chars().count() + 2 + right_w
            <= usize::from(header_area.width);
    let metrics: Vec<(&str, ratatui::style::Color)> = if keep_subtitle {
        vec![(subtitle, accent)]
    } else {
        Vec::new()
    };
    if focused_dot {
        draw_section_header_full(
            buf,
            header_area,
            title,
            &metrics,
            &[("● ", theme.accent), (&badge, theme.accent)],
            accent,
            theme,
        );
    } else {
        let color = if multi_overflow {
            theme.fg_muted
        } else {
            theme.accent
        };
        draw_section_header_full(
            buf,
            header_area,
            title,
            &metrics,
            &[(&badge, color)],
            accent,
            theme,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_disk_side(
    buf: &mut Buffer,
    chunks: &[Rect],
    disks: &[retch_sysinfo::DiskIoSnapshot],
    disk_visible: usize,
    fses: &[retch_sysinfo::FilesystemSnapshot],
    fs_visible: usize,
    state: &TelemetryState,
    scroll_frac: f64,
    mirrored: bool,
    eco_mode: bool,
    io_ui: &IoUiState,
    multi_overflow: bool,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    let disk_series = if eco_mode {
        state
            .history
            .disk_series_snapped(io_ui.pinned_disk.as_deref())
    } else {
        state.history.disk_series(io_ui.pinned_disk.as_deref(), now)
    };
    let disk_title = match disk_series.pinned_name {
        Some(ref name) => format!("Disk I/O [{}]", truncate_ellipsis(name, 12)),
        None => "Disk I/O".to_string(),
    };
    let r_full = format!("R {}", format_rate(disk_series.upper_now));
    let w_full = format!("W {}", format_rate(disk_series.lower_now));
    let disk_right_owned = state
        .snapshot
        .pressure
        .as_ref()
        .and_then(|p| p.io.as_ref())
        .map(|p| {
            let triplet_spans = build_psi_header_spans(&p.some, true, theme);
            let triplet_w: usize = triplet_spans.iter().map(|(s, _)| s.chars().count()).sum();
            let fits_triplet = 2
                + disk_title.chars().count()
                + 2
                + r_full.chars().count()
                + 2
                + w_full.chars().count()
                + 2
                + triplet_w
                <= usize::from(chunks[0].width);
            if fits_triplet {
                triplet_spans
            } else {
                build_psi_header_spans(&p.some, false, theme)
            }
        })
        .unwrap_or_default();
    let psi_w: usize = disk_right_owned
        .iter()
        .map(|(s, _)| s.chars().count())
        .sum();
    let (r_str, w_str, sep) = if psi_w > 0 {
        let full_w = 2
            + disk_title.chars().count()
            + 2
            + r_full.chars().count()
            + 2
            + w_full.chars().count()
            + 2
            + psi_w;
        if full_w <= usize::from(chunks[0].width) {
            (r_full, w_full, "  ")
        } else {
            (
                format!("R {}", format_rate_compact(disk_series.upper_now)),
                format!("W {}", format_rate_compact(disk_series.lower_now)),
                " ",
            )
        }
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
    draw_section_header_full(
        buf,
        chunks[0],
        &disk_title,
        &disk_spans,
        &disk_right,
        theme.disk_r,
        theme,
    );

    let horizon = Some(crate::format::graph_horizon_secs(
        state.history.capacity(),
        state.sample_interval,
    ));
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
    .render(chunks[1], buf);

    draw_io_pane_header(
        buf,
        chunks[2],
        "Devices",
        "IOPS / Busy",
        theme.disk_w,
        io_ui.disk_scroll,
        disk_visible,
        disks.len(),
        io_ui.focused == IoPane::Devices,
        multi_overflow,
        theme,
    );
    let dev_inner = if io_ui.disk_overflow {
        Rect::new(
            chunks[3].x,
            chunks[3].y,
            chunks[3].width.saturating_sub(2),
            chunks[3].height,
        )
    } else {
        chunks[3]
    };
    for (i, d) in disks
        .iter()
        .skip(io_ui.disk_scroll)
        .take(disk_visible)
        .enumerate()
    {
        let y = dev_inner.y + i as u16;
        let iops = match (d.read_iops, d.write_iops) {
            (Some(r), Some(w)) => format!("{:>4.0}/{:<4.0} ", r, w),
            _ => "          ".to_string(),
        };
        let has_busy = d.busy_pct.is_some();
        let avail = if has_busy && dev_inner.width > 54 {
            dev_inner.width.saturating_sub(14)
        } else {
            dev_inner.width
        };
        let is_pinned = io_ui.pinned_disk.as_deref() == Some(d.device.as_str());
        let name_prefix = if is_pinned { "★" } else { " " };
        let name_style = if is_pinned {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.fg)
        };
        let line = Line::from(vec![
            Span::styled(name_prefix, Style::default().fg(theme.accent)),
            Span::styled(
                format!("{:<10} ", truncate_ellipsis(&d.device, 10)),
                name_style,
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
        buf.set_line(dev_inner.x, y, &line, avail);
        if let Some(busy) = d.busy_pct
            && dev_inner.width > 54
        {
            let busy_anim = anims.sample(&format!("disk.{}.busy", d.device), busy, now);
            let bx = dev_inner.right().saturating_sub(13);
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
    if io_ui.disk_overflow {
        draw_vertical_scrollbar(
            buf,
            chunks[3],
            io_ui.disk_scroll,
            disk_visible,
            disks.len(),
            theme,
        );
    }

    draw_io_pane_header(
        buf,
        chunks[4],
        "Filesystems",
        "",
        theme.accent,
        io_ui.fs_scroll,
        fs_visible,
        fses.len(),
        io_ui.focused == IoPane::Filesystems,
        multi_overflow,
        theme,
    );
    let fs_inner = if io_ui.fs_overflow {
        Rect::new(
            chunks[5].x,
            chunks[5].y,
            chunks[5].width.saturating_sub(2),
            chunks[5].height,
        )
    } else {
        chunks[5]
    };
    for (i, fs) in fses
        .iter()
        .skip(io_ui.fs_scroll)
        .take(fs_visible)
        .enumerate()
    {
        let y = fs_inner.y + i as u16;
        let pct_anim = anims.sample(&format!("fs.{}", fs.mount_point), fs.usage_pct, now);
        let mp = truncate_ellipsis(&fs.mount_point, 14);
        let size = format!(
            "{}/{}",
            format_bytes(fs.used_bytes),
            format_bytes(fs.total_bytes)
        );
        let head = format!(" {mp:<14} {:<6} ", truncate_ellipsis(&fs.fs_type, 6));
        buf.set_string(fs_inner.x, y, &head, Style::default().fg(theme.fg));
        let tail = format!(" {} {size}", format_pct(pct_anim));
        let bar_x = fs_inner.x + head.chars().count() as u16;
        let bar_w = fs_inner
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
                truncate_ellipsis(&tail, fs_inner.right().saturating_sub(bar_x) as usize),
                Style::default().fg(theme.fg_muted),
            );
        }
    }
    if io_ui.fs_overflow {
        draw_vertical_scrollbar(
            buf,
            chunks[5],
            io_ui.fs_scroll,
            fs_visible,
            fses.len(),
            theme,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_net_side(
    buf: &mut Buffer,
    chunks: &[Rect],
    net_ordered: &[&retch_sysinfo::NetIoSnapshot],
    net_visible: usize,
    net_scrollbar: (usize, usize, usize),
    state: &TelemetryState,
    scroll_frac: f64,
    mirrored: bool,
    eco_mode: bool,
    io_ui: &mut IoUiState,
    multi_overflow: bool,
    now: Instant,
    theme: &Theme,
) {
    let horizon = Some(crate::format::graph_horizon_secs(
        state.history.capacity(),
        state.sample_interval,
    ));
    let net_series = if eco_mode {
        state
            .history
            .net_series_snapped(io_ui.pinned_net.as_deref())
    } else {
        state.history.net_series(io_ui.pinned_net.as_deref(), now)
    };
    let tx_full = format!("↑ {}", format_bit_rate(net_series.upper_now));
    let rx_full = format!("↓ {}", format_bit_rate(net_series.lower_now));
    let net_title = match net_series.pinned_name {
        Some(ref name) => format!("Network [{}]", truncate_ellipsis(name, 12)),
        None => "Network".to_string(),
    };
    let wifi_iface = state
        .snapshot
        .net_io
        .as_deref()
        .and_then(|nets| select_header_wifi(nets, net_series.pinned_name.as_deref()));
    let header_w = usize::from(chunks[0].width);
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
        chunks[0],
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
    .render(chunks[1], buf);

    draw_io_pane_header(
        buf,
        chunks[2],
        "Interfaces",
        "State / Rate / Packets",
        theme.net_tx,
        io_ui.net_scroll,
        net_visible,
        net_ordered.len(),
        io_ui.focused == IoPane::Interfaces,
        multi_overflow,
        theme,
    );

    let net_inner = if io_ui.net_overflow {
        Rect::new(
            chunks[3].x,
            chunks[3].y,
            chunks[3].width.saturating_sub(2),
            chunks[3].height,
        )
    } else {
        chunks[3]
    };
    io_ui.net_row_slots = vec![None; usize::from(net_inner.height)];
    let mut y = net_inner.y;
    for iface in net_ordered.iter().skip(io_ui.net_scroll).take(net_visible) {
        if y >= net_inner.bottom() {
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
            .map(format_link_speed_mbps)
            .unwrap_or_default();
        let is_pinned = io_ui.pinned_net.as_deref() == Some(iface.interface.as_str());
        let name_prefix = if is_pinned { "★" } else { " " };
        let name_style = if is_pinned {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.fg)
        };
        buf.set_string(net_inner.x + 1, y, badge, badge_style);
        let line = Line::from(vec![
            Span::styled(name_prefix, Style::default().fg(theme.accent)),
            Span::styled(
                format!(
                    "{:<12} {:>6}  ",
                    truncate_ellipsis(&iface.interface, 12),
                    speed
                ),
                name_style,
            ),
            Span::styled(
                format!("↓ {:>10}", format_bit_rate(iface.rx_bytes_per_sec)),
                Style::default().fg(theme.net_rx),
            ),
            Span::styled("  ", Style::default().fg(theme.fg_muted)),
            Span::styled(
                format!("↑ {:>10}", format_bit_rate(iface.tx_bytes_per_sec)),
                Style::default().fg(theme.net_tx),
            ),
        ]);
        buf.set_line(net_inner.x + 5, y, &line, net_inner.width.saturating_sub(6));
        io_ui.net_row_slots[usize::from(y - net_inner.y)] = Some(iface.interface.clone());
        y += 1;
        if y < net_inner.bottom() {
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
                net_inner.x + 1,
                y,
                truncate_ellipsis(&sub, net_inner.width.saturating_sub(2) as usize),
                Style::default().fg(theme.fg_dim),
            );
            io_ui.net_row_slots[usize::from(y - net_inner.y)] = Some(iface.interface.clone());
            y += 1;
        }
        if let Some(ref wifi) = iface.wifi
            && y < net_inner.bottom()
        {
            let wifi_line = build_wifi_interface_line(
                wifi,
                usize::from(net_inner.width.saturating_sub(8)),
                theme,
            );
            buf.set_line(
                net_inner.x + 1,
                y,
                &wifi_line,
                net_inner.width.saturating_sub(2),
            );
            io_ui.net_row_slots[usize::from(y - net_inner.y)] = Some(iface.interface.clone());
            y += 1;
        }
    }
    if io_ui.net_overflow {
        draw_vertical_scrollbar(
            buf,
            chunks[3],
            net_scrollbar.0,
            net_scrollbar.1,
            net_scrollbar.2,
            theme,
        );
    }
}

fn build_wifi_interface_line<'a>(
    wifi: &retch_sysinfo::WifiLinkSnapshot,
    avail: usize,
    theme: &Theme,
) -> Line<'a> {
    let dim = Style::default().fg(theme.fg_dim);
    let muted = Style::default().fg(theme.fg_muted);
    let sig_style = Style::default().fg(wifi_signal_color(wifi, theme));

    let mut spans = vec![Span::styled("      ", dim)];
    if avail == 0 {
        return Line::from(spans);
    }

    let rate_str = match (wifi.rx_bitrate_mbps, wifi.tx_bitrate_mbps) {
        (Some(r), Some(t)) if r.is_finite() && r > 0.0 && t.is_finite() && t > 0.0 => {
            let rs = format_wifi_rate_short(f64::from(r));
            let ts = format_wifi_rate_short(f64::from(t));
            if rs.ends_with('M') && ts.ends_with('M') {
                Some(format!("↓{}/↑{ts}", &rs[..rs.len() - 1]))
            } else {
                Some(format!("↓{rs}/↑{ts}"))
            }
        }
        (Some(r), _) if r.is_finite() && r > 0.0 => {
            Some(format!("↓{}", format_wifi_rate_short(f64::from(r))))
        }
        (_, Some(t)) if t.is_finite() && t > 0.0 => {
            Some(format!("↑{}", format_wifi_rate_short(f64::from(t))))
        }
        _ => None,
    };
    let sig_full = format_wifi_signal_full(wifi);
    let sig_compact = wifi
        .signal_dbm
        .map(|d| format!("{d}dBm"))
        .or_else(|| wifi.signal_pct.map(|p| format!("{p}%")));
    let sig_tiny = wifi
        .signal_pct
        .map(|p| format!("{p}%"))
        .or_else(|| wifi.signal_dbm.map(|d| format!("{d}dBm")));

    let mut tail_spans: Vec<Span<'a>> = Vec::new();
    let mut metrics_w = 0usize;
    let combined_w = match (&rate_str, &sig_full) {
        (Some(r), Some(s)) => r.chars().count() + 3 + s.chars().count(),
        (Some(r), None) => r.chars().count(),
        (None, Some(s)) => s.chars().count(),
        (None, None) => 0,
    };
    if combined_w > 0 && combined_w <= avail {
        if let Some(ref r) = rate_str {
            tail_spans.push(Span::styled(r.clone(), dim));
        }
        if rate_str.is_some() && sig_full.is_some() {
            tail_spans.push(Span::styled(" · ", dim));
        }
        if let Some(ref s) = sig_full {
            tail_spans.push(Span::styled(s.clone(), sig_style));
        }
        metrics_w = combined_w;
    } else if let Some(ref s) = sig_full
        && s.chars().count() <= avail
    {
        tail_spans.push(Span::styled(s.clone(), sig_style));
        metrics_w = s.chars().count();
    } else if let Some(ref s) = sig_compact
        && s.chars().count() <= avail
    {
        tail_spans.push(Span::styled(s.clone(), sig_style));
        metrics_w = s.chars().count();
    } else if let Some(ref s) = sig_tiny
        && s.chars().count() <= avail
    {
        tail_spans.push(Span::styled(s.clone(), sig_style));
        metrics_w = s.chars().count();
    } else if let Some(ref r) = rate_str
        && r.chars().count() <= avail
    {
        tail_spans.push(Span::styled(r.clone(), dim));
        metrics_w = r.chars().count();
    }

    let left_budget = if metrics_w > 0 {
        avail.saturating_sub(metrics_w + 3)
    } else {
        avail
    };
    let ssid = wifi
        .ssid
        .as_deref()
        .map(sanitize_terminal_text)
        .filter(|s| !s.is_empty());
    let std_str = wifi
        .phy_standard
        .as_deref()
        .map(|p| format_wifi_standard(p, wifi.freq_mhz).to_string());
    let band_ch_w = format_wifi_band_short(wifi.freq_mhz, wifi.channel, wifi.channel_width_mhz);
    let band_only = wifi
        .freq_mhz
        .and_then(format_wifi_band_label)
        .map(|s| s.to_string());
    let join_opt = |a: Option<&str>, b: Option<&str>| -> Option<String> {
        match (a, b) {
            (Some(x), Some(y)) => Some(format!("{x} {y}")),
            (Some(x), None) => Some(x.to_string()),
            (None, Some(y)) => Some(y.to_string()),
            (None, None) => None,
        }
    };
    let radio_full = join_opt(std_str.as_deref(), band_ch_w.as_deref());
    let radio_short = join_opt(std_str.as_deref(), band_only.as_deref());

    let mut left_spans: Vec<Span<'a>> = Vec::new();
    if left_budget > 0 {
        if let Some(ref raw_ssid) = ssid {
            let ssid_w = raw_ssid.chars().count();
            let try_pair = |radio: Option<&str>, min_ssid: usize| -> Option<(String, String)> {
                let r = radio?;
                let rw = r.chars().count();
                if left_budget >= min_ssid + 3 + rw {
                    let max_ssid = left_budget - 3 - rw;
                    let shown = if ssid_w <= max_ssid {
                        raw_ssid.clone()
                    } else {
                        truncate_ellipsis(raw_ssid, max_ssid)
                    };
                    Some((shown, r.to_string()))
                } else {
                    None
                }
            };
            if let Some((s_txt, r_txt)) = try_pair(radio_full.as_deref(), 8)
                .or_else(|| try_pair(radio_short.as_deref(), 6))
                .or_else(|| try_pair(std_str.as_deref(), 6))
            {
                left_spans.push(Span::styled(s_txt, muted));
                left_spans.push(Span::styled(" · ", dim));
                left_spans.push(Span::styled(r_txt, dim));
            } else if left_budget >= 4 {
                left_spans.push(Span::styled(
                    truncate_ellipsis(raw_ssid, left_budget),
                    muted,
                ));
            }
        } else {
            let chosen = [
                radio_full.as_deref(),
                radio_short.as_deref(),
                std_str.as_deref(),
            ]
            .into_iter()
            .flatten()
            .find(|s| s.chars().count() <= left_budget);
            if let Some(r_txt) = chosen {
                left_spans.push(Span::styled(r_txt.to_string(), dim));
            }
        }
    }

    let has_left = !left_spans.is_empty();
    let has_tail = !tail_spans.is_empty();
    spans.extend(left_spans);
    if has_left && has_tail {
        spans.push(Span::styled(" · ", dim));
    }
    spans.extend(tail_spans);
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn io_ui_state_cycles_and_toggles_pinned_devices() {
        let mut ui = IoUiState::default();
        assert_eq!(ui.cycle_pinned_net(), None);
        assert_eq!(ui.cycle_pinned_disk(), None);

        ui.net_names = vec!["eth0".to_string(), "wlan0".to_string()];
        assert_eq!(ui.cycle_pinned_net(), Some("eth0"));
        assert_eq!(ui.cycle_pinned_net(), Some("wlan0"));
        assert_eq!(ui.cycle_pinned_net(), None);

        assert_eq!(ui.toggle_pin_net("wlan0".to_string()), Some("wlan0"));
        assert_eq!(ui.toggle_pin_net("wlan0".to_string()), None);

        ui.disk_names = vec!["nvme0n1".to_string(), "sda".to_string()];
        assert_eq!(ui.cycle_pinned_disk(), Some("nvme0n1"));
        assert_eq!(ui.cycle_pinned_disk(), Some("sda"));
        assert_eq!(ui.cycle_pinned_disk(), None);

        assert_eq!(ui.toggle_pin_disk("sda".to_string()), Some("sda"));
        assert_eq!(ui.toggle_pin_disk("sda".to_string()), None);
    }

    #[test]
    fn net_variable_height_window_and_max_scroll_mix_wifi_and_wired() {
        let mut wifi = mk_net("wlan0", true, true, Some(2402), 100, 100);
        wifi.wifi = Some(retch_sysinfo::WifiLinkSnapshot::default());
        let eth0 = mk_net("eth0", true, false, Some(1000), 50, 50);
        let eth1 = mk_net("eth1", false, false, None, 0, 0);
        let nets = vec![&wifi, &eth0, &eth1]; // heights: 3, 2, 2 (total 7)

        // Exact fit at height 7 -> max_scroll 0, all 3 visible.
        assert_eq!(net_max_scroll_offset(&nets, 7), 0);
        assert_eq!(net_window_count(&nets, 0, 7), 3);

        // Height 6: tail [eth0, eth1] (4) fits, [wifi, eth0, eth1] (7) does not -> max_scroll 1.
        assert_eq!(net_max_scroll_offset(&nets, 6), 1);
        assert_eq!(net_window_count(&nets, 0, 6), 2); // wifi(3) + eth0(2) = 5 <= 6
        assert_eq!(net_window_count(&nets, 1, 6), 2); // eth0(2) + eth1(2) = 4 <= 6

        // Height 4: [eth0, eth1] (4) fits exactly -> max_scroll 1.
        assert_eq!(net_max_scroll_offset(&nets, 4), 1);
        assert_eq!(net_window_count(&nets, 0, 4), 1); // wifi(3), cannot fit eth0(2)

        // Height 3: only eth1(2) fits at tail -> max_scroll 2.
        assert_eq!(net_max_scroll_offset(&nets, 3), 2);
        assert_eq!(net_window_count(&nets, 0, 3), 1);
        assert_eq!(net_window_count(&nets, 2, 3), 1);

        // Height 1: still reports 1 entry when non-empty and clamps max_scroll to last entry.
        assert_eq!(net_max_scroll_offset(&nets, 1), 2);
        assert_eq!(net_window_count(&nets, 0, 1), 1);
        assert_eq!(net_window_count(&[], 0, 5), 0);
        assert_eq!(net_max_scroll_offset(&[], 5), 0);
    }

    #[test]
    fn mixed_height_net_scrollbar_keeps_thumb_height_and_advances_monotonically() {
        let mut nets = Vec::new();
        for i in 0..5 {
            let mut iface = mk_net(&format!("wlan{i}"), true, i == 0, Some(2402), 1000, 1000);
            iface.wifi = Some(retch_sysinfo::WifiLinkSnapshot::default());
            nets.push(iface);
        }
        for i in 0..6 {
            nets.push(mk_net(
                &format!("eth{i}"),
                true,
                false,
                Some(1000),
                500,
                500,
            ));
        }

        let mut state = TelemetryState {
            static_hw: std::sync::Arc::new(retch_sysinfo::StaticHardware::detect()),
            snapshot: retch_sysinfo::LiveSnapshot::default(),
            history: crate::history::TelemetryHistory::new(16),
            scroll: crate::history::GraphScroll::new(std::time::Duration::from_secs(1)),
            last_sample_at: Instant::now(),
            sample_interval: std::time::Duration::from_secs(1),
            sample_count: 1,
            paused: false,
            inspected_target: None,
            inspected_detail: None,
            inspected_history: crate::collector::InspectedHistory::default(),
            inspected_env_target: None,
            inspected_env: crate::collector::InspectedEnv::default(),
        };
        state.snapshot.net_io = Some(nets.clone());
        let ordered = ordered_net_interfaces(&nets);
        let area = Rect::new(0, 0, 120, 28);
        let theme = Theme::from_id(crate::ui::theme::ThemeId::CatppuccinMocha, false);
        let mut anims = BarAnimations::default();
        let now = Instant::now();

        let mut io_ui = IoUiState::default();
        let mut buf = Buffer::empty(area);
        render(
            &mut buf, area, &state, 0.0, true, false, &mut io_ui, &mut anims, now, &theme,
        );
        let avail_rows = usize::from(io_ui.net_list_area.height);
        let max_scroll = net_max_scroll_offset(&ordered, avail_rows);
        assert!(max_scroll >= 3);

        let mut thumb_heights = Vec::new();
        let mut thumb_tops = Vec::new();
        for offset in 0..=max_scroll {
            let mut ui = IoUiState {
                net_scroll: offset,
                ..Default::default()
            };
            let mut frame = Buffer::empty(area);
            render(
                &mut frame, area, &state, 0.0, true, false, &mut ui, &mut anims, now, &theme,
            );
            let sb_x = ui.net_list_area.right() - 1;
            let thumbs: Vec<u16> = (ui.net_list_area.y..ui.net_list_area.bottom())
                .filter(|&y| frame[(sb_x, y)].symbol() == "┃")
                .collect();
            assert!(
                !thumbs.is_empty(),
                "expected scrollbar thumb at offset={offset}"
            );
            thumb_heights.push(thumbs.len());
            thumb_tops.push(thumbs[0] - ui.net_list_area.y);
        }

        assert!(
            thumb_heights.windows(2).all(|w| w[0] == w[1]),
            "thumb height must stay constant across mixed-height scroll: {thumb_heights:?}"
        );
        assert_eq!(thumb_tops[0], 0);
        assert_eq!(
            thumb_tops.last().copied().unwrap() + thumb_heights[0] as u16,
            avail_rows as u16
        );
        assert!(
            thumb_tops.windows(2).all(|w| w[0] <= w[1]),
            "thumb top must advance monotonically: {thumb_tops:?}"
        );
        assert!(thumb_tops.first() < thumb_tops.last());
    }
}

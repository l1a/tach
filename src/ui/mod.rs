// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Rendering coordinator combining theme, widgets, and active view.

pub mod theme;
pub mod views;
pub mod widgets;

use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Style};
use retch_sysinfo::SensorCategory;

use crate::collector::TelemetryState;
use crate::format::{format_temp, format_watts, format_wifi_rate_short, format_wifi_standard};
use crate::ui::theme::Theme;
use crate::ui::views::processes::ProcessUiState;
use crate::ui::widgets::chrome::{
    StatusBarHitbox, StatusHints, TabHitbox, render_status_bar, render_tab_bar,
};
use crate::ui::widgets::glow_bar::BarAnimations;

/// Returns a theme-aware severity color for a Wi-Fi link signal reading.
pub(crate) fn wifi_signal_color(wifi: &retch_sysinfo::WifiLinkSnapshot, theme: &Theme) -> Color {
    if let Some(pct) = wifi.signal_pct {
        if pct >= 60 {
            theme.good
        } else if pct >= 35 {
            theme.warn
        } else {
            theme.crit
        }
    } else if let Some(dbm) = wifi.signal_dbm {
        if dbm >= -65 {
            theme.good
        } else if dbm >= -78 {
            theme.warn
        } else {
            theme.crit
        }
    } else {
        theme.fg_muted
    }
}

/// Formats Wi-Fi signal strength with raw dBm and percentage when available (`-48 dBm (100%)`).
pub(crate) fn format_wifi_signal_full(wifi: &retch_sysinfo::WifiLinkSnapshot) -> Option<String> {
    match (wifi.signal_dbm, wifi.signal_pct) {
        (Some(dbm), Some(pct)) => Some(format!("{dbm} dBm ({pct}%)")),
        (Some(dbm), None) => Some(format!("{dbm} dBm")),
        (None, Some(pct)) => Some(format!("{pct}%")),
        (None, None) => None,
    }
}

/// Picks the Wi-Fi interface (if any) to summarize in compact `Net` / `Network` wave headers.
///
/// Pinning a wired or VPN interface suppresses the Wi-Fi readout; an active physical wired NIC
/// (one reporting a link speed without Wi-Fi metadata) also suppresses it.
pub(crate) fn select_header_wifi<'a>(
    nets: &'a [retch_sysinfo::NetIoSnapshot],
    pinned_net: Option<&str>,
) -> Option<&'a retch_sysinfo::NetIoSnapshot> {
    if let Some(pin) = pinned_net
        && !pin.eq_ignore_ascii_case("all")
        && let Some(pinned_iface) = nets.iter().find(|n| n.interface == pin)
    {
        return pinned_iface.wifi.is_some().then_some(pinned_iface);
    }
    if let Some(active_wifi) = nets.iter().find(|n| n.is_active && n.wifi.is_some()) {
        return Some(active_wifi);
    }
    if nets
        .iter()
        .any(|n| n.is_active && n.link_speed_mbps.is_some() && n.wifi.is_none())
    {
        return None;
    }
    views::io::ordered_net_interfaces(nets)
        .into_iter()
        .find(|n| n.is_up && n.wifi.is_some())
}

/// Builds width-adaptive right-aligned Wi-Fi header spans (**omitting SSID**) fitting `max_width`.
pub(crate) fn build_wifi_header_spans(
    iface: &retch_sysinfo::NetIoSnapshot,
    max_width: usize,
    theme: &Theme,
) -> Vec<(String, Color)> {
    let Some(wifi) = iface.wifi.as_ref() else {
        return Vec::new();
    };
    let sig_color = wifi_signal_color(wifi, theme);
    let std_str = wifi
        .phy_standard
        .as_deref()
        .map(|p| format_wifi_standard(p, wifi.freq_mhz).to_string());
    let sig_full = format_wifi_signal_full(wifi);
    let sig_compact = wifi
        .signal_dbm
        .map(|d| format!("{d}dBm"))
        .or_else(|| wifi.signal_pct.map(|p| format!("{p}%")));
    let sig_tiny = wifi
        .signal_pct
        .map(|p| format!("{p}%"))
        .or_else(|| wifi.signal_dbm.map(|d| format!("{d}dBm")));
    let rate_mbps = match (wifi.rx_bitrate_mbps, wifi.tx_bitrate_mbps) {
        (Some(r), Some(t)) if r.is_finite() && t.is_finite() => Some(f64::from(r.max(t))),
        (Some(r), _) if r.is_finite() => Some(f64::from(r)),
        (_, Some(t)) if t.is_finite() => Some(f64::from(t)),
        _ => iface.link_speed_mbps.map(|m| m as f64),
    };
    let speed = rate_mbps
        .map(format_wifi_rate_short)
        .filter(|s| !s.is_empty());

    let spans_len =
        |spans: &[(String, Color)]| -> usize { spans.iter().map(|(s, _)| s.chars().count()).sum() };
    let join_sep = |parts: Vec<(String, Color)>, sep: &str| -> Vec<(String, Color)> {
        let mut out = Vec::with_capacity(parts.len() * 2);
        for (idx, part) in parts.into_iter().enumerate() {
            if idx > 0 {
                out.push((sep.to_string(), theme.fg_dim));
            }
            out.push(part);
        }
        out
    };

    let mut tier1_parts = Vec::with_capacity(3);
    if let Some(ref s) = std_str {
        tier1_parts.push((s.clone(), theme.fg_muted));
    }
    if let Some(ref s) = sig_full {
        tier1_parts.push((s.clone(), sig_color));
    }
    if let Some(ref s) = speed {
        tier1_parts.push((s.clone(), theme.fg_muted));
    }
    let tier1 = join_sep(tier1_parts, " · ");

    let mut tier2_parts = Vec::with_capacity(2);
    if let Some(ref s) = sig_full {
        tier2_parts.push((s.clone(), sig_color));
    }
    if let Some(ref s) = speed {
        tier2_parts.push((s.clone(), theme.fg_muted));
    }
    let tier2 = join_sep(tier2_parts, " · ");

    let tier3 = sig_full
        .into_iter()
        .map(|s| (s, sig_color))
        .collect::<Vec<_>>();

    let mut tier4_parts = Vec::with_capacity(2);
    if let Some(ref s) = sig_compact {
        tier4_parts.push((s.clone(), sig_color));
    }
    if let Some(ref s) = speed {
        tier4_parts.push((s.clone(), theme.fg_muted));
    }
    let tier4 = join_sep(tier4_parts, " ");

    let tier5 = sig_compact
        .into_iter()
        .map(|s| (s, sig_color))
        .collect::<Vec<_>>();
    let tier6 = sig_tiny
        .into_iter()
        .map(|s| (s, sig_color))
        .collect::<Vec<_>>();

    for tier in [tier1, tier2, tier3, tier4, tier5, tier6] {
        if !tier.is_empty() && spans_len(&tier) <= max_width {
            return tier;
        }
    }
    Vec::new()
}

/// Returns a theme-aware severity color for a PSI stall percentage.
pub(crate) fn psi_severity_color(avg10: f32, theme: &Theme) -> Color {
    if !avg10.is_finite() {
        return theme.fg_muted;
    }
    if avg10 >= 25.0 {
        theme.crit
    } else if avg10 >= 5.0 {
        theme.warn
    } else {
        theme.good
    }
}

/// Builds right-aligned header spans for a PSI readout (`psi(10s) 1.2%` or
/// `psi(10/60/300s) 1.2/0.5/0.2%`), coloring each window independently by severity.
pub(crate) fn build_psi_header_spans(
    avg: &retch_sysinfo::PsiAverages,
    triplet: bool,
    theme: &Theme,
) -> Vec<(String, Color)> {
    let clean = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
    if !triplet {
        return vec![
            ("psi(10s) ".to_string(), theme.fg),
            (
                format!("{:.1}%", clean(avg.avg10)),
                psi_severity_color(avg.avg10, theme),
            ),
        ];
    }
    vec![
        ("psi(10/60/300s) ".to_string(), theme.fg),
        (
            format!("{:.1}", clean(avg.avg10)),
            psi_severity_color(avg.avg10, theme),
        ),
        ("/".to_string(), theme.fg),
        (
            format!("{:.1}", clean(avg.avg60)),
            psi_severity_color(avg.avg60, theme),
        ),
        ("/".to_string(), theme.fg),
        (
            format!("{:.1}%", clean(avg.avg300)),
            psi_severity_color(avg.avg300, theme),
        ),
    ]
}

/// Mutable view state held by the UI thread across frames.
#[derive(Debug, Default)]
pub struct UiState {
    pub active_tab: usize,
    pub mirrored: bool,
    pub irix_mode: bool,
    pub eco_mode: bool,
    pub overview_gpu_pin: Option<String>,
    pub overview_gpu: views::dashboard::OverviewGpuState,
    pub overview_ui: views::dashboard::OverviewUiState,
    pub cpu_ui: views::cpu::CpuUiState,
    pub show_help: bool,
    pub sensors_scroll: usize,
    pub gpu_ui: views::gpu::GpuUiState,
    pub io_ui: views::io::IoUiState,
    pub proc_ui: ProcessUiState,
    pub bar_anims: BarAnimations,
    pub tab_hitboxes: Vec<TabHitbox>,
    pub status_hitboxes: Vec<StatusBarHitbox>,
    pub last_row_click: Option<(usize, usize, Instant)>,
    pub toast: Option<(String, Instant)>,
    pub pending_osc52: Option<String>,
}

/// Renders one complete frame of `tach` into `buf`.
pub fn render_frame(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    ui: &mut UiState,
    theme: &Theme,
    now: Instant,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    if !theme.no_color {
        let bg = Style::default().bg(theme.bg).fg(theme.fg);
        for y in area.y..area.bottom() {
            for x in area.x..area.right() {
                buf[(x, y)].set_style(bg);
            }
        }
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2), // Tab bar
            Constraint::Min(1),    // Main content
            Constraint::Length(1), // Status bar
        ])
        .split(area);

    let pill = build_right_pill(state, theme, area.width);
    ui.tab_hitboxes = render_tab_bar(buf, chunks[0], ui.active_tab, &pill, theme);

    ui.bar_anims.set_instant(ui.eco_mode);
    let frac = if ui.eco_mode {
        0.0
    } else {
        state.scroll.fraction_at(now)
    };
    let content = chunks[1];

    match ui.active_tab {
        0 => views::dashboard::render(
            buf,
            content,
            state,
            frac,
            ui.mirrored,
            ui.irix_mode,
            ui.eco_mode,
            ui.overview_gpu_pin.as_deref(),
            &mut ui.overview_gpu,
            &mut ui.overview_ui,
            ui.io_ui.pinned_net.as_deref(),
            ui.io_ui.pinned_disk.as_deref(),
            &mut ui.bar_anims,
            now,
            theme,
        ),
        1 => views::cpu::render(
            buf,
            content,
            state,
            frac,
            ui.irix_mode,
            &mut ui.cpu_ui,
            &mut ui.bar_anims,
            now,
            theme,
        ),
        2 => views::gpu::render(
            buf,
            content,
            state,
            frac,
            ui.irix_mode,
            &mut ui.gpu_ui,
            &mut ui.bar_anims,
            now,
            theme,
        ),
        3 => views::io::render(
            buf,
            content,
            state,
            frac,
            ui.mirrored,
            ui.eco_mode,
            &mut ui.io_ui,
            &mut ui.bar_anims,
            now,
            theme,
        ),
        4 => {
            let procs = state.snapshot.processes.as_deref().unwrap_or(&[]);
            let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
            views::processes::render(
                buf,
                content,
                procs,
                gpus,
                state.logical_cores(),
                ui.irix_mode,
                state.inspected_detail.as_ref(),
                state.inspected_target,
                Some(&state.inspected_history),
                &state.inspected_env,
                state.inspected_env_target,
                &mut ui.proc_ui,
                &mut ui.bar_anims,
                now,
                theme,
            );
        }
        5 => views::sensors::render(
            buf,
            content,
            state,
            &mut ui.sensors_scroll,
            &mut ui.bar_anims,
            now,
            theme,
        ),
        _ => {}
    }

    if ui.show_help {
        let help_ctx = views::help::HelpContext {
            active_tab: ui.active_tab,
            multi_gpu: state.snapshot.gpus.as_deref().is_some_and(|g| g.len() > 1),
            overview_gpu_pinned: ui.overview_gpu_pin.is_some(),
            gpu_has_processes: ui.gpu_ui.has_processes(),
            show_inspector: ui.proc_ui.show_inspector,
            show_env: ui.proc_ui.show_env,
            tree_foldable: ui.proc_ui.tree_view && ui.proc_ui.filter.trim().is_empty(),
        };
        views::help::render_help_modal(buf, area, &help_ctx, theme);
    }

    const COMMON_TAIL: &[(&str, &str)] = &[("?", "Help"), ("q", "Quit")];
    let env_reveal_hints: &[(&str, &str)] = if ui.proc_ui.reveal_env_secrets {
        &[
            ("Esc/i", "Close"),
            ("e", "Hide Env"),
            ("v", "Mask"),
            ("↑/↓", "Scroll"),
            ("/", "Filter"),
        ]
    } else {
        &[
            ("Esc/i", "Close"),
            ("e", "Hide Env"),
            ("v", "Reveal"),
            ("↑/↓", "Scroll"),
            ("/", "Filter"),
        ]
    };
    let hints = if ui.show_help {
        StatusHints {
            primary: &[("Esc/?/h/q", "Close")],
            extra: &[],
            tail: &[],
        }
    } else if ui.proc_ui.signal_modal.is_some() {
        StatusHints {
            primary: &[
                ("↑/↓ j/k", "Signal"),
                ("Enter", "Send"),
                ("Esc/q", "Cancel"),
            ],
            extra: &[],
            tail: &[],
        }
    } else if ui.active_tab == 4
        && (ui.proc_ui.filter_active
            || (ui.proc_ui.show_inspector && ui.proc_ui.inspector_filter_active))
    {
        StatusHints {
            primary: &[("Enter", "Keep"), ("Backspace", "Del"), ("Esc", "Clear")],
            extra: &[],
            tail: &[],
        }
    } else {
        match ui.active_tab {
            0 if state.snapshot.gpus.as_deref().is_some_and(|g| g.len() > 1) => StatusHints {
                primary: &[
                    ("m", "Mirror"),
                    ("G", "GPU"),
                    ("I", "CPU%"),
                    ("Space", "Pause"),
                ],
                extra: &[
                    ("+/-", "Rate"),
                    ("r", "Refresh"),
                    ("T", "Theme"),
                    ("Enter", "Procs"),
                    ("E", "Eco"),
                ],
                tail: COMMON_TAIL,
            },
            0 => StatusHints {
                primary: &[
                    ("m", "Mirror"),
                    ("I", "CPU%"),
                    ("Space", "Pause"),
                    ("+/-", "Rate"),
                ],
                extra: &[
                    ("r", "Refresh"),
                    ("T", "Theme"),
                    ("Enter", "Procs"),
                    ("E", "Eco"),
                ],
                tail: COMMON_TAIL,
            },
            1 => StatusHints {
                primary: &[
                    ("I", "CPU%"),
                    ("Enter", "Procs"),
                    ("Space", "Pause"),
                    ("r", "Refresh"),
                ],
                extra: &[("+/-", "Rate"), ("T", "Theme"), ("E", "Eco")],
                tail: COMMON_TAIL,
            },
            2 if ui.gpu_ui.has_processes() => StatusHints {
                primary: &[
                    ("↑/↓", "Proc"),
                    ("s/R", "Sort"),
                    ("Enter", "Inspect"),
                    ("I", "CPU%"),
                ],
                extra: &[
                    ("Space", "Pause"),
                    ("+/-", "Rate"),
                    ("r", "Refresh"),
                    ("T", "Theme"),
                    ("E", "Eco"),
                ],
                tail: COMMON_TAIL,
            },
            2 => StatusHints {
                primary: &[
                    ("Space", "Pause"),
                    ("+/-", "Rate"),
                    ("r", "Refresh"),
                    ("T", "Theme"),
                ],
                extra: &[("I", "CPU%"), ("E", "Eco")],
                tail: COMMON_TAIL,
            },
            3 if ui.io_ui.overflow_count() >= 2 => StatusHints {
                primary: &[
                    ("↑/↓", "Scroll"),
                    ("←/→", "Pane"),
                    ("n/d", "Pin"),
                    ("m", "Mirror"),
                ],
                extra: &[
                    ("Space", "Pause"),
                    ("+/-", "Rate"),
                    ("r", "Refresh"),
                    ("T", "Theme"),
                    ("E", "Eco"),
                ],
                tail: COMMON_TAIL,
            },
            3 if ui.io_ui.overflow_count() == 1 => StatusHints {
                primary: &[
                    ("↑/↓", "Scroll"),
                    ("n/d", "Pin"),
                    ("m", "Mirror"),
                    ("Space", "Pause"),
                ],
                extra: &[
                    ("+/-", "Rate"),
                    ("r", "Refresh"),
                    ("T", "Theme"),
                    ("E", "Eco"),
                ],
                tail: COMMON_TAIL,
            },
            3 => StatusHints {
                primary: &[
                    ("n/d", "Pin"),
                    ("m", "Mirror"),
                    ("Space", "Pause"),
                    ("+/-", "Rate"),
                ],
                extra: &[("r", "Refresh"), ("T", "Theme"), ("E", "Eco")],
                tail: COMMON_TAIL,
            },
            4 if ui.proc_ui.show_inspector && ui.proc_ui.show_env => StatusHints {
                primary: env_reveal_hints,
                extra: &[
                    ("←/→", "Proc"),
                    ("s/r", "Sort"),
                    ("I", "CPU%"),
                    ("y", "Copy"),
                    ("K", "Sig"),
                ],
                tail: COMMON_TAIL,
            },
            4 if ui.proc_ui.show_inspector => StatusHints {
                primary: &[
                    ("Esc/i", "Close"),
                    ("↑/↓", "Scroll"),
                    ("←/→", "Proc"),
                    ("I", "CPU%"),
                    ("e", "Env"),
                ],
                extra: &[
                    ("/", "Filter"),
                    ("s/r", "Sort"),
                    ("y", "Copy"),
                    ("K", "Sig"),
                ],
                tail: COMMON_TAIL,
            },
            4 if ui.proc_ui.tree_view && ui.proc_ui.filter.trim().is_empty() => StatusHints {
                primary: &[
                    ("/", "Filter"),
                    ("t", "Flat"),
                    ("z/Z", "Fold"),
                    ("s/r", "Sort"),
                    ("I", "CPU%"),
                    ("i", "Info"),
                ],
                extra: &[
                    ("K", "Signal"),
                    ("Space", "Pause"),
                    ("+/-", "Rate"),
                    ("T", "Theme"),
                    ("E", "Eco"),
                ],
                tail: COMMON_TAIL,
            },
            4 => StatusHints {
                primary: &[
                    ("/", "Filter"),
                    ("t", "Tree"),
                    ("s/r", "Sort"),
                    ("I", "CPU%"),
                    ("i", "Info"),
                    ("K", "Sig"),
                ],
                extra: &[
                    ("Space", "Pause"),
                    ("+/-", "Rate"),
                    ("T", "Theme"),
                    ("E", "Eco"),
                ],
                tail: COMMON_TAIL,
            },
            5 => StatusHints {
                primary: &[
                    ("↑/↓ j/k", "Scroll"),
                    ("Space", "Pause"),
                    ("+/-", "Rate"),
                    ("r", "Refresh"),
                ],
                extra: &[("T", "Theme"), ("E", "Eco")],
                tail: COMMON_TAIL,
            },
            _ => StatusHints {
                primary: &[
                    ("Space", "Pause"),
                    ("+/-", "Rate"),
                    ("r", "Refresh"),
                    ("T", "Theme"),
                ],
                extra: &[],
                tail: COMMON_TAIL,
            },
        }
    };
    let active_toast = ui.toast.as_ref().and_then(|(msg, until)| {
        if now < *until {
            Some(msg.as_str())
        } else {
            None
        }
    });
    let chips = [
        ("PAUSED", state.paused),
        ("ECO", ui.eco_mode),
        (
            "IRIX",
            ui.irix_mode && matches!(ui.active_tab, 0 | 1 | 2 | 4),
        ),
        ("STACKED", !ui.mirrored && matches!(ui.active_tab, 0 | 3)),
        ("NO-COLOR", theme.no_color),
    ];
    ui.status_hitboxes = render_status_bar(buf, chunks[2], &hints, &chips, active_toast, theme);
}

fn build_right_pill(state: &TelemetryState, theme: &Theme, width: u16) -> String {
    if width < 84 {
        return String::new();
    }
    let mut parts = Vec::new();
    if let Some(ref sensors) = state.snapshot.sensors {
        if let Some(cpu_t) = sensors
            .temperatures
            .iter()
            .find(|t| t.category == SensorCategory::Cpu)
        {
            parts.push(format_temp(cpu_t.temp_c));
        }
        if width >= 96
            && let Some(pwr) = sensors.power.iter().find(|p| {
                p.source.contains("rapl") || p.label.to_ascii_lowercase().contains("package")
            })
        {
            parts.push(format_watts(pwr.watts));
        }
    }
    let ms = state.sample_interval.as_millis();
    if state.paused {
        parts.push("PAUSED".to_string());
    } else {
        parts.push(format!("{ms}ms"));
    }
    if width >= 112 {
        parts.push(theme.display_name().to_string());
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collector::{TelemetryState, record_history};
    use crate::history::TelemetryHistory;
    use crate::ui::theme::ThemeId;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use retch_sysinfo::{LiveCollector, LiveMask, StaticHardware};
    use std::sync::Arc;
    use std::time::Duration;

    fn sample_state() -> TelemetryState {
        let mut collector = LiveCollector::new();
        let _ = collector.sample_masked(LiveMask::ALL);
        let snap = collector.sample_masked(LiveMask::ALL);
        let mut history = TelemetryHistory::new(60);
        record_history(&mut history, &snap);
        TelemetryState {
            static_hw: Arc::new(StaticHardware::detect()),
            snapshot: snap,
            history,
            scroll: crate::history::GraphScroll::new(Duration::from_secs(1)),
            last_sample_at: Instant::now(),
            sample_interval: Duration::from_secs(1),
            sample_count: 2,
            paused: false,
            inspected_target: None,
            inspected_detail: None,
            inspected_history: crate::collector::InspectedHistory::new(),
            inspected_env_target: None,
            inspected_env: crate::collector::InspectedEnv::Closed,
        }
    }

    #[test]
    fn all_tabs_and_modals_render_cleanly_across_sizes() {
        let state = sample_state();
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let sizes = [(80u16, 24u16), (120, 36), (200, 55)];

        for (w, h) in sizes {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut ui = UiState {
                mirrored: true,
                ..Default::default()
            };
            for tab in 0..6 {
                ui.active_tab = tab;
                terminal
                    .draw(|frame| {
                        let area = frame.area();
                        render_frame(
                            frame.buffer_mut(),
                            area,
                            &state,
                            &mut ui,
                            &theme,
                            Instant::now(),
                        );
                    })
                    .unwrap();
                let rendered: String = terminal
                    .backend()
                    .buffer()
                    .content()
                    .iter()
                    .map(|c| c.symbol())
                    .collect();
                assert!(
                    rendered.contains("tach"),
                    "missing brand on tab {tab} {w}x{h}"
                );
                for title in crate::ui::widgets::chrome::TAB_TITLES {
                    assert!(
                        rendered.contains(title),
                        "missing tab label {title:?} at {w}x{h}"
                    );
                }
            }

            // Help modal & Signal modal on Processes tab.
            ui.active_tab = 4;
            ui.show_help = true;
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    render_frame(
                        frame.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();

            ui.show_help = false;
            ui.proc_ui.show_inspector = true;
            ui.proc_ui.signal_modal = Some((1234, 5678, "testproc".to_string(), 0));
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    render_frame(
                        frame.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
        }
    }

    #[test]
    fn overview_memory_legend_and_swap_match_bar_colors() {
        let mut state = sample_state();
        if let Some(ref mut mem) = state.snapshot.memory {
            mem.total_bytes = 16 * 1024 * 1024 * 1024;
            mem.used_bytes = 4 * 1024 * 1024 * 1024;
            mem.buffers_bytes = Some(1024 * 1024 * 1024);
            mem.cached_bytes = Some(2 * 1024 * 1024 * 1024);
            mem.slab_reclaimable_bytes = Some(512 * 1024 * 1024);
            mem.app_bytes = None;
            mem.wired_bytes = None;
            mem.compressed_bytes = None;
            mem.swap_total_bytes = 4 * 1024 * 1024 * 1024;
            mem.swap_used_bytes = 2 * 1024 * 1024 * 1024;
        }
        // Use Gruvbox where `mem_zram` (#83a598) differs from `net_rx` (#8ec07c).
        let theme = Theme::from_id(ThemeId::Gruvbox, false);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let mut ui = UiState {
            active_tab: 0,
            mirrored: true,
            ..Default::default()
        };
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        let row_text = |y: u16| -> String { (0..120).map(|x| buf[(x, y)].symbol()).collect() };

        let bar_y = (0..40)
            .find(|&y| {
                let t = row_text(y);
                t.contains("▎ Memory ")
            })
            .expect("memory header not found")
            + 1;
        let mem_line = row_text(bar_y);
        assert!(
            (0..60)
                .any(|x| buf[(x, bar_y)].symbol() == "▃" && buf[(x, bar_y)].fg == theme.mem_active),
            "expected ▃ filled memory bar cells in mem_active color, got: {mem_line}"
        );
        assert!(
            (0..60).any(|x| buf[(x, bar_y)].symbol() == "▃" && buf[(x, bar_y)].fg == theme.rule),
            "expected ▃ recessed memory bar track cells in rule color, got: {mem_line}"
        );
        let legend_y = (0..40)
            .find(|&y| {
                let t = row_text(y);
                t.contains("act ")
                    && t.contains("buf ")
                    && t.contains("cache ")
                    && t.contains("slab ")
            })
            .expect("memory legend row not found");
        let legend = row_text(legend_y);
        assert!(
            legend_y >= bar_y + 2,
            "expected blank separation row between memory bar ({bar_y}) and legend ({legend_y})"
        );
        for (marker, expected) in [
            (" act ", theme.mem_active),
            (" buf ", theme.mem_buffers),
            (" cache ", theme.mem_cached),
            (" slab ", theme.mem_slab),
        ] {
            let byte_idx = legend.find(marker).expect("legend marker missing");
            let char_idx = legend[..byte_idx].chars().count() as u16;
            assert!(char_idx > 0, "expected swatch before {marker:?}");
            assert_eq!(
                buf[(char_idx - 1, legend_y)].symbol(),
                "■",
                "expected compact ■ swatch before {marker:?}"
            );
            assert_eq!(
                buf[(char_idx - 1, legend_y)].fg,
                expected,
                "swatch before {marker:?} color mismatch"
            );
        }

        let swap_y = (0..40)
            .find(|&y| row_text(y).contains("Swap"))
            .expect("swap row not found");
        let total_swap_cols = (0..60)
            .filter(|&x| buf[(x, swap_y)].symbol() == "▃")
            .count();
        let bar_cols: Vec<u16> = (0..60)
            .filter(|&x| buf[(x, swap_y)].symbol() == "▃" && buf[(x, swap_y)].fg != theme.rule)
            .collect();
        assert!(!bar_cols.is_empty(), "expected filled swap bar cells");
        let exact = (0.50 * total_swap_cols as f32).max(1.0);
        let t0 = 0.55 * (0.5 / exact);
        assert_eq!(
            buf[(bar_cols[0], swap_y)].fg,
            theme.mem_zram_ramp.sample_smooth(t0)
        );
        assert_ne!(
            buf[(bar_cols[0], swap_y)].fg,
            theme.net_rx_ramp.sample_smooth(t0)
        );
    }

    #[test]
    fn overview_memory_macos_vm_breakdown_and_windows_minimal_render_cleanly() {
        let mut state = sample_state();
        let gib = 1024u64 * 1024 * 1024;
        if let Some(ref mut mem) = state.snapshot.memory {
            mem.total_bytes = 18 * gib;
            mem.used_bytes = 9 * gib;
            mem.buffers_bytes = None;
            mem.slab_reclaimable_bytes = None;
            mem.shared_bytes = None;
            mem.app_bytes = Some(6 * gib);
            mem.wired_bytes = Some(1536 * 1024 * 1024);
            mem.compressed_bytes = Some(1536 * 1024 * 1024);
            mem.cached_bytes = Some(8 * gib);
        }
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut wide = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let mut ui = UiState {
            active_tab: 0,
            mirrored: true,
            ..Default::default()
        };
        wide.draw(|frame| {
            let area = frame.area();
            render_frame(
                frame.buffer_mut(),
                area,
                &state,
                &mut ui,
                &theme,
                Instant::now(),
            );
        })
        .unwrap();
        let buf = wide.backend().buffer();
        let row_text = |y: u16| -> String { (0..120).map(|x| buf[(x, y)].symbol()).collect() };
        let bar_y = (0..40)
            .find(|&y| row_text(y).contains("▎ Memory "))
            .expect("memory header not found")
            + 1;
        assert!((0..60).any(|x| buf[(x, bar_y)].fg == theme.mem_active));
        assert!((0..60).any(|x| buf[(x, bar_y)].fg == theme.mem_buffers));
        assert!((0..60).any(|x| buf[(x, bar_y)].fg == theme.mem_slab));
        assert!((0..60).any(|x| buf[(x, bar_y)].fg == theme.mem_cached));

        let legend_y = (0..40)
            .find(|&y| {
                let t = row_text(y);
                t.contains("app ")
                    && t.contains("wired ")
                    && t.contains("comp ")
                    && t.contains("cache ")
            })
            .expect("macOS memory legend row not found");
        let legend = row_text(legend_y);
        assert!(!legend.contains("buf "));
        assert!(!legend.contains("slab "));
        for (marker, expected) in [
            (" app ", theme.mem_active),
            (" wired ", theme.mem_buffers),
            (" comp ", theme.mem_slab),
            (" cache ", theme.mem_cached),
        ] {
            let byte_idx = legend.find(marker).expect("macOS legend marker missing");
            let char_idx = legend[..byte_idx].chars().count() as u16;
            assert_eq!(buf[(char_idx - 1, legend_y)].symbol(), "■");
            assert_eq!(buf[(char_idx - 1, legend_y)].fg, expected);
        }

        // Narrow 80x24 fits all 4 compact macOS labels unclipped without buf/slab.
        let mut narrow = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut narrow_ui = UiState {
            active_tab: 0,
            mirrored: true,
            ..Default::default()
        };
        narrow
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut narrow_ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        let narrow_buf = narrow.backend().buffer();
        let narrow_text: String = (0..24)
            .map(|y| {
                (0..40)
                    .map(|x| narrow_buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        for lbl in ["app ", "wir ", "cmp ", "cch "] {
            assert!(
                narrow_text.contains(lbl),
                "missing compact macOS label {lbl:?} in:\n{narrow_text}"
            );
        }
        assert!(!narrow_text.contains("buf "));
        assert!(!narrow_text.contains("slab "));

        // Windows/minimal memory fixture shows only `act`.
        if let Some(ref mut mem) = state.snapshot.memory {
            mem.app_bytes = None;
            mem.wired_bytes = None;
            mem.compressed_bytes = None;
            mem.cached_bytes = None;
            mem.buffers_bytes = None;
            mem.slab_reclaimable_bytes = None;
            mem.active_bytes = None;
            mem.inactive_bytes = None;
            mem.shared_bytes = None;
        }
        let mut win_term = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let mut win_ui = UiState {
            active_tab: 0,
            mirrored: true,
            ..Default::default()
        };
        win_term
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut win_ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        let win_buf = win_term.backend().buffer();
        let win_mem: String = (0..40)
            .map(|y| {
                (0..60)
                    .map(|x| win_buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(win_mem.contains("■ act "));
        for absent in ["buf ", "cache ", "slab ", "wired ", "comp "] {
            assert!(
                !win_mem.contains(absent),
                "unexpected {absent:?} in minimal memory view:\n{win_mem}"
            );
        }
    }

    #[test]
    fn cpu_breakdown_adapts_for_linux_macos_and_windows() {
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let render_tab = |state: &TelemetryState, tab: usize| -> String {
            let mut term = Terminal::new(TestBackend::new(120, 36)).unwrap();
            let mut ui = UiState {
                active_tab: tab,
                mirrored: true,
                ..Default::default()
            };
            term.draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
            (0..36)
                .map(|y| {
                    (0..120)
                        .map(|x| term.backend().buffer()[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };

        let cpu_header_of = |rendered: &str| -> String {
            rendered
                .lines()
                .find(|l| l.contains("▎ CPU "))
                .expect("CPU header missing")
                .to_string()
        };
        let breakdown_of = |rendered: &str| -> String {
            rendered
                .lines()
                .skip_while(|l| !l.contains("▎ Breakdown"))
                .take_while(|l| !l.contains("▎ Cores"))
                .collect::<Vec<_>>()
                .join("\n")
        };

        // 1. Linux: user+nice folded into User/usr, irq+softirq folded into IRQ, 2x3 grid.
        let mut linux_state = sample_state();
        if let Some(ref mut cpu) = linux_state.snapshot.cpu {
            cpu.total = retch_sysinfo::CpuUsage::default();
            cpu.total.total_pct = 45.0;
            cpu.total.user_pct = Some(20.0);
            cpu.total.nice_pct = Some(5.0);
            cpu.total.system_pct = Some(10.0);
            cpu.total.iowait_pct = Some(4.0);
            cpu.total.irq_pct = Some(2.0);
            cpu.total.softirq_pct = Some(3.0);
            cpu.total.steal_pct = Some(1.0);
            cpu.total.idle_pct = 55.0;
        }
        let lx_ov = cpu_header_of(&render_tab(&linux_state, 0));
        assert!(lx_ov.contains("usr 25%"), "got:\n{lx_ov}");
        assert!(lx_ov.contains("sys 10%"), "got:\n{lx_ov}");
        assert!(lx_ov.contains("io 4%"), "got:\n{lx_ov}");
        let lx_cpu = breakdown_of(&render_tab(&linux_state, 1));
        for needle in [
            "User  ", "25.0%", "System", "10.0%", "IOWait", "4.0%", "IRQ   ", "5.0%", "Steal ",
            "1.0%", "Idle  ", "55.0%",
        ] {
            assert!(
                lx_cpu.contains(needle),
                "missing {needle:?} in Linux CPU Breakdown:\n{lx_cpu}"
            );
        }
        assert!(!lx_cpu.contains("Nice  "));

        // 2. macOS: omit `io`, 2x2 User/Nice/System/Idle grid.
        let mut mac_state = sample_state();
        if let Some(ref mut cpu) = mac_state.snapshot.cpu {
            cpu.total = retch_sysinfo::CpuUsage::default();
            cpu.total.total_pct = 46.0;
            cpu.total.user_pct = Some(30.0);
            cpu.total.nice_pct = Some(4.0);
            cpu.total.system_pct = Some(12.0);
            cpu.total.idle_pct = 54.0;
        }
        let mac_ov = cpu_header_of(&render_tab(&mac_state, 0));
        assert!(mac_ov.contains("usr 34%"), "got:\n{mac_ov}");
        assert!(mac_ov.contains("sys 12%"), "got:\n{mac_ov}");
        assert!(
            !mac_ov.contains("io "),
            "unexpected io on macOS Overview CPU header:\n{mac_ov}"
        );
        let mac_cpu = breakdown_of(&render_tab(&mac_state, 1));
        for needle in [
            "User  ", "30.0%", "Nice  ", "4.0%", "System", "12.0%", "Idle  ", "54.0%",
        ] {
            assert!(
                mac_cpu.contains(needle),
                "missing {needle:?} in macOS CPU Breakdown:\n{mac_cpu}"
            );
        }
        for absent in ["IOWait", "IRQ   ", "Steal "] {
            assert!(
                !mac_cpu.contains(absent),
                "unexpected {absent:?} in macOS CPU Breakdown:\n{mac_cpu}"
            );
        }

        // 3. Windows NT: omit io/nice/steal, show irq, 2x2 User/System/IRQ/Idle grid.
        let mut win_nt_state = sample_state();
        if let Some(ref mut cpu) = win_nt_state.snapshot.cpu {
            cpu.total = retch_sysinfo::CpuUsage::default();
            cpu.total.total_pct = 42.0;
            cpu.total.user_pct = Some(25.0);
            cpu.total.system_pct = Some(12.0);
            cpu.total.irq_pct = Some(2.0);
            cpu.total.softirq_pct = Some(3.0);
            cpu.total.idle_pct = 58.0;
        }
        let win_nt_ov = cpu_header_of(&render_tab(&win_nt_state, 0));
        for needle in ["usr 25%", "sys 12%", "irq 5%"] {
            assert!(
                win_nt_ov.contains(needle),
                "missing {needle:?} in Windows NT CPU header: {win_nt_ov:?}"
            );
        }
        assert!(
            !win_nt_ov.contains("io "),
            "unexpected io in Windows NT CPU header: {win_nt_ov:?}"
        );
        let win_nt_cpu = breakdown_of(&render_tab(&win_nt_state, 1));
        for needle in [
            "User  ", "25.0%", "System", "12.0%", "IRQ   ", "5.0%", "Idle  ", "58.0%",
        ] {
            assert!(
                win_nt_cpu.contains(needle),
                "missing {needle:?} in Windows NT CPU Breakdown:\n{win_nt_cpu}"
            );
        }
        for absent in ["IOWait", "Steal ", "Nice  ", "Busy  "] {
            assert!(
                !win_nt_cpu.contains(absent),
                "unexpected {absent:?} in Windows NT CPU Breakdown:\n{win_nt_cpu}"
            );
        }

        // 4. Minimal fallback: omit usr/sys/io/irq on Overview, 2x1 Busy/Idle grid.
        let mut min_state = sample_state();
        if let Some(ref mut cpu) = min_state.snapshot.cpu {
            cpu.total = retch_sysinfo::CpuUsage::default();
            cpu.total.total_pct = 42.0;
            cpu.total.idle_pct = 58.0;
        }
        let cpu_header = cpu_header_of(&render_tab(&min_state, 0));
        for absent in ["usr ", "sys ", "io ", "irq "] {
            assert!(
                !cpu_header.contains(absent),
                "unexpected {absent:?} in minimal CPU header: {cpu_header:?}"
            );
        }
        let min_cpu = breakdown_of(&render_tab(&min_state, 1));
        for needle in ["Busy  ", "42.0%", "Idle  ", "58.0%"] {
            assert!(
                min_cpu.contains(needle),
                "missing {needle:?} in minimal CPU Breakdown:\n{min_cpu}"
            );
        }
        for absent in ["User  ", "System", "IOWait", "IRQ   ", "Steal ", "Nice  "] {
            assert!(
                !min_cpu.contains(absent),
                "unexpected {absent:?} in minimal CPU Breakdown:\n{min_cpu}"
            );
        }
    }

    #[test]
    fn cpu_header_shows_model_on_overview_and_cpu_tab_without_clipping_metrics() {
        let mut state = sample_state();
        Arc::make_mut(&mut state.static_hw).cpu_brand =
            "13th Gen Intel(R) Core(TM) i7-1360P".to_string();
        state.snapshot.load_avg = Some([1.23, 0.98, 0.76]);
        state.snapshot.uptime_secs = 90_061;
        if let Some(ref mut cpu) = state.snapshot.cpu {
            cpu.avg_freq_mhz = Some(3800);
            cpu.total = retch_sysinfo::CpuUsage::default();
            cpu.total.total_pct = 45.0;
            cpu.total.user_pct = Some(20.0);
            cpu.total.nice_pct = Some(5.0);
            cpu.total.system_pct = Some(10.0);
            cpu.total.iowait_pct = Some(4.0);
            cpu.total.irq_pct = Some(2.0);
            cpu.total.softirq_pct = Some(3.0);
            cpu.total.steal_pct = Some(1.0);
            cpu.total.idle_pct = 55.0;
        }
        let mut psi = retch_sysinfo::PressureSnapshot::default();
        let mut cpu_psi = retch_sysinfo::PsiResource::default();
        cpu_psi.some.avg10 = 0.4;
        psi.cpu = Some(cpu_psi);
        state.snapshot.pressure = Some(psi);

        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let render = |st: &TelemetryState, tab: usize, w: u16, h: u16| -> String {
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut ui = UiState {
                active_tab: tab,
                mirrored: true,
                ..Default::default()
            };
            term.draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    st,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
            (0..h)
                .map(|y| {
                    (0..w)
                        .map(|x| term.backend().buffer()[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };

        // 1 Overview at 120x36: full brand, all metrics, and PSI with no ellipsis.
        let ov_120 = render(&state, 0, 120, 36);
        let ov_120_hdr = ov_120
            .lines()
            .find(|l| l.contains("▎ CPU "))
            .expect("Overview 120 CPU header missing");
        for needle in [
            "▎ CPU 13th Gen Intel(R) Core(TM) i7-1360P",
            "usr 25%",
            "sys 10%",
            "io 4%",
            "load 1.23 0.98 0.76",
            "psi(10s) 0.4%",
        ] {
            assert!(
                ov_120_hdr.contains(needle),
                "missing {needle:?} in Overview 120 CPU header: {ov_120_hdr:?}"
            );
        }
        assert!(
            !ov_120_hdr.contains('…'),
            "unexpected ellipsis in Overview 120 CPU header: {ov_120_hdr:?}"
        );

        // 1 Overview at 80x24: omits long brand so metrics and PSI stay unclipped.
        let ov_80 = render(&state, 0, 80, 24);
        let ov_80_hdr = ov_80
            .lines()
            .find(|l| l.contains("▎ CPU "))
            .expect("Overview 80 CPU header missing");
        assert!(
            ov_80_hdr.starts_with("▎ CPU  "),
            "expected long brand omitted at 80 cols: {ov_80_hdr:?}"
        );
        for needle in [
            "usr 25%",
            "sys 10%",
            "io 4%",
            "load 1.23 0.98 0.76",
            "psi(10s) 0.4%",
        ] {
            assert!(
                ov_80_hdr.contains(needle),
                "missing {needle:?} in Overview 80 CPU header: {ov_80_hdr:?}"
            );
        }
        assert!(
            !ov_80_hdr.contains('…'),
            "unexpected ellipsis in Overview 80 CPU header: {ov_80_hdr:?}"
        );

        // 2 CPU at 120x36: full brand in top CPU header, Cores shows logical count only.
        let cpu_120 = render(&state, 1, 120, 36);
        let cpu_120_hdr = cpu_120
            .lines()
            .find(|l| l.contains("▎ CPU "))
            .expect("2 CPU 120 header missing");
        let cores_120_hdr = cpu_120
            .lines()
            .find(|l| l.contains("▎ Cores"))
            .expect("2 CPU 120 Cores header missing");
        assert!(
            cpu_120_hdr.contains("▎ CPU 13th Gen Intel(R) Core(TM) i7-1360P"),
            "expected full brand in 2 CPU 120 header: {cpu_120_hdr:?}"
        );
        assert!(
            cores_120_hdr.contains("logical") && !cores_120_hdr.contains("i7-1360P"),
            "expected logical count without brand in Cores header: {cores_120_hdr:?}"
        );

        // 2 CPU at 80x24: truncated brand keeps uptime unclipped; Cores omits brand.
        let cpu_80 = render(&state, 1, 80, 24);
        let cpu_80_hdr = cpu_80
            .lines()
            .find(|l| l.contains("▎ CPU "))
            .expect("2 CPU 80 header missing");
        let cores_80_hdr = cpu_80
            .lines()
            .find(|l| l.contains("▎ Cores"))
            .expect("2 CPU 80 Cores header missing");
        assert!(
            cpu_80_hdr.contains("▎ CPU 13th Gen") && cpu_80_hdr.contains("up "),
            "expected truncated brand with unclipped uptime at 80 cols: {cpu_80_hdr:?}"
        );
        assert!(
            !cores_80_hdr.contains("i7-1360P"),
            "unexpected brand in 2 CPU 80 Cores header: {cores_80_hdr:?}"
        );

        // Empty cpu_brand renders bare "▎ CPU  " without stray spaces.
        let mut empty_brand_state = state;
        Arc::make_mut(&mut empty_brand_state.static_hw)
            .cpu_brand
            .clear();
        let empty_hdr = render(&empty_brand_state, 0, 120, 36)
            .lines()
            .find(|l| l.contains("▎ CPU "))
            .expect("empty brand header missing")
            .to_string();
        assert!(
            empty_hdr.starts_with("▎ CPU  45.0%"),
            "unexpected spacing for empty cpu_brand: {empty_hdr:?}"
        );
    }

    #[test]
    fn headless_json_omits_unsupported_os_memory_and_cpu_fields() {
        let mut mac_mem = retch_sysinfo::MemorySnapshot::default();
        mac_mem.total_bytes = 18;
        mac_mem.used_bytes = 9;
        mac_mem.app_bytes = Some(5);
        mac_mem.wired_bytes = Some(2);
        mac_mem.compressed_bytes = Some(2);
        mac_mem.cached_bytes = Some(4);
        let mac_mem_json = serde_json::to_value(&mac_mem).expect("serialize mac mem");
        let mac_mem_obj = mac_mem_json.as_object().expect("mem object");
        for key in [
            "app_bytes",
            "wired_bytes",
            "compressed_bytes",
            "cached_bytes",
        ] {
            assert!(mac_mem_obj.contains_key(key), "missing {key}");
        }
        for key in ["buffers_bytes", "slab_reclaimable_bytes", "shared_bytes"] {
            assert!(!mac_mem_obj.contains_key(key), "unexpected {key}");
        }

        let mut linux_mem = retch_sysinfo::MemorySnapshot::default();
        linux_mem.total_bytes = 16;
        linux_mem.used_bytes = 8;
        linux_mem.buffers_bytes = Some(1);
        linux_mem.cached_bytes = Some(3);
        linux_mem.slab_reclaimable_bytes = Some(1);
        let linux_mem_json = serde_json::to_value(&linux_mem).expect("serialize linux mem");
        let linux_mem_obj = linux_mem_json.as_object().expect("mem object");
        for key in ["buffers_bytes", "cached_bytes", "slab_reclaimable_bytes"] {
            assert!(linux_mem_obj.contains_key(key), "missing {key}");
        }
        for key in ["app_bytes", "wired_bytes", "compressed_bytes"] {
            assert!(!linux_mem_obj.contains_key(key), "unexpected {key}");
        }

        let mut win_cpu = retch_sysinfo::CpuUsage::default();
        win_cpu.total_pct = 33.0;
        win_cpu.idle_pct = 67.0;
        let win_cpu_json = serde_json::to_value(win_cpu).expect("serialize win cpu");
        let win_cpu_obj = win_cpu_json.as_object().expect("cpu object");
        assert!(win_cpu_obj.contains_key("total_pct"));
        assert!(win_cpu_obj.contains_key("idle_pct"));
        for key in [
            "user_pct",
            "nice_pct",
            "system_pct",
            "iowait_pct",
            "irq_pct",
            "softirq_pct",
            "steal_pct",
        ] {
            assert!(!win_cpu_obj.contains_key(key), "unexpected {key}");
        }
    }

    #[test]
    fn vram_and_dual_headers_match_wave_colors() {
        let mut state = sample_state();
        let mut gpu = retch_sysinfo::GpuLiveSnapshot::default();
        gpu.name = "Test GPU".to_string();
        gpu.card_id = Some("card0".to_string());
        gpu.vendor = Some("AMD".to_string());
        gpu.suspended = false;
        gpu.util_pct = Some(42);
        gpu.mem_util_pct = Some(50);
        gpu.vram_used_bytes = Some(2 * 1024 * 1024 * 1024);
        gpu.vram_total_bytes = Some(4 * 1024 * 1024 * 1024);
        gpu.temp_c = Some(50.0);
        gpu.power_watts = Some(20.0);
        gpu.clock_mhz = Some(1200);
        gpu.mem_clock_mhz = Some(1000);
        state.snapshot.gpus = Some(vec![gpu]);
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();

        let render_tab = |term: &mut Terminal<TestBackend>, tab: usize| {
            let mut ui = UiState {
                active_tab: tab,
                mirrored: true,
                ..Default::default()
            };
            term.draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        };

        // Overview tab: VRAM sits directly under GPU header as a slim ▃ meter; Net TX/RX headers match.
        render_tab(&mut terminal, 0);
        {
            let buf = terminal.backend().buffer();
            let row_text = |y: u16| -> String { (0..120).map(|x| buf[(x, y)].symbol()).collect() };
            let gpu_hdr_y = (0..40)
                .find(|&y| row_text(y).contains("▎ GPU "))
                .expect("overview GPU header not found");
            let vram_y = (0..40)
                .find(|&y| row_text(y).contains("VRAM│"))
                .expect("overview VRAM row not found");
            assert_eq!(
                vram_y,
                gpu_hdr_y + 1,
                "VRAM row should sit directly below GPU header, above the wave"
            );
            let vram_line = row_text(vram_y);
            let vram_col = vram_line[..vram_line.find("VRAM").unwrap()].chars().count() as u16;
            assert_eq!(buf[(vram_col, vram_y)].fg, theme.vram);
            let total_vram_cols = (60..120)
                .filter(|&x| buf[(x, vram_y)].symbol() == "▃")
                .count();
            let vram_filled: Vec<u16> = (60..120)
                .filter(|&x| buf[(x, vram_y)].symbol() == "▃" && buf[(x, vram_y)].fg != theme.rule)
                .collect();
            assert!(
                !vram_filled.is_empty(),
                "expected ▃ filled VRAM meter cells, got: {vram_line}"
            );
            let exact = (0.50 * total_vram_cols as f32).max(1.0);
            let t0 = 0.55 * (0.5 / exact);
            assert_eq!(
                buf[(vram_filled[0], vram_y)].fg,
                theme.vram_ramp.sample_smooth(t0)
            );
            assert!(
                (60..120)
                    .any(|x| buf[(x, vram_y)].symbol() == "▃" && buf[(x, vram_y)].fg == theme.rule),
                "expected ▃ recessed VRAM track cells in rule color, got: {vram_line}"
            );

            let net_y = (0..40)
                .find(|&y| row_text(y).contains("▎ Net "))
                .expect("overview Net header not found");
            let net_line = row_text(net_y);
            let tx_col = net_line[..net_line.find('↑').unwrap()].chars().count() as u16;
            let rx_col = net_line[..net_line.find('↓').unwrap()].chars().count() as u16;
            assert_eq!(buf[(tx_col, net_y)].fg, theme.net_tx);
            assert_eq!(buf[(rx_col, net_y)].fg, theme.net_rx);

            let disk_y = (0..40)
                .find(|&y| row_text(y).contains("▎ Disk "))
                .expect("overview Disk header not found");
            let disk_line = row_text(disk_y);
            let w_col = disk_line[..disk_line.find("W ").unwrap()].chars().count() as u16;
            assert_eq!(buf[(w_col, disk_y)].fg, theme.disk_w);
        }

        // GPU tab: every "VRAM" label uses the same `theme.vram` color.
        render_tab(&mut terminal, 2);
        let buf = terminal.backend().buffer();
        let row_text = |y: u16| -> String { (0..120).map(|x| buf[(x, y)].symbol()).collect() };
        let mut found = 0usize;
        for y in 0..40 {
            let line = row_text(y);
            let mut offset = 0usize;
            while let Some(rel) = line[offset..].find("VRAM") {
                let abs = offset + rel;
                let col = line[..abs].chars().count() as u16;
                assert_eq!(
                    buf[(col, y)].fg,
                    theme.vram,
                    "GPU tab VRAM label color mismatch at ({col},{y})"
                );
                found += 1;
                offset = abs + 4;
            }
        }
        assert!(found >= 2, "expected VRAM wave and bar labels on GPU tab");
    }

    #[test]
    fn cpu_tab_hides_pe_topology_on_homogeneous_cpu_and_shows_on_hybrid() {
        let mut state = sample_state();
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();

        let render_cpu = |term: &mut Terminal<TestBackend>, st: &TelemetryState| -> String {
            let mut ui = UiState {
                active_tab: 1,
                mirrored: true,
                ..Default::default()
            };
            term.draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    st,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
            term.backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect()
        };

        // Homogeneous / non-hybrid CPUs (`None` or zero counts) omit `topo P:`.
        Arc::make_mut(&mut state.static_hw).cpu_topology.p_cores = None;
        Arc::make_mut(&mut state.static_hw).cpu_topology.e_cores = None;
        assert!(!render_cpu(&mut terminal, &state).contains("topo P:"));

        Arc::make_mut(&mut state.static_hw).cpu_topology.p_cores = Some(8);
        Arc::make_mut(&mut state.static_hw).cpu_topology.e_cores = Some(0);
        assert!(!render_cpu(&mut terminal, &state).contains("topo P:"));

        // Hybrid CPUs with both P and E cores show `topo P:<p> E:<e>`.
        Arc::make_mut(&mut state.static_hw).cpu_topology.p_cores = Some(6);
        Arc::make_mut(&mut state.static_hw).cpu_topology.e_cores = Some(8);
        assert!(render_cpu(&mut terminal, &state).contains("topo P:6 E:8"));
    }

    #[test]
    fn net_dual_wave_plots_tx_upper_and_rx_lower() {
        let mut state = sample_state();
        state.history.net_tx_total.push(4_096.0);
        state.history.net_rx_total.push(8_192.0);
        state.history.disk_read_total.push(16_384.0);
        state.history.disk_write_total.push(8_192.0);
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();

        for tab in [0usize, 3] {
            let mut ui = UiState {
                active_tab: tab,
                mirrored: true,
                ..Default::default()
            };
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    render_frame(
                        frame.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
            let buf = terminal.backend().buffer();
            let row_text = |y: u16| -> String { (0..120).map(|x| buf[(x, y)].symbol()).collect() };
            let net_slice = |y: u16| -> String { (0..60).map(|x| buf[(x, y)].symbol()).collect() };
            let disk_slice =
                |y: u16| -> String { (60..120).map(|x| buf[(x, y)].symbol()).collect() };

            let tx_y = (0..40)
                .find(|&y| net_slice(y).contains("TX│"))
                .unwrap_or_else(|| panic!("TX tag missing on left half of tab {tab}"));
            let rx_y = (0..40)
                .find(|&y| net_slice(y).contains("RX│"))
                .unwrap_or_else(|| panic!("RX tag missing on left half of tab {tab}"));
            let div_y = (0..40)
                .find(|&y| net_slice(y).contains("0┼"))
                .unwrap_or_else(|| panic!("Net 0┼ divider missing on left half of tab {tab}"));
            assert!(
                tx_y < div_y && div_y < rx_y,
                "expected TX ({tx_y}) above 0┼ ({div_y}) above RX ({rx_y}) on tab {tab}"
            );
            let tx_line = row_text(tx_y);
            let rx_line = row_text(rx_y);
            let tx_col = tx_line[..tx_line.find("TX│").unwrap()].chars().count() as u16;
            let rx_col = rx_line[..rx_line.find("RX│").unwrap()].chars().count() as u16;
            assert_eq!(buf[(tx_col, tx_y)].fg, theme.net_tx);
            assert_eq!(buf[(rx_col, rx_y)].fg, theme.net_rx);

            let net_txt: String = (0..40).map(net_slice).collect();
            assert!(
                net_txt.contains("bps") || net_txt.contains("Kbps") || net_txt.contains("Mbps"),
                "expected bit-rate units on Net side of tab {tab}: {net_txt}"
            );

            let r_y = (0..40)
                .find(|&y| disk_slice(y).contains("READ│"))
                .unwrap_or_else(|| panic!("READ tag missing on right half of tab {tab}"));
            let w_y = (0..40)
                .find(|&y| disk_slice(y).contains("WRITE│"))
                .unwrap_or_else(|| panic!("WRITE tag missing on right half of tab {tab}"));
            let d_div_y = (0..40)
                .find(|&y| disk_slice(y).contains("0┼"))
                .unwrap_or_else(|| panic!("Disk 0┼ divider missing on right half of tab {tab}"));
            assert!(
                r_y < d_div_y && d_div_y < w_y,
                "expected READ ({r_y}) above 0┼ ({d_div_y}) above WRITE ({w_y}) on tab {tab}"
            );
            let disk_txt: String = (0..40).map(disk_slice).collect();
            assert!(
                disk_txt.contains("B/s") || disk_txt.contains("K/s") || disk_txt.contains("M/s"),
                "expected byte-rate units on Disk side of tab {tab}"
            );
        }
    }

    #[test]
    fn gpu_npu_tab_renders_per_engine_bars_and_live_npu_wave() {
        let mut state = sample_state();
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);

        // Live NPU + active GPU render cleanly at both 80x24 and 120x40.
        let mut npu = retch_sysinfo::NpuLiveSnapshot::default();
        npu.name = "Test NPU".to_string();
        npu.device_id = Some("accel0".to_string());
        npu.util_pct = Some(35);
        npu.freq_mhz = Some(1400);
        npu.mem_used_bytes = Some(256 * 1024 * 1024);
        state.snapshot.npus = Some(vec![npu]);
        state
            .history
            .push_npus(state.snapshot.npus.as_deref().unwrap());

        for (w, h) in [(80u16, 24u16), (120, 40)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut ui = UiState {
                active_tab: 2,
                ..Default::default()
            };
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    render_frame(
                        frame.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(text.contains("GPU/NPU"), "missing GPU/NPU tab at {w}x{h}");
            assert!(
                text.contains("NPU 0: Test NPU"),
                "missing live NPU card at {w}x{h}"
            );
            assert!(
                text.contains("35%"),
                "missing live NPU utilization at {w}x{h}"
            );
        }

        // Suspended NPU shows `[suspended]` badge.
        let mut susp_npu = retch_sysinfo::NpuLiveSnapshot::default();
        susp_npu.name = "Sleep NPU".to_string();
        susp_npu.suspended = true;
        state.snapshot.npus = Some(vec![susp_npu]);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let mut ui = UiState {
            active_tab: 2,
            ..Default::default()
        };
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        let susp_text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(susp_text.contains("[suspended]"));

        // Static-only NPU fallback shows `no live counter` and device name.
        state.snapshot.npus = Some(Vec::new());
        Arc::make_mut(&mut state.static_hw).npus = vec!["Static NPU".to_string()];
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        let static_text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(static_text.contains("no live counter"));
        assert!(static_text.contains("Static NPU"));

        // Per-engine multi-column grid renders labels and percentages for all engine classes.
        let area = Rect::new(0, 0, 114, 4);
        let mut buf = Buffer::empty(area);
        let mut anims = crate::ui::widgets::glow_bar::BarAnimations::new();
        let engines = [
            views::gpu::EngineRow {
                name: "GFX",
                kind: retch_sysinfo::GpuEngineKind::Graphics,
                util_pct: 61.0,
            },
            views::gpu::EngineRow {
                name: "Compute",
                kind: retch_sysinfo::GpuEngineKind::Compute,
                util_pct: 22.0,
            },
            views::gpu::EngineRow {
                name: "Video",
                kind: retch_sysinfo::GpuEngineKind::Video,
                util_pct: 15.0,
            },
            views::gpu::EngineRow {
                name: "Copy",
                kind: retch_sysinfo::GpuEngineKind::Copy,
                util_pct: 7.0,
            },
        ];
        views::gpu::render_gpu_engines(
            &mut buf,
            area,
            0,
            &engines,
            false,
            &mut anims,
            Instant::now(),
            &theme,
        );
        let eng_text: String = buf.content().iter().map(|c| c.symbol()).collect();
        assert!(eng_text.contains("Engines"));
        for label in ["GFX", "Compute", "Video", "Copy", "61%", "22%", "15%", "7%"] {
            assert!(
                eng_text.contains(label),
                "missing {label:?} in engine grid:\n{eng_text}"
            );
        }
    }

    #[test]
    fn gpu_tab_renders_all_engines_as_bars_without_inline_summary_collapse() {
        let mk_eng = |name: &str, kind: retch_sysinfo::GpuEngineKind, util_pct: f32| {
            let mut e = retch_sysinfo::GpuEngineSnapshot::default();
            e.name = name.to_string();
            e.kind = kind;
            e.util_pct = util_pct;
            e
        };
        let mk_gpu = |id: &str, name: &str, engines: Vec<retch_sysinfo::GpuEngineSnapshot>| {
            let mut g = retch_sysinfo::GpuLiveSnapshot::default();
            g.card_id = Some(id.to_string());
            g.name = name.to_string();
            g.util_pct = Some(15);
            g.engines = engines;
            g
        };
        let render_gpu_tab = |state: &TelemetryState, w: u16, h: u16| -> String {
            let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut ui = UiState {
                active_tab: 2,
                ..Default::default()
            };
            term.draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
            (0..h)
                .map(|y| {
                    (0..w)
                        .map(|x| term.backend().buffer()[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };

        // 2-GPU fixture with active GPU process and battery.
        let mut state = sample_state();
        Arc::make_mut(&mut state.static_hw).gpus.clear();
        Arc::make_mut(&mut state.static_hw).npus.clear();
        state.snapshot.npus = Some(Vec::new());
        state.history.gpu_util.clear();
        state.history.gpu_vram_pct.clear();
        state.history.gpu_has_vram_pct.clear();
        state.history.gpu_known_engines.clear();

        let g0 = mk_gpu(
            "card0",
            "Alpha GPU",
            vec![
                mk_eng("GFX", retch_sysinfo::GpuEngineKind::Graphics, 30.0),
                mk_eng("Decode", retch_sysinfo::GpuEngineKind::VideoDecode, 10.0),
                mk_eng("Encode", retch_sysinfo::GpuEngineKind::VideoEncode, 5.0),
            ],
        );
        let mut g1 = mk_gpu(
            "card1",
            "Beta GPU",
            vec![
                mk_eng("GFX", retch_sysinfo::GpuEngineKind::Graphics, 25.0),
                mk_eng("Compute", retch_sysinfo::GpuEngineKind::Compute, 12.0),
                mk_eng("Copy", retch_sysinfo::GpuEngineKind::Copy, 4.0),
                mk_eng("Decode", retch_sysinfo::GpuEngineKind::VideoDecode, 0.0),
                mk_eng("Encode", retch_sysinfo::GpuEngineKind::VideoEncode, 0.0),
                mk_eng("JPEG", retch_sysinfo::GpuEngineKind::Jpeg, 0.0),
                mk_eng("VPE", retch_sysinfo::GpuEngineKind::VideoEnhance, 0.0),
            ],
        );
        let mut gp = retch_sysinfo::GpuProcessSnapshot::default();
        gp.pid = 4242;
        gp.kind = retch_sysinfo::GpuProcessKind::Graphics;
        gp.util_pct = Some(15.0);
        g1.processes = vec![gp];
        state.snapshot.gpus = Some(vec![g0, g1]);
        state.snapshot.battery = Some({
            let mut b = retch_sysinfo::BatteryLiveSnapshot::default();
            b.percentage = 80.0;
            b
        });
        state
            .history
            .push_gpus(state.snapshot.gpus.as_deref().unwrap());

        for (w, h) in [(120u16, 36u16), (80, 24)] {
            let rendered = render_gpu_tab(&state, w, h);
            assert!(
                !rendered.contains(" Engines  "),
                "unexpected inline engine summary collapse at {w}x{h}:\n{rendered}"
            );
            for (label, expected) in [
                ("GFX", 2usize),
                ("Decode", 2),
                ("Encode", 2),
                ("Compute", 1),
                ("Copy", 1),
                ("JPEG", 1),
                ("VPE", 1),
            ] {
                let needle = format!("{label:<8} ");
                let count: usize = rendered
                    .lines()
                    .filter(|l| l.contains('▃'))
                    .map(|l| l.matches(&needle).count())
                    .sum();
                assert_eq!(
                    count, expected,
                    "expected {expected} bar rows for {label:?} at {w}x{h}, got {count}:\n{rendered}"
                );
            }
        }

        // Single 8-engine GPU at 80x28 renders all 8 engines as bars.
        let mut single_state = sample_state();
        Arc::make_mut(&mut single_state.static_hw).gpus.clear();
        Arc::make_mut(&mut single_state.static_hw).npus.clear();
        single_state.snapshot.npus = Some(Vec::new());
        single_state.snapshot.battery = None;
        single_state.history.gpu_util.clear();
        single_state.history.gpu_vram_pct.clear();
        single_state.history.gpu_has_vram_pct.clear();
        single_state.history.gpu_known_engines.clear();
        single_state.snapshot.gpus = Some(vec![mk_gpu(
            "card0",
            "Wide GPU",
            vec![
                mk_eng("GFX", retch_sysinfo::GpuEngineKind::Graphics, 40.0),
                mk_eng("Compute", retch_sysinfo::GpuEngineKind::Compute, 15.0),
                mk_eng("Copy", retch_sysinfo::GpuEngineKind::Copy, 5.0),
                mk_eng("Decode", retch_sysinfo::GpuEngineKind::VideoDecode, 10.0),
                mk_eng("Encode", retch_sysinfo::GpuEngineKind::VideoEncode, 8.0),
                mk_eng("Media", retch_sysinfo::GpuEngineKind::Video, 3.0),
                mk_eng("VPE", retch_sysinfo::GpuEngineKind::VideoEnhance, 1.0),
                mk_eng("JPEG", retch_sysinfo::GpuEngineKind::Jpeg, 0.0),
            ],
        )]);
        single_state
            .history
            .push_gpus(single_state.snapshot.gpus.as_deref().unwrap());
        let single_rendered = render_gpu_tab(&single_state, 80, 28);
        assert!(
            !single_rendered.contains(" Engines  "),
            "unexpected inline engine summary collapse for 8-engine GPU:\n{single_rendered}"
        );
        for label in [
            "GFX", "Compute", "Copy", "Decode", "Encode", "Media", "VPE", "JPEG",
        ] {
            let needle = format!("{label:<8} ");
            let count: usize = single_rendered
                .lines()
                .filter(|l| l.contains('▃'))
                .map(|l| l.matches(&needle).count())
                .sum();
            assert_eq!(
                count, 1,
                "expected bar row for {label:?} on 8-engine GPU at 80x28:\n{single_rendered}"
            );
        }
    }

    #[test]
    fn overview_gpu_engines_renders_compact_inline_readout_with_engine_colors() {
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let engines = [
            views::gpu::EngineRow {
                name: "GFX",
                kind: retch_sysinfo::GpuEngineKind::Graphics,
                util_pct: 12.0,
            },
            views::gpu::EngineRow {
                name: "Compute",
                kind: retch_sysinfo::GpuEngineKind::Compute,
                util_pct: 0.0,
            },
            views::gpu::EngineRow {
                name: "Media",
                kind: retch_sysinfo::GpuEngineKind::Video,
                util_pct: 4.0,
            },
            views::gpu::EngineRow {
                name: "Copy",
                kind: retch_sysinfo::GpuEngineKind::Copy,
                util_pct: 1.0,
            },
        ];

        let area = Rect::new(0, 0, 58, 1);
        let mut buf = Buffer::empty(area);
        views::dashboard::render_overview_gpu_engines(&mut buf, area, &engines, false, &theme);
        let line: String = (0..58).map(|x| buf[(x, 0)].symbol()).collect();
        for token in ["Eng", "GFX 12%", "Comp 0%", "Media 4%", "Copy 1%", "·"] {
            assert!(
                line.contains(token),
                "missing {token:?} in overview engine strip: {line:?}"
            );
        }
        let col_of = |needle: &str| line[..line.find(needle).unwrap()].chars().count() as u16;
        for (lbl, kind) in [
            ("GFX", retch_sysinfo::GpuEngineKind::Graphics),
            ("Comp", retch_sysinfo::GpuEngineKind::Compute),
            ("Media", retch_sysinfo::GpuEngineKind::Video),
            ("Copy", retch_sysinfo::GpuEngineKind::Copy),
        ] {
            let col = col_of(lbl);
            assert_eq!(
                buf[(col, 0)].fg,
                views::gpu::engine_ramp(kind, &theme).at(0.0),
                "color mismatch for {lbl}"
            );
        }
        assert_eq!(buf[(col_of("12%"), 0)].fg, theme.fg);
        assert_eq!(buf[(col_of("0%"), 0)].fg, theme.fg_dim);

        // Narrow width truncates cleanly between items without panicking or half-clipping.
        let narrow = Rect::new(0, 0, 24, 1);
        let mut narrow_buf = Buffer::empty(narrow);
        views::dashboard::render_overview_gpu_engines(
            &mut narrow_buf,
            narrow,
            &engines,
            false,
            &theme,
        );
        let narrow_line: String = (0..24).map(|x| narrow_buf[(x, 0)].symbol()).collect();
        assert!(narrow_line.contains("Eng"), "missing Eng: {narrow_line:?}");
        assert!(
            narrow_line.contains("GFX 12%"),
            "missing first engine: {narrow_line:?}"
        );
        assert!(
            !narrow_line.contains("Media"),
            "expected later engines dropped cleanly at width 24: {narrow_line:?}"
        );
    }

    #[test]
    fn overview_vertical_axes_align_across_left_and_right_columns() {
        let mut state = sample_state();
        if let Some(ref mut cpu) = state.snapshot.cpu
            && let Some(template) = cpu.cores.first().cloned()
        {
            cpu.cores = (0..16)
                .map(|id| {
                    let mut c = template.clone();
                    c.id = id;
                    c.kind = if id < 8 {
                        retch_sysinfo::CoreKind::Performance
                    } else {
                        retch_sysinfo::CoreKind::Efficiency
                    };
                    c.usage.total_pct = (id as f32) * 2.0;
                    c
                })
                .collect();
        }
        // Build a fresh fixture so host OS memory fields (e.g. macOS VM stats) cannot bleed in.
        let mut mem = retch_sysinfo::MemorySnapshot::default();
        mem.total_bytes = 16 * 1024 * 1024 * 1024;
        mem.used_bytes = 4 * 1024 * 1024 * 1024;
        mem.buffers_bytes = Some(1024 * 1024);
        mem.cached_bytes = Some(4 * 1024 * 1024 * 1024);
        mem.slab_reclaimable_bytes = Some(1024 * 1024 * 1024);
        mem.swap_total_bytes = 8 * 1024 * 1024 * 1024;
        mem.swap_used_bytes = 512 * 1024 * 1024;
        state.snapshot.memory = Some(mem);
        let mut gpu = retch_sysinfo::GpuLiveSnapshot::default();
        gpu.card_id = Some("card1".to_string());
        gpu.name = "Integrated GPU".to_string();
        gpu.util_pct = Some(20);
        gpu.vram_used_bytes = Some(1024 * 1024 * 1024);
        let mut eng = retch_sysinfo::GpuEngineSnapshot::default();
        eng.name = "GFX".to_string();
        eng.kind = retch_sysinfo::GpuEngineKind::Graphics;
        eng.util_pct = 20.0;
        gpu.engines = vec![eng];
        state.snapshot.gpus = Some(vec![gpu]);
        state
            .history
            .push_gpus(state.snapshot.gpus.as_deref().unwrap());

        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let mut ui = UiState {
            active_tab: 0,
            mirrored: true,
            ..Default::default()
        };
        term.draw(|frame| {
            let area = frame.area();
            render_frame(
                frame.buffer_mut(),
                area,
                &state,
                &mut ui,
                &theme,
                Instant::now(),
            );
        })
        .unwrap();
        let buf = term.backend().buffer();
        let slice_text = |y: u16, x0: u16, x1: u16| -> String {
            (x0..x1).map(|x| buf[(x, y)].symbol()).collect()
        };
        let row_text = |y: u16| -> String { slice_text(y, 0, 120) };

        let cpu_hdr = (0..40)
            .find(|&y| row_text(y).contains("▎ CPU "))
            .expect("CPU header missing");
        let mem_hdr = (0..40)
            .find(|&y| row_text(y).contains("▎ Memory "))
            .expect("Memory header missing");
        let net_hdr = (0..40)
            .find(|&y| row_text(y).contains("▎ Net "))
            .expect("Net header missing");
        let proc_hdr = (0..40)
            .find(|&y| row_text(y).contains("▎ Top Processes"))
            .expect("Top Processes header missing");

        // Right-column section headers all start at x = 61 (50/50 split + 1-col gutter).
        assert_eq!(slice_text(mem_hdr, 61, 66), "▎ GPU");
        assert_eq!(slice_text(net_hdr, 61, 67), "▎ Disk");

        // Left-column vertical rails all align at x = 7.
        for y in (cpu_hdr + 1)..mem_hdr {
            assert!(
                matches!(buf[(7, y)].symbol(), "│" | "└"),
                "expected CPU rail at (7,{y}), got {:?}",
                buf[(7, y)].symbol()
            );
        }
        let swap_y = (mem_hdr + 1..net_hdr)
            .find(|&y| row_text(y).contains("Swap"))
            .expect("Swap row missing");
        for y in (mem_hdr + 1)..=swap_y {
            assert_eq!(
                buf[(7, y)].symbol(),
                "│",
                "expected Memory rail at (7,{y}), got {:?}",
                buf[(7, y)].symbol()
            );
        }
        assert!(row_text(mem_hdr + 1).starts_with("    RAM│"));
        assert!(row_text(swap_y).starts_with("   Swap│"));
        for y in (net_hdr + 1)..proc_hdr {
            assert!(
                matches!(buf[(7, y)].symbol(), "│" | "┼"),
                "expected Net rail at (7,{y}), got {:?}",
                buf[(7, y)].symbol()
            );
        }

        // Right-column vertical rails all align at x = 68 (61 + 7).
        for y in (mem_hdr + 1)..net_hdr {
            assert_eq!(
                buf[(68, y)].symbol(),
                "│",
                "expected GPU rail at (68,{y}), got {:?}",
                buf[(68, y)].symbol()
            );
        }
        assert!(slice_text(mem_hdr + 1, 61, 120).contains("VRAM│"));
        assert!(slice_text(net_hdr - 1, 61, 120).contains("Eng│"));
        for y in (net_hdr + 1)..proc_hdr {
            assert!(
                matches!(buf[(68, y)].symbol(), "│" | "┼"),
                "expected Disk rail at (68,{y}), got {:?}",
                buf[(68, y)].symbol()
            );
        }

        // 16 cores balance evenly (8 rows in each of 2 columns) starting at x = 61.
        let core_rows: Vec<u16> = ((cpu_hdr + 1)..mem_hdr)
            .filter(|&y| {
                let right = slice_text(y, 61, 120);
                right.starts_with('P') || right.starts_with('E')
            })
            .collect();
        assert_eq!(core_rows.len(), 8, "expected 8 balanced rows for 16 cores");

        // Narrow portrait tile (84x40, m_area.width = 42, height >= 7) keeps the Memory rail
        // at x = 7 and wraps the 4-item legend into a 2x2 aligned grid with full labels.
        let mut portrait_term = Terminal::new(TestBackend::new(84, 40)).unwrap();
        portrait_term
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        let pbuf = portrait_term.backend().buffer();
        let prow = |y: u16| -> String { (0..84).map(|x| pbuf[(x, y)].symbol()).collect() };
        let p_mem_hdr = (0..40)
            .find(|&y| prow(y).contains("▎ Memory "))
            .expect("portrait Memory header missing");
        let p_net_hdr = (0..40)
            .find(|&y| prow(y).contains("▎ Net "))
            .expect("portrait Net header missing");
        let p_swap_y = (p_mem_hdr + 1..p_net_hdr)
            .find(|&y| prow(y).contains("Swap"))
            .expect("portrait Swap row missing");
        for y in (p_mem_hdr + 1)..=p_swap_y {
            assert_eq!(
                pbuf[(7, y)].symbol(),
                "│",
                "expected portrait Memory rail at (7,{y}), got {:?}",
                pbuf[(7, y)].symbol()
            );
        }
        assert!(prow(p_mem_hdr + 1).starts_with("    RAM│"));
        assert!(prow(p_swap_y).starts_with("   Swap│"));
        let p_legend: String = (p_mem_hdr + 2..p_swap_y)
            .map(|y| (8..42).map(|x| pbuf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        for full_lbl in ["act ", "buf ", "cache ", "slab "] {
            assert!(
                p_legend.contains(full_lbl),
                "expected full legend label {full_lbl:?} in:\n{p_legend}"
            );
        }
        assert!(
            !p_legend.contains("cch ") && !p_legend.contains("slb "),
            "unexpected abbreviated labels in wrapped portrait legend:\n{p_legend}"
        );
        let legend_rows_used = (p_mem_hdr + 2..p_swap_y)
            .filter(|&y| (8..42).any(|x| pbuf[(x, y)].symbol() == "■"))
            .count();
        assert_eq!(legend_rows_used, 2, "expected 2-row wrapped legend");

        // macOS VM 4-segment fixture also keeps the Memory rail at x = 7 and wraps
        // into a 2x2 aligned grid with full labels (`app`/`wired`/`comp`/`cache`).
        let mut mac_mem = retch_sysinfo::MemorySnapshot::default();
        mac_mem.total_bytes = 16 * 1024 * 1024 * 1024;
        mac_mem.used_bytes = 8 * 1024 * 1024 * 1024;
        mac_mem.app_bytes = Some(4 * 1024 * 1024 * 1024);
        mac_mem.wired_bytes = Some(1024 * 1024 * 1024);
        mac_mem.compressed_bytes = Some(512 * 1024 * 1024);
        mac_mem.cached_bytes = Some(2 * 1024 * 1024 * 1024);
        mac_mem.swap_total_bytes = 8 * 1024 * 1024 * 1024;
        mac_mem.swap_used_bytes = 512 * 1024 * 1024;
        state.snapshot.memory = Some(mac_mem);
        portrait_term
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        let mbuf = portrait_term.backend().buffer();
        let mrow = |y: u16| -> String { (0..84).map(|x| mbuf[(x, y)].symbol()).collect() };
        let m_mem_hdr = (0..40)
            .find(|&y| mrow(y).contains("▎ Memory "))
            .expect("macOS portrait Memory header missing");
        let m_net_hdr = (0..40)
            .find(|&y| mrow(y).contains("▎ Net "))
            .expect("macOS portrait Net header missing");
        let m_swap_y = (m_mem_hdr + 1..m_net_hdr)
            .find(|&y| mrow(y).contains("Swap"))
            .expect("macOS portrait Swap row missing");
        for y in (m_mem_hdr + 1)..=m_swap_y {
            assert_eq!(
                mbuf[(7, y)].symbol(),
                "│",
                "expected macOS portrait Memory rail at (7,{y}), got {:?}",
                mbuf[(7, y)].symbol()
            );
        }
        let m_legend: String = (m_mem_hdr + 2..m_swap_y)
            .map(|y| (8..42).map(|x| mbuf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        for full_lbl in ["app ", "wired ", "comp ", "cache "] {
            assert!(
                m_legend.contains(full_lbl),
                "expected full macOS legend label {full_lbl:?} in:\n{m_legend}"
            );
        }
        assert!(
            !m_legend.contains("wir ") && !m_legend.contains("cmp ") && !m_legend.contains("cch "),
            "unexpected abbreviated macOS labels in wrapped portrait legend:\n{m_legend}"
        );
        let mac_legend_rows = (m_mem_hdr + 2..m_swap_y)
            .filter(|&y| (8..42).any(|x| mbuf[(x, y)].symbol() == "■"))
            .count();
        assert_eq!(mac_legend_rows, 2, "expected 2-row wrapped macOS legend");

        // Narrow railed GPU panel (23 cols at width 48) falls back to VRAM text when bw < 4.
        let mut narrow_gpu = retch_sysinfo::GpuLiveSnapshot::default();
        narrow_gpu.card_id = Some("card1".to_string());
        narrow_gpu.name = "GPU".to_string();
        narrow_gpu.mem_util_pct = Some(75);
        narrow_gpu.vram_used_bytes = Some(12 * 1024 * 1024 * 1024);
        narrow_gpu.vram_total_bytes = Some(16 * 1024 * 1024 * 1024);
        state.snapshot.gpus = Some(vec![narrow_gpu]);
        let mut narrow_term = Terminal::new(TestBackend::new(48, 28)).unwrap();
        narrow_term
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        let nbuf = narrow_term.backend().buffer();
        let ntext: String = (0..28)
            .map(|y| (0..48).map(|x| nbuf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            ntext.contains("VRAM│ 12.0G/16.0G"),
            "expected narrow VRAM capacity fallback in:\n{ntext}"
        );
    }

    #[test]
    fn all_bar_views_use_unified_slim_three_eighths_bars() {
        let mut state = sample_state();
        let mut gpu = retch_sysinfo::GpuLiveSnapshot::default();
        gpu.name = "Test GPU".to_string();
        gpu.card_id = Some("card0".to_string());
        gpu.vendor = Some("AMD".to_string());
        gpu.util_pct = Some(40);
        gpu.mem_util_pct = Some(50);
        gpu.vram_used_bytes = Some(2 * 1024 * 1024 * 1024);
        gpu.vram_total_bytes = Some(4 * 1024 * 1024 * 1024);
        state.snapshot.gpus = Some(vec![gpu]);

        let mut npu = retch_sysinfo::NpuLiveSnapshot::default();
        npu.name = "Test NPU".to_string();
        npu.device_id = Some("accel0".to_string());
        npu.util_pct = Some(30);
        state.snapshot.npus = Some(vec![npu]);

        let mut fs = retch_sysinfo::FilesystemSnapshot::default();
        fs.mount_point = "/".to_string();
        fs.fs_type = "ext4".to_string();
        fs.total_bytes = 100 * 1024 * 1024 * 1024;
        fs.used_bytes = 55 * 1024 * 1024 * 1024;
        fs.usage_pct = 55.0;
        state.snapshot.filesystems = Some(vec![fs]);

        let mut fan = retch_sysinfo::FanReading::default();
        fan.chip = "test".to_string();
        fan.label = "CPU Fan".to_string();
        fan.rpm = 2400;
        fan.max_rpm = Some(4800);
        let mut sensors = state.snapshot.sensors.take().unwrap_or_default();
        sensors.fans = vec![fan];
        state.snapshot.sensors = Some(sensors);

        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();

        for tab in [0usize, 1, 2, 3, 5] {
            let mut ui = UiState {
                active_tab: tab,
                mirrored: true,
                ..Default::default()
            };
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    render_frame(
                        frame.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
            let buf = terminal.backend().buffer();
            let rendered: String = buf.content().iter().map(|c| c.symbol()).collect();
            assert!(
                rendered.contains('▃'),
                "expected unified ▃ bars on tab {tab}"
            );
            if tab != 5 {
                assert!(
                    !rendered.contains('█') && !rendered.contains('▌'),
                    "unexpected full-height bar glyph on tab {tab}"
                );
            } else {
                let row_text =
                    |y: u16| -> String { (0..120).map(|x| buf[(x, y)].symbol()).collect() };
                let fan_y = (0..40)
                    .find(|&y| row_text(y).contains("CPU Fan"))
                    .expect("CPU Fan row missing on Sensors tab");
                assert!(
                    row_text(fan_y).contains('▃'),
                    "expected ▃ Fan bar on Sensors tab, got: {}",
                    row_text(fan_y)
                );
                if state.snapshot.battery.is_some() {
                    let bat_hdr_y = (0..40)
                        .find(|&y| row_text(y).contains("▎ Battery"))
                        .expect("Battery header missing on Sensors tab");
                    assert!(
                        row_text(bat_hdr_y + 1).contains('▃'),
                        "expected ▃ Battery bar on Sensors tab, got: {}",
                        row_text(bat_hdr_y + 1)
                    );
                }
            }
        }
    }

    #[test]
    fn sensors_tab_shows_scroll_shortcut_and_clamps_scroll() {
        let mut state = sample_state();
        let mut sensors = state.snapshot.sensors.take().unwrap_or_default();
        sensors.temperatures = (0..25)
            .map(|i| {
                let mut t = retch_sysinfo::TempReading::default();
                t.chip = "coretemp".to_string();
                t.label = format!("Core {i}");
                t.category = SensorCategory::Cpu;
                t.temp_c = 40.0 + i as f32;
                t
            })
            .collect();
        state.snapshot.sensors = Some(sensors);
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);

        for (w, h) in [(80u16, 24u16), (120, 36)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut ui = UiState {
                active_tab: 5,
                sensors_scroll: 999,
                ..Default::default()
            };
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    render_frame(
                        frame.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
            let buf = terminal.backend().buffer();
            let row_text = |y: u16| -> String { (0..w).map(|x| buf[(x, y)].symbol()).collect() };
            let status = row_text(h - 1);
            assert!(
                status.contains("↑/↓ j/k") && status.contains("Scroll"),
                "missing scroll hint on Sensors tab at {w}x{h}: {status:?}"
            );
            assert!(
                status.contains("Quit"),
                "Quit hint clipped on Sensors tab at {w}x{h}: {status:?}"
            );
            let visible = (h - 3 - 1) as usize;
            let expected_max = 26usize.saturating_sub(visible); // 1 category header + 25 readings
            assert_eq!(ui.sensors_scroll, expected_max);
            if expected_max > 0 {
                let hdr = row_text(2);
                assert!(
                    hdr.contains("/26"),
                    "expected scroll range in Temperatures header at {w}x{h}: {hdr:?}"
                );
                let sb_x = ((w as f32 * 0.6).round() as u16).saturating_sub(1);
                assert!(
                    (3..h - 1).any(|y| matches!(buf[(sb_x, y)].symbol(), "│" | "┃"))
                        || (3..h - 1).any(|y| {
                            (0..w).any(|x| matches!(buf[(x, y)].symbol(), "│" | "┃"))
                        }),
                    "expected scrollbar glyphs on overflowing Sensors tab at {w}x{h}"
                );
            }
        }
    }

    #[test]
    fn processes_tab_shows_order_shortcut_and_active_header_arrow() {
        let state = sample_state();
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);

        for (w, h) in [(80u16, 24u16), (120, 36)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut ui = UiState {
                active_tab: 4,
                ..Default::default()
            };
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    render_frame(
                        frame.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
            let buf = terminal.backend().buffer();
            let row_text = |y: u16| -> String { (0..w).map(|x| buf[(x, y)].symbol()).collect() };
            let status = row_text(h - 1);
            assert!(
                status.contains("[s/r]") && status.contains("Sort"),
                "missing Sort hint at {w}x{h}: {status:?}"
            );
            assert!(
                status.contains("[I]") && status.contains("CPU%"),
                "missing CPU% scale hint at {w}x{h}: {status:?}"
            );
            assert!(
                status.contains("Help") && status.contains("Quit"),
                "Help/Quit hint clipped on Processes tab at {w}x{h}: {status:?}"
            );
            let hdr_row = row_text(ui.proc_ui.header_row);
            assert!(
                hdr_row.contains("CPU%▼"),
                "expected active CPU%▼ header marker at {w}x{h}: {hdr_row:?}"
            );

            ui.proc_ui.toggle_sort_order();
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    render_frame(
                        frame.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
            let buf = terminal.backend().buffer();
            let hdr_row: String = (0..w)
                .map(|x| buf[(x, ui.proc_ui.header_row)].symbol())
                .collect();
            assert!(
                hdr_row.contains("CPU%▲"),
                "expected reversed CPU%▲ header marker at {w}x{h}: {hdr_row:?}"
            );
        }
    }

    #[test]
    fn gpu_views_keep_engines_visible_and_avoid_empty_dashes() {
        let mut state = sample_state();
        Arc::make_mut(&mut state.static_hw).gpus.clear();
        let mut active_gpu = retch_sysinfo::GpuLiveSnapshot::default();
        active_gpu.name = "Intel Iris Xe".to_string();
        active_gpu.card_id = Some("card1".to_string());
        active_gpu.vendor = Some("Intel".to_string());
        state.history.gpu_known_engines.insert(
            crate::history::gpu_identity_key(0, active_gpu.card_id.as_deref(), &active_gpu.name),
            vec![
                ("GFX".to_string(), retch_sysinfo::GpuEngineKind::Graphics),
                ("Media".to_string(), retch_sysinfo::GpuEngineKind::Video),
            ],
        );
        state.history.push_gpus(&[active_gpu.clone()]);
        state.snapshot.gpus = Some(vec![active_gpu]);

        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();

        let render_text = |term: &mut Terminal<TestBackend>, st: &TelemetryState, tab: usize| {
            let mut ui = UiState {
                active_tab: tab,
                mirrored: true,
                ..Default::default()
            };
            term.draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    st,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
            term.backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };

        // Active engine-only GPU shows derived utilization and never renders "--  --  --".
        let ov_active = render_text(&mut terminal, &state, 0);
        assert!(ov_active.contains("0.0%"), "missing derived GPU util");
        assert!(!ov_active.contains("--  --  --"));
        assert!(ov_active.contains("Eng│ GFX 0%"));

        let gpu_active = render_text(&mut terminal, &state, 2);
        assert!(gpu_active.contains("Engines"));
        assert!(!gpu_active.contains("--  --"));

        // Suspended tick keeps both Overview Eng strip and GPU/NPU Engines section mounted.
        let mut susp_gpu = retch_sysinfo::GpuLiveSnapshot::default();
        susp_gpu.name = "Intel Iris Xe".to_string();
        susp_gpu.card_id = Some("card1".to_string());
        susp_gpu.vendor = Some("Intel".to_string());
        susp_gpu.suspended = true;
        state.snapshot.gpus = Some(vec![susp_gpu]);

        let ov_susp = render_text(&mut terminal, &state, 0);
        assert!(ov_susp.contains("[D3cold]"));
        assert!(ov_susp.contains("Eng│ GFX 0%"));

        let gpu_susp = render_text(&mut terminal, &state, 2);
        assert!(gpu_susp.contains("[D3cold]"));
        assert!(gpu_susp.contains("Engines"));
        assert!(gpu_susp.contains("GFX"));
        assert!(gpu_susp.contains("Media"));
    }

    #[test]
    fn missing_optional_fields_render_cleanly_without_placeholders() {
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let render_text = |term: &mut Terminal<TestBackend>, st: &TelemetryState, tab: usize| {
            let mut ui = UiState {
                active_tab: tab,
                mirrored: true,
                ..Default::default()
            };
            term.draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    st,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
            term.backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };

        // 1. VRAM-less integrated GPU omits VRAM row on Overview, omits VRAM:/clk -- on GPU/NPU,
        //    and displays "shared memory" when static hardware marks it Integrated.
        let mut state = sample_state();
        state.history.gpu_has_vram_pct.clear();
        state.history.gpu_known_engines.clear();
        let mut igpu_info = retch_sysinfo::GpuInfo::default();
        igpu_info.name = "Intel Iris Xe".to_string();
        igpu_info.gpu_type = Some("Integrated".to_string());
        Arc::make_mut(&mut state.static_hw).gpus = vec![igpu_info];
        let mut igpu = retch_sysinfo::GpuLiveSnapshot::default();
        igpu.name = "Intel Iris Xe".to_string();
        igpu.card_id = Some("card1".to_string());
        igpu.vendor = Some("Intel".to_string());
        state.snapshot.gpus = Some(vec![igpu]);

        let ov = render_text(&mut terminal, &state, 0);
        assert!(
            !ov.contains("VRAM│") && !ov.contains(" VRAM "),
            "expected VRAM row omitted on Overview for VRAM-less iGPU"
        );
        let gpu_txt = render_text(&mut terminal, &state, 2);
        assert!(
            gpu_txt.contains("shared memory"),
            "expected shared memory label on GPU/NPU for Integrated GPU"
        );
        assert!(!gpu_txt.contains("VRAM: --"));
        assert!(!gpu_txt.contains("clk --"));
        assert!(!gpu_txt.contains("VRAM"));

        // 2. Unified-memory GPU (used-only VRAM) shows used bytes cleanly without fake 0% bar.
        let mut ugpu = retch_sysinfo::GpuLiveSnapshot::default();
        ugpu.name = "Unified GPU".to_string();
        ugpu.vram_used_bytes = Some(512 * 1024 * 1024);
        state.snapshot.gpus = Some(vec![ugpu]);

        let ov_u = render_text(&mut terminal, &state, 0);
        assert!(ov_u.contains("VRAM│ 512 MiB"), "missing unified VRAM text");
        let gpu_u = render_text(&mut terminal, &state, 2);
        assert!(gpu_u.contains("VRAM 512 MiB"), "missing unified VRAM line");
        assert!(!gpu_u.contains("VRAM: --"));

        // 3. Discrete GPU retains VRAM wave/bar layout across D3cold suspend via gpu_has_vram_pct.
        let mut dgpu_active = retch_sysinfo::GpuLiveSnapshot::default();
        dgpu_active.name = "Discrete GPU".to_string();
        dgpu_active.mem_util_pct = Some(25);
        dgpu_active.vram_used_bytes = Some(1024 * 1024 * 1024);
        dgpu_active.vram_total_bytes = Some(4 * 1024 * 1024 * 1024);
        state.history.push_gpus(&[dgpu_active]);
        let mut dgpu_susp = retch_sysinfo::GpuLiveSnapshot::default();
        dgpu_susp.name = "Discrete GPU".to_string();
        dgpu_susp.suspended = true;
        state.snapshot.gpus = Some(vec![dgpu_susp]);

        let ov_d = render_text(&mut terminal, &state, 0);
        assert!(
            ov_d.contains("VRAM│"),
            "expected suspended dGPU to retain VRAM row on Overview"
        );
        let gpu_d = render_text(&mut terminal, &state, 2);
        assert!(
            gpu_d.contains("VRAM") && gpu_d.contains("runtime-suspended"),
            "expected suspended dGPU to retain VRAM layout and show runtime-suspended"
        );

        // 4. CPU omits `pwr --` when sensors.power is empty.
        let mut sensors = retch_sysinfo::SensorsSnapshot::default();
        let mut temp = retch_sysinfo::TempReading::default();
        temp.chip = "coretemp".to_string();
        temp.label = "Core 0".to_string();
        temp.category = SensorCategory::Cpu;
        temp.temp_c = 42.0;
        sensors.temperatures = vec![temp];
        state.snapshot.sensors = Some(sensors);

        let cpu_txt = render_text(&mut terminal, &state, 1);
        assert!(
            !cpu_txt.contains("pwr --"),
            "expected pwr -- omitted when no package/PPT power rail is present"
        );

        // 5. Sensors displays "No power sensors exposed" and omits `-/-` when limits are None.
        let sens_txt = render_text(&mut terminal, &state, 5);
        assert!(sens_txt.contains("No power sensors exposed"));
        assert!(!sens_txt.contains("-/-"));

        // 6. Disk/Net omits `--/--`, `--` link speed, `pkt --`, and `err --` when None.
        let mut disk = retch_sysinfo::DiskIoSnapshot::default();
        disk.device = "nvme0n1".to_string();
        disk.read_bytes_per_sec = 1024.0;
        state.snapshot.disk_io = Some(vec![disk]);
        let mut net = retch_sysinfo::NetIoSnapshot::default();
        net.interface = "wlan0".to_string();
        net.is_up = true;
        net.is_active = true;
        state.snapshot.net_io = Some(vec![net]);

        let io_txt = render_text(&mut terminal, &state, 3);
        assert!(!io_txt.contains("--/--"));
        assert!(!io_txt.contains("pkt --"));
        assert!(!io_txt.contains("err --"));
        assert!(!io_txt.contains("wlan0     --"));
    }

    #[test]
    fn macos_and_battery_not_charging_render_cleanly() {
        let mut state = sample_state();
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);

        // BatteryState::NotCharging renders human-readable label on GPU/NPU and Sensors tabs.
        let mut bat = retch_sysinfo::BatteryLiveSnapshot::default();
        bat.percentage = 80.0;
        bat.state = retch_sysinfo::BatteryState::NotCharging;
        bat.health_pct = Some(98.6);
        bat.power_watts = Some(0.0);
        bat.voltage_v = Some(12.45);
        bat.cycle_count = Some(56);
        state.snapshot.battery = Some(bat);

        // Unified-memory GPU + idle NPU with static specs fallback.
        let mut gpu_info = retch_sysinfo::GpuInfo::default();
        gpu_info.name = "Apple M3 Pro".to_string();
        gpu_info.cores = Some(18);
        gpu_info.clock_mhz = Some(1380);
        gpu_info.gpu_type = Some("Integrated".to_string());
        Arc::make_mut(&mut state.static_hw).gpus = vec![gpu_info];

        let mut eng_ren = retch_sysinfo::GpuEngineSnapshot::default();
        eng_ren.name = "Renderer".to_string();
        eng_ren.kind = retch_sysinfo::GpuEngineKind::Graphics;
        eng_ren.util_pct = 0.0;
        let mut eng_til = retch_sysinfo::GpuEngineSnapshot::default();
        eng_til.name = "Tiler".to_string();
        eng_til.kind = retch_sysinfo::GpuEngineKind::Tiler;
        eng_til.util_pct = 0.0;

        let mut gpu = retch_sysinfo::GpuLiveSnapshot::default();
        gpu.name = "Apple M3 Pro".to_string();
        gpu.vendor = Some("Apple".to_string());
        gpu.util_pct = Some(0);
        gpu.vram_used_bytes = Some(16 * 1024 * 1024);
        gpu.engines = vec![eng_ren, eng_til];
        state.snapshot.gpus = Some(vec![gpu]);

        let mut npu = retch_sysinfo::NpuLiveSnapshot::default();
        npu.name = "Apple Neural Engine".to_string();
        npu.device_id = Some("ane0".to_string());
        npu.util_pct = Some(0);
        state.snapshot.npus = Some(vec![npu]);

        state
            .history
            .push_gpus(state.snapshot.gpus.as_deref().unwrap());
        state
            .history
            .push_npus(state.snapshot.npus.as_deref().unwrap());

        // Omit optional CPU freq/load and Process Inspector metadata cleanly.
        if let Some(ref mut cpu) = state.snapshot.cpu {
            cpu.avg_freq_mhz = None;
        }
        state.snapshot.load_avg = None;

        // Sensors: macOS duplicate chip==label (high_c None upstream in retch-sysinfo 0.3.4+) + Linux real threshold.
        let mut sensors = retch_sysinfo::SensorsSnapshot::default();
        let mut mac_t = retch_sysinfo::TempReading::default();
        mac_t.chip = "gas gauge battery".to_string();
        mac_t.label = "gas gauge battery".to_string();
        mac_t.category = SensorCategory::Battery;
        mac_t.temp_c = 23.8;
        mac_t.high_c = None;
        let mut linux_t = retch_sysinfo::TempReading::default();
        linux_t.chip = "coretemp".to_string();
        linux_t.label = "Core 0".to_string();
        linux_t.category = SensorCategory::Cpu;
        linux_t.temp_c = 82.0;
        linux_t.high_c = Some(80.0);
        linux_t.crit_c = Some(100.0);
        sensors.temperatures = vec![linux_t, mac_t];
        state.snapshot.sensors = Some(sensors);

        // Net/Disk: upstream-deduplicated filesystems + noisy idle virtual interfaces.
        let mut fs_root = retch_sysinfo::FilesystemSnapshot::default();
        fs_root.mount_point = "/".to_string();
        fs_root.device = "Macintosh HD".to_string();
        fs_root.fs_type = "apfs".to_string();
        fs_root.total_bytes = 1_000_000_000;
        let mut fs_ext = retch_sysinfo::FilesystemSnapshot::default();
        fs_ext.mount_point = "/Volumes/Ext".to_string();
        fs_ext.device = "Ext".to_string();
        fs_ext.fs_type = "apfs".to_string();
        fs_ext.total_bytes = 2_000_000_000;
        state.snapshot.filesystems = Some(vec![fs_root, fs_ext]);

        let mk_net = |name: &str, act: bool, up: bool, spd: Option<u64>, rx: u64, tx: u64| {
            let mut n = retch_sysinfo::NetIoSnapshot::default();
            n.interface = name.to_string();
            n.is_active = act;
            n.is_up = up;
            n.link_speed_mbps = spd;
            n.rx_total_bytes = rx;
            n.tx_total_bytes = tx;
            n
        };
        state.snapshot.net_io = Some(vec![
            mk_net("anpi0", false, true, None, 0, 0),
            mk_net("anpi1", false, true, None, 0, 0),
            mk_net("anpi2", false, true, None, 0, 0),
            mk_net("ap1", false, true, None, 0, 0),
            mk_net("bridge0", false, true, None, 0, 0),
            mk_net("gif0", false, false, None, 0, 0),
            mk_net("utun100", false, true, None, 31_000_000, 147_000_000),
            mk_net("en0", false, true, Some(240), 186_000_000, 18_000_000),
            mk_net("en9", true, true, Some(1000), 421_000_000, 325_000_000),
        ]);

        // Process with missing uid, nice, and disk I/O.
        let proc_fixture: retch_sysinfo::ProcessSnapshot =
            serde_json::from_value(serde_json::json!({
                "pid": 4242,
                "ppid": 1,
                "uid": null,
                "user": "alice",
                "name": "worker",
                "cmdline": "/usr/bin/worker",
                "state": "Running",
                "cpu_pct": 12.5,
                "mem_rss_bytes": 1048576,
                "mem_virt_bytes": 2097152,
                "mem_pct": 0.5,
                "disk_read_bytes_per_sec": null,
                "disk_write_bytes_per_sec": null,
                "threads": 4,
                "nice": null,
                "uptime_secs": 90,
                "start_id": 123456,
            }))
            .expect("process fixture");
        state.snapshot.processes = Some(vec![proc_fixture]);

        // GPU/NPU tab at both 80x24 and 120x40.
        for (w, h) in [(80u16, 24u16), (120, 40)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut ui = UiState {
                active_tab: 2,
                ..Default::default()
            };
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    render_frame(
                        frame.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(
                text.contains("Not charging") && !text.contains("NotCharging"),
                "battery state formatting wrong at {w}x{h}: {text}"
            );
            for token in [
                "└",
                "─",
                "max clk 1.38 GHz",
                "18 cores",
                "Renderer",
                "Tiler",
            ] {
                assert!(
                    text.contains(token),
                    "missing {token:?} on GPU/NPU tab at {w}x{h}: {text}"
                );
            }
        }

        // Overview tab: compact Renderer name and omitted CPU freq/load.
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let mut ui = UiState {
            active_tab: 0,
            mirrored: true,
            ..Default::default()
        };
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        {
            let buf = terminal.backend().buffer();
            let row_text = |y: u16| -> String { (0..120).map(|x| buf[(x, y)].symbol()).collect() };
            let full: String = buf.content().iter().map(|c| c.symbol()).collect();
            assert!(full.contains("Render 0%"), "missing compact Render 0%");
            let cpu_hdr = (0..40)
                .map(row_text)
                .find(|r| r.contains("▎ CPU "))
                .expect("CPU header missing");
            assert!(
                !cpu_hdr.contains("--") && !cpu_hdr.contains("load"),
                "unexpected placeholder in Overview CPU header: {cpu_hdr:?}"
            );
        }

        // CPU tab omits missing avg_freq_mhz placeholder.
        ui.active_tab = 1;
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        {
            let buf = terminal.backend().buffer();
            let cpu_hdr = (0..40)
                .map(|y| (0..120).map(|x| buf[(x, y)].symbol()).collect::<String>())
                .find(|r| r.contains("▎ CPU "))
                .expect("CPU tab header missing");
            assert!(
                !cpu_hdr.contains("--"),
                "unexpected placeholder in CPU tab header: {cpu_hdr:?}"
            );
        }

        // Disk/Net tab deduplicates APFS Data volume and orders active interfaces first.
        ui.active_tab = 3;
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        {
            let buf = terminal.backend().buffer();
            let row_text = |y: u16| -> String { (0..120).map(|x| buf[(x, y)].symbol()).collect() };
            let full: String = buf.content().iter().map(|c| c.symbol()).collect();
            assert!(!full.contains("/System/Volumes/Data"));
            assert!(full.contains("/Volumes/Ext"));
            let find_row = |needle: &str| {
                (0..40)
                    .find(|&y| row_text(y).contains(needle))
                    .unwrap_or_else(|| panic!("missing {needle:?} in Disk/Net view"))
            };
            let r_en9 = find_row(" en9 ");
            let r_en0 = find_row(" en0 ");
            let r_utun = find_row(" utun100 ");
            let r_anpi = find_row(" anpi0 ");
            assert!(
                r_en9 < r_en0 && r_en0 < r_utun && r_utun < r_anpi,
                "unexpected interface row order: en9={r_en9} en0={r_en0} utun100={r_utun} anpi0={r_anpi}"
            );
        }

        // Processes Inspector omits optional uid, nice, and disk I/O placeholders.
        ui.active_tab = 4;
        ui.proc_ui.show_inspector = true;
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        {
            let buf = terminal.backend().buffer();
            let row_text = |y: u16| -> String { (0..120).map(|x| buf[(x, y)].symbol()).collect() };
            let insp_y = (0..40)
                .find(|&y| row_text(y).contains("Inspector"))
                .expect("Inspector header missing");
            let insp_block: String = (insp_y..39).map(row_text).collect();
            for forbidden in ["--", "UID ", "Nice ", "Disk R"] {
                assert!(
                    !insp_block.contains(forbidden),
                    "unexpected {forbidden:?} in Process Inspector: {insp_block:?}"
                );
            }
        }

        // Sensors tab deduplicates macOS labels, filters session peaks, and keeps Linux limits.
        ui.active_tab = 5;
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        let row_text = |y: u16| -> String { (0..120).map(|x| buf[(x, y)].symbol()).collect() };
        let full: String = buf.content().iter().map(|c| c.symbol()).collect();
        assert!(full.contains("Not charging") && !full.contains("NotCharging"));
        assert_eq!(full.matches("gas gauge battery").count(), 1);
        assert!(!full.contains("24°C/-"));
        assert!(full.contains("80°C/100°C"));

        let mac_y = (0..40)
            .find(|&y| row_text(y).contains("gas gauge battery"))
            .expect("macOS battery sensor row missing");
        let mac_row = row_text(mac_y);
        let mac_col = mac_row[..mac_row.find("24°C").unwrap()].chars().count() as u16;
        assert_eq!(buf[(mac_col, mac_y)].fg, theme.good);

        let linux_y = (0..40)
            .find(|&y| row_text(y).contains("Core 0"))
            .expect("Linux CPU sensor row missing");
        let linux_row = row_text(linux_y);
        let linux_col = linux_row[..linux_row.find("82°C").unwrap()].chars().count() as u16;
        assert_eq!(buf[(linux_col, linux_y)].fg, theme.warn);
    }

    #[test]
    fn none_theme_renders_all_tabs_and_process_styles_with_reset_surfaces() {
        let state = sample_state();
        let theme = Theme::from_id(ThemeId::None, false);
        let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
        let mut ui = UiState {
            mirrored: true,
            ..Default::default()
        };
        for tab in 0..6 {
            ui.active_tab = tab;
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    render_frame(
                        frame.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
        }
        // Overview pill includes `none` at width >= 112 and preserves Color::Reset surface.
        ui.active_tab = 0;
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        let ov_buf = terminal.backend().buffer();
        let top_row: String = (0..120).map(|x| ov_buf[(x, 0)].symbol()).collect();
        assert!(
            top_row.contains("none"),
            "expected theme pill 'none': {top_row}"
        );
        assert_eq!(ov_buf[(0, 0)].bg, ratatui::style::Color::Reset);

        // Processes tab uses UNDERLINED header and REVERSED selection when surface/selection_bg are Reset.
        ui.active_tab = 4;
        ui.proc_ui.selected = 0;
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        let proc_buf = terminal.backend().buffer();
        let hdr_y = ui.proc_ui.header_row;
        assert!(
            proc_buf[(1, hdr_y)]
                .modifier
                .contains(ratatui::style::Modifier::UNDERLINED)
        );
        assert_eq!(proc_buf[(1, hdr_y)].bg, ratatui::style::Color::Reset);
        if state
            .snapshot
            .processes
            .as_ref()
            .is_some_and(|p| !p.is_empty())
        {
            let sel_y = ui.proc_ui.table_area.y;
            assert!(
                proc_buf[(1, sel_y)]
                    .modifier
                    .contains(ratatui::style::Modifier::REVERSED)
            );
            assert_eq!(proc_buf[(1, sel_y)].bg, ratatui::style::Color::Reset);
        }

        // Help and signal modals also render cleanly under `none`.
        ui.show_help = true;
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        ui.show_help = false;
        ui.proc_ui.signal_modal = Some((1234, 5678, "testproc".to_string(), 0));
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
    }

    #[test]
    fn expanded_process_inspector_renders_all_cards_scrolls_and_rejects_stale_detail() {
        let mut state = sample_state();
        let procs: Vec<retch_sysinfo::ProcessSnapshot> = serde_json::from_value(serde_json::json!([
            {
                "pid": 1, "ppid": 0, "uid": 0, "user": "root", "name": "systemd",
                "cmdline": "/usr/lib/systemd/systemd", "state": "Sleeping",
                "cpu_pct": 0.2, "mem_rss_bytes": 12_582_912, "mem_virt_bytes": 100_000_000,
                "mem_pct": 0.1, "disk_read_bytes_per_sec": null, "disk_write_bytes_per_sec": null,
                "threads": 1, "nice": 0, "uptime_secs": 3600, "start_id": 10
            },
            {
                "pid": 420, "ppid": 1, "uid": 1000, "user": "alice", "name": "worker",
                "cmdline": "/usr/bin/worker --mode fast --threads 4 --config /etc/worker/prod.toml --extra long-value-that-wraps-cleanly",
                "state": "Running",
                "cpu_pct": 37.5, "mem_rss_bytes": 268_435_456, "mem_virt_bytes": 1_073_741_824,
                "mem_pct": 1.6, "disk_read_bytes_per_sec": 4096.0, "disk_write_bytes_per_sec": 8192.0,
                "threads": 4, "nice": -2, "uptime_secs": 125, "start_id": 4200
            },
            {
                "pid": 421, "ppid": 420, "uid": 1000, "user": "alice", "name": "subtask",
                "cmdline": "/usr/bin/subtask", "state": "Sleeping",
                "cpu_pct": 5.5, "mem_rss_bytes": 67_108_864, "mem_virt_bytes": 200_000_000,
                "mem_pct": 0.4, "disk_read_bytes_per_sec": null, "disk_write_bytes_per_sec": null,
                "threads": 2, "nice": 0, "uptime_secs": 90, "start_id": 4210
            }
        ]))
        .expect("process list fixture");
        state.snapshot.processes = Some(procs);

        let mut detail = retch_sysinfo::ProcessDetail::default();
        detail.pid = 420;
        detail.ppid = 1;
        detail.start_id = 4200;
        detail.pgid = Some(420);
        detail.sid = Some(420);
        detail.uid = Some(1000);
        detail.gid = Some(1000);
        detail.group = Some("alice".to_string());
        detail.tty = Some("pts/3".to_string());
        detail.cgroup = Some("/user.slice/app.scope".to_string());
        detail.seccomp = Some("filter".to_string());
        detail.tracer_pid = Some(999);
        detail.exe = Some("/usr/bin/worker".to_string());
        detail.exe_deleted = true;
        detail.cwd = Some("/home/alice/project".to_string());
        detail.root = Some("/".to_string());
        detail.cmdline = Some(
            "/usr/bin/worker --mode fast --threads 4 --config /etc/worker/prod.toml --extra long-value-that-wraps-cleanly".to_string(),
        );
        detail.priority = Some(18);
        detail.nice = Some(-2);
        detail.cpu_core = Some(3);
        detail.cpu_affinity = Some("0-15".to_string());
        detail.cpu_user_ms = Some(12_400);
        detail.cpu_system_ms = Some(1_200);
        detail.voluntary_ctxt_switches = Some(5_000);
        detail.nonvoluntary_ctxt_switches = Some(320);
        detail.mem_peak_rss_bytes = Some(300_000_000);
        detail.mem_anon_bytes = Some(200_000_000);
        detail.mem_file_bytes = Some(60_000_000);
        detail.mem_shared_bytes = Some(8_000_000);
        detail.mem_swap_bytes = Some(0);
        detail.minor_faults = Some(14_200);
        detail.major_faults = Some(12);
        detail.oom_score = Some(250);
        detail.oom_score_adj = Some(0);
        detail.io_read_bytes = Some(10_485_760);
        detail.io_write_bytes = Some(2_097_152);
        detail.io_rchar_bytes = Some(20_971_520);
        detail.io_wchar_bytes = Some(4_194_304);
        detail.io_read_syscalls = Some(1_234);
        detail.io_write_syscalls = Some(567);
        detail.open_fds = Some(24);
        detail.fd_soft_limit = Some(1024);
        detail.fd_hard_limit = Some(4096);
        detail.env_count = Some(42);
        detail.wchan = Some("do_epoll_wait".to_string());

        state.inspected_target = Some((420, 4200));
        state.inspected_detail = Some(detail);

        let theme = Theme::from_id(ThemeId::None, false);
        // Two-column layout at 120x36.
        let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
        let mut ui = UiState {
            active_tab: 4,
            ..Default::default()
        };
        ui.proc_ui.selected_pid = Some(420);
        ui.proc_ui.show_inspector = true;
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        let full: String = buf.content().iter().map(|c| c.symbol()).collect();
        for token in [
            "Identity & Ownership",
            "Scheduling & CPU",
            "Memory",
            "Disk I/O & Open Files",
            "Process Lineage & Children",
            "Paths & Command Line",
            "[deleted]",
            "systemd (1) › worker (420)",
            "1 direct · 1 desc",
            "24/1024",
            "Esc/i",
        ] {
            assert!(full.contains(token), "missing {token:?} in inspector view");
        }
        assert!(!full.contains("Env Vars"));
        // Scheduling card renders in the right column (x >= 60).
        let right_half: String = (0..36)
            .map(|y| (60..120).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect();
        assert!(right_half.contains("Scheduling & CPU"));

        // Narrow 80x24 uses single-column layout and clamps extreme scroll.
        let mut narrow = Terminal::new(TestBackend::new(80, 24)).unwrap();
        ui.proc_ui.inspector_scroll = 9999;
        narrow
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        assert!(ui.proc_ui.inspector_scroll < 100);

        // Stale detail from a different PID must never be displayed.
        ui.proc_ui.selected_pid = Some(421);
        ui.proc_ui.inspector_scroll = 0;
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        let stale_txt: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(!stale_txt.contains("[deleted]"));
        assert!(!stale_txt.contains("24/1024"));
    }

    #[test]
    fn cpu_tab_shows_mini_top_procs_when_space_allows_and_omits_when_tight() {
        let mut state = sample_state();
        if let Some(ref mut cpu) = state.snapshot.cpu {
            let template = cpu.cores[0].clone();
            cpu.cores = (0..8)
                .map(|i| {
                    let mut c = template.clone();
                    c.id = i;
                    c
                })
                .collect();
        }
        let procs: Vec<retch_sysinfo::ProcessSnapshot> = serde_json::from_value(serde_json::json!([
            {
                "pid": 100, "ppid": 1, "uid": 1000, "user": "alice", "name": "busy-app",
                "cmdline": "/usr/bin/busy-app", "state": "Running",
                "cpu_pct": 45.0, "mem_rss_bytes": 1048576, "mem_virt_bytes": 2097152,
                "mem_pct": 0.5, "disk_read_bytes_per_sec": null, "disk_write_bytes_per_sec": null,
                "threads": 2, "nice": 0, "uptime_secs": 30, "start_id": 1000
            }
        ]))
        .expect("cpu tab proc fixture");
        state.snapshot.processes = Some(procs);
        let theme = Theme::from_id(ThemeId::None, false);

        // 120x36 with 8 cores has ample vertical room -> shows Top Processes.
        let mut big = Terminal::new(TestBackend::new(120, 36)).unwrap();
        let mut ui = UiState {
            active_tab: 1,
            ..Default::default()
        };
        big.draw(|frame| {
            let area = frame.area();
            render_frame(
                frame.buffer_mut(),
                area,
                &state,
                &mut ui,
                &theme,
                Instant::now(),
            );
        })
        .unwrap();
        let big_txt: String = big
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(big_txt.contains("Top Processes"));
        assert!(big_txt.contains("Enter: Processes"));
        assert!(big_txt.contains("busy-app"));

        // 80x24 with 16 cores is too tight -> omits Top Processes cleanly.
        if let Some(ref mut cpu) = state.snapshot.cpu {
            let template = cpu.cores[0].clone();
            cpu.cores = (0..16)
                .map(|i| {
                    let mut c = template.clone();
                    c.id = i;
                    c
                })
                .collect();
        }
        let mut small = Terminal::new(TestBackend::new(80, 24)).unwrap();
        small
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        let small_txt: String = small
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(!small_txt.contains("Top Processes"));
    }

    #[test]
    fn network_headers_show_bit_rates_while_disk_stays_bytes_per_sec() {
        let mut state = sample_state();
        state.history.net_tx_total.push(125_000.0); // 1.00 Mbps
        state.history.net_rx_total.push(1_550_000.0); // 12.4 Mbps
        state.history.disk_read_total.push(1_048_576.0); // 1.00 MiB/s
        state.history.disk_write_total.push(2_097_152.0); // 2.00 MiB/s
        let mut net = retch_sysinfo::NetIoSnapshot::default();
        net.interface = "eth0".to_string();
        net.is_up = true;
        net.is_active = true;
        net.rx_bytes_per_sec = 1_550_000.0;
        net.tx_bytes_per_sec = 125_000.0;
        net.rx_total_bytes = 5_242_880;
        net.tx_total_bytes = 1_048_576;
        state.snapshot.net_io = Some(vec![net]);
        let theme = Theme::from_id(ThemeId::None, false);
        let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();

        for tab in [0usize, 3] {
            let mut ui = UiState {
                active_tab: tab,
                mirrored: true,
                ..Default::default()
            };
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    render_frame(
                        frame.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
            let txt: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(txt.contains("1.00 Mbps"), "missing 1.00 Mbps on tab {tab}");
            assert!(txt.contains("12.4 Mbps"), "missing 12.4 Mbps on tab {tab}");
            assert!(
                txt.contains("1.00 MiB/s"),
                "missing 1.00 MiB/s on tab {tab}"
            );
            assert!(
                txt.contains("2.00 MiB/s"),
                "missing 2.00 MiB/s on tab {tab}"
            );
        }
    }

    #[test]
    fn process_inspector_shows_scrollbar_badge_and_scrolls_to_bottom() {
        let mut state = sample_state();
        let mut procs: Vec<retch_sysinfo::ProcessSnapshot> = vec![
            serde_json::from_value(serde_json::json!({
                "pid": 1, "ppid": 0, "uid": 0, "user": "root", "name": "systemd",
                "cmdline": "/usr/lib/systemd/systemd", "state": "Sleeping",
                "cpu_pct": 0.2, "mem_rss_bytes": 12_582_912, "mem_virt_bytes": 100_000_000,
                "mem_pct": 0.1, "disk_read_bytes_per_sec": null, "disk_write_bytes_per_sec": null,
                "threads": 1, "nice": 0, "uptime_secs": 3600, "start_id": 10
            }))
            .unwrap(),
            serde_json::from_value(serde_json::json!({
                "pid": 420, "ppid": 1, "uid": 1000, "user": "alice", "name": "worker",
                "cmdline": "/usr/bin/worker --mode fast --threads 4 --config /etc/worker/prod.toml --extra long-value-that-wraps-cleanly",
                "state": "Running",
                "cpu_pct": 37.5, "mem_rss_bytes": 268_435_456, "mem_virt_bytes": 1_073_741_824,
                "mem_pct": 1.6, "disk_read_bytes_per_sec": 4096.0, "disk_write_bytes_per_sec": 8192.0,
                "threads": 4, "nice": -2, "uptime_secs": 125, "start_id": 4200
            }))
            .unwrap(),
        ];
        // Add enough direct children to guarantee overflow even on 120x36.
        for i in 0..10u32 {
            procs.push(
                serde_json::from_value(serde_json::json!({
                    "pid": 500 + i, "ppid": 420, "uid": 1000, "user": "alice",
                    "name": format!("child-{i}"), "cmdline": format!("/usr/bin/child-{i}"),
                    "state": "Sleeping", "cpu_pct": 1.0, "mem_rss_bytes": 10_000_000,
                    "mem_virt_bytes": 20_000_000, "mem_pct": 0.1,
                    "disk_read_bytes_per_sec": null, "disk_write_bytes_per_sec": null,
                    "threads": 1, "nice": 0, "uptime_secs": 10, "start_id": 5000 + i as u64
                }))
                .unwrap(),
            );
        }
        state.snapshot.processes = Some(procs);

        let mut detail = retch_sysinfo::ProcessDetail::default();
        detail.pid = 420;
        detail.ppid = 1;
        detail.start_id = 4200;
        detail.pgid = Some(420);
        detail.sid = Some(420);
        detail.uid = Some(1000);
        detail.gid = Some(1000);
        detail.group = Some("alice".to_string());
        detail.tty = Some("pts/3".to_string());
        detail.cgroup = Some("/user.slice/app.scope".to_string());
        detail.seccomp = Some("filter".to_string());
        detail.exe = Some("/usr/bin/worker".to_string());
        detail.cwd = Some("/home/alice/project".to_string());
        detail.cmdline = Some(
            "/usr/bin/worker --mode fast --threads 4 --config /etc/worker/prod.toml --tail-marker-xyz"
                .to_string(),
        );
        detail.priority = Some(18);
        detail.nice = Some(-2);
        detail.cpu_core = Some(3);
        detail.cpu_user_ms = Some(12_400);
        detail.cpu_system_ms = Some(1_200);
        detail.mem_peak_rss_bytes = Some(300_000_000);
        detail.mem_anon_bytes = Some(200_000_000);
        detail.minor_faults = Some(14_200);
        detail.oom_score = Some(250);
        detail.io_read_bytes = Some(10_485_760);
        detail.io_write_bytes = Some(2_097_152);
        detail.open_fds = Some(24);
        detail.fd_soft_limit = Some(1024);
        detail.env_count = Some(42);
        state.inspected_target = Some((420, 4200));
        state.inspected_detail = Some(detail);

        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        for (w, h) in [(120u16, 36u16), (80, 24)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut ui = UiState {
                active_tab: 4,
                ..Default::default()
            };
            ui.proc_ui.selected_pid = Some(420);
            ui.proc_ui.show_inspector = true;

            terminal
                .draw(|frame| {
                    let area = frame.area();
                    render_frame(
                        frame.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
            {
                let buf = terminal.backend().buffer();
                let row_text =
                    |y: u16| -> String { (0..w).map(|x| buf[(x, y)].symbol()).collect() };
                let insp_hdr_y = ui.proc_ui.inspector_area.y - 1;
                let hdr = row_text(insp_hdr_y);
                assert!(
                    hdr.contains('↓') && hdr.contains("[Esc/i]"),
                    "expected right-aligned ↓ badge and [Esc/i] at {w}x{h}: {hdr:?}"
                );
                let sb_x = ui.proc_ui.inspector_area.right() - 1;
                assert!(
                    (ui.proc_ui.inspector_area.y..ui.proc_ui.inspector_area.bottom())
                        .any(|y| buf[(sb_x, y)].symbol() == "┃"),
                    "expected scrollbar thumb at {w}x{h}"
                );
                assert!(
                    (ui.proc_ui.inspector_area.y..ui.proc_ui.inspector_area.bottom())
                        .any(|y| buf[(sb_x, y)].symbol() == "│"),
                    "expected scrollbar track at {w}x{h}"
                );
                let status = row_text(h - 1);
                let has_expected = status.contains("Scroll")
                    && status.contains("Proc")
                    && status.contains("CPU%")
                    && (w < 120 || status.contains("Sort"));
                assert!(
                    has_expected,
                    "unexpected inspector status hints at {w}x{h}: {status:?}"
                );
            }

            // Scrolling to bottom shows the wrapped command marker and flips badge arrow to ↑.
            ui.proc_ui.inspector_scroll = usize::MAX;
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    render_frame(
                        frame.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
            let buf = terminal.backend().buffer();
            let row_text = |y: u16| -> String { (0..w).map(|x| buf[(x, y)].symbol()).collect() };
            let insp_hdr_y = ui.proc_ui.inspector_area.y - 1;
            let hdr = row_text(insp_hdr_y);
            assert!(
                hdr.contains('↑'),
                "expected ↑ badge at bottom of inspector at {w}x{h}: {hdr:?}"
            );
            let full: String = buf.content().iter().map(|c| c.symbol()).collect();
            assert!(
                full.contains("--tail-marker-xyz"),
                "expected scrolled inspector to show bottom command text at {w}x{h}"
            );
        }
    }

    #[test]
    fn process_table_shows_scrollbar_and_new_sort_headers() {
        let mut state = sample_state();
        let procs: Vec<retch_sysinfo::ProcessSnapshot> = (0..40u32)
            .map(|i| {
                serde_json::from_value(serde_json::json!({
                    "pid": 100 + i, "ppid": 1, "uid": 1000, "user": format!("u{i}"),
                    "name": format!("proc-{i}"), "cmdline": format!("/usr/bin/proc-{i}"),
                    "state": "Running", "cpu_pct": i as f32, "mem_rss_bytes": 1024 * (i as u64 + 1),
                    "mem_virt_bytes": 2048, "mem_pct": 0.5,
                    "disk_read_bytes_per_sec": null, "disk_write_bytes_per_sec": null,
                    "threads": 1, "nice": 0, "uptime_secs": i as u64 * 10, "start_id": i as u64 + 1
                }))
                .unwrap()
            })
            .collect();
        state.snapshot.processes = Some(procs);

        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
        let mut ui = UiState {
            active_tab: 4,
            ..Default::default()
        };

        for (col, expected_hdr) in [
            (views::processes::SortColumn::User, "USER▲"),
            (views::processes::SortColumn::State, "S▲"),
            (views::processes::SortColumn::Uptime, "UP▼"),
        ] {
            ui.proc_ui.select_sort(col);
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    render_frame(
                        frame.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
            let buf = terminal.backend().buffer();
            let row_text = |y: u16| -> String { (0..120).map(|x| buf[(x, y)].symbol()).collect() };
            let proc_hdr = row_text(2);
            assert!(
                proc_hdr.contains("/40 ↓"),
                "expected right-aligned scroll badge on Processes header: {proc_hdr:?}"
            );
            let table_hdr = row_text(ui.proc_ui.header_row);
            assert!(
                table_hdr.contains(expected_hdr),
                "expected {expected_hdr:?} in header: {table_hdr:?}"
            );
            let sb_x = ui.proc_ui.table_area.right() - 1;
            assert!(
                (ui.proc_ui.table_area.y..ui.proc_ui.table_area.bottom())
                    .any(|y| buf[(sb_x, y)].symbol() == "┃"),
                "expected scrollbar thumb on overflowing process table"
            );
        }
    }

    #[test]
    fn net_disk_tab_shows_scrollbars_badges_clamps_and_scrolls_all_panes() {
        let mut state = sample_state();
        state.snapshot.net_io = Some(
            (0..15u32)
                .map(|i| {
                    let mut n = retch_sysinfo::NetIoSnapshot::default();
                    n.interface = format!("eth{i:02}");
                    n.is_up = true;
                    n.is_active = i == 0;
                    n.rx_total_bytes = 1_000_000 - u64::from(i) * 10_000;
                    n.tx_total_bytes = 500_000;
                    n
                })
                .collect(),
        );
        state.snapshot.disk_io = Some(
            (0..10u32)
                .map(|i| {
                    let mut d = retch_sysinfo::DiskIoSnapshot::default();
                    d.device = format!("nvme{i}n1");
                    d.read_bytes_per_sec = 1024.0;
                    d.busy_pct = Some(20.0);
                    d
                })
                .collect(),
        );
        state.snapshot.filesystems = Some(
            (0..15u32)
                .map(|i| {
                    let mut fs = retch_sysinfo::FilesystemSnapshot::default();
                    fs.mount_point = format!("/mnt/vol{i:02}");
                    fs.fs_type = "ext4".to_string();
                    fs.total_bytes = 100 * 1024 * 1024 * 1024;
                    fs.used_bytes = 20 * 1024 * 1024 * 1024;
                    fs.usage_pct = 20.0;
                    fs
                })
                .collect(),
        );

        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
        let mut ui = UiState {
            active_tab: 3,
            mirrored: true,
            ..Default::default()
        };

        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        assert!(ui.io_ui.net_overflow && ui.io_ui.disk_overflow && ui.io_ui.fs_overflow);
        {
            let buf = terminal.backend().buffer();
            let row_text = |y: u16| -> String { (0..120).map(|x| buf[(x, y)].symbol()).collect() };
            let net_hdr = row_text(ui.io_ui.net_area.y);
            let disk_hdr = row_text(ui.io_ui.disk_area.y);
            let fs_hdr = row_text(ui.io_ui.fs_area.y);
            assert!(
                net_hdr.contains("● ") && net_hdr.contains("/15 ↓"),
                "expected focused badge on Interfaces: {net_hdr:?}"
            );
            assert!(
                disk_hdr.contains("/10 ↓"),
                "missing Devices badge: {disk_hdr:?}"
            );
            assert!(
                fs_hdr.contains("/15 ↓"),
                "missing Filesystems badge: {fs_hdr:?}"
            );
            for pane in [ui.io_ui.net_area, ui.io_ui.disk_area, ui.io_ui.fs_area] {
                let sb_x = pane.right() - 1;
                assert!(
                    (pane.y + 1..pane.bottom()).any(|y| buf[(sb_x, y)].symbol() == "┃"),
                    "expected scrollbar thumb in pane {pane:?}"
                );
            }
            let full: String = buf.content().iter().map(|c| c.symbol()).collect();
            assert!(!full.contains("eth14"));
            assert!(!full.contains("nvme9n1"));
            assert!(!full.contains("/mnt/vol14"));
        }

        // Scroll all three panes to the bottom and verify clamping plus revealed tail rows.
        ui.io_ui.net_scroll = usize::MAX;
        ui.io_ui.disk_scroll = usize::MAX;
        ui.io_ui.fs_scroll = usize::MAX;
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        assert!(ui.io_ui.net_scroll < 15);
        assert!(ui.io_ui.disk_scroll < 10);
        assert!(ui.io_ui.fs_scroll < 15);
        let buf = terminal.backend().buffer();
        let row_text = |y: u16| -> String { (0..120).map(|x| buf[(x, y)].symbol()).collect() };
        assert!(row_text(ui.io_ui.net_area.y).contains('↑'));
        assert!(row_text(ui.io_ui.disk_area.y).contains('↑'));
        assert!(row_text(ui.io_ui.fs_area.y).contains('↑'));
        let full: String = buf.content().iter().map(|c| c.symbol()).collect();
        assert!(full.contains("eth14"));
        assert!(full.contains("nvme9n1"));
        assert!(full.contains("/mnt/vol14"));
    }

    #[test]
    fn status_bar_hints_only_show_applicable_shortcuts_per_tab_and_modal() {
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mk_nets = |n: usize| -> Vec<retch_sysinfo::NetIoSnapshot> {
            (0..n)
                .map(|i| {
                    let mut net = retch_sysinfo::NetIoSnapshot::default();
                    net.interface = format!("eth{i:02}");
                    net.is_up = true;
                    net
                })
                .collect()
        };
        let mk_disks = |n: usize| -> Vec<retch_sysinfo::DiskIoSnapshot> {
            (0..n)
                .map(|i| {
                    let mut d = retch_sysinfo::DiskIoSnapshot::default();
                    d.device = format!("nvme{i}n1");
                    d
                })
                .collect()
        };

        let status_for = |w: u16, h: u16, st: &TelemetryState, ui: &mut UiState| -> String {
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            term.draw(|frame| {
                let area = frame.area();
                render_frame(frame.buffer_mut(), area, st, ui, &theme, Instant::now());
            })
            .unwrap();
            let buf = term.backend().buffer();
            (0..w).map(|x| buf[(x, h - 1)].symbol()).collect()
        };

        for (w, h) in [(80u16, 24u16), (120, 36)] {
            let mut state = sample_state();
            state.snapshot.net_io = Some(Vec::new());
            state.snapshot.disk_io = Some(Vec::new());
            state.snapshot.filesystems = Some(Vec::new());
            state.snapshot.gpus = Some(Vec::new());
            let mut ui = UiState::default();

            // 1 Overview: Mirror, CPU%, Help, and Quit (active_tab defaults to 0).
            let s0 = status_for(w, h, &state, &mut ui);
            assert!(
                s0.contains("Mirror")
                    && s0.contains("CPU%")
                    && s0.contains("Help")
                    && s0.contains("Quit"),
                "{w}x{h}: {s0:?}"
            );
            assert!(
                !s0.contains("Tabs"),
                "redundant Tabs hint at {w}x{h}: {s0:?}"
            );
            if w >= 120 {
                assert!(
                    s0.contains("Refresh") && s0.contains("Theme") && s0.contains("Procs"),
                    "expected extra Overview hints at {w}x{h}: {s0:?}"
                );
            }
            // Multi-GPU Overview exposes [G] GPU alongside [m] Mirror.
            state.snapshot.gpus = Some(vec![
                retch_sysinfo::GpuLiveSnapshot::default(),
                retch_sysinfo::GpuLiveSnapshot::default(),
            ]);
            let s0_multi = status_for(w, h, &state, &mut ui);
            assert!(
                s0_multi.contains("GPU") && s0_multi.contains("Mirror"),
                "expected multi-GPU Overview hints at {w}x{h}: {s0_multi:?}"
            );
            state.snapshot.gpus = Some(Vec::new());

            // 2 CPU & 3 GPU/NPU: Refresh, Help, and Quit, never Mirror (when GPU procs empty).
            if let Some(ref mut gpus) = state.snapshot.gpus {
                for g in gpus {
                    g.processes.clear();
                }
            }
            for tab in [1usize, 2] {
                ui.active_tab = tab;
                let s = status_for(w, h, &state, &mut ui);
                assert!(!s.contains("Mirror"), "tab {tab} {w}x{h}: {s:?}");
                assert!(
                    s.contains("Refresh") && s.contains("Help") && s.contains("Quit"),
                    "tab {tab} {w}x{h}: {s:?}"
                );
                if tab == 1 {
                    assert!(
                        s.contains("CPU%") && s.contains("Procs"),
                        "tab 1 {w}x{h}: {s:?}"
                    );
                }
            }

            // 3 GPU/NPU with active GPU processes: Proc, Sort, Inspect, CPU%, Help, Quit, never Mirror.
            {
                let mut gp = retch_sysinfo::GpuProcessSnapshot::default();
                gp.pid = 4242;
                gp.kind = retch_sysinfo::GpuProcessKind::Graphics;
                gp.util_pct = Some(15.0);
                let mut g = retch_sysinfo::GpuLiveSnapshot::default();
                g.name = "Hint GPU".to_string();
                g.processes = vec![gp];
                let saved_gpus = state.snapshot.gpus.replace(vec![g]);
                ui.active_tab = 2;
                let s2_procs = status_for(w, h, &state, &mut ui);
                assert!(!s2_procs.contains("Mirror"), "{w}x{h}: {s2_procs:?}");
                assert!(
                    s2_procs.contains("Proc")
                        && s2_procs.contains("Sort")
                        && s2_procs.contains("Inspect")
                        && s2_procs.contains("CPU%")
                        && s2_procs.contains("Help")
                        && s2_procs.contains("Quit"),
                    "{w}x{h}: {s2_procs:?}"
                );
                state.snapshot.gpus = saved_gpus;
            }

            // 4 Net/Disk: Mirror, Pin, Help, Quit always; Scroll/Pane reflect overflow count.
            ui.active_tab = 3;
            let s3_none = status_for(w, h, &state, &mut ui);
            assert!(
                s3_none.contains("Mirror")
                    && s3_none.contains("Pin")
                    && s3_none.contains("Help")
                    && s3_none.contains("Quit"),
                "{w}x{h}: {s3_none:?}"
            );
            assert!(
                !s3_none.contains("Scroll") && !s3_none.contains("Pane"),
                "{w}x{h}: {s3_none:?}"
            );

            state.snapshot.net_io = Some(mk_nets(18));
            let s3_one = status_for(w, h, &state, &mut ui);
            assert!(
                s3_one.contains("Mirror")
                    && s3_one.contains("Pin")
                    && s3_one.contains("Scroll")
                    && s3_one.contains("Help")
                    && s3_one.contains("Quit"),
                "{w}x{h}: {s3_one:?}"
            );
            assert!(!s3_one.contains("Pane"), "{w}x{h}: {s3_one:?}");

            state.snapshot.disk_io = Some(mk_disks(12));
            let s3_multi = status_for(w, h, &state, &mut ui);
            assert!(
                s3_multi.contains("Mirror")
                    && s3_multi.contains("Pin")
                    && s3_multi.contains("Scroll")
                    && s3_multi.contains("Pane")
                    && s3_multi.contains("Help")
                    && s3_multi.contains("Quit"),
                "{w}x{h}: {s3_multi:?}"
            );

            // 5 Processes: table, filter, inspector, env, tree, and signal modal.
            ui.active_tab = 4;
            let s4_tbl = status_for(w, h, &state, &mut ui);
            assert!(!s4_tbl.contains("Mirror"), "{w}x{h}: {s4_tbl:?}");
            assert!(
                s4_tbl.contains("[s/r]")
                    && s4_tbl.contains("Sort")
                    && s4_tbl.contains("CPU%")
                    && s4_tbl.contains("Help")
                    && s4_tbl.contains("Quit"),
                "{w}x{h}: {s4_tbl:?}"
            );

            ui.proc_ui.filter_active = true;
            let s4_flt = status_for(w, h, &state, &mut ui);
            assert!(
                s4_flt.contains("Keep") && s4_flt.contains("Clear"),
                "{w}x{h}: {s4_flt:?}"
            );
            assert!(
                !s4_flt.contains("Sort") && !s4_flt.contains("Mirror"),
                "{w}x{h}: {s4_flt:?}"
            );
            ui.proc_ui.filter_active = false;

            ui.proc_ui.show_inspector = true;
            let s4_insp = status_for(w, h, &state, &mut ui);
            assert!(!s4_insp.contains("Mirror"), "{w}x{h}: {s4_insp:?}");
            assert!(
                s4_insp.contains("Close")
                    && s4_insp.contains("Scroll")
                    && s4_insp.contains("Proc")
                    && s4_insp.contains("CPU%")
                    && s4_insp.contains("Env")
                    && s4_insp.contains("Help")
                    && s4_insp.contains("Quit"),
                "{w}x{h}: {s4_insp:?}"
            );
            if w >= 120 {
                assert!(
                    s4_insp.contains("Filter")
                        && s4_insp.contains("Sort")
                        && s4_insp.contains("Copy"),
                    "expected extra Inspector hints at {w}x{h}: {s4_insp:?}"
                );
                let s4_insp_wide = status_for(132, h, &state, &mut ui);
                assert!(
                    s4_insp_wide.contains("Sig"),
                    "expected Sig hint in Inspector at 132x{h}: {s4_insp_wide:?}"
                );
            }

            ui.proc_ui.show_env = true;
            let s4_env = status_for(w, h, &state, &mut ui);
            assert!(
                s4_env.contains("Close")
                    && s4_env.contains("Hide Env")
                    && s4_env.contains("Reveal")
                    && s4_env.contains("Scroll")
                    && s4_env.contains("Filter")
                    && s4_env.contains("Help")
                    && s4_env.contains("Quit"),
                "{w}x{h}: {s4_env:?}"
            );
            if w >= 120 {
                assert!(
                    s4_env.contains("Proc") && s4_env.contains("Sort") && s4_env.contains("CPU%"),
                    "expected extra Env Inspector hints at {w}x{h}: {s4_env:?}"
                );
            }
            ui.proc_ui.show_env = false;

            ui.proc_ui.inspector_filter_active = true;
            let s4_iflt = status_for(w, h, &state, &mut ui);
            assert!(
                s4_iflt.contains("Keep") && s4_iflt.contains("Del") && s4_iflt.contains("Clear"),
                "{w}x{h}: {s4_iflt:?}"
            );
            ui.proc_ui.inspector_filter_active = false;
            ui.proc_ui.show_inspector = false;

            ui.proc_ui.tree_view = true;
            let s4_tree = status_for(w, h, &state, &mut ui);
            assert!(
                s4_tree.contains("Fold")
                    && s4_tree.contains("[s/r]")
                    && s4_tree.contains("Sort")
                    && s4_tree.contains("CPU%")
                    && s4_tree.contains("Help")
                    && s4_tree.contains("Quit"),
                "{w}x{h}: {s4_tree:?}"
            );

            // With [IRIX] chip active at 80x24, Quit and Help remain unclipped and separated.
            if w == 80 {
                ui.irix_mode = true;
                for (tree, insp) in [(false, false), (true, false), (false, true)] {
                    ui.proc_ui.tree_view = tree;
                    ui.proc_ui.show_inspector = insp;
                    let s_irix = status_for(w, h, &state, &mut ui);
                    assert!(
                        s_irix.contains("Help")
                            && s_irix.contains("Quit")
                            && s_irix.contains("[IRIX]"),
                        "tree={tree} insp={insp} at {w}x{h}: {s_irix:?}"
                    );
                    let quit_pos = s_irix.find("Quit").unwrap();
                    let chip_pos = s_irix.find("[IRIX]").unwrap();
                    assert!(
                        chip_pos > quit_pos + "Quit".len(),
                        "Quit collided with [IRIX] (tree={tree} insp={insp}) at {w}x{h}: {s_irix:?}"
                    );
                }
                ui.irix_mode = false;
            }
            ui.proc_ui.tree_view = false;
            ui.proc_ui.show_inspector = true;

            ui.proc_ui.signal_modal = Some((1234, 5678, "test".to_string(), 0));
            let s_sig = status_for(w, h, &state, &mut ui);
            assert!(
                s_sig.contains("Signal") && s_sig.contains("Send") && s_sig.contains("Cancel"),
                "{w}x{h}: {s_sig:?}"
            );
            ui.proc_ui.signal_modal = None;
            ui.proc_ui.show_inspector = false;

            // 6 Sensors: Scroll, Refresh, Help, and Quit, never Mirror.
            ui.active_tab = 5;
            let s5 = status_for(w, h, &state, &mut ui);
            assert!(!s5.contains("Mirror"), "{w}x{h}: {s5:?}");
            assert!(
                s5.contains("Scroll")
                    && s5.contains("Refresh")
                    && s5.contains("Help")
                    && s5.contains("Quit"),
                "{w}x{h}: {s5:?}"
            );

            // Help modal: Close only, never Mirror.
            ui.show_help = true;
            let s_help = status_for(w, h, &state, &mut ui);
            assert!(
                s_help.contains("Close") && !s_help.contains("Mirror"),
                "{w}x{h}: {s_help:?}"
            );
        }
    }

    #[test]
    fn scroll_badges_never_overwrite_headers_at_80x24() {
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut state = sample_state();
        state.snapshot.net_io = Some(
            (0..15u32)
                .map(|i| {
                    let mut n = retch_sysinfo::NetIoSnapshot::default();
                    n.interface = format!("eth{i:02}");
                    n.is_up = true;
                    n
                })
                .collect(),
        );
        state.snapshot.processes = Some(vec![
            serde_json::from_value(serde_json::json!({
                "pid": 4200, "ppid": 1, "uid": 1000, "user": "alice",
                "name": "very-long-process-name", "cmdline": "/usr/bin/very-long-process-name",
                "state": "Running", "cpu_pct": 37.5, "mem_rss_bytes": 100_000_000,
                "mem_virt_bytes": 200_000_000, "mem_pct": 1.0,
                "disk_read_bytes_per_sec": null, "disk_write_bytes_per_sec": null,
                "threads": 4, "nice": 0, "uptime_secs": 3600, "start_id": 42000
            }))
            .unwrap(),
        ]);

        // 4 Net/Disk at 80x24 drops the decorative subtitle rather than overwriting "Packets".
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut ui = UiState {
            active_tab: 3,
            mirrored: true,
            ..Default::default()
        };
        term.draw(|frame| {
            let area = frame.area();
            render_frame(
                frame.buffer_mut(),
                area,
                &state,
                &mut ui,
                &theme,
                Instant::now(),
            );
        })
        .unwrap();
        let net_hdr: String = (0..40)
            .map(|x| term.backend().buffer()[(x, ui.io_ui.net_area.y)].symbol())
            .collect();
        assert!(
            net_hdr.starts_with("▎ Interfaces ─"),
            "expected clean rule after title on 80x24 Interfaces: {net_hdr:?}"
        );
        assert!(
            net_hdr.contains("/15 ↓") && !net_hdr.contains("Pac "),
            "badge overwrote subtitle on 80x24 Interfaces: {net_hdr:?}"
        );

        // 5 Processes Inspector at 80x24 keeps title, badge, and [Esc/i] separated without overlap.
        ui.active_tab = 4;
        ui.proc_ui.show_inspector = true;
        term.draw(|frame| {
            let area = frame.area();
            render_frame(
                frame.buffer_mut(),
                area,
                &state,
                &mut ui,
                &theme,
                Instant::now(),
            );
        })
        .unwrap();
        let insp_hdr_y = ui.proc_ui.inspector_area.y - 1;
        let insp_hdr: String = (0..80)
            .map(|x| term.backend().buffer()[(x, insp_hdr_y)].symbol())
            .collect();
        assert!(
            insp_hdr.contains("Inspector — PID 4200")
                && insp_hdr.contains('↓')
                && insp_hdr.ends_with("[Esc/i]"),
            "unexpected 80x24 inspector header: {insp_hdr:?}"
        );
        assert!(
            insp_hdr.contains("… ") || insp_hdr.contains("─ "),
            "expected clean separator before inspector right badge: {insp_hdr:?}"
        );
    }

    #[test]
    fn gpu_processes_table_and_process_inspector_gpu_card_render_cleanly() {
        let mut state = sample_state();
        state.snapshot.npus = None;
        Arc::make_mut(&mut state.static_hw).npus.clear();
        state.snapshot.battery = None;
        let procs: Vec<retch_sysinfo::ProcessSnapshot> = vec![
            serde_json::from_value(serde_json::json!({
                "pid": 1001, "ppid": 1, "uid": 1000, "user": "alice",
                "name": "renderer", "cmdline": "/usr/bin/renderer --gpu",
                "state": "Running", "cpu_pct": 18.5, "mem_rss_bytes": 512_000_000,
                "mem_virt_bytes": 1_000_000_000, "mem_pct": 3.2,
                "disk_read_bytes_per_sec": null, "disk_write_bytes_per_sec": null,
                "threads": 8, "nice": 0, "uptime_secs": 300, "start_id": 10010
            }))
            .unwrap(),
            serde_json::from_value(serde_json::json!({
                "pid": 1002, "ppid": 1, "uid": 1000, "user": "alice",
                "name": "compute", "cmdline": "/usr/bin/compute",
                "state": "Running", "cpu_pct": 45.0, "mem_rss_bytes": 256_000_000,
                "mem_virt_bytes": 512_000_000, "mem_pct": 1.6,
                "disk_read_bytes_per_sec": null, "disk_write_bytes_per_sec": null,
                "threads": 4, "nice": 0, "uptime_secs": 120, "start_id": 10020
            }))
            .unwrap(),
        ];
        state.snapshot.processes = Some(procs);

        let mut e0 = retch_sysinfo::GpuEngineSnapshot::default();
        e0.kind = retch_sysinfo::GpuEngineKind::Graphics;
        e0.name = "GFX".to_string();
        e0.util_pct = 42.5;
        let mut gp0 = retch_sysinfo::GpuProcessSnapshot::default();
        gp0.pid = 1001;
        gp0.kind = retch_sysinfo::GpuProcessKind::Graphics;
        gp0.util_pct = Some(42.5);
        gp0.mem_bytes = Some(700_000_000);
        gp0.engines = vec![e0];
        let mut gpu0 = retch_sysinfo::GpuLiveSnapshot::default();
        gpu0.name = "Alpha GPU".to_string();
        gpu0.card_id = Some("card0".to_string());
        gpu0.vendor = Some("AMD".to_string());
        gpu0.suspended = false;
        gpu0.util_pct = Some(55);
        gpu0.mem_util_pct = Some(30);
        gpu0.vram_used_bytes = Some(1_200_000_000);
        gpu0.vram_total_bytes = Some(4_000_000_000);
        gpu0.processes = vec![gp0];

        let mut e1 = retch_sysinfo::GpuEngineSnapshot::default();
        e1.kind = retch_sysinfo::GpuEngineKind::Compute;
        e1.name = "Compute".to_string();
        e1.util_pct = 68.0;
        let mut gp1 = retch_sysinfo::GpuProcessSnapshot::default();
        gp1.pid = 1002;
        gp1.kind = retch_sysinfo::GpuProcessKind::Compute;
        gp1.util_pct = Some(68.0);
        gp1.mem_bytes = Some(3_000_000_000);
        gp1.engines = vec![e1];
        let mut gpu1 = retch_sysinfo::GpuLiveSnapshot::default();
        gpu1.name = "Beta GPU".to_string();
        gpu1.card_id = Some("card1".to_string());
        gpu1.vendor = Some("NVIDIA".to_string());
        gpu1.suspended = false;
        gpu1.util_pct = Some(70);
        gpu1.mem_util_pct = Some(50);
        gpu1.vram_used_bytes = Some(4_000_000_000);
        gpu1.vram_total_bytes = Some(8_000_000_000);
        gpu1.processes = vec![gp1];

        for theme_id in [ThemeId::None, ThemeId::CatppuccinMocha] {
            let theme = Theme::from_id(theme_id, false);
            for (w, h) in [(80u16, 24u16), (120, 36), (200, 55)] {
                // Single-GPU Tab 3 + Tab 5 GPU% column & Inspector GPU card.
                state.snapshot.gpus = Some(vec![gpu0.clone()]);
                let mut ui = UiState {
                    active_tab: 2,
                    ..Default::default()
                };
                let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
                term.draw(|f| {
                    let area = f.area();
                    render_frame(
                        f.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
                let buf_text: String = term
                    .backend()
                    .buffer()
                    .content()
                    .iter()
                    .map(|c| c.symbol())
                    .collect();
                assert!(
                    buf_text.contains("GPU Processes"),
                    "missing GPU Processes table at {w}x{h} ({theme_id:?})"
                );
                let status3: String = (0..w)
                    .map(|x| term.backend().buffer()[(x, h - 1)].symbol())
                    .collect();
                assert!(
                    status3.contains("Inspect") && status3.contains("Sort"),
                    "missing GPU process status hints at {w}x{h}: {status3:?}"
                );

                // Multi-GPU Tab 3.
                state.snapshot.gpus = Some(vec![gpu0.clone(), gpu1.clone()]);
                term.draw(|f| {
                    let area = f.area();
                    render_frame(
                        f.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
                let multi_text: String = term
                    .backend()
                    .buffer()
                    .content()
                    .iter()
                    .map(|c| c.symbol())
                    .collect();
                assert!(
                    multi_text.contains("GPU Processes"),
                    "missing multi-GPU Processes table at {w}x{h}"
                );
                assert!(
                    multi_text.contains("gpu1"),
                    "missing multi-GPU adapter indicator cell at {w}x{h}"
                );

                // Tab 5 GPU% column (width >= 96) and Inspector GPU card.
                ui.active_tab = 4;
                ui.proc_ui.selected_pid = Some(1001);
                term.draw(|f| {
                    let area = f.area();
                    render_frame(
                        f.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
                let hdr5: String = (0..w)
                    .map(|x| term.backend().buffer()[(x, ui.proc_ui.header_row)].symbol())
                    .collect();
                if w >= 96 {
                    assert!(
                        hdr5.contains("GPU%"),
                        "expected GPU% column at {w}x{h}: {hdr5:?}"
                    );
                } else {
                    assert!(
                        !hdr5.contains("GPU%"),
                        "GPU% should hide at {w}x{h}: {hdr5:?}"
                    );
                }

                ui.proc_ui.show_inspector = true;
                if w < 96 {
                    // Single-column layout at 80x24 places the GPU card below the fold.
                    ui.proc_ui.inspector_scroll = usize::MAX;
                }
                term.draw(|f| {
                    let area = f.area();
                    render_frame(
                        f.buffer_mut(),
                        area,
                        &state,
                        &mut ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
                let insp_text: String = term
                    .backend()
                    .buffer()
                    .content()
                    .iter()
                    .map(|c| c.symbol())
                    .collect();
                assert!(
                    insp_text.contains("▸ GPU") && insp_text.contains("Alpha GPU"),
                    "expected Inspector GPU card at {w}x{h} ({theme_id:?})"
                );
            }
        }
    }

    #[test]
    fn process_inspector_renders_network_sockets_and_expandable_env_viewer() {
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut state = sample_state();
        let proc_item: retch_sysinfo::ProcessSnapshot = serde_json::from_value(serde_json::json!({
            "pid": 510, "ppid": 1, "uid": 1000, "user": "alice", "name": "netd",
            "cmdline": "/usr/bin/netd --listen", "state": "Running",
            "cpu_pct": 4.2, "mem_rss_bytes": 67_108_864, "mem_virt_bytes": 268_435_456,
            "mem_pct": 0.4, "disk_read_bytes_per_sec": null, "disk_write_bytes_per_sec": null,
            "threads": 3, "nice": 0, "uptime_secs": 300, "start_id": 5100
        }))
        .unwrap();
        state.snapshot.processes = Some(vec![proc_item]);

        let mut detail_with_net = retch_sysinfo::ProcessDetail::default();
        detail_with_net.pid = 510;
        detail_with_net.ppid = 1;
        detail_with_net.start_id = 5100;
        detail_with_net.env_count = Some(3);
        detail_with_net.unix_sockets = Some(2);
        detail_with_net.sockets = serde_json::from_value(serde_json::json!([
            {
                "protocol": "Tcp",
                "local_addr": "0.0.0.0",
                "local_port": 8080,
                "remote_addr": null,
                "remote_port": null,
                "state": "Listen"
            },
            {
                "protocol": "Tcp6",
                "local_addr": "::1",
                "local_port": 5432,
                "remote_addr": "::1",
                "remote_port": 49152,
                "state": "Established"
            },
            {
                "protocol": "Udp",
                "local_addr": "127.0.0.1",
                "local_port": 5353,
                "remote_addr": null,
                "remote_port": null,
                "state": "Bound"
            }
        ]))
        .expect("ProcessSocket fixture");
        state.inspected_target = Some((510, 5100));
        state.inspected_detail = Some(detail_with_net);

        let draw_text =
            |w: u16, h: u16, state: &TelemetryState, ui: &mut UiState| -> (String, String) {
                let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
                term.draw(|f| {
                    let area = f.area();
                    render_frame(f.buffer_mut(), area, state, ui, &theme, Instant::now());
                })
                .unwrap();
                let buf = term.backend().buffer();
                let full: String = buf.content().iter().map(|c| c.symbol()).collect();
                let status: String = (0..w).map(|x| buf[(x, h - 1)].symbol()).collect();
                (full, status)
            };

        // 1. Collapsed state shows Network & Sockets card and collapsed Environment prompt.
        let mut ui = UiState {
            active_tab: 4,
            ..Default::default()
        };
        ui.proc_ui.show_inspector = true;
        let (full, status) = draw_text(120, 40, &state, &mut ui);
        assert!(
            full.contains("Network & Sockets"),
            "missing network heading: {full}"
        );
        assert!(
            full.contains("1 listening · 1 established · 1 UDP · 2 Unix"),
            "missing summary: {full}"
        );
        assert!(
            full.contains("0.0.0.0:8080"),
            "missing TCP listen endpoint: {full}"
        );
        assert!(
            full.contains("[::1]:5432 → [::1]:49152"),
            "missing TCP6 established endpoint: {full}"
        );
        assert!(
            full.contains("127.0.0.1:5353"),
            "missing UDP bound endpoint: {full}"
        );
        assert!(
            full.contains("Environment") && full.contains("press e to view"),
            "missing env prompt: {full}"
        );
        assert!(
            status.contains("Env"),
            "missing Env hint in status bar: {status}"
        );

        // 2. Expanded env viewer masks secrets by default and shows Hide Env / Reveal hints.
        let env_vars: Vec<retch_sysinfo::ProcessEnvVar> =
            serde_json::from_value(serde_json::json!([
                { "key": "API_TOKEN", "value": "super-secret-value-123" },
                { "key": "EMPTY_VAR", "value": "" },
                { "key": "RUST_LOG", "value": "info" }
            ]))
            .unwrap();
        state.inspected_env_target = Some((510, 5100));
        state.inspected_env = crate::collector::InspectedEnv::Loaded(env_vars);
        ui.proc_ui.show_env = true;
        for (w, h) in [(80u16, 24u16), (120u16, 36u16)] {
            ui.proc_ui.scroll_to_env = true;
            let (full, status) = draw_text(w, h, &state, &mut ui);
            assert!(
                full.contains("API_TOKEN=••••••••"),
                "secret must be masked at {w}x{h}: {full}"
            );
            assert!(
                !full.contains("super-secret-value-123"),
                "secret leaked while masked at {w}x{h}"
            );
            assert!(
                full.contains("EMPTY_VAR=(empty)"),
                "empty var missing at {w}x{h}: {full}"
            );
            assert!(
                full.contains("RUST_LOG=info"),
                "benign var missing at {w}x{h}: {full}"
            );
            assert!(
                status.contains("Hide Env") && status.contains("Reveal"),
                "expected Hide Env & Reveal hints at {w}x{h}: {status:?}"
            );
        }

        // 3. Reveal toggle exposes secrets and flips status hint to Mask.
        ui.proc_ui.reveal_env_secrets = true;
        let (full, status) = draw_text(120, 36, &state, &mut ui);
        assert!(
            full.contains("super-secret-value-123"),
            "secret should show when revealed"
        );
        assert!(
            status.contains("Mask"),
            "expected Mask hint when revealed: {status:?}"
        );

        // 4. Stale env target shows loading rather than wrong process env vars,
        // and preserves `scroll_to_env` until matching data arrives.
        state.inspected_env_target = Some((999, 9999));
        ui.proc_ui.scroll_to_env = true;
        let (full, _) = draw_text(120, 36, &state, &mut ui);
        assert!(full.contains("loading…") && !full.contains("super-secret-value-123"));
        assert!(
            ui.proc_ui.scroll_to_env,
            "scroll_to_env must wait until env_ready"
        );

        // Long env key wraps value onto continuation line at 80 cols without dropping characters.
        let long_env: Vec<retch_sysinfo::ProcessEnvVar> =
            serde_json::from_value(serde_json::json!([
                {
                    "key": "VERY_LONG_APPLICATION_CONFIGURATION_PREFIX_NAME_THAT_EXCEEDS_WIDTH_LIMIT_XYZ",
                    "value": "tail-value-intact"
                }
            ]))
            .unwrap();
        state.inspected_env_target = Some((510, 5100));
        state.inspected_env = crate::collector::InspectedEnv::Loaded(long_env);
        let (full, _) = draw_text(80, 24, &state, &mut ui);
        assert!(
            !ui.proc_ui.scroll_to_env,
            "scroll_to_env must clear once env_ready"
        );
        assert!(
            full.contains("tail-value-intact"),
            "long env key must not clip value at 80x24: {full}"
        );

        // 5. Unavailable state renders cleanly.
        state.inspected_env_target = Some((510, 5100));
        state.inspected_env = crate::collector::InspectedEnv::Unavailable;
        let (full, _) = draw_text(120, 36, &state, &mut ui);
        assert!(full.contains("Environment unreadable"));

        // 6. Empty sockets and None/0 unix_sockets omit Network & Sockets card cleanly.
        let mut empty_detail = retch_sysinfo::ProcessDetail::default();
        empty_detail.pid = 510;
        empty_detail.start_id = 5100;
        empty_detail.unix_sockets = Some(0);
        state.inspected_detail = Some(empty_detail);
        ui.proc_ui.show_env = false;
        ui.proc_ui.inspector_scroll = 0;
        let (full, _) = draw_text(120, 40, &state, &mut ui);
        assert!(
            !full.contains("Network & Sockets"),
            "empty network card should be omitted"
        );
    }

    #[test]
    fn hybrid_gpu_badges_and_overview_selection_render_cleanly() {
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let render_text = |term: &mut Terminal<TestBackend>, st: &TelemetryState, tab: usize| {
            let mut ui = UiState {
                active_tab: tab,
                mirrored: true,
                ..Default::default()
            };
            term.draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    st,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
            term.backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };

        let mut state = sample_state();
        let mut dgpu_info = retch_sysinfo::GpuInfo::default();
        dgpu_info.name = "Discrete GPU".to_string();
        dgpu_info.gpu_type = Some("Discrete".to_string());
        let mut igpu_info = retch_sysinfo::GpuInfo::default();
        igpu_info.name = "Integrated GPU".to_string();
        igpu_info.gpu_type = Some("Integrated".to_string());
        Arc::make_mut(&mut state.static_hw).gpus = vec![dgpu_info, igpu_info];

        // 1. Suspended Integrated GPU shows `[suspended]` (not `[D3cold]`) on Overview and GPU tab;
        //    suspended Discrete GPU shows `[D3cold]` on GPU tab.
        let mut dgpu_susp = retch_sysinfo::GpuLiveSnapshot::default();
        dgpu_susp.name = "Discrete GPU".to_string();
        dgpu_susp.card_id = Some("card0".to_string());
        dgpu_susp.vendor = Some("NVIDIA".to_string());
        dgpu_susp.suspended = true;
        let mut igpu_susp = retch_sysinfo::GpuLiveSnapshot::default();
        igpu_susp.name = "Integrated GPU".to_string();
        igpu_susp.card_id = Some("card1".to_string());
        igpu_susp.vendor = Some("Intel".to_string());
        igpu_susp.suspended = true;

        state.snapshot.gpus = Some(vec![igpu_susp.clone()]);
        let ov_igpu_susp = render_text(&mut terminal, &state, 0);
        assert!(
            ov_igpu_susp.contains("[suspended]") && !ov_igpu_susp.contains("[D3cold]"),
            "expected [suspended] for Integrated GPU on Overview: {ov_igpu_susp}"
        );

        state.snapshot.gpus = Some(vec![dgpu_susp.clone(), igpu_susp]);
        let gpu_both_susp = render_text(&mut terminal, &state, 2);
        assert!(
            gpu_both_susp.contains("[D3cold]") && gpu_both_susp.contains("[suspended]"),
            "expected [D3cold] on Discrete GPU and [suspended] on Integrated GPU: {gpu_both_susp}"
        );

        // 2. Hybrid 2-GPU active state: idle dGPU (0 procs) vs active iGPU (1 proc + engine history).
        //    Overview should feature gpu1 with its `gpu_series_key(1, ...)` engines and history.
        let mut dgpu_idle = retch_sysinfo::GpuLiveSnapshot::default();
        dgpu_idle.name = "Discrete GPU".to_string();
        dgpu_idle.card_id = Some("card0".to_string());
        dgpu_idle.vendor = Some("NVIDIA".to_string());
        dgpu_idle.util_pct = Some(0);
        let mut igpu_active = retch_sysinfo::GpuLiveSnapshot::default();
        igpu_active.name = "Integrated GPU".to_string();
        igpu_active.card_id = Some("card1".to_string());
        igpu_active.vendor = Some("Intel".to_string());
        igpu_active.util_pct = Some(12);
        let mut eng = retch_sysinfo::GpuEngineSnapshot::default();
        eng.name = "GFX".to_string();
        eng.kind = retch_sysinfo::GpuEngineKind::Graphics;
        eng.util_pct = 12.0;
        igpu_active.engines = vec![eng];
        let mut gp = retch_sysinfo::GpuProcessSnapshot::default();
        gp.pid = 4242;
        gp.kind = retch_sysinfo::GpuProcessKind::Graphics;
        gp.util_pct = Some(12.0);
        igpu_active.processes = vec![gp];

        let gpus = vec![dgpu_idle, igpu_active];
        state.history.push_gpus(&gpus);
        state.snapshot.gpus = Some(gpus);

        let ov_hybrid = render_text(&mut terminal, &state, 0);
        assert!(
            ov_hybrid.contains("GPU Integrated GPU"),
            "expected Overview to select active Integrated GPU: {ov_hybrid}"
        );
        assert!(
            ov_hybrid.contains("12.0%") && ov_hybrid.contains("Eng│ GFX 12%"),
            "expected Overview to show gpu1 history/engines: {ov_hybrid}"
        );
    }

    #[test]
    fn psi_and_pinning_render_on_overview_cpu_and_net_disk() {
        let mut state = sample_state();
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();

        let render_with =
            |term: &mut Terminal<TestBackend>, st: &TelemetryState, ui: &mut UiState| {
                term.draw(|frame| {
                    let area = frame.area();
                    render_frame(frame.buffer_mut(), area, st, ui, &theme, Instant::now());
                })
                .unwrap();
                term.backend()
                    .buffer()
                    .content()
                    .iter()
                    .map(|c| c.symbol())
                    .collect::<String>()
            };

        // 1. Pressure omitted -> no `psi(` or `psi ` marker on Overview, CPU, or Net/Disk.
        state.snapshot.pressure = None;
        for tab in [0usize, 1, 3] {
            let mut ui = UiState {
                active_tab: tab,
                mirrored: true,
                ..Default::default()
            };
            let txt = render_with(&mut terminal, &state, &mut ui);
            assert!(
                !txt.contains("psi(") && !txt.contains("psi "),
                "unexpected psi readout when pressure is None on tab {tab}"
            );
        }

        // 2. Pressure present -> short avg10 on Overview, triplets on CPU and Net/Disk.
        let mut pressure = retch_sysinfo::PressureSnapshot::default();
        let mut cpu_psi = retch_sysinfo::PsiResource::default();
        cpu_psi.some.avg10 = 1.2;
        cpu_psi.some.avg60 = 0.5;
        cpu_psi.some.avg300 = 0.2;
        let mut mem_psi = retch_sysinfo::PsiResource::default();
        mem_psi.some.avg10 = 6.4;
        let mut io_psi = retch_sysinfo::PsiResource::default();
        io_psi.some.avg10 = 28.0;
        io_psi.some.avg60 = 12.3;
        io_psi.some.avg300 = 4.5;
        pressure.cpu = Some(cpu_psi);
        pressure.memory = Some(mem_psi);
        pressure.io = Some(io_psi);
        state.snapshot.pressure = Some(pressure);

        let mut ov_ui = UiState {
            active_tab: 0,
            mirrored: true,
            ..Default::default()
        };
        let ov_psi = render_with(&mut terminal, &state, &mut ov_ui);
        assert!(
            ov_psi.contains("psi(10s) 1.2%")
                && ov_psi.contains("psi(10s) 6.4%")
                && ov_psi.contains("psi(10s) 28.0%"),
            "expected CPU/Mem/IO short PSI on Overview: {ov_psi}"
        );

        let mut cpu_ui = UiState {
            active_tab: 1,
            mirrored: true,
            ..Default::default()
        };
        let cpu_txt = render_with(&mut terminal, &state, &mut cpu_ui);
        assert!(
            cpu_txt.contains("psi(10/60/300s) 1.2/0.5/0.2%"),
            "expected CPU PSI triplet on CPU tab: {cpu_txt}"
        );

        // 3. Pinning GPU, NIC, and Disk renders `[pin]`, `[eth0]`, `[nvme0n1]`, and `★`.
        let mut g0 = retch_sysinfo::GpuLiveSnapshot::default();
        g0.name = "Primary GPU".to_string();
        g0.card_id = Some("card0".to_string());
        g0.util_pct = Some(40);
        let mut g1 = retch_sysinfo::GpuLiveSnapshot::default();
        g1.name = "Secondary GPU".to_string();
        g1.card_id = Some("card1".to_string());
        g1.util_pct = Some(0);
        state.snapshot.gpus = Some(vec![g0, g1]);

        let mut eth0 = retch_sysinfo::NetIoSnapshot::default();
        eth0.interface = "eth0".to_string();
        eth0.is_up = true;
        eth0.is_active = true;
        eth0.rx_bytes_per_sec = 1_024.0;
        eth0.tx_bytes_per_sec = 2_048.0;
        state.snapshot.net_io = Some(vec![eth0.clone()]);
        state.history.push_net(&[eth0]);

        let mut nvme = retch_sysinfo::DiskIoSnapshot::default();
        nvme.device = "nvme0n1".to_string();
        nvme.read_bytes_per_sec = 4_096.0;
        nvme.write_bytes_per_sec = 8_192.0;
        state.snapshot.disk_io = Some(vec![nvme.clone()]);
        state.history.push_disk(&[nvme]);

        let mut pinned_ui = UiState {
            active_tab: 0,
            mirrored: true,
            overview_gpu_pin: Some("1".to_string()),
            io_ui: views::io::IoUiState {
                pinned_net: Some("eth0".to_string()),
                pinned_disk: Some("nvme0n1".to_string()),
                ..Default::default()
            },
            ..Default::default()
        };
        let ov_pinned = render_with(&mut terminal, &state, &mut pinned_ui);
        assert!(
            ov_pinned.contains("GPU [pin] Secondary")
                && ov_pinned.contains("Net [eth0]")
                && ov_pinned.contains("Disk [nvme0n1]"),
            "expected pinned GPU/Net/Disk headers on Overview: {ov_pinned}"
        );

        pinned_ui.active_tab = 3;
        let io_pinned = render_with(&mut terminal, &state, &mut pinned_ui);
        assert!(
            io_pinned.contains("Network [eth0]")
                && io_pinned.contains("Disk I/O [nvme0n1]")
                && io_pinned.contains("psi(10s) 28.0%")
                && io_pinned.matches('★').count() >= 2,
            "expected pinned Net/Disk headers, short PSI, and ★ markers at 120 cols: {io_pinned}"
        );

        let mut wide_terminal = Terminal::new(TestBackend::new(164, 36)).unwrap();
        let io_wide = render_with(&mut wide_terminal, &state, &mut pinned_ui);
        assert!(
            io_wide.contains("Disk I/O [nvme0n1]")
                && io_wide.contains("psi(10/60/300s) 28.0/12.3/4.5%"),
            "expected pinned Disk I/O PSI triplet at 164 cols: {io_wide}"
        );
    }

    #[test]
    fn psi_severity_color_uses_good_warn_crit_and_muted_for_nan() {
        let theme = Theme::from_id(ThemeId::None, false);
        assert_eq!(psi_severity_color(0.0, &theme), theme.good);
        assert_eq!(psi_severity_color(4.9, &theme), theme.good);
        assert_eq!(psi_severity_color(5.0, &theme), theme.warn);
        assert_eq!(psi_severity_color(24.9, &theme), theme.warn);
        assert_eq!(psi_severity_color(25.0, &theme), theme.crit);
        assert_eq!(psi_severity_color(f32::NAN, &theme), theme.fg_muted);

        let mut invalid = retch_sysinfo::PsiAverages::default();
        invalid.avg10 = f32::NAN;
        invalid.avg60 = f32::INFINITY;
        invalid.avg300 = 12.0;
        let short = build_psi_header_spans(&invalid, false, &theme);
        assert_eq!(short[1], ("0.0%".to_string(), theme.fg_muted));
        let triplet = build_psi_header_spans(&invalid, true, &theme);
        assert_eq!(triplet[1], ("0.0".to_string(), theme.fg_muted));
        assert_eq!(triplet[3], ("0.0".to_string(), theme.fg_muted));
        assert_eq!(triplet[5], ("12.0%".to_string(), theme.warn));
    }

    #[test]
    fn psi_renders_unclipped_and_high_contrast_at_80_cols_in_none_theme() {
        let mut state = sample_state();
        Arc::make_mut(&mut state.static_hw).cpu_topology.p_cores = Some(8);
        Arc::make_mut(&mut state.static_hw).cpu_topology.e_cores = Some(8);
        if let Some(ref mut cpu) = state.snapshot.cpu {
            cpu.avg_freq_mhz = Some(4250);
            cpu.context_switches_per_sec = Some(4321.0);
            cpu.interrupts_per_sec = Some(2109.0);
            cpu.procs_running = Some(3);
        }
        if let Some(ref mut mem) = state.snapshot.memory {
            mem.total_bytes = 16 * 1024 * 1024 * 1024;
            mem.used_bytes = 8 * 1024 * 1024 * 1024;
        }
        let mut pwr = retch_sysinfo::PowerReading::default();
        pwr.source = "intel-rapl".to_string();
        pwr.label = "Package".to_string();
        pwr.watts = 12.5;
        let mut sensors = retch_sysinfo::SensorsSnapshot::default();
        sensors.power = vec![pwr];
        state.snapshot.sensors = Some(sensors);
        state.snapshot.load_avg = Some([1.23, 0.98, 0.77]);

        let mut pressure = retch_sysinfo::PressureSnapshot::default();
        let mut cpu_psi = retch_sysinfo::PsiResource::default();
        cpu_psi.some.avg10 = 1.2;
        cpu_psi.some.avg60 = 6.5;
        cpu_psi.some.avg300 = 28.0;
        let mut mem_psi = retch_sysinfo::PsiResource::default();
        mem_psi.some.avg10 = 6.4;
        let mut io_psi = retch_sysinfo::PsiResource::default();
        io_psi.some.avg10 = 28.0;
        pressure.cpu = Some(cpu_psi);
        pressure.memory = Some(mem_psi);
        pressure.io = Some(io_psi);
        state.snapshot.pressure = Some(pressure);

        let theme = Theme::from_id(ThemeId::None, false);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();

        let assert_psi_on_row =
            |buf: &ratatui::buffer::Buffer,
             label: &str,
             prefix: &str,
             expected_segments: &[(&str, ratatui::style::Color)]| {
                let mut found = false;
                let section = format!("▎ {label}");
                let value_text: String = expected_segments.iter().map(|(s, _)| *s).collect();
                let needle = format!("{prefix}{value_text}");
                let prefix_len = prefix.chars().count() as u16;
                for y in 0..buf.area.height {
                    let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
                    if row.contains(&section) {
                        let pos = row.find(&needle).unwrap_or_else(|| {
                            panic!("missing {needle:?} on {section:?} row at 80 cols: {row:?}")
                        });
                        let col = row[..pos].chars().count() as u16;
                        assert_eq!(buf[(col, y)].fg, theme.fg, "psi label fg on {section}");
                        assert_ne!(
                            buf[(col, y)].fg,
                            ratatui::style::Color::DarkGray,
                            "psi label should not be DarkGray on {section}"
                        );
                        let mut vx = col + prefix_len;
                        for &(seg, expected_fg) in expected_segments {
                            for _ in seg.chars() {
                                assert_eq!(
                                    buf[(vx, y)].fg,
                                    expected_fg,
                                    "psi segment {seg:?} fg mismatch on {section}"
                                );
                                assert_ne!(
                                    buf[(vx, y)].fg,
                                    ratatui::style::Color::DarkGray,
                                    "psi segment {seg:?} should not be DarkGray on {section}"
                                );
                                vx += 1;
                            }
                        }
                        found = true;
                        break;
                    }
                }
                assert!(found, "did not find row containing {label:?}");
            };

        // 1 Overview
        let mut ov_ui = UiState {
            active_tab: 0,
            mirrored: true,
            ..Default::default()
        };
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ov_ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        assert_psi_on_row(
            terminal.backend().buffer(),
            "CPU",
            "psi(10s) ",
            &[("1.2%", theme.good)],
        );
        assert_psi_on_row(
            terminal.backend().buffer(),
            "Memory",
            "psi(10s) ",
            &[("6.4%", theme.warn)],
        );
        assert_psi_on_row(
            terminal.backend().buffer(),
            "Disk",
            "psi(10s) ",
            &[("28.0%", theme.crit)],
        );

        // 2 CPU (triplet with independent per-window severity colors)
        let mut cpu_ui = UiState {
            active_tab: 1,
            mirrored: true,
            ..Default::default()
        };
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut cpu_ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        assert_psi_on_row(
            terminal.backend().buffer(),
            "Breakdown",
            "psi(10/60/300s) ",
            &[
                ("1.2", theme.good),
                ("/", theme.fg),
                ("6.5", theme.warn),
                ("/", theme.fg),
                ("28.0%", theme.crit),
            ],
        );

        // 4 Net/Disk (half width 39 cols -> short PSI)
        let mut io_ui = UiState {
            active_tab: 3,
            mirrored: true,
            ..Default::default()
        };
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut io_ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        assert_psi_on_row(
            terminal.backend().buffer(),
            "Disk I/O",
            "psi(10s) ",
            &[("28.0%", theme.crit)],
        );
    }

    #[test]
    fn multi_gpu_tab_preserves_graph_and_procs_across_igpu_suspend_and_dgpu_name_change() {
        let mut state = sample_state();
        state.history = TelemetryHistory::new(60);
        let mut dgpu_info = retch_sysinfo::GpuInfo::default();
        dgpu_info.name = "Discrete GPU".to_string();
        dgpu_info.gpu_type = Some("Discrete".to_string());
        let mut igpu_info = retch_sysinfo::GpuInfo::default();
        igpu_info.name = "Integrated GPU".to_string();
        igpu_info.gpu_type = Some("Integrated".to_string());
        Arc::make_mut(&mut state.static_hw).gpus = vec![dgpu_info, igpu_info];

        // Active tick: card0 has VRAM + engine + util; card1 has 2 live processes.
        let mut eng = retch_sysinfo::GpuEngineSnapshot::default();
        eng.name = "GFX".to_string();
        eng.kind = retch_sysinfo::GpuEngineKind::Graphics;
        eng.util_pct = 35.0;

        let mut dgpu_active = retch_sysinfo::GpuLiveSnapshot::default();
        dgpu_active.name = "Discrete GPU".to_string();
        dgpu_active.card_id = Some("card0".to_string());
        dgpu_active.vendor = Some("NVIDIA".to_string());
        dgpu_active.util_pct = Some(35);
        dgpu_active.mem_util_pct = Some(20);
        dgpu_active.vram_used_bytes = Some(400 * 1024 * 1024);
        dgpu_active.vram_total_bytes = Some(2048 * 1024 * 1024);
        dgpu_active.engines = vec![eng];

        let mut gp1 = retch_sysinfo::GpuProcessSnapshot::default();
        gp1.pid = 4242;
        gp1.kind = retch_sysinfo::GpuProcessKind::Graphics;
        gp1.util_pct = Some(0.0);
        gp1.mem_bytes = Some(300 * 1024 * 1024);
        let mut gp2 = retch_sysinfo::GpuProcessSnapshot::default();
        gp2.pid = 4243;
        gp2.kind = retch_sysinfo::GpuProcessKind::Graphics;
        gp2.util_pct = Some(0.0);
        gp2.mem_bytes = Some(100 * 1024 * 1024);

        let mut igpu_active = retch_sysinfo::GpuLiveSnapshot::default();
        igpu_active.name = "Integrated GPU".to_string();
        igpu_active.card_id = Some("card1".to_string());
        igpu_active.vendor = Some("Intel".to_string());
        igpu_active.util_pct = Some(5);
        igpu_active.processes = vec![gp1.clone(), gp2.clone()];

        state.history.push_gpus(&[dgpu_active, igpu_active]);

        // Suspended tick: card0 reports a different udev name in D3cold; card1 is runtime-suspended
        // with its carried-forward idle client processes.
        let mut dgpu_susp = retch_sysinfo::GpuLiveSnapshot::default();
        dgpu_susp.name = "PCI Fallback [Discrete]".to_string();
        dgpu_susp.card_id = Some("card0".to_string());
        dgpu_susp.vendor = Some("NVIDIA".to_string());
        dgpu_susp.suspended = true;

        let mut igpu_susp = retch_sysinfo::GpuLiveSnapshot::default();
        igpu_susp.name = "Integrated GPU".to_string();
        igpu_susp.card_id = Some("card1".to_string());
        igpu_susp.vendor = Some("Intel".to_string());
        igpu_susp.suspended = true;
        igpu_susp.processes = vec![gp1, gp2];

        let card0_key = crate::history::gpu_identity_key(0, Some("card0"), "Discrete GPU");
        state
            .history
            .push_gpus(&[dgpu_susp.clone(), igpu_susp.clone()]);
        assert_eq!(state.history.gpu_util[&card0_key].len(), 2);
        assert_eq!(state.history.gpu_vram_pct[&card0_key].len(), 2);
        assert!(state.history.gpu_has_vram_pct.contains(&card0_key));
        assert_eq!(state.history.gpu_known_engines[&card0_key].len(), 1);

        state.snapshot.gpus = Some(vec![dgpu_susp, igpu_susp]);
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut terminal = Terminal::new(TestBackend::new(120, 34)).unwrap();
        let mut ui = UiState {
            active_tab: 2,
            ..Default::default()
        };
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_frame(
                    frame.buffer_mut(),
                    area,
                    &state,
                    &mut ui,
                    &theme,
                    Instant::now(),
                );
            })
            .unwrap();
        let txt: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(txt.contains("[D3cold]"), "expected [D3cold]: {txt}");
        assert!(txt.contains("[suspended]"), "expected [suspended]: {txt}");
        assert!(
            txt.contains("GPU Processes") && txt.contains("2 active"),
            "expected integrated GPU processes retained across suspend: {txt}"
        );
        assert!(txt.contains("4242") && txt.contains("4243"), "{txt}");
    }

    #[test]
    fn help_modal_is_tab_and_mode_aware() {
        let mut state = sample_state();
        // Isolate host GPUs and processes so assertions are deterministic on any runner.
        Arc::make_mut(&mut state.static_hw).gpus.clear();
        state.snapshot.gpus = None;
        state.snapshot.processes = Some(vec![
            serde_json::from_value(serde_json::json!({
                "pid": 1001, "ppid": 1, "uid": 1000, "user": "alice",
                "name": "worker", "cmdline": "/usr/bin/worker",
                "state": "Running", "cpu_pct": 12.5, "mem_rss_bytes": 64_000_000,
                "mem_virt_bytes": 128_000_000, "mem_pct": 0.5,
                "disk_read_bytes_per_sec": null, "disk_write_bytes_per_sec": null,
                "threads": 2, "nice": 0, "uptime_secs": 120, "start_id": 10010
            }))
            .unwrap(),
        ]);

        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let render_help = |st: &TelemetryState, ui: &mut UiState| -> String {
            let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
            ui.show_help = true;
            term.draw(|frame| {
                let area = frame.area();
                render_frame(frame.buffer_mut(), area, st, ui, &theme, Instant::now());
            })
            .unwrap();
            term.backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect()
        };

        let make_gpu = |id: &str, name: &str, with_proc: bool| -> retch_sysinfo::GpuLiveSnapshot {
            let mut g = retch_sysinfo::GpuLiveSnapshot::default();
            g.card_id = Some(id.to_string());
            g.name = name.to_string();
            g.vendor = Some("AMD".to_string());
            g.suspended = false;
            g.util_pct = Some(25);
            if with_proc {
                let mut gp = retch_sysinfo::GpuProcessSnapshot::default();
                gp.pid = 1001;
                gp.util_pct = Some(15.0);
                gp.mem_bytes = Some(128 * 1024 * 1024);
                gp.kind = retch_sysinfo::GpuProcessKind::Graphics;
                g.processes.push(gp);
            }
            g
        };

        // Tab 0: Overview (single GPU).
        state.snapshot.gpus = Some(vec![make_gpu("card0", "GPU A", false)]);
        let mut ui = UiState {
            active_tab: 0,
            ..Default::default()
        };
        let ov_single = render_help(&state, &mut ui);
        assert!(ov_single.contains("Overview Controls"), "{ov_single}");
        assert!(ov_single.contains("Toggle mirrored"), "{ov_single}");
        assert!(ov_single.contains("Jump to Processes"), "{ov_single}");
        assert!(
            ov_single.contains("Force immediate telemetry refresh"),
            "{ov_single}"
        );
        for absent in [
            "Cycle / pin featured GPU",
            "Pin Net interface",
            "Toggle process tree",
            "Open signal dialog",
            "Environment viewer",
        ] {
            assert!(
                !ov_single.contains(absent),
                "unexpected {absent:?} on Overview: {ov_single}"
            );
        }

        // Tab 0: Overview (multi-GPU).
        state.snapshot.gpus = Some(vec![
            make_gpu("card0", "GPU A", false),
            make_gpu("card1", "GPU B", false),
        ]);
        let ov_multi = render_help(&state, &mut ui);
        assert!(ov_multi.contains("Cycle / pin GPU"), "{ov_multi}");

        // Tab 1: CPU.
        ui.active_tab = 1;
        let cpu = render_help(&state, &mut ui);
        assert!(cpu.contains("CPU Controls"), "{cpu}");
        assert!(cpu.contains("Jump to Processes"), "{cpu}");
        assert!(cpu.contains("Force immediate telemetry refresh"), "{cpu}");
        for absent in ["Toggle mirrored", "Scroll sensor groups", "Sort:"] {
            assert!(!cpu.contains(absent), "unexpected {absent:?} on CPU: {cpu}");
        }

        // Tab 2: GPU/NPU (empty vs active GPU processes).
        state.snapshot.gpus = Some(vec![make_gpu("card0", "GPU A", false)]);
        ui.active_tab = 2;
        ui.gpu_ui.total_rows = 0;
        let gpu_idle = render_help(&state, &mut ui);
        assert!(gpu_idle.contains("GPU/NPU Controls"), "{gpu_idle}");
        assert!(!gpu_idle.contains("Select GPU process"), "{gpu_idle}");
        assert!(!gpu_idle.contains("Cycle GPU Processes"), "{gpu_idle}");

        state.snapshot.gpus = Some(vec![make_gpu("card0", "GPU A", true)]);
        let gpu_active = render_help(&state, &mut ui);
        assert!(gpu_active.contains("Select GPU process"), "{gpu_active}");
        assert!(gpu_active.contains("Cycle GPU Processes"), "{gpu_active}");
        for absent in [
            "Toggle mirrored",
            "Toggle process tree",
            "Open signal dialog",
        ] {
            assert!(
                !gpu_active.contains(absent),
                "unexpected {absent:?} on GPU/NPU: {gpu_active}"
            );
        }

        // Tab 3: Net/Disk.
        ui.active_tab = 3;
        let io = render_help(&state, &mut ui);
        assert!(io.contains("Net/Disk Controls"), "{io}");
        assert!(io.contains("Toggle mirrored"), "{io}");
        assert!(io.contains("Pin Net interface"), "{io}");
        assert!(io.contains("Focus Interfaces"), "{io}");
        for absent in [
            "Toggle process tree",
            "Open signal dialog",
            "Cycle / pin featured GPU",
        ] {
            assert!(
                !io.contains(absent),
                "unexpected {absent:?} on Net/Disk: {io}"
            );
        }

        // Tab 4: Processes (flat vs unfiltered tree).
        ui.active_tab = 4;
        ui.proc_ui.show_inspector = false;
        ui.proc_ui.tree_view = false;
        let proc_flat = render_help(&state, &mut ui);
        assert!(proc_flat.contains("Processes Controls"), "{proc_flat}");
        assert!(proc_flat.contains("Toggle process tree"), "{proc_flat}");
        assert!(proc_flat.contains("Reverse sort direction"), "{proc_flat}");
        assert!(
            !proc_flat.contains("Fold selected / all subtrees"),
            "{proc_flat}"
        );
        for absent in [
            "Force immediate telemetry refresh",
            "Toggle mirrored",
            "Environment viewer",
            "Copy command line",
        ] {
            assert!(
                !proc_flat.contains(absent),
                "unexpected {absent:?} on Processes: {proc_flat}"
            );
        }

        ui.proc_ui.tree_view = true;
        ui.proc_ui.filter.clear();
        let proc_tree = render_help(&state, &mut ui);
        assert!(
            proc_tree.contains("Fold selected / all subtrees"),
            "{proc_tree}"
        );

        // Tab 4: Process Inspector (env closed vs env open).
        ui.proc_ui.show_inspector = true;
        ui.proc_ui.show_env = false;
        let insp = render_help(&state, &mut ui);
        assert!(insp.contains("Process Inspector Controls"), "{insp}");
        assert!(insp.contains("Close Inspector"), "{insp}");
        assert!(insp.contains("Environment viewer"), "{insp}");
        assert!(insp.contains("Copy command line"), "{insp}");
        assert!(!insp.contains("Reveal / mask"), "{insp}");
        for absent in [
            "Toggle process tree",
            "Fold selected / all subtrees",
            "Force immediate telemetry refresh",
        ] {
            assert!(
                !insp.contains(absent),
                "unexpected {absent:?} on Inspector: {insp}"
            );
        }

        ui.proc_ui.show_env = true;
        let insp_env = render_help(&state, &mut ui);
        assert!(insp_env.contains("Reveal / mask"), "{insp_env}");

        // Tab 5: Sensors.
        ui.active_tab = 5;
        ui.proc_ui.show_inspector = false;
        ui.proc_ui.show_env = false;
        let sensors = render_help(&state, &mut ui);
        assert!(sensors.contains("Sensors Controls"), "{sensors}");
        assert!(sensors.contains("Scroll sensor groups"), "{sensors}");
        assert!(
            sensors.contains("Force immediate telemetry refresh"),
            "{sensors}"
        );
        for absent in [
            "Toggle mirrored",
            "Pin Net interface",
            "Toggle process tree",
            "Open signal dialog",
        ] {
            assert!(
                !sensors.contains(absent),
                "unexpected {absent:?} on Sensors: {sensors}"
            );
        }
    }

    #[test]
    fn process_inspector_renders_named_unix_sockets_and_filters_cleanly() {
        let theme = Theme::from_id(ThemeId::TokyoNight, false);
        let mut state = sample_state();
        let proc_item: retch_sysinfo::ProcessSnapshot = serde_json::from_value(serde_json::json!({
            "pid": 612, "ppid": 1, "uid": 1000, "user": "alice", "name": "compositor",
            "cmdline": "/usr/bin/compositor", "state": "Sleeping",
            "cpu_pct": 4.2, "mem_rss_bytes": 134_217_728u64, "mem_virt_bytes": 268_435_456u64,
            "mem_pct": 1.0, "disk_read_bytes_per_sec": null, "disk_write_bytes_per_sec": null,
            "threads": 4, "nice": 0, "uptime_secs": 300, "start_id": 6120
        }))
        .unwrap();
        state.snapshot.processes = Some(vec![proc_item]);

        let mut detail = retch_sysinfo::ProcessDetail::default();
        detail.pid = 612;
        detail.ppid = 1;
        detail.start_id = 6120;
        detail.unix_sockets = Some(9);
        detail.unix_socket_entries = serde_json::from_value(serde_json::json!([
            {
                "path": "/run/user/1000/wayland-0",
                "peer_path": null,
                "state": "Established",
                "count": 3
            },
            {
                "path": null,
                "peer_path": "/run/user/1000/pipewire-0",
                "state": "Established",
                "count": 1
            }
        ]))
        .expect("ProcessUnixSocket fixture");
        state.inspected_target = Some((612, 6120));
        state.inspected_detail = Some(detail);

        let draw = |w: u16, h: u16, ui: &mut UiState| -> String {
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            term.draw(|f| {
                let area = f.area();
                render_frame(f.buffer_mut(), area, &state, ui, &theme, Instant::now());
            })
            .unwrap();
            term.backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect()
        };

        for (w, h) in [(120u16, 40u16), (80u16, 36u16)] {
            let mut ui = UiState {
                active_tab: 4,
                ..Default::default()
            };
            ui.proc_ui.show_inspector = true;
            let full = draw(w, h, &mut ui);
            assert!(
                full.contains("UNIX"),
                "missing UNIX badge at {w}x{h}: {full}"
            );
            assert!(
                full.contains("9 Unix (4 named)"),
                "missing named/total summary at {w}x{h}: {full}"
            );
            assert!(
                full.contains("→ /run/user/1000/pipewire-0"),
                "missing peer path at {w}x{h}: {full}"
            );
            assert!(
                full.contains("(×3)"),
                "missing multiplicity badge at {w}x{h}: {full}"
            );
        }

        let mut ui = UiState {
            active_tab: 4,
            ..Default::default()
        };
        ui.proc_ui.show_inspector = true;
        ui.proc_ui.inspector_filter = "pipewire".to_string();
        let filtered = draw(120, 40, &mut ui);
        assert!(
            filtered.contains("(1/2 shown)"),
            "expected filtered heading count: {filtered}"
        );
        assert!(
            filtered.contains("→ /run/user/1000/pipewire-0"),
            "missing matched socket: {filtered}"
        );
        assert!(
            !filtered.contains("/run/user/1000/wayland-0"),
            "non-matching socket should be hidden: {filtered}"
        );
    }

    #[test]
    fn process_cpu_scaling_applies_across_all_views_and_irix_toggle() {
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut state = sample_state();
        Arc::make_mut(&mut state.static_hw)
            .cpu_topology
            .logical_cores = 12;
        Arc::make_mut(&mut state.static_hw).npus.clear();
        state.snapshot.npus = None;
        state.snapshot.battery = None;
        if let Some(ref mut cpu) = state.snapshot.cpu {
            let template = cpu.cores[0].clone();
            cpu.cores = (0..12)
                .map(|i| {
                    let mut c = template.clone();
                    c.id = i;
                    c
                })
                .collect();
        }
        let proc_item: retch_sysinfo::ProcessSnapshot = serde_json::from_value(serde_json::json!({
            "pid": 777, "ppid": 1, "uid": 1000, "user": "alice", "name": "compiler",
            "cmdline": "/usr/bin/compiler --jobs 4", "state": "Running",
            "cpu_pct": 287.0, "mem_rss_bytes": 268_435_456u64, "mem_virt_bytes": 536_870_912u64,
            "mem_pct": 2.0, "disk_read_bytes_per_sec": null, "disk_write_bytes_per_sec": null,
            "threads": 4, "nice": 0, "uptime_secs": 42, "start_id": 7770
        }))
        .unwrap();
        state.snapshot.processes = Some(vec![proc_item.clone()]);
        state.inspected_target = Some((777, 7770));
        state.inspected_history.reset(Some((777, 7770)));
        let mut earlier = proc_item.clone();
        earlier.cpu_pct = 96.0;
        state.inspected_history.push_proc(&earlier);
        state.inspected_history.push_proc(&proc_item);

        let mut gp = retch_sysinfo::GpuProcessSnapshot::default();
        gp.pid = 777;
        gp.kind = retch_sysinfo::GpuProcessKind::Compute;
        gp.util_pct = Some(40.0);
        gp.mem_bytes = Some(512 * 1024 * 1024);
        let mut gpu = retch_sysinfo::GpuLiveSnapshot::default();
        gpu.name = "Test GPU".to_string();
        gpu.card_id = Some("card0".to_string());
        gpu.vendor = Some("AMD".to_string());
        gpu.util_pct = Some(40);
        gpu.processes = vec![gp];
        state.snapshot.gpus = Some(vec![gpu]);

        let draw = |ui: &mut UiState| -> (String, String) {
            let mut term = Terminal::new(TestBackend::new(120, 36)).unwrap();
            term.draw(|f| {
                let area = f.area();
                render_frame(f.buffer_mut(), area, &state, ui, &theme, Instant::now());
            })
            .unwrap();
            let buf = term.backend().buffer();
            let full: String = buf.content().iter().map(|c| c.symbol()).collect();
            let status: String = (0..120).map(|x| buf[(x, 35)].symbol()).collect();
            (full, status)
        };

        // Default Solaris mode across Overview (0), CPU (1), GPU/NPU (2), and Processes (4).
        for tab in [0usize, 1, 2, 4] {
            let mut ui = UiState {
                active_tab: tab,
                ..Default::default()
            };
            let (full, status) = draw(&mut ui);
            assert!(
                full.contains("23.9%"),
                "expected Solaris 23.9% on tab {tab}: {full}"
            );
            assert!(
                !full.contains("287.0%"),
                "unexpected raw Irix 287.0% on tab {tab}: {full}"
            );
            assert!(
                !status.contains("IRIX"),
                "unexpected IRIX chip on tab {tab} in default mode: {status}"
            );
        }

        // Inspector default Solaris mode shows total % + core equivalent.
        let mut insp_ui = UiState {
            active_tab: 4,
            ..Default::default()
        };
        insp_ui.proc_ui.show_inspector = true;
        let (insp_sol, _) = draw(&mut insp_ui);
        assert!(
            insp_sol.contains("23.9% (2.87/12c)"),
            "missing Solaris inspector CPU readout: {insp_sol}"
        );
        assert!(
            insp_sol.contains("pk 23.9% (2.87c)"),
            "missing Solaris inspector trend peak: {insp_sol}"
        );

        // Irix mode across Overview (0), CPU (1), GPU/NPU (2), Processes (4), and Inspector.
        for tab in [0usize, 1, 2, 4] {
            let mut ui = UiState {
                active_tab: tab,
                irix_mode: true,
                ..Default::default()
            };
            let (full, status) = draw(&mut ui);
            assert!(
                full.contains("287.0%"),
                "expected Irix 287.0% on tab {tab}: {full}"
            );
            assert!(
                status.contains("IRIX"),
                "expected IRIX chip on tab {tab}: {status}"
            );
        }
        insp_ui.irix_mode = true;
        let (insp_irix, insp_status) = draw(&mut insp_ui);
        assert!(
            insp_irix.contains("287.0% / 1200% (23.9%)"),
            "missing Irix inspector CPU readout: {insp_irix}"
        );
        assert!(
            insp_irix.contains("pk 287.0% / 1200%"),
            "missing Irix inspector trend peak: {insp_irix}"
        );
        assert!(insp_status.contains("IRIX"));

        // Inspector trend peak stays unclipped even at the narrowest two-column split (96 cols).
        for (irix, expected_peak) in [(false, "pk 23.9% (2.87c)"), (true, "pk 287.0% / 1200%")] {
            let mut narrow_term = Terminal::new(TestBackend::new(96, 36)).unwrap();
            let mut narrow_ui = UiState {
                active_tab: 4,
                irix_mode: irix,
                ..Default::default()
            };
            narrow_ui.proc_ui.show_inspector = true;
            narrow_term
                .draw(|f| {
                    let area = f.area();
                    render_frame(
                        f.buffer_mut(),
                        area,
                        &state,
                        &mut narrow_ui,
                        &theme,
                        Instant::now(),
                    );
                })
                .unwrap();
            let narrow_full: String = narrow_term
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(
                narrow_full.contains(expected_peak),
                "trend peak {expected_peak:?} clipped at 96x36 (irix={irix}): {narrow_full}"
            );
        }

        // Tabs without process CPU% (3 Net/Disk, 5 Sensors) omit the IRIX status chip.
        for tab in [3usize, 5] {
            let mut ui = UiState {
                active_tab: tab,
                irix_mode: true,
                ..Default::default()
            };
            let (_, status) = draw(&mut ui);
            assert!(
                !status.contains("IRIX"),
                "IRIX chip should be omitted on tab {tab}: {status}"
            );
        }

        // Live per-core count takes precedence over stale startup topology (hot-plug/offline).
        Arc::make_mut(&mut state.static_hw)
            .cpu_topology
            .logical_cores = 16;
        assert_eq!(state.logical_cores(), 12);
    }

    #[test]
    fn eco_mode_renders_chip_across_tabs_settles_bars_and_freezes_inter_sample_frames() {
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut state = sample_state();
        let t0 = Instant::now();
        // Seed scroll and scale transitions so smooth mode would move between samples.
        state.scroll.record_sample(t0, Duration::from_secs(1));
        state
            .scroll
            .record_sample(t0 + Duration::from_millis(500), Duration::from_secs(1));
        state.history.net_tx_ceil.update_peak_at(5_000.0, t0);
        let mut net = retch_sysinfo::NetIoSnapshot::default();
        net.interface = "eth0".to_string();
        net.tx_bytes_per_sec = 5_000.0;
        net.rx_bytes_per_sec = 9_000.0;
        state.snapshot.net_io = Some(vec![net.clone()]);
        state.history.push_net(&[net]);

        // [ECO] chip shows on all 6 tabs and Process Inspector when eco_mode is true, and never when false.
        for tab in 0..=5 {
            let mut ui_off = UiState {
                active_tab: tab,
                eco_mode: false,
                ..Default::default()
            };
            let mut term_off = Terminal::new(TestBackend::new(120, 36)).unwrap();
            term_off
                .draw(|f| {
                    let area = f.area();
                    render_frame(f.buffer_mut(), area, &state, &mut ui_off, &theme, t0);
                })
                .unwrap();
            let s_off: String = (0..120)
                .map(|x| term_off.backend().buffer()[(x, 35)].symbol())
                .collect();
            assert!(!s_off.contains("[ECO]"), "unexpected [ECO] on tab {tab}");

            let mut ui_on = UiState {
                active_tab: tab,
                eco_mode: true,
                ..Default::default()
            };
            let mut term_on = Terminal::new(TestBackend::new(120, 36)).unwrap();
            term_on
                .draw(|f| {
                    let area = f.area();
                    render_frame(f.buffer_mut(), area, &state, &mut ui_on, &theme, t0);
                })
                .unwrap();
            let s_on: String = (0..120)
                .map(|x| term_on.backend().buffer()[(x, 35)].symbol())
                .collect();
            assert!(
                s_on.contains("[ECO]"),
                "missing [ECO] on tab {tab}: {s_on:?}"
            );
        }

        // At 80x24 with [ECO], [IRIX], and [STACKED] all active, Help and Quit remain unclipped and separated.
        let mut narrow_ui = UiState {
            active_tab: 0,
            eco_mode: true,
            irix_mode: true,
            mirrored: false,
            ..Default::default()
        };
        let mut narrow_term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        narrow_term
            .draw(|f| {
                let area = f.area();
                render_frame(f.buffer_mut(), area, &state, &mut narrow_ui, &theme, t0);
            })
            .unwrap();
        let narrow_status: String = (0..80)
            .map(|x| narrow_term.backend().buffer()[(x, 23)].symbol())
            .collect();
        assert!(
            narrow_status.contains("Help")
                && narrow_status.contains("Quit")
                && narrow_status.contains("[ECO]")
                && narrow_status.contains("[IRIX]")
                && narrow_status.contains("[STACKED]"),
            "narrow status collision at 80x24: {narrow_status:?}"
        );
        let quit_pos = narrow_status.find("Quit").unwrap();
        let eco_pos = narrow_status.find("[ECO]").unwrap();
        assert!(
            eco_pos > quit_pos + "Quit".len(),
            "Quit collided with [ECO] at 80x24: {narrow_status:?}"
        );

        // Process Inspector also shows [ECO].
        let mut insp_ui = UiState {
            active_tab: 4,
            eco_mode: true,
            ..Default::default()
        };
        insp_ui.proc_ui.show_inspector = true;
        let mut insp_term = Terminal::new(TestBackend::new(120, 36)).unwrap();
        insp_term
            .draw(|f| {
                let area = f.area();
                render_frame(f.buffer_mut(), area, &state, &mut insp_ui, &theme, t0);
            })
            .unwrap();
        let insp_status: String = (0..120)
            .map(|x| insp_term.backend().buffer()[(x, 35)].symbol())
            .collect();
        assert!(insp_status.contains("[ECO]"), "missing [ECO] in Inspector");

        // Between telemetry samples, eco_mode settles BarAnimations and yields identical buffers across timestamps.
        let mut eco_ui = UiState {
            active_tab: 0,
            eco_mode: true,
            ..Default::default()
        };
        let _ = eco_ui.bar_anims.sample("cpu.total", 10.0, t0);
        let _ = eco_ui.bar_anims.sample("cpu.total", 90.0, t0);
        let render_at = |ui: &mut UiState, ts: Instant| -> Vec<String> {
            let mut term = Terminal::new(TestBackend::new(120, 36)).unwrap();
            term.draw(|f| {
                let area = f.area();
                render_frame(f.buffer_mut(), area, &state, ui, &theme, ts);
            })
            .unwrap();
            let buf = term.backend().buffer();
            (0..36)
                .map(|y| (0..120).map(|x| buf[(x, y)].symbol().to_string()).collect())
                .collect()
        };
        let frame_a = render_at(&mut eco_ui, t0 + Duration::from_millis(550));
        assert!(!eco_ui.bar_anims.has_active(t0 + Duration::from_millis(550)));
        let frame_b = render_at(&mut eco_ui, t0 + Duration::from_millis(900));
        assert_eq!(
            frame_a, frame_b,
            "eco_mode should produce identical inter-sample frames"
        );
    }

    #[test]
    fn wifi_telemetry_renders_on_overview_and_net_disk_with_sanitization_and_hitboxes() {
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mk_wifi_iface = |name: &str, is_active: bool, ssid: &str| {
            let mut iface = retch_sysinfo::NetIoSnapshot::default();
            iface.interface = name.to_string();
            iface.is_up = true;
            iface.is_active = is_active;
            iface.link_speed_mbps = Some(2402);
            iface.rx_bytes_per_sec = 125_000.0;
            iface.tx_bytes_per_sec = 62_500.0;
            iface.rx_packets_per_sec = Some(120.0);
            iface.tx_packets_per_sec = Some(80.0);
            iface.rx_errors = Some(0);
            iface.tx_errors = Some(0);
            iface.rx_total_bytes = 10_485_760;
            iface.tx_total_bytes = 2_097_152;
            let mut wifi = retch_sysinfo::WifiLinkSnapshot::default();
            wifi.ssid = Some(ssid.to_string());
            wifi.signal_dbm = Some(-48);
            wifi.signal_pct = Some(100);
            wifi.rx_bitrate_mbps = Some(2402.0);
            wifi.tx_bitrate_mbps = Some(1729.0);
            wifi.freq_mhz = Some(5745);
            wifi.channel = Some(149);
            wifi.channel_width_mhz = Some(160);
            wifi.phy_standard = Some("802.11ax".to_string());
            iface.wifi = Some(wifi);
            iface
        };
        let mk_wired = |name: &str, is_active: bool| {
            let mut iface = retch_sysinfo::NetIoSnapshot::default();
            iface.interface = name.to_string();
            iface.is_up = true;
            iface.is_active = is_active;
            iface.link_speed_mbps = Some(1000);
            iface.rx_total_bytes = 4_096;
            iface.tx_total_bytes = 2_048;
            iface
        };
        let mk_vpn = |name: &str, is_active: bool| {
            let mut iface = retch_sysinfo::NetIoSnapshot::default();
            iface.interface = name.to_string();
            iface.is_up = true;
            iface.is_active = is_active;
            iface.rx_total_bytes = 1_024;
            iface.tx_total_bytes = 1_024;
            iface
        };

        let render_buf = |w: u16, h: u16, st: &TelemetryState, ui: &mut UiState| -> Buffer {
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            term.draw(|f| {
                let area = f.area();
                render_frame(f.buffer_mut(), area, st, ui, &theme, Instant::now());
            })
            .unwrap();
            term.backend().buffer().clone()
        };
        let buf_text = |buf: &Buffer| -> String {
            buf.content().iter().map(|c| c.symbol()).collect::<String>()
        };
        let row_text = |buf: &Buffer, y: u16| -> String {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        };

        // Selection rules: wired active hides Wi-Fi; speedless VPN active falls back to Wi-Fi; wired pin hides Wi-Fi.
        let wired_active = vec![
            mk_wifi_iface("wlan0", false, "TestWiFi"),
            mk_wired("eth0", true),
        ];
        assert!(select_header_wifi(&wired_active, None).is_none());
        let vpn_active = vec![
            mk_vpn("wg0", true),
            mk_wifi_iface("wlan0", false, "TestWiFi"),
        ];
        assert_eq!(
            select_header_wifi(&vpn_active, None).map(|n| n.interface.as_str()),
            Some("wlan0")
        );
        let wifi_and_wired = vec![
            mk_wifi_iface("wlan0", true, "TestWiFi"),
            mk_wired("eth0", false),
        ];
        assert!(select_header_wifi(&wifi_and_wired, Some("eth0")).is_none());
        assert_eq!(
            select_header_wifi(&wifi_and_wired, Some("all")).map(|n| n.interface.as_str()),
            Some("wlan0")
        );
        assert_eq!(
            select_header_wifi(&wifi_and_wired, Some("missing0")).map(|n| n.interface.as_str()),
            Some("wlan0")
        );

        // 1 Overview at 80, 120, and 160 cols: never shows SSID; shows signal/rate/standard when space permits.
        let mut state = sample_state();
        state.snapshot.net_io = Some(wifi_and_wired.clone());
        state.history.push_net(&wifi_and_wired);
        for (w, expect_full) in [(80u16, false), (120u16, true), (160u16, true)] {
            let mut ui = UiState {
                active_tab: 0,
                mirrored: true,
                ..Default::default()
            };
            let buf = render_buf(w, 36, &state, &mut ui);
            let hdr = row_text(&buf, ui.overview_ui.net_header_area.y);
            let net_hdr: String = hdr.chars().take(usize::from(w / 2)).collect();
            assert!(
                !buf_text(&buf).contains("TestWiFi"),
                "Overview must never display SSID at {w} cols: {net_hdr}"
            );
            assert!(
                net_hdr.contains("↑") && net_hdr.contains("↓"),
                "Overview Net header must keep TX/RX rates at {w} cols: {net_hdr}"
            );
            if expect_full {
                assert!(
                    net_hdr.contains("-48 dBm") || net_hdr.contains("-48dBm"),
                    "expected dBm signal in Overview Net header at {w} cols: {net_hdr}"
                );
                assert!(
                    net_hdr.contains("2402M"),
                    "expected link rate in Overview Net header at {w} cols: {net_hdr}"
                );
            }
            if w == 160 {
                assert!(
                    net_hdr.contains("Wi-Fi 6"),
                    "expected Wi-Fi generation at 160 cols: {net_hdr}"
                );
            }
        }

        // Pinning a wired NIC removes Wi-Fi from Overview Net header.
        let mut pinned_ui = UiState {
            active_tab: 0,
            mirrored: true,
            io_ui: views::io::IoUiState {
                pinned_net: Some("eth0".to_string()),
                ..Default::default()
            },
            ..Default::default()
        };
        let pinned_buf = render_buf(160, 36, &state, &mut pinned_ui);
        let pinned_hdr: String = row_text(&pinned_buf, pinned_ui.overview_ui.net_header_area.y)
            .chars()
            .take(80)
            .collect();
        assert!(
            pinned_hdr.contains("Net [eth0]") && !pinned_hdr.contains("dBm"),
            "wired pin must suppress Wi-Fi header badge: {pinned_hdr}"
        );

        // `"all"` and unresolved pins fall back to aggregate in `net_series`, keeping the Wi-Fi badge.
        for pin in ["all", "missing0"] {
            let mut fallback_ui = UiState {
                active_tab: 0,
                mirrored: true,
                io_ui: views::io::IoUiState {
                    pinned_net: Some(pin.to_string()),
                    ..Default::default()
                },
                ..Default::default()
            };
            let fallback_buf = render_buf(160, 36, &state, &mut fallback_ui);
            let fallback_hdr: String =
                row_text(&fallback_buf, fallback_ui.overview_ui.net_header_area.y)
                    .chars()
                    .take(80)
                    .collect();
            assert!(
                fallback_hdr.contains("Wi-Fi 6") && fallback_hdr.contains("-48 dBm"),
                "pin={pin:?} must keep Wi-Fi badge on aggregate fallback: {fallback_hdr}"
            );
        }

        // 4 Net/Disk at 160 cols: Row 1 has 2402M, Row 3 has SSID + radio + RX/TX + colored dBm (%), exact row slots.
        let mut io_ui = UiState {
            active_tab: 3,
            mirrored: true,
            ..Default::default()
        };
        let io_buf = render_buf(160, 36, &state, &mut io_ui);
        let io_hdr: String = row_text(&io_buf, io_ui.io_ui.net_header_area.y)
            .chars()
            .take(80)
            .collect();
        assert!(
            io_hdr.contains("Wi-Fi 6")
                && io_hdr.contains("-48 dBm")
                && !io_hdr.contains("TestWiFi"),
            "Network wave header must show Wi-Fi summary without SSID: {io_hdr}"
        );
        let list_y = io_ui.io_ui.net_list_area.y;
        let r0 = row_text(&io_buf, list_y);
        let r2 = row_text(&io_buf, list_y + 2);
        assert!(
            r0.contains("wlan0") && r0.contains("2402M"),
            "expected wlan0 speed 2402M on row 0: {r0}"
        );
        assert!(
            r2.contains("TestWiFi")
                && r2.contains("Wi-Fi 6")
                && r2.contains("5GHz ch149 160MHz")
                && r2.contains("↓2402/↑1729M")
                && r2.contains("-48 dBm (100%)"),
            "expected full Wi-Fi telemetry on row 2: {r2}"
        );
        let dbm_col = r2.find("-48 dBm").unwrap();
        let dbm_x = r2[..dbm_col].chars().count() as u16;
        assert_eq!(io_buf[(dbm_x, list_y + 2)].fg, theme.good);
        assert_eq!(
            &io_ui.io_ui.net_row_slots[..6],
            &[
                Some("wlan0".to_string()),
                Some("wlan0".to_string()),
                Some("wlan0".to_string()),
                Some("eth0".to_string()),
                Some("eth0".to_string()),
                None,
            ]
        );

        // Untrusted SSID with ANSI ESC / newline control chars is sanitized before rendering.
        let evil_nets = vec![mk_wifi_iface("wlan0", true, "\x1b[31mEvil\nSSID")];
        state.snapshot.net_io = Some(evil_nets);
        let mut evil_ui = UiState {
            active_tab: 3,
            mirrored: true,
            ..Default::default()
        };
        let evil_buf = render_buf(180, 36, &state, &mut evil_ui);
        let evil_r2 = row_text(&evil_buf, evil_ui.io_ui.net_list_area.y + 2);
        assert!(
            evil_r2.contains(" [31mEvil SSID")
                && !evil_r2.contains('\x1b')
                && !evil_r2.contains('\n'),
            "expected control chars sanitized in SSID row: {evil_r2:?}"
        );
    }
}

// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Rendering coordinator combining theme, widgets, and active view.

pub mod theme;
pub mod views;
pub mod widgets;

use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::Style;
use retch_sysinfo::SensorCategory;

use crate::collector::TelemetryState;
use crate::format::{format_temp, format_watts};
use crate::ui::theme::Theme;
use crate::ui::views::processes::ProcessUiState;
use crate::ui::widgets::chrome::{TabHitbox, render_status_bar, render_tab_bar};
use crate::ui::widgets::glow_bar::BarAnimations;

/// Mutable view state held by the UI thread across frames.
#[derive(Debug, Default)]
pub struct UiState {
    pub active_tab: usize,
    pub mirrored: bool,
    pub show_help: bool,
    pub sensors_scroll: usize,
    pub proc_ui: ProcessUiState,
    pub bar_anims: BarAnimations,
    pub tab_hitboxes: Vec<TabHitbox>,
    pub toast: Option<(String, Instant)>,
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

    let frac = state.scroll.fraction_at(now);
    let content = chunks[1];

    match ui.active_tab {
        0 => views::dashboard::render(
            buf,
            content,
            state,
            frac,
            ui.mirrored,
            &mut ui.bar_anims,
            now,
            theme,
        ),
        1 => views::cpu::render(buf, content, state, frac, &mut ui.bar_anims, now, theme),
        2 => views::gpu::render(buf, content, state, frac, &mut ui.bar_anims, now, theme),
        3 => views::io::render(
            buf,
            content,
            state,
            frac,
            ui.mirrored,
            &mut ui.bar_anims,
            now,
            theme,
        ),
        4 => {
            let procs = state.snapshot.processes.as_deref().unwrap_or(&[]);
            views::processes::render(buf, content, procs, &mut ui.proc_ui, theme);
        }
        5 => views::sensors::render(
            buf,
            content,
            state,
            ui.sensors_scroll,
            &mut ui.bar_anims,
            now,
            theme,
        ),
        _ => {}
    }

    if ui.show_help {
        views::help::render_help_modal(buf, area, theme);
    }

    let hints: &[(&str, &str)] = if ui.active_tab == 4 {
        &[
            ("1-6", "Tabs"),
            ("/", "Filter"),
            ("t", "Tree"),
            ("s", "Sort"),
            ("i", "Info"),
            ("K", "Signal"),
            ("?", "Help"),
            ("q", "Quit"),
        ]
    } else {
        &[
            ("1-6", "Tabs"),
            ("Space", "Pause"),
            ("+/-", "Rate"),
            ("T", "Theme"),
            ("m", "Mirror"),
            ("?", "Help"),
            ("q", "Quit"),
        ]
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
        ("STACKED", !ui.mirrored),
        ("NO-COLOR", theme.no_color),
    ];
    render_status_bar(buf, chunks[2], hints, &chips, active_toast, theme);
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
        parts.push(theme.id.name().to_string());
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
    use std::time::Duration;

    fn sample_state() -> TelemetryState {
        let mut collector = LiveCollector::new();
        let _ = collector.sample_masked(LiveMask::ALL);
        let snap = collector.sample_masked(LiveMask::ALL);
        let mut history = TelemetryHistory::new(60);
        record_history(&mut history, &snap);
        TelemetryState {
            static_hw: StaticHardware::detect(),
            snapshot: snap,
            history,
            scroll: crate::history::GraphScroll::new(Duration::from_secs(1)),
            last_sample_at: Instant::now(),
            sample_interval: Duration::from_secs(1),
            sample_count: 2,
            paused: false,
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
            mem.buffers_bytes = 1024 * 1024 * 1024;
            mem.cached_bytes = 2 * 1024 * 1024 * 1024;
            mem.slab_reclaimable_bytes = 512 * 1024 * 1024;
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
            .find(|&y| row_text(y).contains(" Swap "))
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
                .find(|&y| row_text(y).contains(" VRAM "))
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
        state.static_hw.cpu_topology.p_cores = None;
        state.static_hw.cpu_topology.e_cores = None;
        assert!(!render_cpu(&mut terminal, &state).contains("topo P:"));

        state.static_hw.cpu_topology.p_cores = Some(8);
        state.static_hw.cpu_topology.e_cores = Some(0);
        assert!(!render_cpu(&mut terminal, &state).contains("topo P:"));

        // Hybrid CPUs with both P and E cores show `topo P:<p> E:<e>`.
        state.static_hw.cpu_topology.p_cores = Some(6);
        state.static_hw.cpu_topology.e_cores = Some(8);
        assert!(render_cpu(&mut terminal, &state).contains("topo P:6 E:8"));
    }

    #[test]
    fn net_dual_wave_plots_tx_upper_and_rx_lower() {
        let mut state = sample_state();
        state.history.net_tx_total.push(4096.0);
        state.history.net_rx_total.push(8192.0);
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
            let x_range = if tab == 0 { 0..60 } else { 60..120 };
            let slice_text =
                |y: u16| -> String { x_range.clone().map(|x| buf[(x, y)].symbol()).collect() };

            let tx_y = (0..40)
                .find(|&y| slice_text(y).contains("TX│"))
                .unwrap_or_else(|| panic!("TX tag missing on tab {tab}"));
            let rx_y = (0..40)
                .find(|&y| slice_text(y).contains("RX│"))
                .unwrap_or_else(|| panic!("RX tag missing on tab {tab}"));
            let div_y = (0..40)
                .find(|&y| slice_text(y).contains("0┼"))
                .unwrap_or_else(|| panic!("0┼ divider missing on tab {tab}"));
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
        state.static_hw.npus = vec!["Static NPU".to_string()];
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
}

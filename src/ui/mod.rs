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
use crate::history::scroll_frac;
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

    let frac = scroll_frac(
        now,
        state.last_sample_at,
        state.sample_interval,
        state.paused,
    );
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
    if width < 78 {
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
}

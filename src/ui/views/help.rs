// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Centered tab- and mode-aware keyboard and mouse shortcut overlay modal (`?` or `h`).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Clear, Widget};

use crate::ui::theme::Theme;
use crate::ui::widgets::chrome::draw_section_header;

/// Active view context used to tailor the help overlay to keys that work right now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HelpContext {
    /// Active tab index (`0..=5`).
    pub active_tab: usize,
    /// Whether more than one GPU is present (enables `G` on `Overview`).
    pub multi_gpu: bool,
    /// Whether an Overview GPU pin is currently set (enables `Esc` reset on `Overview`).
    pub overview_gpu_pinned: bool,
    /// Whether active GPU processes are shown on `GPU/NPU` (enables table keys).
    pub gpu_has_processes: bool,
    /// Whether the full-tab Process Inspector is open on `Processes`.
    pub show_inspector: bool,
    /// Whether the Process Inspector environment viewer is expanded (enables `v`).
    pub show_env: bool,
    /// Whether process tree folding (`z`/`Z`) is currently active (unfiltered tree view).
    pub tree_foldable: bool,
}

/// Logical group of shortcuts rendered under a single section header in the help modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HelpSection {
    pub title: &'static str,
    pub entries: Vec<(&'static str, &'static str)>,
}

/// Returns the modal border title matching the active tab or sub-mode.
pub(crate) fn help_title(ctx: &HelpContext) -> &'static str {
    match ctx.active_tab {
        0 => " tach — Overview Controls (? / Esc to close) ",
        1 => " tach — CPU Controls (? / Esc to close) ",
        2 => " tach — GPU/NPU Controls (? / Esc to close) ",
        3 => " tach — Net/Disk Controls (? / Esc to close) ",
        4 if ctx.show_inspector => " tach — Process Inspector Controls (? / Esc to close) ",
        4 => " tach — Processes Controls (? / Esc to close) ",
        5 => " tach — Sensors Controls (? / Esc to close) ",
        _ => " tach — Controls (? / Esc to close) ",
    }
}

/// Builds the shortcut sections whose bindings actually work in `ctx`.
pub(crate) fn help_sections(ctx: &HelpContext) -> Vec<HelpSection> {
    let mut sections = Vec::with_capacity(2);

    let tab_section = match ctx.active_tab {
        0 => {
            let mut entries = vec![("m", "Toggle mirrored / stacked I/O waves")];
            if ctx.multi_gpu {
                entries.push(("G / Click", "Cycle / pin GPU (Esc or right-click resets)"));
            } else if ctx.overview_gpu_pinned {
                entries.push(("Esc", "Reset pinned Overview GPU to Auto"));
            }
            entries.push(("Enter", "Jump to Processes (or click a Top Process row)"));
            Some(HelpSection {
                title: "Overview",
                entries,
            })
        }
        1 => Some(HelpSection {
            title: "CPU",
            entries: vec![("Enter", "Jump to Processes (or click a Top Process row)")],
        }),
        2 if ctx.gpu_has_processes => Some(HelpSection {
            title: "GPU/NPU",
            entries: vec![
                (
                    "↑/↓ j/k",
                    "Select GPU process (PgUp/PgDn, Ctrl-U/D, Home/End)",
                ),
                (
                    "s/S </> ←/→",
                    "Cycle GPU Processes sort column (or click header)",
                ),
                ("R", "Reverse GPU Processes sort order"),
                ("i / Enter", "Inspect GPU process (or double-click row)"),
            ],
        }),
        3 => Some(HelpSection {
            title: "Net/Disk",
            entries: vec![
                ("m", "Toggle mirrored / stacked I/O waves"),
                (
                    "n / d / Click",
                    "Pin Net interface or Disk device wave (Esc resets)",
                ),
                (
                    "↑/↓ j/k",
                    "Scroll focused pane (PgUp/PgDn, Ctrl-U/D, Home/End)",
                ),
                (
                    "←/→ [ ]",
                    "Focus Interfaces / Devices / Filesystems (or click)",
                ),
            ],
        }),
        4 if ctx.show_inspector => {
            let mut entries = vec![
                (
                    "Esc / i / Enter",
                    "Close Inspector (Esc/R-click clears filter first)",
                ),
                (
                    "↑/↓ j/k",
                    "Scroll Inspector (PgUp/PgDn, Ctrl-U/D, Home/End)",
                ),
                ("←/→ [ ]", "Switch previous / next process (or click strip)"),
                ("/", "Filter sockets & environment vars (Esc clears)"),
                ("e", "Toggle Environment viewer (or click heading)"),
            ];
            if ctx.show_env {
                entries.push(("v", "Reveal / mask sensitive environment values"));
            }
            entries.extend([
                ("y / Y", "Copy command line (y) or summary (Y) via OSC 52"),
                ("s/S </>", "Cycle process sort column"),
                (
                    "c/g/M/p/u/U/n/d",
                    "Sort: CPU / GPU / Mem / PID / User / Up / Name / I/O",
                ),
                ("r / R", "Reverse sort direction"),
                ("K / x", "Open signal dialog for inspected process"),
            ]);
            Some(HelpSection {
                title: "Process Inspector",
                entries,
            })
        }
        4 => {
            let mut entries = vec![
                ("↑/↓ j/k", "Select process (PgUp/PgDn, Ctrl-U/D, Home/End)"),
                ("/", "Live filter (user:/pid:/state:/cmd:/!; Esc clears)"),
                ("t", "Toggle process tree / flat view"),
            ];
            if ctx.tree_foldable {
                entries.push(("z / Z", "Fold selected / all subtrees (or right-click)"));
            }
            entries.extend([
                ("s/S </> ←/→", "Cycle sort column (or click column header)"),
                (
                    "c/g/M/p/u/U/n/d",
                    "Sort: CPU / GPU / Mem / PID / User / Up / Name / I/O",
                ),
                ("r / R", "Reverse sort direction"),
                ("i / Enter", "Open Process Inspector (or double-click row)"),
                ("K / x", "Open signal dialog for selected process"),
            ]);
            Some(HelpSection {
                title: "Processes",
                entries,
            })
        }
        5 => Some(HelpSection {
            title: "Sensors",
            entries: vec![(
                "↑/↓ j/k",
                "Scroll sensor groups (PgUp/PgDn, Ctrl-U/D, Home/End)",
            )],
        }),
        _ => None,
    };

    if let Some(section) = tab_section {
        sections.push(section);
    }

    let mut global_entries = vec![
        (
            "1–6 / Tab",
            "Switch tabs (Shift+Tab prev, or click tab bar)",
        ),
        ("Space", "Pause / resume live telemetry sampling"),
        ("+ / -", "Speed up / slow down interval (200 ms – 10 s)"),
    ];
    // On Processes (tab 4), `r` reverses sort order instead of forcing a refresh.
    if ctx.active_tab != 4 {
        global_entries.push(("r", "Force immediate telemetry refresh"));
    }
    global_entries.extend([
        ("I", "Toggle process CPU% scale (total vs per-core Irix)"),
        ("E", "Toggle eco mode (redraw only on refresh interval)"),
        ("T", "Cycle color theme preset"),
        ("? / h / Esc", "Toggle or close this help overlay"),
        ("q / Ctrl-C", "Quit tach cleanly"),
    ]);
    sections.push(HelpSection {
        title: "Global",
        entries: global_entries,
    });

    sections
}

/// Draws the centered context-aware help overlay modal.
pub fn render_help_modal(buf: &mut Buffer, area: Rect, ctx: &HelpContext, theme: &Theme) {
    if area.width < 6 || area.height < 4 {
        return;
    }
    let sections = help_sections(ctx);
    let content_rows: usize = sections.iter().map(|s| 1 + s.entries.len()).sum::<usize>()
        + sections.len().saturating_sub(1);
    let pad_y: u16 = u16::from(content_rows + 4 <= area.height as usize);
    let desired_h = (content_rows as u16).saturating_add(2 + pad_y * 2);
    let w = area.width.min(76).max(32.min(area.width));
    let h = area.height.min(desired_h).max(6.min(area.height));
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    let modal = Rect::new(x, y, w, h);

    Clear.render(modal, buf);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.accent))
        .style(if theme.no_color {
            Style::default()
        } else {
            Style::default().bg(theme.surface).fg(theme.fg)
        })
        .title(help_title(ctx));
    let inner = block.inner(modal);
    block.render(modal, buf);

    if inner.width < 4 || inner.height == 0 {
        return;
    }

    let max_key = sections
        .iter()
        .flat_map(|s| s.entries.iter())
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(10);
    let usable_w = inner.width.saturating_sub(3); // 2 left inset + 1 right margin
    let max_key_w = (usable_w / 2).max(1);
    let key_w = ((max_key + 2) as u16).min(max_key_w);

    let key_style = if theme.no_color {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD)
    };
    let desc_style = Style::default().fg(theme.fg);

    let mut ry = inner.y + pad_y;
    for (s_idx, section) in sections.iter().enumerate() {
        if s_idx > 0 {
            ry = ry.saturating_add(1);
        }
        if ry >= inner.bottom() {
            break;
        }
        draw_section_header(
            buf,
            Rect::new(inner.x + 1, ry, inner.width.saturating_sub(2), 1),
            section.title,
            "",
            theme.accent,
            theme,
        );
        ry = ry.saturating_add(1);

        for (key, desc) in &section.entries {
            if ry >= inner.bottom() {
                break;
            }
            let entry_x = inner.x + 2;
            let key_clip: String = key
                .chars()
                .take(key_w.saturating_sub(1).max(1) as usize)
                .collect();
            buf.set_string(entry_x, ry, &key_clip, key_style);
            let desc_x = entry_x.saturating_add(key_w);
            let desc_w = inner.right().saturating_sub(desc_x + 1) as usize;
            let clipped: String = desc.chars().take(desc_w).collect();
            buf.set_string(desc_x, ry, &clipped, desc_style);
            ry = ry.saturating_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::ThemeId;

    fn all_keys(ctx: &HelpContext) -> Vec<&'static str> {
        help_sections(ctx)
            .into_iter()
            .flat_map(|s| s.entries.into_iter().map(|(k, _)| k))
            .collect()
    }

    fn all_descs(ctx: &HelpContext) -> Vec<&'static str> {
        help_sections(ctx)
            .into_iter()
            .flat_map(|s| s.entries.into_iter().map(|(_, d)| d))
            .collect()
    }

    fn sample_contexts() -> Vec<HelpContext> {
        vec![
            HelpContext {
                active_tab: 0,
                ..Default::default()
            },
            HelpContext {
                active_tab: 0,
                multi_gpu: true,
                ..Default::default()
            },
            HelpContext {
                active_tab: 0,
                overview_gpu_pinned: true,
                ..Default::default()
            },
            HelpContext {
                active_tab: 1,
                ..Default::default()
            },
            HelpContext {
                active_tab: 2,
                gpu_has_processes: false,
                ..Default::default()
            },
            HelpContext {
                active_tab: 2,
                gpu_has_processes: true,
                ..Default::default()
            },
            HelpContext {
                active_tab: 3,
                ..Default::default()
            },
            HelpContext {
                active_tab: 4,
                ..Default::default()
            },
            HelpContext {
                active_tab: 4,
                tree_foldable: true,
                ..Default::default()
            },
            HelpContext {
                active_tab: 4,
                show_inspector: true,
                show_env: false,
                ..Default::default()
            },
            HelpContext {
                active_tab: 4,
                show_inspector: true,
                show_env: true,
                ..Default::default()
            },
            HelpContext {
                active_tab: 5,
                ..Default::default()
            },
        ]
    }

    #[test]
    fn help_sections_match_active_tab_and_mode_bindings() {
        // Overview: single GPU, multi-GPU, and single-GPU with existing pin.
        let ov_single = HelpContext {
            active_tab: 0,
            ..Default::default()
        };
        assert_eq!(
            help_title(&ov_single),
            " tach — Overview Controls (? / Esc to close) "
        );
        assert!(all_keys(&ov_single).contains(&"m"));
        assert!(all_keys(&ov_single).contains(&"I"));
        assert!(all_keys(&ov_single).contains(&"E"));
        assert!(all_keys(&ov_single).contains(&"Enter"));
        assert!(all_keys(&ov_single).contains(&"r"));
        assert!(!all_keys(&ov_single).contains(&"G / Click"));
        assert!(!all_keys(&ov_single).contains(&"Esc"));
        assert!(!all_keys(&ov_single).contains(&"n / d / Click"));
        assert!(!all_keys(&ov_single).contains(&"t"));
        assert!(!all_keys(&ov_single).contains(&"K / x"));
        assert!(!all_keys(&ov_single).contains(&"e"));

        let ov_multi = HelpContext {
            active_tab: 0,
            multi_gpu: true,
            ..Default::default()
        };
        assert!(all_keys(&ov_multi).contains(&"G / Click"));

        let ov_pinned = HelpContext {
            active_tab: 0,
            overview_gpu_pinned: true,
            ..Default::default()
        };
        assert!(all_keys(&ov_pinned).contains(&"Esc"));
        assert!(!all_keys(&ov_pinned).contains(&"G / Click"));

        // CPU.
        let cpu = HelpContext {
            active_tab: 1,
            ..Default::default()
        };
        assert_eq!(help_title(&cpu), " tach — CPU Controls (? / Esc to close) ");
        assert!(all_keys(&cpu).contains(&"Enter"));
        assert!(all_keys(&cpu).contains(&"r"));
        assert!(!all_keys(&cpu).contains(&"m"));
        assert!(!all_keys(&cpu).contains(&"↑/↓ j/k"));
        assert!(!all_keys(&cpu).contains(&"c/g/M/p/u/U/n/d"));

        // GPU/NPU without vs with active GPU processes.
        let gpu_idle = HelpContext {
            active_tab: 2,
            gpu_has_processes: false,
            ..Default::default()
        };
        assert_eq!(
            help_sections(&gpu_idle).len(),
            1,
            "idle GPU/NPU should show only Global"
        );
        assert!(all_keys(&gpu_idle).contains(&"r"));
        assert!(!all_keys(&gpu_idle).contains(&"↑/↓ j/k"));
        assert!(!all_keys(&gpu_idle).contains(&"s/S </> ←/→"));
        assert!(!all_keys(&gpu_idle).contains(&"R"));
        assert!(!all_keys(&gpu_idle).contains(&"i / Enter"));
        assert!(!all_keys(&gpu_idle).contains(&"m"));

        let gpu_active = HelpContext {
            active_tab: 2,
            gpu_has_processes: true,
            ..Default::default()
        };
        assert!(all_keys(&gpu_active).contains(&"r"));
        assert!(all_keys(&gpu_active).contains(&"↑/↓ j/k"));
        assert!(all_keys(&gpu_active).contains(&"s/S </> ←/→"));
        assert!(all_keys(&gpu_active).contains(&"R"));
        assert!(all_keys(&gpu_active).contains(&"i / Enter"));
        assert!(!all_keys(&gpu_active).contains(&"m"));
        assert!(!all_keys(&gpu_active).contains(&"←/→ [ ]"));
        assert!(!all_keys(&gpu_active).contains(&"K / x"));

        // Net/Disk.
        let io = HelpContext {
            active_tab: 3,
            ..Default::default()
        };
        assert!(all_keys(&io).contains(&"m"));
        assert!(all_keys(&io).contains(&"n / d / Click"));
        assert!(all_keys(&io).contains(&"↑/↓ j/k"));
        assert!(all_keys(&io).contains(&"←/→ [ ]"));
        assert!(all_keys(&io).contains(&"r"));
        assert!(!all_keys(&io).contains(&"G / Click"));
        assert!(!all_keys(&io).contains(&"t"));
        assert!(!all_keys(&io).contains(&"K / x"));

        // Processes flat vs foldable tree.
        let proc_flat = HelpContext {
            active_tab: 4,
            ..Default::default()
        };
        assert_eq!(
            help_title(&proc_flat),
            " tach — Processes Controls (? / Esc to close) "
        );
        assert!(all_keys(&proc_flat).contains(&"t"));
        assert!(all_keys(&proc_flat).contains(&"r / R"));
        assert!(!all_keys(&proc_flat).contains(&"r"));
        assert!(!all_descs(&proc_flat).contains(&"Force immediate telemetry refresh"));
        assert!(!all_keys(&proc_flat).contains(&"z / Z"));
        assert!(!all_keys(&proc_flat).contains(&"e"));
        assert!(!all_keys(&proc_flat).contains(&"v"));
        assert!(!all_keys(&proc_flat).contains(&"y / Y"));
        assert!(!all_keys(&proc_flat).contains(&"m"));

        let proc_tree = HelpContext {
            active_tab: 4,
            tree_foldable: true,
            ..Default::default()
        };
        assert!(all_keys(&proc_tree).contains(&"z / Z"));

        // Process Inspector env closed vs env open.
        let insp = HelpContext {
            active_tab: 4,
            show_inspector: true,
            ..Default::default()
        };
        assert_eq!(
            help_title(&insp),
            " tach — Process Inspector Controls (? / Esc to close) "
        );
        assert!(all_keys(&insp).contains(&"Esc / i / Enter"));
        assert!(all_keys(&insp).contains(&"←/→ [ ]"));
        assert!(all_keys(&insp).contains(&"s/S </>"));
        assert!(!all_keys(&insp).contains(&"s/S </> ←/→"));
        assert!(all_keys(&insp).contains(&"e"));
        assert!(!all_keys(&insp).contains(&"v"));
        assert!(all_keys(&insp).contains(&"y / Y"));
        assert!(all_keys(&insp).contains(&"K / x"));
        assert!(!all_keys(&insp).contains(&"t"));
        assert!(!all_keys(&insp).contains(&"z / Z"));
        assert!(!all_keys(&insp).contains(&"r"));
        assert!(!all_descs(&insp).contains(&"Force immediate telemetry refresh"));

        let insp_env = HelpContext {
            active_tab: 4,
            show_inspector: true,
            show_env: true,
            ..Default::default()
        };
        assert!(all_keys(&insp_env).contains(&"v"));

        // Sensors.
        let sensors = HelpContext {
            active_tab: 5,
            ..Default::default()
        };
        assert!(all_keys(&sensors).contains(&"↑/↓ j/k"));
        assert!(all_keys(&sensors).contains(&"r"));
        assert!(!all_keys(&sensors).contains(&"m"));
        assert!(!all_keys(&sensors).contains(&"n / d / Click"));
        assert!(!all_keys(&sensors).contains(&"t"));
        assert!(!all_keys(&sensors).contains(&"K / x"));

        // Out-of-range tab falls back cleanly to Global only.
        let unknown = HelpContext {
            active_tab: 99,
            ..Default::default()
        };
        assert_eq!(help_title(&unknown), " tach — Controls (? / Esc to close) ");
        assert_eq!(help_sections(&unknown).len(), 1);
        assert!(all_keys(&unknown).contains(&"r"));
    }

    #[test]
    fn all_help_entries_fit_unclipped_inside_80x24_modal() {
        for ctx in sample_contexts() {
            let sections = help_sections(&ctx);
            let max_key = sections
                .iter()
                .flat_map(|s| s.entries.iter())
                .map(|(k, _)| k.chars().count())
                .max()
                .unwrap_or(0);
            for section in &sections {
                for (key, desc) in &section.entries {
                    let row_w = max_key + 2 + desc.chars().count();
                    assert!(
                        row_w <= 71,
                        "entry {key:?} => {desc:?} overflows 80x24 modal (width {row_w} > 71) for {ctx:?}"
                    );
                }
            }
            let content_rows: usize = sections.iter().map(|s| 1 + s.entries.len()).sum::<usize>()
                + sections.len().saturating_sub(1);
            assert!(
                content_rows + 2 <= 24,
                "modal height {} exceeds 24 rows for {ctx:?}",
                content_rows + 2
            );
        }
    }

    #[test]
    fn render_help_modal_handles_tiny_areas_without_panicking() {
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let no_color = Theme::from_id(ThemeId::None, true);
        let ctx = HelpContext {
            active_tab: 4,
            show_inspector: true,
            show_env: true,
            ..Default::default()
        };
        for (w, h) in [(0u16, 0u16), (10, 4), (24, 10)] {
            let area = Rect::new(0, 0, w, h);
            let mut buf = Buffer::empty(area);
            render_help_modal(&mut buf, area, &ctx, &theme);
            render_help_modal(&mut buf, area, &ctx, &no_color);
        }
    }
}

// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Interactive Processes tab (`5`) with tree/flat views, live filter, sort, inspector, and signal dialog.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Widget};
use retch_sysinfo::{ProcessSignal, ProcessSnapshot, ProcessState};

use crate::format::{
    format_bytes_compact, format_duration, format_rate_compact, truncate_ellipsis,
};
use crate::ui::theme::Theme;
use crate::ui::widgets::chrome::draw_section_header;

/// Supported sort columns for the process table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SortColumn {
    #[default]
    Cpu,
    Memory,
    Pid,
    Name,
    DiskIo,
}

impl SortColumn {
    pub const fn next(self) -> Self {
        match self {
            Self::Cpu => Self::Memory,
            Self::Memory => Self::Pid,
            Self::Pid => Self::Name,
            Self::Name => Self::DiskIo,
            Self::DiskIo => Self::Cpu,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU%",
            Self::Memory => "MEM",
            Self::Pid => "PID",
            Self::Name => "NAME",
            Self::DiskIo => "IO/s",
        }
    }

    /// Returns the natural initial sort direction for this column (`false` for PID/name).
    pub const fn default_descending(self) -> bool {
        !matches!(self, Self::Pid | Self::Name)
    }
}

/// Ordered selectable signals shown in the signal modal.
pub const SIGNALS: &[(ProcessSignal, &str, &str)] = &[
    (ProcessSignal::Terminate, "SIGTERM", "Graceful stop (15)"),
    (ProcessSignal::Kill, "SIGKILL", "Force kill (9)"),
    (ProcessSignal::Interrupt, "SIGINT", "Interrupt (2)"),
    (ProcessSignal::Hangup, "SIGHUP", "Reload / hangup (1)"),
    (ProcessSignal::Stop, "SIGSTOP", "Suspend process"),
    (ProcessSignal::Continue, "SIGCONT", "Resume process"),
];

/// Interactive UI state for the Processes tab.
#[derive(Debug, Clone)]
pub struct ProcessUiState {
    pub sort: SortColumn,
    pub descending: bool,
    pub tree_view: bool,
    pub filter: String,
    pub filter_active: bool,
    pub selected: usize,
    pub scroll: usize,
    pub selected_pid: Option<u32>,
    pub show_inspector: bool,
    pub signal_modal: Option<(u32, u64, String, usize)>, // (pid, start_id, name, signal_idx)
    pub table_area: Rect,
    pub header_row: u16,
}

impl ProcessUiState {
    /// Selects `col` (reversing direction if already active) and resets scroll to the top.
    pub fn select_sort(&mut self, col: SortColumn) {
        if self.sort == col {
            self.descending = !self.descending;
        } else {
            self.sort = col;
            self.descending = col.default_descending();
        }
        self.selected = 0;
        self.scroll = 0;
        self.selected_pid = None;
    }

    /// Advances to the next sort column with its default direction and resets scroll to the top.
    pub fn cycle_sort(&mut self) {
        self.sort = self.sort.next();
        self.descending = self.sort.default_descending();
        self.selected = 0;
        self.scroll = 0;
        self.selected_pid = None;
    }

    /// Reverses the current sort direction and resets scroll to the top.
    pub fn toggle_sort_order(&mut self) {
        self.descending = !self.descending;
        self.selected = 0;
        self.scroll = 0;
        self.selected_pid = None;
    }
}

impl Default for ProcessUiState {
    fn default() -> Self {
        Self {
            sort: SortColumn::Cpu,
            descending: true,
            tree_view: false,
            filter: String::new(),
            filter_active: false,
            selected: 0,
            scroll: 0,
            selected_pid: None,
            show_inspector: false,
            signal_modal: None,
            table_area: Rect::default(),
            header_row: 0,
        }
    }
}

/// Display entry prepared after filtering, sorting, and optional tree nesting.
#[derive(Debug, Clone)]
pub struct DisplayRow<'a> {
    pub proc: &'a ProcessSnapshot,
    pub prefix: String,
}

/// Builds the filtered, sorted, optionally tree-structured list of processes.
pub fn build_display_rows<'a>(
    procs: &'a [ProcessSnapshot],
    ui: &ProcessUiState,
) -> Vec<DisplayRow<'a>> {
    let query = ui.filter.trim().to_ascii_lowercase();
    let filtered: Vec<&'a ProcessSnapshot> = procs
        .iter()
        .filter(|p| {
            if query.is_empty() {
                return true;
            }
            p.name.to_ascii_lowercase().contains(&query)
                || p.cmdline.to_ascii_lowercase().contains(&query)
                || p.user.to_ascii_lowercase().contains(&query)
                || p.pid.to_string().contains(&query)
        })
        .collect();

    if !ui.tree_view || !query.is_empty() {
        let mut sorted = filtered;
        sorted.sort_by(|a, b| compare_procs(a, b, ui.sort, ui.descending));
        return sorted
            .into_iter()
            .map(|proc| DisplayRow {
                proc,
                prefix: String::new(),
            })
            .collect();
    }

    // Cycle-safe and orphan-safe tree construction preserving sibling sort order.
    let by_pid: HashMap<u32, &'a ProcessSnapshot> = filtered.iter().map(|&p| (p.pid, p)).collect();
    let mut children: HashMap<u32, Vec<&'a ProcessSnapshot>> = HashMap::new();
    let mut roots: Vec<&'a ProcessSnapshot> = Vec::new();
    for &p in &filtered {
        if p.ppid != 0 && p.ppid != p.pid && by_pid.contains_key(&p.ppid) {
            children.entry(p.ppid).or_default().push(p);
        } else {
            roots.push(p);
        }
    }
    roots.sort_by(|a, b| compare_procs(a, b, ui.sort, ui.descending));
    for kids in children.values_mut() {
        kids.sort_by(|a, b| compare_procs(a, b, ui.sort, ui.descending));
    }

    let mut out = Vec::with_capacity(filtered.len());
    let mut visited = HashSet::new();
    for root in roots {
        dfs_tree(root, "", true, true, &children, &mut visited, &mut out);
    }
    // Emit any remaining members of pathological cycles.
    let mut leftovers: Vec<&'a ProcessSnapshot> = filtered
        .into_iter()
        .filter(|p| !visited.contains(&p.pid))
        .collect();
    leftovers.sort_by(|a, b| compare_procs(a, b, ui.sort, ui.descending));
    for p in leftovers {
        if !visited.contains(&p.pid) {
            dfs_tree(p, "", true, true, &children, &mut visited, &mut out);
        }
    }
    out
}

fn dfs_tree<'a>(
    node: &'a ProcessSnapshot,
    indent: &str,
    is_root: bool,
    is_last: bool,
    children: &HashMap<u32, Vec<&'a ProcessSnapshot>>,
    visited: &mut HashSet<u32>,
    out: &mut Vec<DisplayRow<'a>>,
) {
    if !visited.insert(node.pid) {
        return;
    }
    let prefix = if is_root {
        String::new()
    } else if is_last {
        format!("{indent}└─ ")
    } else {
        format!("{indent}├─ ")
    };
    out.push(DisplayRow { proc: node, prefix });
    let next_indent = if is_root {
        String::new()
    } else if is_last {
        format!("{indent}   ")
    } else {
        format!("{indent}│  ")
    };
    if let Some(kids) = children.get(&node.pid) {
        for (idx, child) in kids.iter().enumerate() {
            dfs_tree(
                child,
                &next_indent,
                false,
                idx + 1 == kids.len(),
                children,
                visited,
                out,
            );
        }
    }
}

fn compare_procs(
    a: &ProcessSnapshot,
    b: &ProcessSnapshot,
    col: SortColumn,
    desc: bool,
) -> Ordering {
    let ord = match col {
        SortColumn::Cpu => a
            .cpu_pct
            .total_cmp(&b.cpu_pct)
            .then_with(|| a.mem_rss_bytes.cmp(&b.mem_rss_bytes)),
        SortColumn::Memory => a
            .mem_rss_bytes
            .cmp(&b.mem_rss_bytes)
            .then_with(|| a.cpu_pct.total_cmp(&b.cpu_pct)),
        SortColumn::Pid => a.pid.cmp(&b.pid),
        SortColumn::Name => a
            .name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase()),
        SortColumn::DiskIo => {
            let io_a = a.disk_read_bytes_per_sec.unwrap_or(0.0)
                + a.disk_write_bytes_per_sec.unwrap_or(0.0);
            let io_b = b.disk_read_bytes_per_sec.unwrap_or(0.0)
                + b.disk_write_bytes_per_sec.unwrap_or(0.0);
            io_a.total_cmp(&io_b)
        }
    };
    let ord = if desc { ord.reverse() } else { ord };
    ord.then_with(|| a.pid.cmp(&b.pid))
}

/// Renders the `5 Processes` view and updates selection/table hitboxes.
pub fn render(
    buf: &mut Buffer,
    area: Rect,
    procs: &[ProcessSnapshot],
    ui: &mut ProcessUiState,
    theme: &Theme,
) {
    if area.width < 20 || area.height < 5 {
        return;
    }
    let rows = build_display_rows(procs, ui);
    if let Some(pid) = ui.selected_pid
        && let Some(pos) = rows.iter().position(|r| r.proc.pid == pid)
    {
        ui.selected = pos;
    }
    if rows.is_empty() {
        ui.selected = 0;
        ui.scroll = 0;
        ui.selected_pid = None;
    } else {
        ui.selected = ui.selected.min(rows.len() - 1);
        ui.selected_pid = Some(rows[ui.selected].proc.pid);
    }

    let inspector_h = if ui.show_inspector && area.height >= 12 {
        6u16
    } else {
        0u16
    };
    let filter_h = u16::from(ui.filter_active || !ui.filter.is_empty());

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(filter_h),
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(inspector_h),
        ])
        .split(area);

    let mode = if ui.tree_view && ui.filter.trim().is_empty() {
        "tree"
    } else {
        "flat"
    };
    let arrow = if ui.descending { "▼" } else { "▲" };
    draw_section_header(
        buf,
        chunks[0],
        "Processes",
        &format!(
            "{}/{}  sort {} {arrow}  [{mode}]",
            rows.len(),
            procs.len(),
            ui.sort.label()
        ),
        theme.accent,
        theme,
    );

    if filter_h > 0 {
        let prompt = if ui.filter_active {
            format!(" / Filter: {}_", ui.filter)
        } else {
            format!(" / Filter: {}  (Esc clears)", ui.filter)
        };
        buf.set_string(
            chunks[1].x,
            chunks[1].y,
            truncate_ellipsis(&prompt, chunks[1].width as usize),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        );
    }

    // Header row.
    ui.header_row = chunks[2].y;
    let hdr_style = if theme.no_color {
        Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else if theme.surface == ratatui::style::Color::Reset {
        Style::default()
            .fg(theme.fg_muted)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        Style::default()
            .bg(theme.surface)
            .fg(theme.fg_muted)
            .add_modifier(Modifier::BOLD)
    };
    for x in chunks[2].x..chunks[2].right() {
        buf[(x, chunks[2].y)].set_char(' ').set_style(hdr_style);
    }
    let active_hdr_style = if theme.no_color {
        Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED | Modifier::REVERSED)
    } else if theme.surface == ratatui::style::Color::Reset {
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        Style::default()
            .bg(theme.surface)
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD)
    };
    let col_style = |col: SortColumn| {
        if ui.sort == col {
            active_hdr_style
        } else {
            hdr_style
        }
    };
    let pid_lbl = if ui.sort == SortColumn::Pid {
        format!("{:>7}", format!("PID{arrow}"))
    } else {
        format!("{:>7}", "PID")
    };
    let cpu_lbl = if ui.sort == SortColumn::Cpu {
        format!("{:>6}", format!("CPU%{arrow}"))
    } else {
        format!("{:>6}", "CPU%")
    };
    let mem_lbl = if ui.sort == SortColumn::Memory {
        format!("{:>6}", format!("MEM%{arrow}"))
    } else {
        format!("{:>6}", "MEM%")
    };
    let io_lbl = if ui.sort == SortColumn::DiskIo {
        format!("{:>9}", format!("IO/s{arrow}"))
    } else {
        format!("{:>9}", "IO/s")
    };
    let cmd_lbl = if ui.sort == SortColumn::Name {
        format!("COMMAND {arrow}")
    } else {
        "COMMAND".to_string()
    };
    let header = Line::from(vec![
        Span::styled(" ", hdr_style),
        Span::styled(pid_lbl, col_style(SortColumn::Pid)),
        Span::styled(format!(" {:<10} {:>2} ", "USER", "S"), hdr_style),
        Span::styled(cpu_lbl, col_style(SortColumn::Cpu)),
        Span::styled(" ", hdr_style),
        Span::styled(mem_lbl, col_style(SortColumn::Memory)),
        Span::styled(format!(" {:>6} ", "RSS"), hdr_style),
        Span::styled(io_lbl, col_style(SortColumn::DiskIo)),
        Span::styled(format!(" {:>7}  ", "UP"), hdr_style),
        Span::styled(cmd_lbl, col_style(SortColumn::Name)),
    ]);
    buf.set_line(chunks[2].x, chunks[2].y, &header, chunks[2].width);

    // Process rows.
    let body = chunks[3];
    ui.table_area = body;
    let visible = body.height as usize;
    if ui.selected < ui.scroll {
        ui.scroll = ui.selected;
    } else if visible > 0 && ui.selected >= ui.scroll + visible {
        ui.scroll = ui.selected + 1 - visible;
    }

    for (offset, row) in rows.iter().skip(ui.scroll).take(visible).enumerate() {
        let idx = ui.scroll + offset;
        let y = body.y + offset as u16;
        let is_sel = idx == ui.selected;
        let p = row.proc;
        let row_style = if is_sel {
            if theme.no_color {
                Style::default().add_modifier(Modifier::REVERSED)
            } else if theme.selection_bg == ratatui::style::Color::Reset {
                Style::default()
                    .fg(theme.selection_fg)
                    .add_modifier(Modifier::REVERSED | Modifier::BOLD)
            } else {
                Style::default()
                    .bg(theme.selection_bg)
                    .fg(theme.selection_fg)
                    .add_modifier(Modifier::BOLD)
            }
        } else {
            Style::default().fg(theme.fg)
        };
        if is_sel {
            for x in body.x..body.right() {
                buf[(x, y)].set_char(' ').set_style(row_style);
            }
        }

        let st = match p.state {
            ProcessState::Running => 'R',
            ProcessState::Sleeping => 'S',
            ProcessState::DiskSleep => 'D',
            ProcessState::Stopped => 'T',
            ProcessState::Zombie => 'Z',
            ProcessState::Idle => 'I',
            ProcessState::Dead => 'X',
            _ => '?',
        };
        let io_bps =
            p.disk_read_bytes_per_sec.unwrap_or(0.0) + p.disk_write_bytes_per_sec.unwrap_or(0.0);
        let io_str = if p.disk_read_bytes_per_sec.is_some() || p.disk_write_bytes_per_sec.is_some()
        {
            format_rate_compact(io_bps)
        } else {
            "--".to_string()
        };
        let cmd_text = if p.cmdline.is_empty() {
            &p.name
        } else {
            &p.cmdline
        };
        let line = format!(
            " {:>7} {:<10}  {} {:>5.1}% {:>5.1}% {:>6} {:>9} {:>7}  {}{}",
            p.pid,
            truncate_ellipsis(&p.user, 10),
            st,
            p.cpu_pct,
            p.mem_pct,
            format_bytes_compact(p.mem_rss_bytes),
            io_str,
            format_duration(p.uptime_secs),
            row.prefix,
            cmd_text
        );
        let style = if !is_sel && p.cpu_pct >= 50.0 && !theme.no_color {
            Style::default().fg(theme.warn)
        } else if !is_sel && p.state == ProcessState::Zombie && !theme.no_color {
            Style::default().fg(theme.crit)
        } else {
            row_style
        };
        buf.set_string(
            body.x,
            y,
            truncate_ellipsis(&line, body.width as usize),
            style,
        );
    }

    if inspector_h > 0
        && let Some(row) = rows.get(ui.selected)
    {
        render_inspector(buf, chunks[4], row.proc, theme);
    }

    if let Some((pid, _start_id, ref name, sig_idx)) = ui.signal_modal {
        render_signal_modal(buf, area, pid, name, sig_idx, theme);
    }
}

fn render_inspector(buf: &mut Buffer, area: Rect, p: &ProcessSnapshot, theme: &Theme) {
    draw_section_header(
        buf,
        Rect::new(area.x, area.y, area.width, 1),
        &format!("Inspector — PID {} ({})", p.pid, p.name),
        &format!("start_id {}", p.start_id),
        theme.accent,
        theme,
    );
    let mut line1_parts = vec![format!("PPID {}", p.ppid)];
    if let Some(u) = p.uid {
        line1_parts.push(format!("UID {u} ({})", p.user));
    } else if !p.user.is_empty() {
        line1_parts.push(format!("User {}", p.user));
    }
    line1_parts.push(format!("State {:?}", p.state));
    line1_parts.push(format!("Threads {}", p.threads));
    if let Some(n) = p.nice {
        line1_parts.push(format!("Nice {n}"));
    }

    let mut line2_parts = vec![
        format!("CPU {:>5.1}%", p.cpu_pct),
        format!("RSS {}", format_bytes_compact(p.mem_rss_bytes)),
        format!(
            "Virt {} ({:.1}%)",
            format_bytes_compact(p.mem_virt_bytes),
            p.mem_pct
        ),
    ];
    match (p.disk_read_bytes_per_sec, p.disk_write_bytes_per_sec) {
        (Some(r), Some(w)) => line2_parts.push(format!(
            "Disk R {} / W {}",
            format_rate_compact(r),
            format_rate_compact(w)
        )),
        (Some(r), None) => line2_parts.push(format!("Disk R {} / W 0B/s", format_rate_compact(r))),
        (None, Some(w)) => line2_parts.push(format!("Disk R 0B/s / W {}", format_rate_compact(w))),
        (None, None) => {}
    }
    line2_parts.push(format!("Up {}", format_duration(p.uptime_secs)));

    let lines = [
        format!(" {}", line1_parts.join("  ")),
        format!(" {}", line2_parts.join("  ")),
        format!(
            " Cmd: {}",
            if p.cmdline.is_empty() {
                &p.name
            } else {
                &p.cmdline
            }
        ),
    ];
    for (i, line) in lines.iter().enumerate() {
        let y = area.y + 1 + i as u16;
        if y >= area.bottom() {
            break;
        }
        buf.set_string(
            area.x,
            y,
            truncate_ellipsis(line, area.width as usize),
            Style::default().fg(theme.fg_muted),
        );
    }
}

fn render_signal_modal(
    buf: &mut Buffer,
    area: Rect,
    pid: u32,
    name: &str,
    sig_idx: usize,
    theme: &Theme,
) {
    let w = area.width.min(54).max(30.min(area.width));
    let h = area
        .height
        .min(SIGNALS.len() as u16 + 5)
        .max(8.min(area.height));
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    let modal = Rect::new(x, y, w, h);
    Clear.render(modal, buf);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.crit))
        .style(if theme.no_color {
            Style::default()
        } else {
            Style::default().bg(theme.surface).fg(theme.fg)
        })
        .title(format!(
            " Signal PID {pid} ({}) ",
            truncate_ellipsis(name, 16)
        ));
    let inner = block.inner(modal);
    block.render(modal, buf);

    for (idx, (_sig, label, desc)) in SIGNALS.iter().enumerate() {
        let ry = inner.y + idx as u16;
        if ry >= inner.bottom().saturating_sub(1) {
            break;
        }
        let selected = idx == sig_idx;
        let style = if selected {
            if theme.no_color {
                Style::default().add_modifier(Modifier::REVERSED)
            } else if theme.selection_bg == ratatui::style::Color::Reset {
                Style::default()
                    .fg(theme.crit)
                    .add_modifier(Modifier::REVERSED | Modifier::BOLD)
            } else {
                Style::default()
                    .bg(theme.selection_bg)
                    .fg(theme.crit)
                    .add_modifier(Modifier::BOLD)
            }
        } else {
            Style::default().fg(theme.fg)
        };
        let line = format!(" {:<8}  {}", label, desc);
        if selected {
            for mx in inner.x..inner.right() {
                buf[(mx, ry)].set_char(' ').set_style(style);
            }
        }
        buf.set_string(
            inner.x,
            ry,
            truncate_ellipsis(&line, inner.width as usize),
            style,
        );
    }
    if inner.height >= 2 {
        buf.set_string(
            inner.x + 1,
            inner.bottom() - 1,
            "Enter: send  ↑/↓: choose  Esc: cancel",
            Style::default().fg(theme.fg_dim),
        );
    }
}

/// Maps a clicked X column on the process header row to a [`SortColumn`].
pub fn header_click_sort(x: u16, area_x: u16) -> Option<SortColumn> {
    let rel = x.checked_sub(area_x)?;
    match rel {
        0..=8 => Some(SortColumn::Pid),
        22..=28 => Some(SortColumn::Cpu),
        29..=42 => Some(SortColumn::Memory),
        43..=52 => Some(SortColumn::DiskIo),
        62.. => Some(SortColumn::Name),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_proc(pid: u32, ppid: u32, name: &str, cpu: f32, rss: u64, io_r: f64) -> ProcessSnapshot {
        serde_json::from_value(serde_json::json!({
            "pid": pid,
            "ppid": ppid,
            "uid": 1000,
            "user": "alice",
            "name": name,
            "cmdline": format!("/usr/bin/{name}"),
            "state": "Running",
            "cpu_pct": cpu,
            "mem_rss_bytes": rss,
            "mem_virt_bytes": rss * 2,
            "mem_pct": 1.0,
            "disk_read_bytes_per_sec": io_r,
            "disk_write_bytes_per_sec": 0.0,
            "threads": 2,
            "nice": 0,
            "uptime_secs": 42,
            "start_id": pid as u64 * 100,
        }))
        .expect("deserialize ProcessSnapshot fixture")
    }

    #[test]
    fn tree_view_handles_nesting_orphans_and_cycles() {
        let procs = vec![
            mk_proc(1, 0, "init", 1.0, 100, 0.0),
            mk_proc(10, 1, "shell", 5.0, 200, 10.0),
            mk_proc(11, 10, "worker", 20.0, 300, 50.0),
            mk_proc(99, 777, "orphan", 2.0, 50, 0.0),
            mk_proc(200, 201, "cyc-a", 3.0, 60, 0.0),
            mk_proc(201, 200, "cyc-b", 4.0, 70, 0.0),
        ];
        let ui = ProcessUiState {
            tree_view: true,
            ..Default::default()
        };
        let rows = build_display_rows(&procs, &ui);
        assert_eq!(rows.len(), procs.len());
        let worker = rows.iter().find(|r| r.proc.pid == 11).unwrap();
        assert!(worker.prefix.contains("└─"));
        // Orphan and both cycle members remain visible without hanging.
        assert!(rows.iter().any(|r| r.proc.pid == 99));
        assert!(rows.iter().any(|r| r.proc.pid == 200));
        assert!(rows.iter().any(|r| r.proc.pid == 201));
    }

    #[test]
    fn filter_and_sort_modes_work() {
        let procs = vec![
            mk_proc(10, 1, "alpha", 5.0, 400, 10.0),
            mk_proc(20, 1, "beta", 25.0, 100, 500.0),
            mk_proc(30, 1, "gamma", 15.0, 900, 50.0),
        ];

        let mut ui = ProcessUiState {
            sort: SortColumn::Memory,
            descending: true,
            ..Default::default()
        };
        let mem_sorted = build_display_rows(&procs, &ui);
        assert_eq!(mem_sorted[0].proc.pid, 30);

        ui.sort = SortColumn::DiskIo;
        assert_eq!(build_display_rows(&procs, &ui)[0].proc.pid, 20);

        ui.sort = SortColumn::Name;
        ui.descending = false;
        assert_eq!(build_display_rows(&procs, &ui)[0].proc.name, "alpha");

        ui.filter = "20".to_string();
        let filtered = build_display_rows(&procs, &ui);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].proc.pid, 20);
    }

    #[test]
    fn sort_helpers_toggle_order_apply_defaults_and_reset_scroll() {
        let mut ui = ProcessUiState {
            selected: 12,
            scroll: 8,
            selected_pid: Some(42),
            ..Default::default()
        };
        assert_eq!(ui.sort, SortColumn::Cpu);
        assert!(ui.descending);

        // Selecting active column reverses direction and resets position.
        ui.select_sort(SortColumn::Cpu);
        assert_eq!(ui.sort, SortColumn::Cpu);
        assert!(!ui.descending);
        assert_eq!((ui.selected, ui.scroll, ui.selected_pid), (0, 0, None));

        // Selecting PID uses ascending default, repeating reverses to descending.
        ui.selected = 5;
        ui.scroll = 3;
        ui.selected_pid = Some(99);
        ui.select_sort(SortColumn::Pid);
        assert_eq!(ui.sort, SortColumn::Pid);
        assert!(!ui.descending);
        assert_eq!((ui.selected, ui.scroll, ui.selected_pid), (0, 0, None));
        ui.select_sort(SortColumn::Pid);
        assert!(ui.descending);

        // Cycling advances column with its natural default and resets position.
        ui.selected = 4;
        ui.scroll = 2;
        ui.selected_pid = Some(7);
        ui.cycle_sort();
        assert_eq!(ui.sort, SortColumn::Name);
        assert!(!ui.descending);
        assert_eq!((ui.selected, ui.scroll, ui.selected_pid), (0, 0, None));

        // Explicit order toggle reverses direction and resets position.
        ui.selected = 9;
        ui.scroll = 6;
        ui.selected_pid = Some(11);
        ui.toggle_sort_order();
        assert!(ui.descending);
        assert_eq!((ui.selected, ui.scroll, ui.selected_pid), (0, 0, None));
    }
}

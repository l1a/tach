// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Interactive Processes tab (`5`) with tree/flat views, live filter, sort, inspector, and signal dialog.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Widget};
use retch_sysinfo::{
    GpuLiveSnapshot, ProcessDetail, ProcessEnvVar, ProcessSignal, ProcessSnapshot, ProcessState,
    ProcessUnixSocket, SocketProtocol, SocketState,
};

use crate::collector::{InspectedEnv, InspectedHistory};

use crate::format::{
    format_bit_rate, format_bit_rate_compact, format_bytes, format_bytes_compact, format_cores_eq,
    format_count, format_cpu_time_ms, format_duration, format_duration_compact, format_pct_col,
    format_rate_compact, format_rtt_us, proc_cpu_cores_used, proc_cpu_total_pct,
    render_inline_sparkline, scale_proc_cpu_pct, truncate_ellipsis,
};
use crate::ui::theme::{GradientRamp, Theme};
use crate::ui::views::gpu::{
    PidGpuSummary, build_pid_gpu_summary, engine_ramp, format_gpu_proc_kind,
};
use crate::ui::widgets::chrome::{
    draw_section_header, draw_section_header_full, draw_vertical_scrollbar, format_scroll_badge,
};
use crate::ui::widgets::glow_bar::{BarAnimations, GlowBar};

/// Supported sort columns for the process table, ordered left-to-right to match rendered headers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SortColumn {
    Pid,
    User,
    State,
    #[default]
    Cpu,
    Gpu,
    Memory,
    DiskIo,
    Uptime,
    Name,
}

impl SortColumn {
    /// All sortable columns in visual left-to-right table order.
    pub const ALL: [Self; 9] = [
        Self::Pid,
        Self::User,
        Self::State,
        Self::Cpu,
        Self::Gpu,
        Self::Memory,
        Self::DiskIo,
        Self::Uptime,
        Self::Name,
    ];

    /// Advances to the next column to the right (wrapping around).
    pub const fn next(self) -> Self {
        match self {
            Self::Pid => Self::User,
            Self::User => Self::State,
            Self::State => Self::Cpu,
            Self::Cpu => Self::Gpu,
            Self::Gpu => Self::Memory,
            Self::Memory => Self::DiskIo,
            Self::DiskIo => Self::Uptime,
            Self::Uptime => Self::Name,
            Self::Name => Self::Pid,
        }
    }

    /// Steps to the previous column to the left (wrapping around).
    pub const fn prev(self) -> Self {
        match self {
            Self::Pid => Self::Name,
            Self::User => Self::Pid,
            Self::State => Self::User,
            Self::Cpu => Self::State,
            Self::Gpu => Self::Cpu,
            Self::Memory => Self::Gpu,
            Self::DiskIo => Self::Memory,
            Self::Uptime => Self::DiskIo,
            Self::Name => Self::Uptime,
        }
    }

    /// Returns the short label displayed in the section header sort indicator.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Pid => "PID",
            Self::User => "USER",
            Self::State => "STATE",
            Self::Cpu => "CPU%",
            Self::Gpu => "GPU%",
            Self::Memory => "MEM",
            Self::DiskIo => "IO/s",
            Self::Uptime => "UP",
            Self::Name => "NAME",
        }
    }

    /// Returns the natural initial sort direction for this column (`false` for ascending columns).
    pub const fn default_descending(self) -> bool {
        !matches!(self, Self::Pid | Self::User | Self::State | Self::Name)
    }

    /// Parses a process sort column name from `config.toml`.
    pub fn parse_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pid" => Some(Self::Pid),
            "user" => Some(Self::User),
            "state" | "s" => Some(Self::State),
            "cpu" => Some(Self::Cpu),
            "gpu" => Some(Self::Gpu),
            "mem" | "memory" | "rss" => Some(Self::Memory),
            "io" | "disk" | "disk_io" | "disk-io" => Some(Self::DiskIo),
            "up" | "uptime" => Some(Self::Uptime),
            "name" | "cmd" | "command" => Some(Self::Name),
            _ => None,
        }
    }

    /// Returns the canonical `config.toml` key value for this sort column.
    pub const fn config_name(self) -> &'static str {
        match self {
            Self::Pid => "pid",
            Self::User => "user",
            Self::State => "state",
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
            Self::Memory => "memory",
            Self::DiskIo => "disk_io",
            Self::Uptime => "uptime",
            Self::Name => "name",
        }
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
    pub collapsed_pids: HashSet<u32>,
    pub filter: String,
    pub filter_active: bool,
    pub inspector_filter: String,
    pub inspector_filter_active: bool,
    pub selected: usize,
    pub scroll: usize,
    pub selected_pid: Option<u32>,
    pub show_inspector: bool,
    pub inspector_scroll: usize,
    pub inspector_area: Rect,
    pub last_inspect_target: Option<(u32, u64)>,
    pub show_env: bool,
    pub reveal_env_secrets: bool,
    pub scroll_to_env: bool,
    pub last_env_target: Option<(u32, u64)>,
    pub signal_modal: Option<(u32, u64, String, usize)>, // (pid, start_id, name, signal_idx)
    pub signal_modal_area: Rect,
    pub signal_list_area: Rect,
    pub table_area: Rect,
    pub filter_bar_area: Rect,
    pub inspector_close_area: Rect,
    pub inspector_env_header_row: Option<u16>,
    pub inspector_env_reveal_range: Option<(u16, u16)>,
    pub header_row: u16,
    pub show_gpu_col: bool,
    pub has_gpu_procs: bool,
}

impl ProcessUiState {
    /// Selects `col` (reversing direction if already active), resetting scroll to the top in
    /// table view while preserving `selected_pid` and `inspector_scroll` when inspecting.
    pub fn select_sort(&mut self, col: SortColumn) {
        if col == SortColumn::Gpu {
            self.show_gpu_col = true;
        }
        if self.sort == col {
            self.descending = !self.descending;
        } else {
            self.sort = col;
            self.descending = col.default_descending();
        }
        self.reset_after_sort();
    }

    /// Advances to the next sort column with its default direction, resetting scroll to the top
    /// in table view while preserving `selected_pid` and `inspector_scroll` when inspecting.
    pub fn cycle_sort(&mut self) {
        let mut next = self.sort.next();
        if next == SortColumn::Gpu && !self.show_gpu_col && !self.has_gpu_procs {
            next = next.next();
        }
        self.sort = next;
        self.descending = self.sort.default_descending();
        self.reset_after_sort();
    }

    /// Steps to the previous sort column with its default direction, resetting scroll to the top
    /// in table view while preserving `selected_pid` and `inspector_scroll` when inspecting.
    pub fn cycle_sort_prev(&mut self) {
        let mut prev = self.sort.prev();
        if prev == SortColumn::Gpu && !self.show_gpu_col && !self.has_gpu_procs {
            prev = prev.prev();
        }
        self.sort = prev;
        self.descending = self.sort.default_descending();
        self.reset_after_sort();
    }

    /// Reverses the current sort direction, resetting scroll to the top in table view while
    /// preserving `selected_pid` and `inspector_scroll` when inspecting.
    pub fn toggle_sort_order(&mut self) {
        self.descending = !self.descending;
        self.reset_after_sort();
    }

    /// Closes the expandable environment viewer and resets secret visibility to masked.
    pub fn reset_env_view(&mut self) {
        self.show_env = false;
        self.reveal_env_secrets = false;
        self.scroll_to_env = false;
    }

    /// Clears the Inspector env & sockets filter and leaves filter input mode.
    pub fn reset_inspector_filter(&mut self) {
        self.inspector_filter.clear();
        self.inspector_filter_active = false;
    }

    fn reset_after_sort(&mut self) {
        if !self.show_inspector {
            self.selected = 0;
            self.scroll = 0;
            self.selected_pid = None;
            self.inspector_scroll = 0;
        }
    }
}

impl Default for ProcessUiState {
    fn default() -> Self {
        Self {
            sort: SortColumn::Cpu,
            descending: true,
            tree_view: false,
            collapsed_pids: HashSet::new(),
            filter: String::new(),
            filter_active: false,
            inspector_filter: String::new(),
            inspector_filter_active: false,
            selected: 0,
            scroll: 0,
            selected_pid: None,
            show_inspector: false,
            inspector_scroll: 0,
            inspector_area: Rect::default(),
            last_inspect_target: None,
            show_env: false,
            reveal_env_secrets: false,
            scroll_to_env: false,
            last_env_target: None,
            signal_modal: None,
            signal_modal_area: Rect::default(),
            signal_list_area: Rect::default(),
            table_area: Rect::default(),
            filter_bar_area: Rect::default(),
            inspector_close_area: Rect::default(),
            inspector_env_header_row: None,
            inspector_env_reveal_range: None,
            header_row: 0,
            show_gpu_col: false,
            has_gpu_procs: false,
        }
    }
}

/// Display entry prepared after filtering, sorting, and optional tree nesting.
#[derive(Debug, Clone)]
pub struct DisplayRow<'a> {
    pub proc: &'a ProcessSnapshot,
    pub prefix: String,
    pub has_children: bool,
    pub hidden_descendants: usize,
}

/// Evaluates whitespace-separated AND tokens with optional `!` negation and field prefixes
/// (`user:`/`u:`, `pid:`, `state:`/`s:`, `cmd:`/`name:`); unrecognized prefixes match bare text.
pub(crate) fn matches_process_filter(p: &ProcessSnapshot, filter: &str) -> bool {
    let trimmed = filter.trim();
    if trimmed.is_empty() {
        return true;
    }
    trimmed.split_whitespace().all(|raw_tok| {
        let (negated, tok) = match raw_tok.strip_prefix('!') {
            Some(rest) if !rest.is_empty() => (true, rest),
            _ => (false, raw_tok),
        };
        let matched = match_process_token(p, tok);
        if negated { !matched } else { matched }
    })
}

fn match_process_token(p: &ProcessSnapshot, tok: &str) -> bool {
    let lower = tok.to_ascii_lowercase();
    if let Some((key, val)) = lower.split_once(':') {
        return match key {
            "user" | "u" => p.user.to_ascii_lowercase().contains(val),
            "pid" => p.pid.to_string().contains(val),
            "state" | "s" => {
                if val.is_empty() {
                    true
                } else if val.len() == 1 {
                    process_state_char(p.state).to_ascii_lowercase().to_string() == val
                } else {
                    process_state_label(p.state)
                        .to_ascii_lowercase()
                        .contains(val)
                }
            }
            "cmd" | "name" => {
                p.name.to_ascii_lowercase().contains(val)
                    || p.cmdline.to_ascii_lowercase().contains(val)
            }
            _ => match_process_bare(p, &lower),
        };
    }
    match_process_bare(p, &lower)
}

fn match_process_bare(p: &ProcessSnapshot, lower: &str) -> bool {
    p.name.to_ascii_lowercase().contains(lower)
        || p.cmdline.to_ascii_lowercase().contains(lower)
        || p.user.to_ascii_lowercase().contains(lower)
        || p.pid.to_string().contains(lower)
}

/// Toggles collapse state for the currently selected parent row when in unfiltered tree view.
/// Returns `Some((pid, collapsed))` when toggled, or `None` for leaves or flat/filtered views.
pub fn toggle_collapse_selected(
    procs: &[ProcessSnapshot],
    gpus: &[GpuLiveSnapshot],
    ui: &mut ProcessUiState,
) -> Option<(u32, bool)> {
    if !ui.tree_view || !ui.filter.trim().is_empty() {
        return None;
    }
    let rows = build_display_rows(procs, gpus, ui);
    let idx = ui
        .selected_pid
        .and_then(|pid| rows.iter().position(|r| r.proc.pid == pid))
        .unwrap_or(ui.selected);
    let row = rows.get(idx)?;
    if !row.has_children {
        return None;
    }
    let pid = row.proc.pid;
    ui.selected_pid = Some(pid);
    if ui.collapsed_pids.remove(&pid) {
        Some((pid, false))
    } else {
        ui.collapsed_pids.insert(pid);
        Some((pid, true))
    }
}

fn live_parent_pids(procs: &[ProcessSnapshot]) -> HashSet<u32> {
    let live_pids: HashSet<u32> = procs.iter().map(|p| p.pid).collect();
    procs
        .iter()
        .filter(|p| p.ppid != 0 && p.ppid != p.pid && live_pids.contains(&p.ppid))
        .map(|p| p.ppid)
        .collect()
}

fn visible_root_ancestor(
    start_pid: u32,
    by_pid: &HashMap<u32, &ProcessSnapshot>,
    visible_pids: &HashSet<u32>,
) -> Option<u32> {
    let mut chain = vec![start_pid];
    let mut seen = HashSet::new();
    seen.insert(start_pid);
    let mut cur = start_pid;
    while let Some(proc) = by_pid.get(&cur) {
        if proc.ppid == 0 || proc.ppid == cur || !by_pid.contains_key(&proc.ppid) {
            break;
        }
        if !seen.insert(proc.ppid) {
            break;
        }
        chain.push(proc.ppid);
        cur = proc.ppid;
    }
    chain.into_iter().find(|pid| visible_pids.contains(pid))
}

/// Unfolds every ancestor along `target_pid`'s parent chain (cycle-safe) so it becomes visible.
pub fn expand_ancestors(target_pid: u32, procs: &[ProcessSnapshot], ui: &mut ProcessUiState) {
    if ui.collapsed_pids.is_empty() {
        return;
    }
    let by_pid: HashMap<u32, &ProcessSnapshot> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut seen = HashSet::new();
    let mut cur = target_pid;
    while let Some(proc) = by_pid.get(&cur) {
        let ppid = proc.ppid;
        if ppid == 0 || ppid == cur || !seen.insert(ppid) {
            break;
        }
        ui.collapsed_pids.remove(&ppid);
        cur = ppid;
    }
}

/// Expands all subtrees if any active parent is collapsed; otherwise collapses every process that has children.
/// Returns `true` when subtrees were collapsed, or `false` when expanded (or when no parents exist).
pub fn toggle_collapse_all(
    procs: &[ProcessSnapshot],
    gpus: &[GpuLiveSnapshot],
    ui: &mut ProcessUiState,
) -> bool {
    let parents = live_parent_pids(procs);
    ui.collapsed_pids.retain(|pid| parents.contains(pid));
    if !ui.collapsed_pids.is_empty() {
        let prev_pid = ui.selected_pid.or_else(|| {
            let rows = build_display_rows(procs, gpus, ui);
            rows.get(ui.selected.min(rows.len().saturating_sub(1)))
                .map(|r| r.proc.pid)
        });
        ui.collapsed_pids.clear();
        if let Some(pid) = prev_pid {
            let new_rows = build_display_rows(procs, gpus, ui);
            if let Some(pos) = new_rows.iter().position(|r| r.proc.pid == pid) {
                ui.selected = pos;
                ui.selected_pid = Some(pid);
            }
        }
        return false;
    }
    if parents.is_empty() {
        return false;
    }
    let current_pid = ui.selected_pid.or_else(|| {
        let rows = build_display_rows(procs, gpus, ui);
        rows.get(ui.selected.min(rows.len().saturating_sub(1)))
            .map(|r| r.proc.pid)
    });
    ui.collapsed_pids = parents;
    let new_rows = build_display_rows(procs, gpus, ui);
    if let Some(pid) = current_pid {
        let visible_pids: HashSet<u32> = new_rows.iter().map(|r| r.proc.pid).collect();
        let by_pid: HashMap<u32, &ProcessSnapshot> = procs.iter().map(|p| (p.pid, p)).collect();
        if let Some(target) = visible_root_ancestor(pid, &by_pid, &visible_pids)
            && let Some(pos) = new_rows.iter().position(|r| r.proc.pid == target)
        {
            ui.selected = pos;
            ui.selected_pid = Some(target);
            return true;
        }
    }
    ui.selected = 0;
    ui.selected_pid = new_rows.first().map(|r| r.proc.pid);
    true
}

/// Builds the filtered, sorted, optionally tree-structured list of processes.
pub fn build_display_rows<'a>(
    procs: &'a [ProcessSnapshot],
    gpus: &[GpuLiveSnapshot],
    ui: &ProcessUiState,
) -> Vec<DisplayRow<'a>> {
    let gpu_map = build_pid_gpu_summary(gpus);
    let filter_empty = ui.filter.trim().is_empty();
    let filtered: Vec<&'a ProcessSnapshot> = procs
        .iter()
        .filter(|p| matches_process_filter(p, &ui.filter))
        .collect();

    if !ui.tree_view || !filter_empty {
        let mut sorted = filtered;
        sorted.sort_by(|a, b| compare_procs(a, b, ui.sort, ui.descending, &gpu_map));
        return sorted
            .into_iter()
            .map(|proc| DisplayRow {
                proc,
                prefix: String::new(),
                has_children: false,
                hidden_descendants: 0,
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
    roots.sort_by(|a, b| compare_procs(a, b, ui.sort, ui.descending, &gpu_map));
    for kids in children.values_mut() {
        kids.sort_by(|a, b| compare_procs(a, b, ui.sort, ui.descending, &gpu_map));
    }

    let mut out = Vec::with_capacity(filtered.len());
    let mut visited = HashSet::new();
    for root in roots {
        dfs_tree(
            root,
            "",
            true,
            true,
            &children,
            &ui.collapsed_pids,
            &mut visited,
            &mut out,
        );
    }
    // Emit any remaining members of pathological cycles, starting from collapsed nodes so
    // fold state never depends on sort order.
    let mut leftovers: Vec<&'a ProcessSnapshot> = filtered
        .into_iter()
        .filter(|p| !visited.contains(&p.pid))
        .collect();
    leftovers.sort_by(|a, b| {
        let a_col = ui.collapsed_pids.contains(&a.pid);
        let b_col = ui.collapsed_pids.contains(&b.pid);
        b_col
            .cmp(&a_col)
            .then_with(|| compare_procs(a, b, ui.sort, ui.descending, &gpu_map))
    });
    for p in leftovers {
        if !visited.contains(&p.pid) {
            dfs_tree(
                p,
                "",
                true,
                true,
                &children,
                &ui.collapsed_pids,
                &mut visited,
                &mut out,
            );
        }
    }
    out
}

fn count_and_hide_descendants(
    root_pid: u32,
    children: &HashMap<u32, Vec<&ProcessSnapshot>>,
    visited: &mut HashSet<u32>,
) -> usize {
    let mut count = 0usize;
    let mut queue = VecDeque::new();
    queue.push_back(root_pid);
    while let Some(pid) = queue.pop_front() {
        if let Some(kids) = children.get(&pid) {
            for &kid in kids {
                if visited.insert(kid.pid) {
                    count += 1;
                    queue.push_back(kid.pid);
                }
            }
        }
    }
    count
}

#[allow(clippy::too_many_arguments)]
fn dfs_tree<'a>(
    node: &'a ProcessSnapshot,
    indent: &str,
    is_root: bool,
    is_last: bool,
    children: &HashMap<u32, Vec<&'a ProcessSnapshot>>,
    collapsed_pids: &HashSet<u32>,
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
    let has_children = children.get(&node.pid).is_some_and(|kids| !kids.is_empty());
    if has_children && collapsed_pids.contains(&node.pid) {
        let hidden_descendants = count_and_hide_descendants(node.pid, children, visited);
        out.push(DisplayRow {
            proc: node,
            prefix,
            has_children: true,
            hidden_descendants,
        });
        return;
    }
    out.push(DisplayRow {
        proc: node,
        prefix,
        has_children,
        hidden_descendants: 0,
    });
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
                collapsed_pids,
                visited,
                out,
            );
        }
    }
}

fn gpu_sort_key(summary: Option<&PidGpuSummary>) -> (u8, f32, u64) {
    match summary {
        Some(s) => match s.util_pct.filter(|v| v.is_finite()) {
            Some(u) => (2, u, s.mem_bytes.unwrap_or(0)),
            None => (1, 0.0, s.mem_bytes.unwrap_or(0)),
        },
        None => (0, 0.0, 0),
    }
}

fn compare_procs(
    a: &ProcessSnapshot,
    b: &ProcessSnapshot,
    col: SortColumn,
    desc: bool,
    gpu_map: &HashMap<u32, PidGpuSummary>,
) -> Ordering {
    let ord = match col {
        SortColumn::Pid => a.pid.cmp(&b.pid),
        SortColumn::User => a
            .user
            .to_ascii_lowercase()
            .cmp(&b.user.to_ascii_lowercase()),
        SortColumn::State => process_state_rank(a.state).cmp(&process_state_rank(b.state)),
        SortColumn::Cpu => a
            .cpu_pct
            .total_cmp(&b.cpu_pct)
            .then_with(|| a.mem_rss_bytes.cmp(&b.mem_rss_bytes)),
        SortColumn::Gpu => {
            let ka = gpu_sort_key(gpu_map.get(&a.pid));
            let kb = gpu_sort_key(gpu_map.get(&b.pid));
            ka.0.cmp(&kb.0)
                .then_with(|| ka.1.total_cmp(&kb.1))
                .then_with(|| ka.2.cmp(&kb.2))
                .then_with(|| a.cpu_pct.total_cmp(&b.cpu_pct))
        }
        SortColumn::Memory => a
            .mem_rss_bytes
            .cmp(&b.mem_rss_bytes)
            .then_with(|| a.cpu_pct.total_cmp(&b.cpu_pct)),
        SortColumn::DiskIo => {
            let io_a = a.disk_read_bytes_per_sec.unwrap_or(0.0)
                + a.disk_write_bytes_per_sec.unwrap_or(0.0);
            let io_b = b.disk_read_bytes_per_sec.unwrap_or(0.0)
                + b.disk_write_bytes_per_sec.unwrap_or(0.0);
            io_a.total_cmp(&io_b)
        }
        SortColumn::Uptime => a.uptime_secs.cmp(&b.uptime_secs),
        SortColumn::Name => a
            .name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase()),
    };
    let ord = if desc { ord.reverse() } else { ord };
    ord.then_with(|| a.pid.cmp(&b.pid))
}

/// Ancestor-to-target lineage chain (`root -> ... -> target`), cycle-safe and depth-capped.
pub(crate) fn build_process_lineage(
    target: &ProcessSnapshot,
    procs: &[ProcessSnapshot],
) -> Vec<(u32, String)> {
    let by_pid: HashMap<u32, &ProcessSnapshot> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut chain = vec![(target.pid, target.name.clone())];
    let mut visited = HashSet::new();
    visited.insert(target.pid);
    let mut cur_ppid = target.ppid;
    for _ in 0..32 {
        if cur_ppid == 0 || !visited.insert(cur_ppid) {
            break;
        }
        let Some(parent) = by_pid.get(&cur_ppid) else {
            break;
        };
        chain.push((parent.pid, parent.name.clone()));
        cur_ppid = parent.ppid;
    }
    chain.reverse();
    chain
}

/// Aggregated direct-children list and subtree resource totals rooted at a process.
#[derive(Debug)]
pub(crate) struct SubtreeStats<'a> {
    pub direct_children: Vec<&'a ProcessSnapshot>,
    pub total_descendants: usize,
    pub total_cpu_pct: f32,
    pub total_rss_bytes: u64,
    pub total_threads: u32,
}

/// Computes direct children (sorted CPU desc, RSS desc, PID asc) and cycle-safe subtree totals.
pub(crate) fn compute_subtree_stats<'a>(
    root: &'a ProcessSnapshot,
    procs: &'a [ProcessSnapshot],
) -> SubtreeStats<'a> {
    let mut children_map: HashMap<u32, Vec<&'a ProcessSnapshot>> = HashMap::new();
    for p in procs {
        if p.ppid != 0 && p.ppid != p.pid {
            children_map.entry(p.ppid).or_default().push(p);
        }
    }
    let mut direct_children = children_map.get(&root.pid).cloned().unwrap_or_default();
    let empty_gpu = HashMap::new();
    direct_children.sort_by(|a, b| compare_procs(a, b, SortColumn::Cpu, true, &empty_gpu));

    let mut visited = HashSet::new();
    visited.insert(root.pid);
    let mut queue = VecDeque::new();
    queue.push_back(root.pid);
    let mut total_descendants = 0usize;
    let mut total_cpu_pct = root.cpu_pct;
    let mut total_rss_bytes = root.mem_rss_bytes;
    let mut total_threads = root.threads;
    while let Some(pid) = queue.pop_front() {
        if let Some(kids) = children_map.get(&pid) {
            for &kid in kids {
                if visited.insert(kid.pid) {
                    total_descendants += 1;
                    total_cpu_pct += kid.cpu_pct;
                    total_rss_bytes = total_rss_bytes.saturating_add(kid.mem_rss_bytes);
                    total_threads = total_threads.saturating_add(kid.threads);
                    queue.push_back(kid.pid);
                }
            }
        }
    }
    SubtreeStats {
        direct_children,
        total_descendants,
        total_cpu_pct,
        total_rss_bytes,
        total_threads,
    }
}

/// Word-wraps `text` to at most `width` Unicode scalar values per line, hard-wrapping long tokens.
pub(crate) fn wrap_text(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for para in text.split('\n') {
        if para.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut cur_len = 0usize;
        for word in para.split_whitespace() {
            let word_len = word.chars().count();
            if cur_len == 0 {
                if word_len <= width {
                    current.push_str(word);
                    cur_len = word_len;
                } else {
                    let chars: Vec<char> = word.chars().collect();
                    for chunk in chars.chunks(width) {
                        if chunk.len() == width {
                            lines.push(chunk.iter().collect());
                        } else {
                            current = chunk.iter().collect();
                            cur_len = chunk.len();
                        }
                    }
                }
            } else if cur_len + 1 + word_len <= width {
                current.push(' ');
                current.push_str(word);
                cur_len += 1 + word_len;
            } else {
                lines.push(std::mem::take(&mut current));
                cur_len = 0;
                if word_len <= width {
                    current.push_str(word);
                    cur_len = word_len;
                } else {
                    let chars: Vec<char> = word.chars().collect();
                    for chunk in chars.chunks(width) {
                        if chunk.len() == width {
                            lines.push(chunk.iter().collect());
                        } else {
                            current = chunk.iter().collect();
                            cur_len = chunk.len();
                        }
                    }
                }
            }
        }
        if !current.is_empty() || lines.is_empty() {
            lines.push(current);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Renders the `5 Processes` view (table or full-tab inspector) and updates hitboxes.
#[allow(clippy::too_many_arguments)]
pub fn render(
    buf: &mut Buffer,
    area: Rect,
    procs: &[ProcessSnapshot],
    gpus: &[GpuLiveSnapshot],
    logical_cores: usize,
    irix_mode: bool,
    detail: Option<&ProcessDetail>,
    detail_target: Option<(u32, u64)>,
    inspected_history: Option<&InspectedHistory>,
    env: &InspectedEnv,
    env_target: Option<(u32, u64)>,
    ui: &mut ProcessUiState,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    if area.width < 20 || area.height < 5 {
        ui.filter_bar_area = Rect::default();
        ui.inspector_close_area = Rect::default();
        ui.inspector_env_header_row = None;
        ui.inspector_env_reveal_range = None;
        ui.signal_modal_area = Rect::default();
        ui.signal_list_area = Rect::default();
        return;
    }
    if !ui.collapsed_pids.is_empty() {
        let parents = live_parent_pids(procs);
        ui.collapsed_pids.retain(|pid| parents.contains(pid));
    }
    let gpu_map = build_pid_gpu_summary(gpus);
    ui.has_gpu_procs = !gpu_map.is_empty();
    let show_gpu_col = (ui.has_gpu_procs && area.width >= 96) || ui.sort == SortColumn::Gpu;
    ui.show_gpu_col = show_gpu_col;

    let rows = build_display_rows(procs, gpus, ui);
    if let Some(pid) = ui.selected_pid {
        if let Some(pos) = rows.iter().position(|r| r.proc.pid == pid) {
            ui.selected = pos;
        } else if ui.tree_view
            && ui.filter.trim().is_empty()
            && !ui.collapsed_pids.is_empty()
            && procs.iter().any(|p| p.pid == pid)
        {
            let visible_pids: HashSet<u32> = rows.iter().map(|r| r.proc.pid).collect();
            let by_pid: HashMap<u32, &ProcessSnapshot> = procs.iter().map(|p| (p.pid, p)).collect();
            if let Some(anc) = visible_root_ancestor(pid, &by_pid, &visible_pids)
                && let Some(pos) = rows.iter().position(|r| r.proc.pid == anc)
            {
                ui.selected = pos;
            }
        }
    }
    if rows.is_empty() {
        ui.selected = 0;
        ui.scroll = 0;
        ui.selected_pid = None;
        ui.show_inspector = false;
        ui.inspector_scroll = 0;
        ui.reset_env_view();
        ui.reset_inspector_filter();
    } else {
        ui.selected = ui.selected.min(rows.len() - 1);
        ui.selected_pid = Some(rows[ui.selected].proc.pid);
    }

    let mode = if ui.tree_view && ui.filter.trim().is_empty() {
        "tree"
    } else {
        "flat"
    };
    let arrow = if ui.descending { "▼" } else { "▲" };

    if ui.show_inspector
        && let Some(sel_row) = rows.get(ui.selected)
    {
        let show_strip = area.height >= 16;
        let strip_h = if show_strip {
            rows.len().min(3) as u16
        } else {
            0
        };
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(strip_h),
                Constraint::Min(3),
            ])
            .split(area);

        draw_section_header(
            buf,
            chunks[0],
            "Processes",
            &format!(
                "{}/{}  sort {} {arrow}  [{mode}]  inspector",
                rows.len(),
                procs.len(),
                ui.sort.label()
            ),
            theme.accent,
            theme,
        );

        ui.header_row = 0;
        if strip_h > 0 {
            let strip_area = chunks[1];
            let count = strip_h as usize;
            let start = ui
                .selected
                .saturating_sub(1)
                .min(rows.len().saturating_sub(count));
            ui.table_area = strip_area;
            ui.scroll = start;
            for (offset, row) in rows.iter().skip(start).take(count).enumerate() {
                let idx = start + offset;
                let y = strip_area.y + offset as u16;
                render_process_row(
                    buf,
                    strip_area,
                    y,
                    row,
                    gpu_map.get(&row.proc.pid).copied(),
                    show_gpu_col,
                    logical_cores,
                    irix_mode,
                    idx == ui.selected,
                    theme,
                );
            }
        } else {
            ui.table_area = Rect::default();
        }

        let p = sel_row.proc;
        let detail_resolved = detail_target == Some((p.pid, p.start_id));
        let active_detail = detail.filter(|d| {
            d.pid == p.pid
                && d.start_id == p.start_id
                && detail_target.is_none_or(|t| t == (p.pid, p.start_id))
        });
        let active_hist = inspected_history.filter(|h| h.target == Some((p.pid, p.start_id)));
        render_full_inspector(
            buf,
            chunks[2],
            p,
            procs,
            gpus,
            logical_cores,
            irix_mode,
            active_detail,
            detail_resolved,
            active_hist,
            env,
            env_target,
            ui,
            anims,
            now,
            theme,
        );

        if let Some((pid, _start_id, ref name, sig_idx)) = ui.signal_modal {
            let (modal, list) = render_signal_modal(buf, area, pid, name, sig_idx, theme);
            ui.signal_modal_area = modal;
            ui.signal_list_area = list;
        } else {
            ui.signal_modal_area = Rect::default();
            ui.signal_list_area = Rect::default();
        }
        return;
    }

    ui.inspector_area = Rect::default();
    ui.inspector_close_area = Rect::default();
    ui.inspector_env_header_row = None;
    ui.inspector_env_reveal_range = None;
    let filter_h = u16::from(ui.filter_active || !ui.filter.is_empty());

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(filter_h),
            Constraint::Length(1),
            Constraint::Min(3),
        ])
        .split(area);

    let body = chunks[3];
    ui.table_area = body;
    let visible = body.height as usize;
    let max_scroll = rows.len().saturating_sub(visible);
    if ui.selected < ui.scroll {
        ui.scroll = ui.selected;
    } else if visible > 0 && ui.selected >= ui.scroll + visible {
        ui.scroll = ui.selected + 1 - visible;
    }
    ui.scroll = ui.scroll.min(max_scroll);

    let has_scroll = rows.len() > visible && visible > 0;
    let metric = format!(
        "{}/{}  sort {} {arrow}  [{mode}]",
        rows.len(),
        procs.len(),
        ui.sort.label()
    );
    if let Some(badge) = has_scroll
        .then(|| format_scroll_badge(ui.scroll, visible, rows.len()))
        .flatten()
    {
        draw_section_header_full(
            buf,
            chunks[0],
            "Processes",
            &[(&metric, theme.accent)],
            &[(&badge, theme.accent)],
            theme.accent,
            theme,
        );
    } else {
        draw_section_header(buf, chunks[0], "Processes", &metric, theme.accent, theme);
    }

    ui.filter_bar_area = if filter_h > 0 {
        chunks[1]
    } else {
        Rect::default()
    };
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
    } else if theme.surface == Color::Reset {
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
    } else if theme.surface == Color::Reset {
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
    let user_lbl = if ui.sort == SortColumn::User {
        format!("{:<10}", format!("USER{arrow}"))
    } else {
        format!("{:<10}", "USER")
    };
    let state_lbl = if ui.sort == SortColumn::State {
        format!("{:>2}", format!("S{arrow}"))
    } else {
        format!("{:>2}", "S")
    };
    let cpu_lbl = if ui.sort == SortColumn::Cpu {
        format!("{:>6}", format!("CPU%{arrow}"))
    } else {
        format!("{:>6}", "CPU%")
    };
    let gpu_lbl = if ui.sort == SortColumn::Gpu {
        format!("{:>6}", format!("GPU%{arrow}"))
    } else {
        format!("{:>6}", "GPU%")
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
    let up_lbl = if ui.sort == SortColumn::Uptime {
        format!("{:>8}", format!("UP{arrow}"))
    } else {
        format!("{:>8}", "UP")
    };
    let cmd_lbl = if ui.sort == SortColumn::Name {
        format!("COMMAND {arrow}")
    } else {
        "COMMAND".to_string()
    };
    let mut header_spans = vec![
        Span::styled(" ", hdr_style),
        Span::styled(pid_lbl, col_style(SortColumn::Pid)),
        Span::styled(" ", hdr_style),
        Span::styled(user_lbl, col_style(SortColumn::User)),
        Span::styled(" ", hdr_style),
        Span::styled(state_lbl, col_style(SortColumn::State)),
        Span::styled(" ", hdr_style),
        Span::styled(cpu_lbl, col_style(SortColumn::Cpu)),
    ];
    if show_gpu_col {
        header_spans.push(Span::styled(" ", hdr_style));
        header_spans.push(Span::styled(gpu_lbl, col_style(SortColumn::Gpu)));
    }
    header_spans.extend([
        Span::styled(" ", hdr_style),
        Span::styled(mem_lbl, col_style(SortColumn::Memory)),
        Span::styled(format!(" {:>6} ", "RSS"), hdr_style),
        Span::styled(io_lbl, col_style(SortColumn::DiskIo)),
        Span::styled(" ", hdr_style),
        Span::styled(up_lbl, col_style(SortColumn::Uptime)),
        Span::styled("  ", hdr_style),
        Span::styled(cmd_lbl, col_style(SortColumn::Name)),
    ]);
    let header = Line::from(header_spans);
    buf.set_line(chunks[2].x, chunks[2].y, &header, chunks[2].width);

    // Process rows.
    let row_area = if has_scroll {
        Rect::new(body.x, body.y, body.width.saturating_sub(2), body.height)
    } else {
        body
    };

    for (offset, row) in rows.iter().skip(ui.scroll).take(visible).enumerate() {
        let idx = ui.scroll + offset;
        let y = body.y + offset as u16;
        render_process_row(
            buf,
            row_area,
            y,
            row,
            gpu_map.get(&row.proc.pid).copied(),
            show_gpu_col,
            logical_cores,
            irix_mode,
            idx == ui.selected,
            theme,
        );
    }
    if has_scroll {
        draw_vertical_scrollbar(buf, body, ui.scroll, visible, rows.len(), theme);
    }

    if let Some((pid, _start_id, ref name, sig_idx)) = ui.signal_modal {
        let (modal, list) = render_signal_modal(buf, area, pid, name, sig_idx, theme);
        ui.signal_modal_area = modal;
        ui.signal_list_area = list;
    } else {
        ui.signal_modal_area = Rect::default();
        ui.signal_list_area = Rect::default();
    }
}

fn process_state_rank(state: ProcessState) -> u8 {
    match state {
        ProcessState::Running => 0,
        ProcessState::DiskSleep => 1,
        ProcessState::Sleeping => 2,
        ProcessState::Idle => 3,
        ProcessState::Stopped => 4,
        ProcessState::Zombie => 5,
        ProcessState::Dead => 6,
        _ => 7,
    }
}

fn process_state_char(state: ProcessState) -> char {
    match state {
        ProcessState::Running => 'R',
        ProcessState::Sleeping => 'S',
        ProcessState::DiskSleep => 'D',
        ProcessState::Stopped => 'T',
        ProcessState::Zombie => 'Z',
        ProcessState::Idle => 'I',
        ProcessState::Dead => 'X',
        _ => '?',
    }
}

fn process_state_label(state: ProcessState) -> &'static str {
    match state {
        ProcessState::Running => "Running",
        ProcessState::Sleeping => "Sleeping",
        ProcessState::DiskSleep => "Disk sleep",
        ProcessState::Stopped => "Stopped",
        ProcessState::Zombie => "Zombie",
        ProcessState::Idle => "Idle",
        ProcessState::Dead => "Dead",
        _ => "Unknown",
    }
}

#[allow(clippy::too_many_arguments)]
fn render_process_row(
    buf: &mut Buffer,
    body: Rect,
    y: u16,
    row: &DisplayRow<'_>,
    gpu_summary: Option<PidGpuSummary>,
    show_gpu_col: bool,
    logical_cores: usize,
    irix_mode: bool,
    is_sel: bool,
    theme: &Theme,
) {
    let p = row.proc;
    let row_style = if is_sel {
        if theme.no_color {
            Style::default().add_modifier(Modifier::REVERSED)
        } else if theme.selection_bg == Color::Reset {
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
    let st = process_state_char(p.state);
    let io_bps =
        p.disk_read_bytes_per_sec.unwrap_or(0.0) + p.disk_write_bytes_per_sec.unwrap_or(0.0);
    let io_str = if p.disk_read_bytes_per_sec.is_some() || p.disk_write_bytes_per_sec.is_some() {
        format_rate_compact(io_bps)
    } else {
        "--".to_string()
    };
    let cmd_text = if p.cmdline.is_empty() {
        &p.name
    } else {
        &p.cmdline
    };
    let gpu_str = if show_gpu_col {
        match gpu_summary {
            Some(s) => match s.util_pct.filter(|v| v.is_finite()) {
                Some(u) => format!(" {:>6}", format_pct_col(u)),
                None => format!(" {:>6}", "--"),
            },
            None => format!(" {:>6}", "-"),
        }
    } else {
        String::new()
    };
    let cpu_display = scale_proc_cpu_pct(p.cpu_pct, logical_cores, irix_mode);
    let fixed_cols = format!(
        " {:>7} {:<10}  {} {:>6}{} {:>6} {:>6} {:>9} {:>8}  ",
        p.pid,
        truncate_ellipsis(&p.user, 10),
        st,
        format_pct_col(cpu_display),
        gpu_str,
        format_pct_col(p.mem_pct),
        format_bytes_compact(p.mem_rss_bytes),
        io_str,
        format_duration_compact(p.uptime_secs),
    );
    let fixed_w = display_width(&fixed_cols);
    let max_w = body.width as usize;
    let display_cmd = if row.hidden_descendants > 0 {
        let lead = format!("{}▸ ", row.prefix);
        let tail = format!(" [+{}]", row.hidden_descendants);
        let chrome_w = fixed_w + display_width(&lead) + display_width(&tail);
        let min_fold_w = fixed_w + display_width(&row.prefix) + 1 + display_width(&tail);
        if max_w > chrome_w {
            format!(
                "{lead}{}{tail}",
                truncate_display_width(cmd_text, max_w - chrome_w)
            )
        } else if max_w >= min_fold_w {
            format!("{}▸{tail}", row.prefix)
        } else {
            format!("{lead}{cmd_text}{tail}")
        }
    } else {
        format!("{}{cmd_text}", row.prefix)
    };
    let line = format!("{fixed_cols}{display_cmd}");
    let style =
        if !is_sel && proc_cpu_total_pct(p.cpu_pct, logical_cores) >= 50.0 && !theme.no_color {
            Style::default().fg(theme.warn)
        } else if !is_sel && p.state == ProcessState::Zombie && !theme.no_color {
            Style::default().fg(theme.crit)
        } else {
            row_style
        };
    buf.set_string(body.x, y, truncate_display_width(&line, max_w), style);
}

enum InspRow {
    Blank,
    Heading(&'static str),
    HeadingWithMeta(&'static str, String),
    Kv {
        label: &'static str,
        value: String,
        value_color: Option<Color>,
        bold_value: bool,
    },
    BarKv {
        label: &'static str,
        key: String,
        pct: f32,
        text: String,
        ramp: GradientRamp,
    },
    TrendKv {
        label: &'static str,
        samples: Vec<f64>,
        min_val: f64,
        max_val: f64,
        spark_color: Color,
        peak_text: String,
    },
    Spans(Vec<(String, Style)>),
    Text {
        text: String,
        style: Style,
    },
}

enum LayoutLine {
    Single(InspRow),
    Pair(Option<InspRow>, Option<InspRow>),
}

const INSP_LABEL_W: usize = 11;

fn kv_row(label: &'static str, value: String) -> InspRow {
    InspRow::Kv {
        label,
        value,
        value_color: None,
        bold_value: false,
    }
}

fn kv_row_colored(label: &'static str, value: String, color: Color, bold: bool) -> InspRow {
    InspRow::Kv {
        label,
        value,
        value_color: Some(color),
        bold_value: bold,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_full_inspector(
    buf: &mut Buffer,
    area: Rect,
    p: &ProcessSnapshot,
    procs: &[ProcessSnapshot],
    gpus: &[GpuLiveSnapshot],
    logical_cores: usize,
    irix_mode: bool,
    detail: Option<&ProcessDetail>,
    detail_resolved: bool,
    hist: Option<&InspectedHistory>,
    env: &InspectedEnv,
    env_target: Option<(u32, u64)>,
    ui: &mut ProcessUiState,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    if area.height < 2 || area.width < 20 {
        ui.inspector_area = Rect::default();
        ui.filter_bar_area = Rect::default();
        ui.inspector_close_area = Rect::default();
        ui.inspector_env_header_row = None;
        ui.inspector_env_reveal_range = None;
        return;
    }
    let insp_filter_h = u16::from(ui.inspector_filter_active || !ui.inspector_filter.is_empty());
    let header_area = Rect::new(area.x, area.y, area.width, 1);
    let filter_area = (insp_filter_h > 0 && area.height >= 3)
        .then(|| Rect::new(area.x, area.y + 1, area.width, 1));
    let body_y = area.y + 1 + u16::from(filter_area.is_some());
    let body = Rect::new(
        area.x,
        body_y,
        area.width,
        area.bottom().saturating_sub(body_y),
    );
    // Reserve a 1-col gap plus the rightmost scrollbar column when wide enough.
    let content_w = if body.width >= 24 {
        body.width.saturating_sub(2)
    } else {
        body.width
    };
    let two_col = content_w >= 94;
    let col_w = if two_col {
        usize::from((content_w - 2) / 2)
    } else {
        usize::from(content_w)
    };
    let right_col_w = if two_col {
        usize::from(content_w - 2 - col_w as u16)
    } else {
        col_w
    };
    let full_w = usize::from(content_w);
    let insp_query = ui.inspector_filter.trim().to_ascii_lowercase();

    // Build card sections.
    let identity = build_identity_card(p, procs, detail, theme);
    let cpu_card = build_cpu_card(p, detail, hist, logical_cores, irix_mode, theme);
    let memory = build_memory_card(p, detail, hist, theme);
    let io_card = build_io_card(p, detail, hist, theme);
    let gpu_card = build_gpu_card(p, gpus, theme);
    let network_card =
        build_network_card(detail, detail_resolved, hist, &insp_query, full_w, theme);
    let lineage_card = build_lineage_card(p, procs, full_w, logical_cores, irix_mode, theme);
    let paths_card = build_paths_card(p, detail, full_w, theme);
    let env_card = build_env_card(p, detail, env, env_target, &insp_query, ui, full_w, theme);

    let mut lines = Vec::new();
    if two_col {
        let mut left = identity;
        left.push(InspRow::Blank);
        left.extend(memory);

        let mut right = cpu_card;
        if !io_card.is_empty() {
            right.push(InspRow::Blank);
            right.extend(io_card);
        }
        if !gpu_card.is_empty() {
            right.push(InspRow::Blank);
            right.extend(gpu_card);
        }

        let max_len = left.len().max(right.len());
        let mut l_iter = left.into_iter();
        let mut r_iter = right.into_iter();
        for _ in 0..max_len {
            lines.push(LayoutLine::Pair(l_iter.next(), r_iter.next()));
        }
    } else {
        for r in identity {
            lines.push(LayoutLine::Single(r));
        }
        lines.push(LayoutLine::Single(InspRow::Blank));
        for r in cpu_card {
            lines.push(LayoutLine::Single(r));
        }
        lines.push(LayoutLine::Single(InspRow::Blank));
        for r in memory {
            lines.push(LayoutLine::Single(r));
        }
        if !io_card.is_empty() {
            lines.push(LayoutLine::Single(InspRow::Blank));
            for r in io_card {
                lines.push(LayoutLine::Single(r));
            }
        }
        if !gpu_card.is_empty() {
            lines.push(LayoutLine::Single(InspRow::Blank));
            for r in gpu_card {
                lines.push(LayoutLine::Single(r));
            }
        }
    }

    if !network_card.is_empty() {
        lines.push(LayoutLine::Single(InspRow::Blank));
        for r in network_card {
            lines.push(LayoutLine::Single(r));
        }
    }
    lines.push(LayoutLine::Single(InspRow::Blank));
    for r in lineage_card {
        lines.push(LayoutLine::Single(r));
    }
    lines.push(LayoutLine::Single(InspRow::Blank));
    for r in paths_card {
        lines.push(LayoutLine::Single(r));
    }
    let env_start_line = if !env_card.is_empty() {
        lines.push(LayoutLine::Single(InspRow::Blank));
        let start = lines.len();
        for r in env_card {
            lines.push(LayoutLine::Single(r));
        }
        Some(start)
    } else {
        None
    };

    let visible = body.height as usize;
    let total = lines.len();
    let max_scroll = total.saturating_sub(visible);
    let env_ready = env_target == Some((p.pid, p.start_id)) && !matches!(env, InspectedEnv::Closed);
    if ui.scroll_to_env {
        if let Some(idx) = env_start_line {
            ui.inspector_scroll = idx;
        }
        if env_ready {
            ui.scroll_to_env = false;
        }
    }
    ui.inspector_scroll = ui.inspector_scroll.min(max_scroll);
    ui.inspector_area = body;
    ui.filter_bar_area = filter_area.unwrap_or_default();
    ui.inspector_env_header_row = None;
    ui.inspector_env_reveal_range = None;
    if let Some(env_idx) = env_start_line
        && env_idx >= ui.inspector_scroll
        && env_idx < ui.inspector_scroll + visible
    {
        let env_y = body.y + (env_idx - ui.inspector_scroll) as u16;
        ui.inspector_env_header_row = Some(env_y);
        if ui.show_env
            && let LayoutLine::Single(InspRow::HeadingWithMeta(_, ref meta)) = lines[env_idx]
        {
            let needle = if meta.contains("v reveal") {
                Some("v reveal")
            } else if meta.contains("v mask") {
                Some("v mask")
            } else {
                None
            };
            if let Some(token) = needle
                && let Some(byte_off) = meta.find(token)
            {
                let char_off = meta[..byte_off].chars().count();
                let meta_x = body.x + " ▸ Environment  ".chars().count() as u16;
                let xs = meta_x.saturating_add(char_off as u16);
                let xe = xs
                    .saturating_add(token.chars().count() as u16)
                    .min(body.x.saturating_add(full_w as u16));
                ui.inspector_env_reveal_range = (xs < xe).then_some((xs, xe));
            }
        }
    }

    let state_color = match p.state {
        ProcessState::Running => theme.good,
        ProcessState::DiskSleep | ProcessState::Stopped => theme.warn,
        ProcessState::Zombie => theme.crit,
        _ => theme.fg_muted,
    };
    let state_str = format!("{} ", process_state_label(p.state));
    let meta_str = format!("{} thr  up {}", p.threads, format_duration(p.uptime_secs));
    let title = format!(
        "Inspector — PID {} ({})",
        p.pid,
        truncate_ellipsis(&p.name, 20)
    );
    let badge = format_scroll_badge(ui.inspector_scroll, visible, total);
    let right_spans_vec: Vec<(&str, Color)> = match badge.as_deref() {
        Some(b) => vec![(b, theme.accent), ("  [Esc/i]", theme.fg_dim)],
        None => vec![("[Esc/i]", theme.fg_dim)],
    };
    let net_header = build_inspector_net_header(detail, detail_resolved, hist, theme);
    let title_w = 2 + title.chars().count();
    let base_metrics_w = state_str.chars().count() + meta_str.chars().count();
    let net_w: usize = net_header.iter().map(|(s, _)| s.chars().count()).sum();
    let right_w: usize = right_spans_vec.iter().map(|(s, _)| s.chars().count()).sum();
    let mut header_metrics = vec![
        (state_str.as_str(), state_color),
        (meta_str.as_str(), theme.fg_muted),
    ];
    if !net_header.is_empty()
        && title_w + 2 + base_metrics_w + net_w + 2 + right_w <= usize::from(header_area.width)
    {
        for (txt, col) in &net_header {
            header_metrics.push((txt.as_str(), *col));
        }
    }
    ui.inspector_close_area = if usize::from(header_area.width) >= title_w + 1 + right_w {
        Rect::new(header_area.right().saturating_sub(7), header_area.y, 7, 1)
    } else {
        Rect::default()
    };
    draw_section_header_full(
        buf,
        header_area,
        &title,
        &header_metrics,
        &right_spans_vec,
        theme.accent,
        theme,
    );

    if let Some(fa) = filter_area {
        let prompt = if ui.inspector_filter_active {
            format!(" / Filter env & sockets: {}_", ui.inspector_filter)
        } else {
            format!(
                " / Filter env & sockets: {}  (Esc clears)",
                ui.inspector_filter
            )
        };
        buf.set_string(
            fa.x,
            fa.y,
            truncate_ellipsis(&prompt, fa.width as usize),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        );
    }

    for (row_off, entry) in lines
        .iter()
        .skip(ui.inspector_scroll)
        .take(visible)
        .enumerate()
    {
        let y = body.y + row_off as u16;
        match entry {
            LayoutLine::Single(r) => {
                draw_insp_row(buf, body.x, y, full_w, r, anims, now, theme);
            }
            LayoutLine::Pair(l, r) => {
                if let Some(row) = l {
                    draw_insp_row(buf, body.x, y, col_w, row, anims, now, theme);
                }
                if let Some(row) = r {
                    draw_insp_row(
                        buf,
                        body.x + col_w as u16 + 2,
                        y,
                        right_col_w,
                        row,
                        anims,
                        now,
                        theme,
                    );
                }
            }
        }
    }
    draw_vertical_scrollbar(buf, body, ui.inspector_scroll, visible, total, theme);
}

#[allow(clippy::too_many_arguments)]
fn draw_insp_row(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: usize,
    row: &InspRow,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    if width < 4 {
        return;
    }
    let dim = Style::default().fg(theme.fg_dim);
    let fg = Style::default().fg(theme.fg);
    let accent_bold = Style::default()
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);
    match row {
        InspRow::Blank => {}
        InspRow::Heading(title) => {
            let text = format!(" ▸ {title}");
            buf.set_string(x, y, truncate_ellipsis(&text, width), accent_bold);
        }
        InspRow::HeadingWithMeta(title, meta) => {
            let head = format!(" ▸ {title}");
            let head_w = head.chars().count();
            buf.set_string(x, y, truncate_ellipsis(&head, width), accent_bold);
            if head_w + 2 < width {
                let tail = format!("  {meta}");
                buf.set_string(
                    x + head_w as u16,
                    y,
                    truncate_ellipsis(&tail, width - head_w),
                    dim,
                );
            }
        }
        InspRow::Kv {
            label,
            value,
            value_color,
            bold_value,
        } => {
            let lbl = format!("  {label:<w$} ", w = INSP_LABEL_W);
            let lbl_w = lbl.chars().count();
            buf.set_string(x, y, truncate_ellipsis(&lbl, width), dim);
            if lbl_w < width {
                let mut style = Style::default().fg(value_color.unwrap_or(theme.fg));
                if *bold_value {
                    style = style.add_modifier(Modifier::BOLD);
                }
                buf.set_string(
                    x + lbl_w as u16,
                    y,
                    truncate_ellipsis(value, width - lbl_w),
                    style,
                );
            }
        }
        InspRow::BarKv {
            label,
            key,
            pct,
            text,
            ramp,
        } => {
            let lbl = format!("  {label:<w$} ", w = INSP_LABEL_W);
            let lbl_w = lbl.chars().count();
            buf.set_string(x, y, truncate_ellipsis(&lbl, width), dim);
            if lbl_w >= width {
                return;
            }
            let anim_pct = anims.sample(key, pct.clamp(0.0, 100.0), now);
            let avail = width - lbl_w;
            let text_w = text.chars().count();
            let bar_w = avail.saturating_sub(text_w + 2).min(18);
            if bar_w >= 4 {
                GlowBar {
                    pct: anim_pct,
                    ramp: *ramp,
                    track_style: Style::default().fg(theme.rule),
                    no_color: theme.no_color,
                }
                .render(Rect::new(x + lbl_w as u16, y, bar_w as u16, 1), buf);
                buf.set_string(
                    x + (lbl_w + bar_w + 1) as u16,
                    y,
                    truncate_ellipsis(text, avail.saturating_sub(bar_w + 1)),
                    fg,
                );
            } else {
                buf.set_string(x + lbl_w as u16, y, truncate_ellipsis(text, avail), fg);
            }
        }
        InspRow::TrendKv {
            label,
            samples,
            min_val,
            max_val,
            spark_color,
            peak_text,
        } => {
            let lbl = format!("  {label:<w$} ", w = INSP_LABEL_W);
            let lbl_w = lbl.chars().count();
            buf.set_string(x, y, truncate_ellipsis(&lbl, width), dim);
            if lbl_w >= width {
                return;
            }
            let avail = width - lbl_w;
            let peak_w = peak_text.chars().count();
            let spark_w = avail.saturating_sub(peak_w + 2).min(16);
            if spark_w >= 4 {
                let spark = render_inline_sparkline(samples, *min_val, *max_val, spark_w);
                let spark_actual_w = spark.chars().count();
                buf.set_string(
                    x + lbl_w as u16,
                    y,
                    &spark,
                    Style::default().fg(*spark_color),
                );
                let peak_x = x + (lbl_w + spark_actual_w + 2) as u16;
                let peak_avail = width.saturating_sub(lbl_w + spark_actual_w + 2);
                if peak_avail > 0 {
                    buf.set_string(peak_x, y, truncate_ellipsis(peak_text, peak_avail), dim);
                }
            } else {
                buf.set_string(
                    x + lbl_w as u16,
                    y,
                    truncate_ellipsis(peak_text, avail),
                    dim,
                );
            }
        }
        InspRow::Spans(items) => {
            let line = Line::from(
                items
                    .iter()
                    .map(|(t, s)| Span::styled(t.as_str(), *s))
                    .collect::<Vec<_>>(),
            );
            buf.set_line(x, y, &line, width as u16);
        }
        InspRow::Text { text, style } => {
            buf.set_string(x, y, truncate_ellipsis(text, width), *style);
        }
    }
}

fn build_identity_card(
    p: &ProcessSnapshot,
    procs: &[ProcessSnapshot],
    detail: Option<&ProcessDetail>,
    theme: &Theme,
) -> Vec<InspRow> {
    let mut rows = vec![InspRow::Heading("Identity & Ownership")];
    let parent_name = procs
        .iter()
        .find(|cand| cand.pid == p.ppid)
        .map(|cand| cand.name.as_str());
    let pid_val = match parent_name {
        Some(pname) => format!("{}  (PPID {} {pname})", p.pid, p.ppid),
        None => format!("{}  (PPID {})", p.pid, p.ppid),
    };
    rows.push(kv_row("PID", pid_val));

    if let Some(d) = detail {
        let mut ids = Vec::new();
        if let Some(pgid) = d.pgid {
            ids.push(format!("PGID {pgid}"));
        }
        if let Some(sid) = d.sid {
            ids.push(format!("SID {sid}"));
        }
        if !ids.is_empty() {
            rows.push(kv_row("Group/Sess", ids.join("  ")));
        }
    }

    let uid = detail.and_then(|d| d.uid).or(p.uid);
    match (p.user.is_empty(), uid) {
        (false, Some(u)) => rows.push(kv_row("User", format!("{} (UID {u})", p.user))),
        (false, None) => rows.push(kv_row("User", p.user.clone())),
        (true, Some(u)) => rows.push(kv_row("User", format!("UID {u}"))),
        (true, None) => {}
    }

    if let Some(d) = detail {
        match (d.group.as_deref(), d.gid) {
            (Some(g), Some(gid)) => rows.push(kv_row("Group", format!("{g} (GID {gid})"))),
            (Some(g), None) => rows.push(kv_row("Group", g.to_string())),
            (None, Some(gid)) => rows.push(kv_row("Group", format!("GID {gid}"))),
            (None, None) => {}
        }
        if let Some(ref tty) = d.tty {
            rows.push(kv_row("Terminal", tty.clone()));
        }
        if let Some(ref sec) = d.seccomp {
            rows.push(kv_row("Seccomp", sec.clone()));
        }
        if let Some(tracer) = d.tracer_pid {
            rows.push(kv_row_colored(
                "Tracer",
                format!("PID {tracer}"),
                theme.warn,
                true,
            ));
        }
        if let Some(ref unit) = d.systemd_unit {
            rows.push(kv_row_colored("Unit", unit.clone(), theme.accent, false));
        }
        if let Some(ref container) = d.container {
            rows.push(kv_row_colored(
                "Container",
                container.clone(),
                theme.good,
                true,
            ));
        }
        if let Some(ref cg) = d.cgroup {
            rows.push(kv_row("Cgroup", cg.clone()));
        }
    }

    rows.push(kv_row("Start ID", p.start_id.to_string()));
    rows
}

fn build_trend_row(
    label: &'static str,
    samples: &[f64],
    min_val: f64,
    max_val: f64,
    spark_color: Color,
    peak_text: String,
    _theme: &Theme,
) -> InspRow {
    InspRow::TrendKv {
        label,
        samples: samples.to_vec(),
        min_val,
        max_val,
        spark_color,
        peak_text,
    }
}

fn build_cpu_card(
    p: &ProcessSnapshot,
    detail: Option<&ProcessDetail>,
    hist: Option<&InspectedHistory>,
    logical_cores: usize,
    irix_mode: bool,
    theme: &Theme,
) -> Vec<InspRow> {
    let cores = logical_cores.max(1);
    let raw_pct = if p.cpu_pct.is_finite() && p.cpu_pct >= 0.0 {
        p.cpu_pct
    } else {
        0.0
    };
    let total_pct = proc_cpu_total_pct(raw_pct, cores);
    let cores_used = proc_cpu_cores_used(raw_pct);
    let cpu_text = if irix_mode {
        format!("{raw_pct:.1}% / {}% ({total_pct:.1}%)", cores * 100)
    } else {
        format!("{total_pct:.1}% ({}/{cores}c)", format_cores_eq(cores_used))
    };
    let mut rows = vec![
        InspRow::Heading("Scheduling & CPU"),
        InspRow::BarKv {
            label: "CPU",
            key: format!("insp.{}.cpu", p.pid),
            pct: total_pct,
            text: cpu_text,
            ramp: theme.cpu_ramp,
        },
    ];
    if let Some(h) = hist
        && h.cpu_pct.len() >= 2
    {
        let samples: Vec<f64> = h
            .cpu_pct
            .to_vec()
            .into_iter()
            .map(|v| f64::from(scale_proc_cpu_pct(v as f32, cores, irix_mode)))
            .collect();
        let peak_raw = h.cpu_pct.max().max(0.0);
        let peak_total = f64::from(proc_cpu_total_pct(peak_raw as f32, cores));
        let peak_cores = proc_cpu_cores_used(peak_raw as f32);
        let spark_max = if irix_mode {
            peak_raw.max(10.0)
        } else {
            peak_total.max(10.0 / cores as f64)
        };
        let peak_text = if irix_mode {
            format!("pk {peak_raw:.1}% / {}%", cores * 100)
        } else {
            format!("pk {peak_total:.1}% ({}c)", format_cores_eq(peak_cores))
        };
        rows.push(build_trend_row(
            "Trend", &samples, 0.0, spark_max, theme.cpu, peak_text, theme,
        ));
    }
    let state_val = match detail.and_then(|d| d.wchan.as_deref()) {
        Some(w) => format!("{}  ({w})", process_state_label(p.state)),
        None => process_state_label(p.state).to_string(),
    };
    let state_color = match p.state {
        ProcessState::Running => theme.good,
        ProcessState::DiskSleep | ProcessState::Stopped => theme.warn,
        ProcessState::Zombie => theme.crit,
        _ => theme.fg,
    };
    rows.push(kv_row_colored("State", state_val, state_color, false));
    rows.push(kv_row("Threads", p.threads.to_string()));
    rows.push(kv_row("Uptime", format_duration(p.uptime_secs)));

    let prio = detail.and_then(|d| d.priority);
    let nice = detail.and_then(|d| d.nice).or(p.nice);
    let mut pn = Vec::new();
    if let Some(pr) = prio {
        pn.push(format!("prio {pr}"));
    }
    if let Some(n) = nice {
        pn.push(format!("nice {n}"));
    }
    if !pn.is_empty() {
        rows.push(kv_row("Prio/Nice", pn.join("  ")));
    }

    if let Some(d) = detail {
        let mut aff = Vec::new();
        if let Some(core) = d.cpu_core {
            aff.push(format!("core {core}"));
        }
        if let Some(ref mask) = d.cpu_affinity {
            aff.push(format!("allowed {mask}"));
        }
        if !aff.is_empty() {
            rows.push(kv_row("Affinity", aff.join("  ")));
        }
        let mut times = Vec::new();
        if let Some(u) = d.cpu_user_ms {
            times.push(format!("usr {}", format_cpu_time_ms(u)));
        }
        if let Some(s) = d.cpu_system_ms {
            times.push(format!("sys {}", format_cpu_time_ms(s)));
        }
        if let (Some(u), Some(s)) = (d.cpu_user_ms, d.cpu_system_ms) {
            times.push(format!("tot {}", format_cpu_time_ms(u.saturating_add(s))));
        }
        if !times.is_empty() {
            rows.push(kv_row("CPU Time", times.join("  ")));
        }
        let mut csw = Vec::new();
        if let Some(v) = d.voluntary_ctxt_switches {
            csw.push(format!("vol {}", format_count(v)));
        }
        if let Some(nv) = d.nonvoluntary_ctxt_switches {
            csw.push(format!("invol {}", format_count(nv)));
        }
        if csw.is_empty()
            && let Some(tot) = d.total_ctxt_switches
        {
            csw.push(format!("total {}", format_count(tot)));
        }
        if !csw.is_empty() {
            rows.push(kv_row("Ctxt Sw", csw.join("  ")));
        }
    }
    rows
}

fn build_memory_card(
    p: &ProcessSnapshot,
    detail: Option<&ProcessDetail>,
    hist: Option<&InspectedHistory>,
    theme: &Theme,
) -> Vec<InspRow> {
    let mut rows = vec![
        InspRow::Heading("Memory"),
        InspRow::BarKv {
            label: "RSS",
            key: format!("insp.{}.mem", p.pid),
            pct: p.mem_pct,
            text: format!("{} ({:.1}%)", format_bytes(p.mem_rss_bytes), p.mem_pct),
            ramp: theme.mem_ramp,
        },
    ];
    if let Some(h) = hist
        && h.mem_rss_bytes.len() >= 2
    {
        let samples = h.mem_rss_bytes.to_vec();
        let min_v = samples.iter().copied().fold(f64::INFINITY, f64::min);
        let peak = h.mem_rss_bytes.max();
        rows.push(build_trend_row(
            "Trend",
            &samples,
            min_v,
            peak.max(min_v + 1.0),
            theme.mem_active,
            format!("pk {}", format_bytes_compact(peak.round() as u64)),
            theme,
        ));
    }
    rows.push(kv_row("Virtual", format_bytes(p.mem_virt_bytes)));
    if let Some(d) = detail {
        if let Some(peak) = d.mem_peak_rss_bytes {
            rows.push(kv_row("Peak RSS", format_bytes(peak)));
        }
        if let Some(fp) = d.mem_phys_footprint_bytes {
            rows.push(kv_row("Footprint", format_bytes(fp)));
        }
        let mut bd = Vec::new();
        if let Some(a) = d.mem_anon_bytes {
            bd.push(format!("anon {}", format_bytes_compact(a)));
        }
        if let Some(f) = d.mem_file_bytes {
            bd.push(format!("file {}", format_bytes_compact(f)));
        }
        if let Some(s) = d.mem_shared_bytes {
            bd.push(format!("shmem {}", format_bytes_compact(s)));
        }
        if !bd.is_empty() {
            rows.push(kv_row("Breakdown", bd.join("  ")));
        }
        if let Some(sw) = d.mem_swap_bytes {
            rows.push(kv_row("Swap", format_bytes(sw)));
        }
        let mut flt = Vec::new();
        if let Some(min) = d.minor_faults {
            flt.push(format!("minor {}", format_count(min)));
        }
        if let Some(maj) = d.major_faults {
            flt.push(format!("major {}", format_count(maj)));
        }
        if !flt.is_empty() {
            rows.push(kv_row("Faults", flt.join("  ")));
        }
        let mut oom = Vec::new();
        if let Some(sc) = d.oom_score {
            oom.push(format!("score {sc}"));
        }
        if let Some(adj) = d.oom_score_adj {
            oom.push(format!("adj {adj}"));
        }
        if !oom.is_empty() {
            let color = match d.oom_score {
                Some(s) if s >= 800 => theme.crit,
                Some(s) if s >= 500 => theme.warn,
                _ => theme.fg,
            };
            rows.push(kv_row_colored("OOM", oom.join("  "), color, false));
        }
    }
    rows
}

fn build_io_card(
    p: &ProcessSnapshot,
    detail: Option<&ProcessDetail>,
    hist: Option<&InspectedHistory>,
    theme: &Theme,
) -> Vec<InspRow> {
    let mut body = Vec::new();
    let dim = Style::default().fg(theme.fg_dim);
    let r_style = Style::default().fg(theme.disk_r);
    let w_style = Style::default().fg(theme.disk_w);

    if p.disk_read_bytes_per_sec.is_some() || p.disk_write_bytes_per_sec.is_some() {
        let mut spans = vec![(format!("  {:<w$} ", "Live Rate", w = INSP_LABEL_W), dim)];
        if let Some(r) = p.disk_read_bytes_per_sec {
            spans.push((format!("R {}", format_rate_compact(r)), r_style));
        }
        if p.disk_read_bytes_per_sec.is_some() && p.disk_write_bytes_per_sec.is_some() {
            spans.push(("  ".to_string(), dim));
        }
        if let Some(w) = p.disk_write_bytes_per_sec {
            spans.push((format!("W {}", format_rate_compact(w)), w_style));
        }
        body.push(InspRow::Spans(spans));
    }
    if let Some(h) = hist
        && h.io_bytes_per_sec.len() >= 2
    {
        let samples = h.io_bytes_per_sec.to_vec();
        let peak = h.io_bytes_per_sec.max();
        body.push(build_trend_row(
            "Trend",
            &samples,
            0.0,
            peak.max(1024.0),
            theme.disk_r,
            format!("pk {}", format_rate_compact(peak)),
            theme,
        ));
    }

    if let Some(d) = detail {
        let mut phys = Vec::new();
        if let Some(r) = d.io_read_bytes {
            phys.push(format!("R {}", format_bytes(r)));
        }
        if let Some(w) = d.io_write_bytes {
            phys.push(format!("W {}", format_bytes(w)));
        }
        if !phys.is_empty() {
            body.push(kv_row("Physical", phys.join("  ")));
        }

        let mut logical = Vec::new();
        if let Some(r) = d.io_rchar_bytes {
            logical.push(format!("R {}", format_bytes(r)));
        }
        if let Some(w) = d.io_wchar_bytes {
            logical.push(format!("W {}", format_bytes(w)));
        }
        if !logical.is_empty() {
            body.push(kv_row("Logical", logical.join("  ")));
        }

        let mut ops = Vec::new();
        if let Some(r) = d.io_read_syscalls {
            ops.push(format!("R {}", format_count(r)));
        }
        if let Some(w) = d.io_write_syscalls {
            ops.push(format!("W {}", format_count(w)));
        }
        if !ops.is_empty() {
            body.push(kv_row("I/O Ops", ops.join("  ")));
        }

        if let Some(fds) = d.open_fds {
            let label = if cfg!(windows) { "Handles" } else { "Open FDs" };
            let limit_text = match (d.fd_soft_limit, d.fd_hard_limit) {
                (Some(s), Some(h)) => format!(" (soft {s} / hard {h})"),
                (Some(s), None) => format!(" (soft {s})"),
                (None, Some(h)) => format!(" (hard {h})"),
                (None, None) => String::new(),
            };
            if let Some(soft) = d.fd_soft_limit
                && soft > 0
            {
                let pct = (f64::from(fds) / soft as f64 * 100.0).clamp(0.0, 100.0) as f32;
                body.push(InspRow::BarKv {
                    label,
                    key: format!("insp.{}.fds", p.pid),
                    pct,
                    text: format!("{fds}/{soft}"),
                    ramp: if pct >= 85.0 {
                        theme.crit_ramp
                    } else if pct >= 65.0 {
                        theme.warn_ramp
                    } else {
                        theme.accent_ramp
                    },
                });
            } else {
                body.push(kv_row(label, format!("{fds}{limit_text}")));
            }
        }
    }

    if body.is_empty() {
        return Vec::new();
    }
    let mut rows = vec![InspRow::Heading("Disk I/O & Open Files")];
    rows.extend(body);
    rows
}

fn build_gpu_card(p: &ProcessSnapshot, gpus: &[GpuLiveSnapshot], theme: &Theme) -> Vec<InspRow> {
    let mut body = Vec::new();
    for (idx, gpu) in gpus.iter().enumerate() {
        if gpu.suspended {
            continue;
        }
        for gp in gpu.processes.iter().filter(|entry| entry.pid == p.pid) {
            let kind_lbl = format_gpu_proc_kind(gp.kind);
            let adapter_val = if kind_lbl == "--" {
                format!("GPU {idx}: {}", gpu.name)
            } else {
                format!("GPU {idx}: {}  [{kind_lbl}]", gpu.name)
            };
            body.push(kv_row("Adapter", adapter_val));
            if let Some(util) = gp.util_pct.filter(|v| v.is_finite() && *v >= 0.0) {
                body.push(InspRow::BarKv {
                    label: "GPU",
                    key: format!("insp.{}.gpu.{idx}", p.pid),
                    pct: util,
                    text: format!("{util:.1}%"),
                    ramp: theme.gpu_ramp,
                });
            }
            if let Some(mem) = gp.mem_bytes {
                if let Some(total) = gpu.vram_total_bytes.filter(|&t| t > 0) {
                    let pct = (mem as f64 / total as f64 * 100.0).clamp(0.0, 100.0) as f32;
                    body.push(InspRow::BarKv {
                        label: "VRAM",
                        key: format!("insp.{}.vram.{idx}", p.pid),
                        pct,
                        text: format!("{} ({:.1}%)", format_bytes(mem), pct),
                        ramp: theme.vram_ramp,
                    });
                } else {
                    body.push(kv_row("VRAM", format_bytes(mem)));
                }
            }
            for eng in gp.engines.iter().take(4) {
                let lbl: &'static str = match eng.name.as_str() {
                    "GFX" => "GFX",
                    "Compute" => "Compute",
                    "Copy" => "Copy",
                    "Video" => "Video",
                    "Decode" => "Decode",
                    "Encode" => "Encode",
                    "Enhance" => "Enhance",
                    "JPEG" => "JPEG",
                    "Tiler" => "Tiler",
                    _ => "Engine",
                };
                let text = if lbl == "Engine" {
                    format!("{} {:.1}%", eng.name, eng.util_pct)
                } else {
                    format!("{:.1}%", eng.util_pct)
                };
                body.push(InspRow::BarKv {
                    label: lbl,
                    key: format!("insp.{}.gpu.{idx}.eng.{}", p.pid, eng.name),
                    pct: eng.util_pct,
                    text,
                    ramp: engine_ramp(eng.kind, theme),
                });
            }
        }
    }
    if body.is_empty() {
        return Vec::new();
    }
    let mut rows = vec![InspRow::Heading("GPU")];
    rows.extend(body);
    rows
}

fn format_socket_endpoint(addr: std::net::IpAddr, port: u16) -> String {
    match addr {
        std::net::IpAddr::V4(v4) => format!("{v4}:{port}"),
        std::net::IpAddr::V6(v6) => format!("[{v6}]:{port}"),
    }
}

fn socket_proto_label(proto: SocketProtocol) -> (&'static str, bool) {
    match proto {
        SocketProtocol::Tcp => ("TCP ", true),
        SocketProtocol::Tcp6 => ("TCP6", true),
        SocketProtocol::Udp => ("UDP ", false),
        SocketProtocol::Udp6 => ("UDP6", false),
        _ => ("SOCK", true),
    }
}

fn socket_state_label(state: SocketState) -> &'static str {
    match state {
        SocketState::Listen => "LISTEN",
        SocketState::Established => "ESTABLISHED",
        SocketState::SynSent => "SYN_SENT",
        SocketState::SynRecv => "SYN_RECV",
        SocketState::FinWait1 => "FIN_WAIT1",
        SocketState::FinWait2 => "FIN_WAIT2",
        SocketState::TimeWait => "TIME_WAIT",
        SocketState::Close => "CLOSE",
        SocketState::CloseWait => "CLOSE_WAIT",
        SocketState::LastAck => "LAST_ACK",
        SocketState::Closing => "CLOSING",
        SocketState::Bound => "BOUND",
        _ => "OTHER",
    }
}

fn socket_state_color(state: SocketState, theme: &Theme) -> Color {
    match state {
        SocketState::Listen => theme.accent,
        SocketState::Established => theme.good,
        SocketState::Bound => theme.fg_muted,
        SocketState::SynSent
        | SocketState::SynRecv
        | SocketState::FinWait1
        | SocketState::FinWait2
        | SocketState::CloseWait
        | SocketState::LastAck
        | SocketState::Closing => theme.warn,
        _ => theme.fg_dim,
    }
}

fn format_unix_socket_endpoint(sock: &ProcessUnixSocket) -> String {
    match (sock.path.as_deref(), sock.peer_path.as_deref()) {
        (Some(local), Some(peer)) => {
            format!("{} → {}", sanitize_env_text(local), sanitize_env_text(peer))
        }
        (Some(local), None) => sanitize_env_text(local),
        (None, Some(peer)) => format!("→ {}", sanitize_env_text(peer)),
        (None, None) => String::new(),
    }
}

fn build_inspector_net_header(
    detail: Option<&ProcessDetail>,
    detail_resolved: bool,
    hist: Option<&InspectedHistory>,
    theme: &Theme,
) -> Vec<(String, Color)> {
    let Some(d) = detail else {
        return if detail_resolved {
            vec![("  net unavailable".to_string(), theme.fg_dim)]
        } else {
            Vec::new()
        };
    };
    let mut tcp_count = 0usize;
    let mut udp_count = 0usize;
    for s in &d.sockets {
        if matches!(s.protocol, SocketProtocol::Udp | SocketProtocol::Udp6) {
            udp_count += 1;
        } else {
            tcp_count += 1;
        }
    }
    let unix_named = d
        .unix_socket_entries
        .iter()
        .fold(0u32, |acc, e| acc.saturating_add(e.count));
    let unix_total = d
        .unix_sockets
        .filter(|&n| n > 0)
        .map(|t| t.max(unix_named))
        .or_else(|| (unix_named > 0).then_some(unix_named))
        .unwrap_or(0);

    let mut parts = Vec::new();
    if tcp_count > 0 {
        parts.push(format!("{tcp_count} TCP"));
    }
    if udp_count > 0 {
        parts.push(format!("{udp_count} UDP"));
    }
    if unix_total > 0 {
        parts.push(format!("{unix_total} Unix"));
    }
    if parts.is_empty() {
        return match d.sockets_readable {
            Some(false) => vec![("  net restricted".to_string(), theme.fg_dim)],
            Some(true) => vec![("  net 0 sock".to_string(), theme.fg_dim)],
            None => Vec::new(),
        };
    }
    if let Some(h) = hist
        && (h.net_tx_bytes_per_sec.is_some() || h.net_rx_bytes_per_sec.is_some())
    {
        let tx = h.net_tx_bytes_per_sec.unwrap_or(0.0).max(0.0);
        let rx = h.net_rx_bytes_per_sec.unwrap_or(0.0).max(0.0);
        if tx + rx > 0.0 {
            return vec![
                ("  net ".to_string(), theme.fg_dim),
                (format!("↑{}", format_bit_rate_compact(tx)), theme.net_tx),
                (" ".to_string(), theme.fg_dim),
                (format!("↓{}", format_bit_rate_compact(rx)), theme.net_rx),
            ];
        }
    }
    vec![(format!("  net {}", parts.join(" · ")), theme.fg_muted)]
}

fn build_network_card(
    detail: Option<&ProcessDetail>,
    detail_resolved: bool,
    hist: Option<&InspectedHistory>,
    query: &str,
    full_w: usize,
    theme: &Theme,
) -> Vec<InspRow> {
    const MAX_IP_SOCKET_ROWS: usize = 32;
    const MAX_UNIX_SOCKET_ROWS: usize = 24;

    let dim = Style::default().fg(theme.fg_dim);
    let Some(d) = detail else {
        return if detail_resolved {
            vec![
                InspRow::HeadingWithMeta("Network & Sockets", "(unavailable)".to_string()),
                InspRow::Text {
                    text: "  Socket telemetry unavailable (insufficient permissions or process exited)."
                        .to_string(),
                    style: dim,
                },
            ]
        } else {
            Vec::new()
        };
    };

    let sockets = d.sockets.as_slice();
    let unix_entries = d.unix_socket_entries.as_slice();
    let unix_named = unix_entries
        .iter()
        .fold(0u32, |acc, e| acc.saturating_add(e.count));
    let unix_total = d
        .unix_sockets
        .filter(|&n| n > 0)
        .map(|t| t.max(unix_named))
        .or_else(|| (unix_named > 0).then_some(unix_named));
    if sockets.is_empty() && unix_entries.is_empty() && unix_total.is_none() {
        return match d.sockets_readable {
            Some(false) => vec![
                InspRow::HeadingWithMeta("Network & Sockets", "(restricted)".to_string()),
                InspRow::Text {
                    text: "  Open sockets unreadable (insufficient permissions for this process)."
                        .to_string(),
                    style: dim,
                },
            ],
            Some(true) => vec![
                InspRow::HeadingWithMeta("Network & Sockets", "(0 open)".to_string()),
                InspRow::Text {
                    text: "  No open IP or Unix sockets.".to_string(),
                    style: dim,
                },
            ],
            None => Vec::new(),
        };
    }

    if sockets.is_empty()
        && unix_entries.is_empty()
        && let Some(u) = unix_total
    {
        return vec![
            InspRow::Heading("Network & Sockets"),
            kv_row(
                "Unix",
                format!("{u} open socket{}", if u == 1 { "" } else { "s" }),
            ),
        ];
    }

    let filtered_ip: Vec<_> = if query.is_empty() {
        sockets.iter().collect()
    } else {
        sockets
            .iter()
            .filter(|sock| {
                let (proto_lbl, _) = socket_proto_label(sock.protocol);
                let state_lbl = socket_state_label(sock.state);
                let local = format_socket_endpoint(sock.local_addr, sock.local_port);
                let endpoint = match (sock.remote_addr, sock.remote_port) {
                    (Some(raddr), Some(rport)) if !(raddr.is_unspecified() && rport == 0) => {
                        format!("{local} → {}", format_socket_endpoint(raddr, rport))
                    }
                    _ => local,
                };
                proto_lbl.trim().to_ascii_lowercase().contains(query)
                    || state_lbl.to_ascii_lowercase().contains(query)
                    || endpoint.to_ascii_lowercase().contains(query)
            })
            .collect()
    };
    let filtered_unix: Vec<_> = if query.is_empty() {
        unix_entries
            .iter()
            .map(|sock| (sock, format_unix_socket_endpoint(sock)))
            .collect()
    } else {
        unix_entries
            .iter()
            .filter_map(|sock| {
                let state_lbl = socket_state_label(sock.state);
                let endpoint = format_unix_socket_endpoint(sock);
                let matched = "unix".contains(query)
                    || state_lbl.to_ascii_lowercase().contains(query)
                    || endpoint.to_ascii_lowercase().contains(query);
                matched.then_some((sock, endpoint))
            })
            .collect()
    };

    let total_rows = sockets.len() + unix_entries.len();
    let shown_rows = filtered_ip.len() + filtered_unix.len();
    let mut rows = if query.is_empty() {
        vec![InspRow::Heading("Network & Sockets")]
    } else {
        vec![InspRow::HeadingWithMeta(
            "Network & Sockets",
            format!("({shown_rows}/{total_rows} shown)"),
        )]
    };

    let mut tcp_listen = 0usize;
    let mut tcp_estab = 0usize;
    let mut tcp_other = 0usize;
    let mut udp_count = 0usize;
    let mut has_tcp_totals = false;
    let mut tx_total = 0u64;
    let mut rx_total = 0u64;
    let mut min_rtt: Option<u32> = None;
    let mut max_rtt: Option<u32> = None;
    let mut total_retrans = 0u64;
    let mut total_rx_q = 0u64;
    let mut total_tx_q = 0u64;

    for s in sockets {
        if matches!(s.protocol, SocketProtocol::Udp | SocketProtocol::Udp6) {
            udp_count += 1;
        } else {
            match s.state {
                SocketState::Listen => tcp_listen += 1,
                SocketState::Established => tcp_estab += 1,
                _ => tcp_other += 1,
            }
            if s.bytes_sent.is_some() || s.bytes_received.is_some() {
                has_tcp_totals = true;
                tx_total = tx_total.saturating_add(s.bytes_sent.unwrap_or(0));
                rx_total = rx_total.saturating_add(s.bytes_received.unwrap_or(0));
            }
            if let Some(rtt) = s.rtt_us {
                min_rtt = Some(min_rtt.map_or(rtt, |m| m.min(rtt)));
                max_rtt = Some(max_rtt.map_or(rtt, |m| m.max(rtt)));
            }
            if let Some(r) = s.retransmits {
                total_retrans = total_retrans.saturating_add(u64::from(r));
            }
        }
        if let Some(rq) = s.recv_queue_bytes {
            total_rx_q = total_rx_q.saturating_add(u64::from(rq));
        }
        if let Some(tq) = s.send_queue_bytes {
            total_tx_q = total_tx_q.saturating_add(u64::from(tq));
        }
    }

    let mut summary_parts = Vec::new();
    if tcp_listen > 0 {
        summary_parts.push(format!("{tcp_listen} listening"));
    }
    if tcp_estab > 0 {
        summary_parts.push(format!("{tcp_estab} established"));
    }
    if tcp_other > 0 {
        summary_parts.push(format!("{tcp_other} other TCP"));
    }
    if udp_count > 0 {
        summary_parts.push(format!("{udp_count} UDP"));
    }
    if let Some(u) = unix_total {
        if unix_named > 0 && unix_named < u {
            summary_parts.push(format!("{u} Unix ({unix_named} named)"));
        } else {
            summary_parts.push(format!("{u} Unix"));
        }
    }
    if !summary_parts.is_empty() {
        rows.push(kv_row("Summary", summary_parts.join(" · ")));
    }

    let tx_style = Style::default().fg(theme.net_tx);
    let rx_style = Style::default().fg(theme.net_rx);
    let fg = Style::default().fg(theme.fg);
    let muted = Style::default().fg(theme.fg_muted);
    let warn = Style::default().fg(theme.warn);

    if let Some(h) = hist
        && (h.net_tx_bytes_per_sec.is_some() || h.net_rx_bytes_per_sec.is_some())
    {
        let tx_bps = h.net_tx_bytes_per_sec.unwrap_or(0.0).max(0.0);
        let rx_bps = h.net_rx_bytes_per_sec.unwrap_or(0.0).max(0.0);
        rows.push(InspRow::Spans(vec![
            (format!("  {:<w$} ", "TCP Rate", w = INSP_LABEL_W), dim),
            (format!("TX {}", format_bit_rate(tx_bps)), tx_style),
            ("  ".to_string(), dim),
            (format!("RX {}", format_bit_rate(rx_bps)), rx_style),
        ]));
    }
    if let Some(h) = hist
        && h.net_bytes_per_sec.len() >= 2
    {
        let samples = h.net_bytes_per_sec.to_vec();
        let peak = h.net_bytes_per_sec.max();
        rows.push(build_trend_row(
            "Trend",
            &samples,
            0.0,
            peak.max(125.0),
            theme.net_rx,
            format!("pk {}", format_bit_rate_compact(peak)),
            theme,
        ));
    }
    if has_tcp_totals {
        rows.push(InspRow::Spans(vec![
            (format!("  {:<w$} ", "TCP Totals", w = INSP_LABEL_W), dim),
            (format!("TX {}", format_bytes(tx_total)), tx_style),
            ("  ".to_string(), dim),
            (format!("RX {}", format_bytes(rx_total)), rx_style),
        ]));
    }
    if let (Some(min_r), Some(max_r)) = (min_rtt, max_rtt) {
        let rtt_text = if min_r == max_r {
            format!("RTT {}", format_rtt_us(min_r))
        } else {
            format!("RTT {}–{}", format_rtt_us(min_r), format_rtt_us(max_r))
        };
        let rtt_color = if max_r >= 300_000 {
            theme.crit
        } else if max_r >= 100_000 {
            theme.warn
        } else {
            theme.fg
        };
        let mut spans = vec![
            (format!("  {:<w$} ", "TCP Health", w = INSP_LABEL_W), dim),
            (rtt_text, Style::default().fg(rtt_color)),
        ];
        if total_retrans > 0 {
            spans.push((" · ".to_string(), dim));
            spans.push((format!("{total_retrans} retrans"), warn));
        }
        if total_rx_q > 0 || total_tx_q > 0 {
            let q_style = if total_rx_q >= 65_536 || total_tx_q >= 65_536 {
                warn
            } else {
                muted
            };
            spans.push((" · ".to_string(), dim));
            spans.push((
                format!(
                    "Q RX {} TX {}",
                    format_bytes_compact(total_rx_q),
                    format_bytes_compact(total_tx_q)
                ),
                q_style,
            ));
        }
        rows.push(InspRow::Spans(spans));
    } else if total_retrans > 0 {
        let mut spans = vec![
            (format!("  {:<w$} ", "TCP Health", w = INSP_LABEL_W), dim),
            (format!("{total_retrans} retrans"), warn),
        ];
        if total_rx_q > 0 || total_tx_q > 0 {
            let q_style = if total_rx_q >= 65_536 || total_tx_q >= 65_536 {
                warn
            } else {
                muted
            };
            spans.push((" · ".to_string(), dim));
            spans.push((
                format!(
                    "Q RX {} TX {}",
                    format_bytes_compact(total_rx_q),
                    format_bytes_compact(total_tx_q)
                ),
                q_style,
            ));
        }
        rows.push(InspRow::Spans(spans));
    } else if total_rx_q > 0 || total_tx_q > 0 {
        rows.push(InspRow::Spans(vec![
            (format!("  {:<w$} ", "Queues", w = INSP_LABEL_W), dim),
            (
                format!(
                    "RX {}  TX {}",
                    format_bytes(total_rx_q),
                    format_bytes(total_tx_q)
                ),
                muted,
            ),
        ]));
    }

    if filtered_ip.is_empty() && filtered_unix.is_empty() {
        rows.push(InspRow::Text {
            text: format!("  No sockets matching \"{query}\"."),
            style: dim,
        });
        return rows;
    }

    let endpoint_w = full_w.saturating_sub(21);
    let tcp_style = Style::default()
        .fg(theme.net_rx)
        .add_modifier(Modifier::BOLD);
    let udp_style = Style::default()
        .fg(theme.net_tx)
        .add_modifier(Modifier::BOLD);
    let unix_style = Style::default()
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);

    for sock in filtered_ip.iter().take(MAX_IP_SOCKET_ROWS) {
        let (proto_lbl, is_tcp) = socket_proto_label(sock.protocol);
        let proto_style = if is_tcp { tcp_style } else { udp_style };
        let state_lbl = socket_state_label(sock.state);
        let state_color = socket_state_color(sock.state, theme);
        let local = format_socket_endpoint(sock.local_addr, sock.local_port);
        let endpoint = match (sock.remote_addr, sock.remote_port) {
            (Some(raddr), Some(rport)) if !(raddr.is_unspecified() && rport == 0) => {
                format!("{local} → {}", format_socket_endpoint(raddr, rport))
            }
            _ => local,
        };

        let mut suffix_spans: Vec<(String, Style)> = Vec::new();
        if sock.state != SocketState::Listen {
            let has_io = sock.bytes_sent.is_some() || sock.bytes_received.is_some();
            if has_io {
                suffix_spans.push(("  ".to_string(), dim));
                suffix_spans.push((
                    format!("↑{}", format_bytes_compact(sock.bytes_sent.unwrap_or(0))),
                    tx_style,
                ));
                suffix_spans.push((" ".to_string(), dim));
                suffix_spans.push((
                    format!(
                        "↓{}",
                        format_bytes_compact(sock.bytes_received.unwrap_or(0))
                    ),
                    rx_style,
                ));
                if let Some(rtt) = sock.rtt_us {
                    let rtt_style = if rtt >= 300_000 {
                        Style::default().fg(theme.crit)
                    } else if rtt >= 100_000 {
                        warn
                    } else {
                        muted
                    };
                    suffix_spans.push((format!(" {}", format_rtt_us(rtt)), rtt_style));
                }
                if let Some(retrans) = sock.retransmits.filter(|&r| r > 0) {
                    suffix_spans.push((format!(" r{retrans}"), warn));
                }
            } else {
                let rq = sock.recv_queue_bytes.unwrap_or(0);
                let tq = sock.send_queue_bytes.unwrap_or(0);
                if rq > 0 || tq > 0 {
                    suffix_spans.push((
                        format!(
                            "  Q {}/{}",
                            format_bytes_compact(u64::from(rq)),
                            format_bytes_compact(u64::from(tq))
                        ),
                        muted,
                    ));
                }
            }
        }
        let suffix_w: usize = suffix_spans.iter().map(|(s, _)| display_width(s)).sum();
        let show_suffix = suffix_w > 0 && endpoint_w >= suffix_w + 24;
        let ep_avail = if show_suffix {
            endpoint_w - suffix_w
        } else {
            endpoint_w
        };

        let mut spans = vec![
            ("  ".to_string(), dim),
            (proto_lbl.to_string(), proto_style),
            ("  ".to_string(), dim),
            (format!("{state_lbl:<11}"), Style::default().fg(state_color)),
            ("  ".to_string(), dim),
            (truncate_display_width(&endpoint, ep_avail), fg),
        ];
        if show_suffix {
            spans.extend(suffix_spans);
        }
        rows.push(InspRow::Spans(spans));
    }
    if filtered_ip.len() > MAX_IP_SOCKET_ROWS {
        let more_label = if filtered_unix.is_empty() {
            "sockets"
        } else {
            "IP sockets"
        };
        rows.push(InspRow::Text {
            text: format!(
                "  ... +{} more {more_label}",
                filtered_ip.len() - MAX_IP_SOCKET_ROWS
            ),
            style: dim,
        });
    }

    for (sock, endpoint) in filtered_unix.iter().take(MAX_UNIX_SOCKET_ROWS) {
        let state_lbl = socket_state_label(sock.state);
        let state_color = socket_state_color(sock.state, theme);
        let mut spans = vec![
            ("  ".to_string(), dim),
            ("UNIX".to_string(), unix_style),
            ("  ".to_string(), dim),
            (format!("{state_lbl:<11}"), Style::default().fg(state_color)),
            ("  ".to_string(), dim),
        ];
        if sock.count > 1 {
            let suffix = format!(" (×{})", sock.count);
            let suffix_w = display_width(&suffix);
            let avail = endpoint_w.saturating_sub(suffix_w);
            spans.push((truncate_display_width(endpoint, avail), fg));
            spans.push((suffix, dim));
        } else {
            spans.push((truncate_display_width(endpoint, endpoint_w), fg));
        }
        rows.push(InspRow::Spans(spans));
    }
    if filtered_unix.len() > MAX_UNIX_SOCKET_ROWS {
        rows.push(InspRow::Text {
            text: format!(
                "  ... +{} more Unix sockets",
                filtered_unix.len() - MAX_UNIX_SOCKET_ROWS
            ),
            style: dim,
        });
    }
    rows
}

fn sanitize_env_text(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub(crate) fn is_sensitive_env_var(key: &str, value: &str) -> bool {
    if value.is_empty() {
        return false;
    }

    // Value-based checks run regardless of key name.
    if let Some(scheme_pos) = value.find("://") {
        let scheme = value[..scheme_pos].to_ascii_lowercase();
        let after_scheme = &value[scheme_pos + 3..];
        let auth_end = after_scheme
            .find(['/', '?', '#'])
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..auth_end];
        if let Some(at_pos) = authority.rfind('@') {
            let userinfo = &authority[..at_pos];
            let net_scheme = matches!(
                scheme.as_str(),
                "http"
                    | "https"
                    | "postgres"
                    | "postgresql"
                    | "mysql"
                    | "redis"
                    | "rediss"
                    | "amqp"
                    | "amqps"
                    | "mongodb"
                    | "mongodb+srv"
                    | "ftp"
                    | "ftps"
                    | "ldap"
                    | "ldaps"
            );
            if userinfo.contains(':') || net_scheme {
                return true;
            }
        }
    }

    const SECRET_PREFIXES: &[&str] = &[
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "sk-",
        "sk_live_",
        "sk_test_",
        "pk_live_",
        "rk_live_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xoxr-",
        "xoxs-",
        "glpat-",
        "npm_",
        "pypi-",
        "AIza",
        "-----BEGIN ",
    ];
    if SECRET_PREFIXES.iter().any(|pfx| value.starts_with(pfx)) {
        return true;
    }
    if (value.starts_with("AKIA") || value.starts_with("ASIA"))
        && value.len() >= 16
        && value
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return true;
    }
    if value.starts_with("eyJ")
        && !value.chars().any(char::is_whitespace)
        && value.bytes().filter(|&b| b == b'.').count() >= 2
    {
        return true;
    }
    let val_lower = value.to_ascii_lowercase();
    if val_lower.starts_with("bearer ") || val_lower.starts_with("basic ") {
        return true;
    }

    // Key-name checks (skip benign system variables).
    let upper = key.to_ascii_uppercase();
    const BENIGN_EXACT: &[&str] = &[
        "SSH_AUTH_SOCK",
        "DBUS_SESSION_BUS_ADDRESS",
        "DESKTOP_SESSION",
        "SESSION_MANAGER",
        "GNOME_KEYRING_CONTROL",
        "GNOME_KEYRING_PID",
        "XDG_SESSION_ID",
    ];
    if BENIGN_EXACT.contains(&upper.as_str()) {
        return false;
    }

    let normalized: String = upper
        .chars()
        .map(|c| if matches!(c, '-' | '.') { '_' } else { c })
        .collect();

    const SENSITIVE_TOKENS: &[&str] = &[
        "AUTH",
        "SECRET",
        "SECRETS",
        "TOKEN",
        "TOKENS",
        "PASSWORD",
        "PASSWD",
        "PASS",
        "PASSPHRASE",
        "APIKEY",
        "CREDENTIAL",
        "CREDENTIALS",
        "CRED",
        "CREDS",
        "PRIVATE",
        "PRIVKEY",
        "BEARER",
        "JWT",
        "COOKIE",
        "COOKIES",
        "OAUTH",
        "SIGNING",
        "ENCRYPTION",
        "PAT",
        "WEBHOOK",
        "DSN",
    ];
    if normalized
        .split('_')
        .any(|tok| SENSITIVE_TOKENS.contains(&tok))
    {
        return true;
    }

    const SENSITIVE_SUBSTRINGS: &[&str] = &[
        "SECRET",
        "TOKEN",
        "PASSWD",
        "PASSWORD",
        "PASSPHRASE",
        "API_KEY",
        "APIKEY",
        "PRIVATE_KEY",
        "PRIV_KEY",
        "ACCESS_KEY",
        "AUTH_KEY",
        "CLIENT_KEY",
        "SIGNING_KEY",
        "MASTER_KEY",
        "SSH_KEY",
        "GPG_KEY",
        "PGP_KEY",
        "TLS_KEY",
        "SSL_KEY",
        "ENCRYPTION_KEY",
        "SESSION_ID",
        "SESSION_KEY",
        "COOKIE",
        "CREDENTIAL",
        "BEARER",
        "BASIC_AUTH",
        "AUTH_HEADER",
        "AUTHORIZATION",
        "DATABASE_URL",
        "DB_URL",
        "REDIS_URL",
        "MONGO_URL",
        "CONNECTION_STRING",
        "CONN_STR",
        "CONNSTR",
        "PGPASSWORD",
        "MYSQL_PWD",
    ];
    if SENSITIVE_SUBSTRINGS
        .iter()
        .any(|needle| normalized.contains(needle))
    {
        return true;
    }

    normalized.ends_with("_KEY") || normalized.ends_with("_KEYS")
}

/// Display width of a single extended grapheme cluster matching `ratatui`'s cell rendering:
/// uses `Span::width()` plus `+1` for each halfwidth katakana voiced/semi-voiced sound mark
/// (`U+FF9E`/`U+FF9F`), which `unicode-width` reports as zero-width while `ratatui` and
/// terminals advance one cell each.
fn grapheme_display_width(g: &str) -> usize {
    let extra = g
        .chars()
        .filter(|&c| matches!(c, '\u{FF9E}' | '\u{FF9F}'))
        .count();
    Span::raw(g).width().saturating_add(extra)
}

fn display_width(s: &str) -> usize {
    Span::raw(s)
        .styled_graphemes(Style::default())
        .map(|g| grapheme_display_width(g.symbol))
        .sum()
}

fn truncate_display_width(s: &str, max_cols: usize) -> String {
    if display_width(s) <= max_cols {
        return s.to_string();
    }
    if max_cols == 0 {
        return String::new();
    }
    if max_cols == 1 {
        return "…".to_string();
    }
    let limit = max_cols - 1;
    let mut out = String::new();
    let mut used = 0usize;
    for g in Span::raw(s).styled_graphemes(Style::default()) {
        let w = grapheme_display_width(g.symbol);
        if used + w > limit {
            break;
        }
        out.push_str(g.symbol);
        used += w;
    }
    out.push('…');
    out
}

fn take_display_chunk(
    graphemes: &[&str],
    pos: &mut usize,
    max_cols: usize,
    reserve_ellipsis: bool,
) -> String {
    let total_w: usize = graphemes[*pos..]
        .iter()
        .map(|g| grapheme_display_width(g))
        .sum();
    if total_w <= max_cols {
        let chunk = graphemes[*pos..].concat();
        *pos = graphemes.len();
        return chunk;
    }
    let limit = if reserve_ellipsis {
        max_cols.saturating_sub(1)
    } else {
        max_cols
    };
    let mut chunk = String::new();
    let mut used = 0usize;
    while *pos < graphemes.len() {
        let g = graphemes[*pos];
        let w = grapheme_display_width(g);
        if used > 0 && used + w > limit {
            break;
        }
        chunk.push_str(g);
        used += w;
        *pos += 1;
        if used >= limit {
            break;
        }
    }
    if reserve_ellipsis && *pos < graphemes.len() {
        chunk.push('…');
    }
    chunk
}

#[allow(clippy::too_many_arguments)]
fn build_env_card(
    p: &ProcessSnapshot,
    detail: Option<&ProcessDetail>,
    env: &InspectedEnv,
    env_target: Option<(u32, u64)>,
    query: &str,
    ui: &ProcessUiState,
    full_w: usize,
    theme: &Theme,
) -> Vec<InspRow> {
    if !ui.show_env {
        if let Some(n) = detail.and_then(|d| d.env_count).filter(|&n| n > 0) {
            return vec![InspRow::HeadingWithMeta(
                "Environment",
                format!("({n} vars · press e to view)"),
            )];
        }
        return Vec::new();
    }

    let dim = Style::default().fg(theme.fg_dim);
    let fg = Style::default().fg(theme.fg);
    let key_style = Style::default().fg(theme.accent);
    let warn = Style::default().fg(theme.warn);

    if env_target != Some((p.pid, p.start_id)) {
        return vec![InspRow::HeadingWithMeta(
            "Environment",
            "(loading…)".to_string(),
        )];
    }

    match env {
        InspectedEnv::Closed => vec![InspRow::HeadingWithMeta(
            "Environment",
            "(loading…)".to_string(),
        )],
        InspectedEnv::Unavailable => vec![
            InspRow::HeadingWithMeta("Environment", "(unavailable · e hide)".to_string()),
            InspRow::Text {
                text: "  Environment unreadable (insufficient permissions or process exited)."
                    .to_string(),
                style: dim,
            },
        ],
        InspectedEnv::Loaded(vars) if vars.is_empty() => vec![
            InspRow::HeadingWithMeta("Environment", "(0 vars · e hide)".to_string()),
            InspRow::Text {
                text: "  Process exposes no environment variables.".to_string(),
                style: dim,
            },
        ],
        InspectedEnv::Loaded(vars) => {
            let masked_count = vars
                .iter()
                .filter(|v: &&ProcessEnvVar| is_sensitive_env_var(&v.key, &v.value))
                .count();
            // Never inspect masked secret values during filtering to avoid leaking them via match presence.
            let filtered: Vec<&ProcessEnvVar> = if query.is_empty() {
                vars.iter().collect()
            } else {
                vars.iter()
                    .filter(|v| {
                        v.key.to_ascii_lowercase().contains(query)
                            || ((!is_sensitive_env_var(&v.key, &v.value) || ui.reveal_env_secrets)
                                && v.value.to_ascii_lowercase().contains(query))
                    })
                    .collect()
            };
            let count_prefix = if query.is_empty() {
                format!("{} vars", vars.len())
            } else {
                format!("{}/{} vars", filtered.len(), vars.len())
            };
            let meta = if masked_count == 0 {
                format!("({count_prefix} · e hide)")
            } else if !ui.reveal_env_secrets {
                format!("({count_prefix} · {masked_count} masked · v reveal · e hide)")
            } else {
                format!("({count_prefix} · {masked_count} revealed · v mask · e hide)")
            };
            let mut rows = vec![InspRow::HeadingWithMeta("Environment", meta)];
            if filtered.is_empty() {
                rows.push(InspRow::Text {
                    text: format!("  No environment variables matching \"{query}\"."),
                    style: dim,
                });
                return rows;
            }
            let max_line = full_w.max(20);
            let cont_indent = "    ";
            let cont_w = max_line.saturating_sub(cont_indent.len()).max(8);
            for var in filtered {
                let clean_key = sanitize_env_text(&var.key);
                let prefix = format!("  {clean_key}=");
                let prefix_w = display_width(&prefix);
                if var.value.is_empty() {
                    if prefix_w + 8 > max_line {
                        rows.push(InspRow::Spans(vec![(
                            truncate_display_width(&prefix, max_line),
                            key_style,
                        )]));
                        rows.push(InspRow::Spans(vec![
                            (cont_indent.to_string(), dim),
                            ("(empty)".to_string(), dim),
                        ]));
                    } else {
                        rows.push(InspRow::Spans(vec![
                            (prefix, key_style),
                            ("(empty)".to_string(), dim),
                        ]));
                    }
                    continue;
                }
                let sensitive = is_sensitive_env_var(&var.key, &var.value);
                if sensitive && !ui.reveal_env_secrets {
                    if prefix_w + 8 > max_line {
                        rows.push(InspRow::Spans(vec![(
                            truncate_display_width(&prefix, max_line),
                            key_style,
                        )]));
                        rows.push(InspRow::Spans(vec![
                            (cont_indent.to_string(), dim),
                            ("••••••••".to_string(), warn),
                        ]));
                    } else {
                        rows.push(InspRow::Spans(vec![
                            (prefix, key_style),
                            ("••••••••".to_string(), warn),
                        ]));
                    }
                    continue;
                }
                let val_style = if sensitive { warn } else { fg };
                let clean_val = sanitize_env_text(&var.value);
                let val_span = Span::raw(clean_val.as_str());
                let graphemes: Vec<&str> = val_span
                    .styled_graphemes(Style::default())
                    .map(|g| g.symbol)
                    .collect();
                let mut pos = 0usize;
                if prefix_w + 4 <= max_line {
                    let first_w = max_line - prefix_w;
                    for line_idx in 0..4usize {
                        if pos >= graphemes.len() {
                            break;
                        }
                        let cap = if line_idx == 0 { first_w } else { cont_w };
                        let chunk = take_display_chunk(&graphemes, &mut pos, cap, line_idx == 3);
                        let lead = if line_idx == 0 {
                            (prefix.clone(), key_style)
                        } else {
                            (cont_indent.to_string(), dim)
                        };
                        rows.push(InspRow::Spans(vec![lead, (chunk, val_style)]));
                    }
                } else {
                    rows.push(InspRow::Spans(vec![(
                        truncate_display_width(&prefix, max_line),
                        key_style,
                    )]));
                    for line_idx in 0..4usize {
                        if pos >= graphemes.len() {
                            break;
                        }
                        let chunk = take_display_chunk(&graphemes, &mut pos, cont_w, line_idx == 3);
                        rows.push(InspRow::Spans(vec![
                            (cont_indent.to_string(), dim),
                            (chunk, val_style),
                        ]));
                    }
                }
            }
            rows
        }
    }
}

fn build_lineage_card(
    p: &ProcessSnapshot,
    procs: &[ProcessSnapshot],
    full_w: usize,
    logical_cores: usize,
    irix_mode: bool,
    theme: &Theme,
) -> Vec<InspRow> {
    let mut rows = vec![InspRow::Heading("Process Lineage & Children")];
    let chain = build_process_lineage(p, procs);
    // Wrap lineage items cleanly on separator boundaries, tracking full line width.
    let content_w = full_w.max(16);
    let muted = Style::default().fg(theme.fg_muted);
    let dim = Style::default().fg(theme.fg_dim);
    let cur_style = Style::default()
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);
    let mut line_spans: Vec<(String, Style)> = vec![("  ".to_string(), dim)];
    let mut cur_len = 2usize;
    let last_idx = chain.len().saturating_sub(1);
    for (idx, (pid, name)) in chain.iter().enumerate() {
        let token = format!("{name} ({pid})");
        let sep = if idx > 0 { " › " } else { "" };
        let needed = sep.chars().count() + token.chars().count();
        if idx > 0 && cur_len + needed > content_w {
            rows.push(InspRow::Spans(std::mem::take(&mut line_spans)));
            line_spans.push(("    › ".to_string(), dim));
            cur_len = 6;
        } else if !sep.is_empty() {
            line_spans.push((sep.to_string(), dim));
            cur_len += sep.chars().count();
        }
        let style = if idx == last_idx { cur_style } else { muted };
        line_spans.push((token.clone(), style));
        cur_len += token.chars().count();
    }
    if line_spans.len() > 1 {
        rows.push(InspRow::Spans(line_spans));
    }

    let stats = compute_subtree_stats(p, procs);
    if stats.total_descendants > 0 {
        let subtree_cpu = scale_proc_cpu_pct(stats.total_cpu_pct, logical_cores, irix_mode);
        rows.push(kv_row(
            "Subtree",
            format!(
                "{} direct · {} desc · {:.1}% CPU · {} RSS · {} thr",
                stats.direct_children.len(),
                stats.total_descendants,
                subtree_cpu,
                format_bytes_compact(stats.total_rss_bytes),
                stats.total_threads,
            ),
        ));
    }
    for child in stats.direct_children.iter().take(8) {
        let st = process_state_char(child.state);
        let child_cpu = scale_proc_cpu_pct(child.cpu_pct, logical_cores, irix_mode);
        rows.push(InspRow::Text {
            text: format!(
                "  {:>7}  {:<16}  {:>6}  {:>6}  {}",
                child.pid,
                truncate_ellipsis(&child.name, 16),
                format_pct_col(child_cpu),
                format_bytes_compact(child.mem_rss_bytes),
                st
            ),
            style: muted,
        });
    }
    if stats.direct_children.len() > 8 {
        rows.push(InspRow::Text {
            text: format!(
                "  ... +{} more direct children",
                stats.direct_children.len() - 8
            ),
            style: dim,
        });
    }
    rows
}

fn build_paths_card(
    p: &ProcessSnapshot,
    detail: Option<&ProcessDetail>,
    full_w: usize,
    theme: &Theme,
) -> Vec<InspRow> {
    let mut rows = vec![InspRow::Heading("Paths & Command Line")];
    let val_w = full_w.saturating_sub(INSP_LABEL_W + 4).max(16);
    let dim = Style::default().fg(theme.fg_dim);
    let fg = Style::default().fg(theme.fg);
    let warn_bold = Style::default().fg(theme.warn).add_modifier(Modifier::BOLD);

    let push_wrapped_kv = |rows: &mut Vec<InspRow>,
                           label: &'static str,
                           text: &str,
                           suffix: Option<(&str, Style)>| {
        let wrapped = wrap_text(text, val_w);
        for (i, line) in wrapped.iter().enumerate() {
            let mut spans = if i == 0 {
                vec![(format!("  {label:<w$} ", w = INSP_LABEL_W), dim)]
            } else {
                vec![(" ".repeat(INSP_LABEL_W + 3), dim)]
            };
            spans.push((line.clone(), fg));
            if i + 1 == wrapped.len()
                && let Some((sfx, sfx_style)) = suffix
            {
                spans.push((sfx.to_string(), sfx_style));
            }
            rows.push(InspRow::Spans(spans));
        }
    };

    if let Some(d) = detail {
        if let Some(ref exe) = d.exe {
            let sfx = d.exe_deleted.then_some((" [deleted]", warn_bold));
            push_wrapped_kv(&mut rows, "Executable", exe, sfx);
        }
        if let Some(ref cwd) = d.cwd {
            push_wrapped_kv(&mut rows, "Working Dir", cwd, None);
        }
        if let Some(ref root) = d.root {
            push_wrapped_kv(&mut rows, "Root Dir", root, None);
        }
    }

    let cmd = detail
        .and_then(|d| d.cmdline.as_deref())
        .filter(|s| !s.is_empty())
        .or_else(|| (!p.cmdline.is_empty()).then_some(p.cmdline.as_str()))
        .unwrap_or(p.name.as_str());
    push_wrapped_kv(&mut rows, "Command", cmd, None);
    rows
}

/// Formats clipboard yank text for the inspected process (`y`: command line, `Y`: compact summary).
/// Never includes environment variables.
pub fn build_inspector_yank_text(
    p: &ProcessSnapshot,
    detail: Option<&ProcessDetail>,
    full_summary: bool,
) -> String {
    let cmd = detail
        .and_then(|d| d.cmdline.as_deref())
        .filter(|s| !s.is_empty())
        .or_else(|| (!p.cmdline.is_empty()).then_some(p.cmdline.as_str()))
        .unwrap_or(p.name.as_str());
    if !full_summary {
        return cmd.to_string();
    }
    let mut parts = vec![
        format!("PID={}", p.pid),
        format!("name={}", p.name),
        format!("user={}", p.user),
    ];
    if let Some(d) = detail {
        if let Some(ref unit) = d.systemd_unit {
            parts.push(format!("unit={unit}"));
        }
        if let Some(ref container) = d.container {
            parts.push(format!("container={container}"));
        }
        if let Some(ref cwd) = d.cwd {
            parts.push(format!("cwd={cwd}"));
        }
    }
    parts.push(format!("cmd={cmd}"));
    parts.join(" ")
}

fn render_signal_modal(
    buf: &mut Buffer,
    area: Rect,
    pid: u32,
    name: &str,
    sig_idx: usize,
    theme: &Theme,
) -> (Rect, Rect) {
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

    let list_area = Rect::new(
        inner.x,
        inner.y,
        inner.width,
        (SIGNALS.len() as u16).min(inner.height.saturating_sub(1)),
    );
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
    (modal, list_area)
}

/// Maps a clicked X column on the process header row to a [`SortColumn`].
pub fn header_click_sort(x: u16, area_x: u16, show_gpu_col: bool) -> Option<SortColumn> {
    let rel = x.checked_sub(area_x)?;
    if !show_gpu_col {
        return match rel {
            0..=8 => Some(SortColumn::Pid),
            9..=19 => Some(SortColumn::User),
            20..=22 => Some(SortColumn::State),
            23..=28 => Some(SortColumn::Cpu),
            29..=42 => Some(SortColumn::Memory),
            43..=52 => Some(SortColumn::DiskIo),
            53..=62 => Some(SortColumn::Uptime),
            63.. => Some(SortColumn::Name),
        };
    }
    match rel {
        0..=8 => Some(SortColumn::Pid),
        9..=19 => Some(SortColumn::User),
        20..=22 => Some(SortColumn::State),
        23..=28 => Some(SortColumn::Cpu),
        29..=35 => Some(SortColumn::Gpu),
        36..=49 => Some(SortColumn::Memory),
        50..=59 => Some(SortColumn::DiskIo),
        60..=69 => Some(SortColumn::Uptime),
        70.. => Some(SortColumn::Name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retch_sysinfo::{GpuEngineKind, GpuEngineSnapshot, GpuProcessKind, GpuProcessSnapshot};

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
        let rows = build_display_rows(&procs, &[], &ui);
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
        let mem_sorted = build_display_rows(&procs, &[], &ui);
        assert_eq!(mem_sorted[0].proc.pid, 30);

        ui.sort = SortColumn::DiskIo;
        assert_eq!(build_display_rows(&procs, &[], &ui)[0].proc.pid, 20);

        ui.sort = SortColumn::Name;
        ui.descending = false;
        assert_eq!(build_display_rows(&procs, &[], &ui)[0].proc.name, "alpha");

        ui.filter = "20".to_string();
        let filtered = build_display_rows(&procs, &[], &ui);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].proc.pid, 20);
    }

    #[test]
    fn sort_helpers_toggle_order_apply_defaults_and_reset_scroll() {
        let mut ui = ProcessUiState {
            selected: 12,
            scroll: 8,
            selected_pid: Some(42),
            inspector_scroll: 5,
            ..Default::default()
        };
        assert_eq!(ui.sort, SortColumn::Cpu);
        assert!(ui.descending);

        // Selecting active column reverses direction and resets position & inspector scroll.
        ui.select_sort(SortColumn::Cpu);
        assert_eq!(ui.sort, SortColumn::Cpu);
        assert!(!ui.descending);
        assert_eq!(
            (ui.selected, ui.scroll, ui.selected_pid, ui.inspector_scroll),
            (0, 0, None, 0)
        );

        // Selecting PID uses ascending default, repeating reverses to descending.
        ui.selected = 5;
        ui.scroll = 3;
        ui.selected_pid = Some(99);
        ui.inspector_scroll = 7;
        ui.select_sort(SortColumn::Pid);
        assert_eq!(ui.sort, SortColumn::Pid);
        assert!(!ui.descending);
        assert_eq!(
            (ui.selected, ui.scroll, ui.selected_pid, ui.inspector_scroll),
            (0, 0, None, 0)
        );
        ui.select_sort(SortColumn::Pid);
        assert!(ui.descending);

        // Cycling forward advances left-to-right across visual columns with natural defaults.
        ui.selected = 4;
        ui.scroll = 2;
        ui.selected_pid = Some(7);
        ui.inspector_scroll = 4;
        ui.cycle_sort();
        assert_eq!(ui.sort, SortColumn::User);
        assert!(!ui.descending);
        assert_eq!(
            (ui.selected, ui.scroll, ui.selected_pid, ui.inspector_scroll),
            (0, 0, None, 0)
        );
        ui.cycle_sort();
        assert_eq!(ui.sort, SortColumn::State);
        assert!(!ui.descending);

        // Cycling backward wraps cleanly across visual columns.
        ui.cycle_sort_prev();
        assert_eq!(ui.sort, SortColumn::User);
        ui.cycle_sort_prev();
        assert_eq!(ui.sort, SortColumn::Pid);
        ui.cycle_sort_prev();
        assert_eq!(ui.sort, SortColumn::Name);
        assert!(!ui.descending);
        ui.cycle_sort_prev();
        assert_eq!(ui.sort, SortColumn::Uptime);
        assert!(ui.descending);

        // Explicit order toggle reverses direction and resets position & inspector scroll.
        ui.selected = 9;
        ui.scroll = 6;
        ui.selected_pid = Some(11);
        ui.inspector_scroll = 3;
        ui.toggle_sort_order();
        assert!(!ui.descending);
        assert_eq!(
            (ui.selected, ui.scroll, ui.selected_pid, ui.inspector_scroll),
            (0, 0, None, 0)
        );

        // When the Process Inspector is open, sorting preserves selected_pid and inspector_scroll.
        ui.show_inspector = true;
        ui.selected = 4;
        ui.selected_pid = Some(4200);
        ui.inspector_scroll = 9;
        ui.select_sort(SortColumn::Memory);
        assert_eq!(ui.sort, SortColumn::Memory);
        assert_eq!((ui.selected_pid, ui.inspector_scroll), (Some(4200), 9));
        ui.cycle_sort();
        assert_eq!(ui.sort, SortColumn::DiskIo);
        assert_eq!((ui.selected_pid, ui.inspector_scroll), (Some(4200), 9));
        ui.cycle_sort_prev();
        assert_eq!(ui.sort, SortColumn::Memory);
        assert_eq!((ui.selected_pid, ui.inspector_scroll), (Some(4200), 9));
        ui.toggle_sort_order();
        assert!(!ui.descending);
        assert_eq!((ui.selected_pid, ui.inspector_scroll), (Some(4200), 9));
    }

    #[test]
    fn sort_by_user_state_and_uptime_orders_correctly() {
        let mut a = mk_proc(10, 1, "alpha", 1.0, 100, 0.0);
        a.user = "charlie".to_string();
        a.state = ProcessState::Zombie;
        a.uptime_secs = 50;

        let mut b = mk_proc(20, 1, "beta", 1.0, 100, 0.0);
        b.user = "Alice".to_string();
        b.state = ProcessState::Running;
        b.uptime_secs = 500;

        let mut c = mk_proc(30, 1, "gamma", 1.0, 100, 0.0);
        c.user = "bob".to_string();
        c.state = ProcessState::Sleeping;
        c.uptime_secs = 200;

        let procs = vec![a, b, c];

        let mut ui = ProcessUiState {
            sort: SortColumn::User,
            descending: false,
            ..Default::default()
        };
        assert_eq!(
            build_display_rows(&procs, &[], &ui)
                .iter()
                .map(|r| r.proc.pid)
                .collect::<Vec<_>>(),
            vec![20, 30, 10]
        );
        ui.descending = true;
        assert_eq!(
            build_display_rows(&procs, &[], &ui)
                .iter()
                .map(|r| r.proc.pid)
                .collect::<Vec<_>>(),
            vec![10, 30, 20]
        );

        ui.sort = SortColumn::State;
        ui.descending = false;
        assert_eq!(
            build_display_rows(&procs, &[], &ui)
                .iter()
                .map(|r| r.proc.pid)
                .collect::<Vec<_>>(),
            vec![20, 30, 10]
        );
        ui.descending = true;
        assert_eq!(
            build_display_rows(&procs, &[], &ui)
                .iter()
                .map(|r| r.proc.pid)
                .collect::<Vec<_>>(),
            vec![10, 30, 20]
        );

        ui.sort = SortColumn::Uptime;
        ui.descending = true;
        assert_eq!(
            build_display_rows(&procs, &[], &ui)
                .iter()
                .map(|r| r.proc.pid)
                .collect::<Vec<_>>(),
            vec![20, 30, 10]
        );
        ui.descending = false;
        assert_eq!(
            build_display_rows(&procs, &[], &ui)
                .iter()
                .map(|r| r.proc.pid)
                .collect::<Vec<_>>(),
            vec![10, 30, 20]
        );
    }

    #[test]
    fn header_click_sort_aligns_with_rendered_header_labels() {
        let theme = Theme::from_id(crate::ui::theme::ThemeId::CatppuccinMocha, false);
        let procs = vec![mk_proc(1, 0, "init", 1.0, 100, 0.0)];
        let area = Rect::new(0, 0, 100, 10);
        let mut buf = Buffer::empty(area);
        let mut ui = ProcessUiState::default();
        let mut anims = BarAnimations::new();
        render(
            &mut buf,
            area,
            &procs,
            &[],
            12,
            false,
            None,
            None,
            None,
            &InspectedEnv::Closed,
            None,
            &mut ui,
            &mut anims,
            Instant::now(),
            &theme,
        );
        let hdr: String = (0..100).map(|x| buf[(x, ui.header_row)].symbol()).collect();
        let col_x = |needle: &str| -> u16 {
            let idx = hdr
                .find(needle)
                .unwrap_or_else(|| panic!("missing {needle:?} in header: {hdr:?}"));
            hdr[..idx].chars().count() as u16
        };
        for (needle, trim_left, trim_right, expected) in [
            ("PID", 0, 0, SortColumn::Pid),
            ("USER", 0, 0, SortColumn::User),
            (" S ", 1, 1, SortColumn::State),
            ("CPU%", 0, 0, SortColumn::Cpu),
            ("MEM%", 0, 0, SortColumn::Memory),
            ("RSS", 0, 0, SortColumn::Memory),
            ("IO/s", 0, 0, SortColumn::DiskIo),
            ("UP", 0, 0, SortColumn::Uptime),
            ("COMMAND", 0, 0, SortColumn::Name),
        ] {
            let x = col_x(needle) + trim_left;
            let len = (needle.chars().count() as u16).saturating_sub(trim_left + trim_right);
            assert_eq!(
                header_click_sort(x, 0, false),
                Some(expected),
                "click at start of {needle:?} (x={x}) in {hdr:?}"
            );
            let end_x = x + len.saturating_sub(1);
            assert_eq!(
                header_click_sort(end_x, 0, false),
                Some(expected),
                "click at end of {needle:?} (x={end_x}) in {hdr:?}"
            );
        }

        // With GPU% column shown, all shifted column hitboxes remain aligned.
        let mut gp = GpuProcessSnapshot::default();
        gp.pid = 1;
        gp.kind = GpuProcessKind::Graphics;
        gp.util_pct = Some(25.0);
        gp.mem_bytes = Some(1024);
        let mut gpu = GpuLiveSnapshot::default();
        gpu.name = "Test GPU".to_string();
        gpu.suspended = false;
        gpu.processes = vec![gp];
        let mut buf_gpu = Buffer::empty(area);
        let mut ui_gpu = ProcessUiState::default();
        render(
            &mut buf_gpu,
            area,
            &procs,
            &[gpu],
            12,
            false,
            None,
            None,
            None,
            &InspectedEnv::Closed,
            None,
            &mut ui_gpu,
            &mut anims,
            Instant::now(),
            &theme,
        );
        assert!(ui_gpu.show_gpu_col);
        let hdr_gpu: String = (0..100)
            .map(|x| buf_gpu[(x, ui_gpu.header_row)].symbol())
            .collect();
        let col_x_gpu = |needle: &str| -> u16 {
            let idx = hdr_gpu
                .find(needle)
                .unwrap_or_else(|| panic!("missing {needle:?} in header: {hdr_gpu:?}"));
            hdr_gpu[..idx].chars().count() as u16
        };
        for (needle, trim_left, trim_right, expected) in [
            ("PID", 0, 0, SortColumn::Pid),
            ("USER", 0, 0, SortColumn::User),
            (" S ", 1, 1, SortColumn::State),
            ("CPU%", 0, 0, SortColumn::Cpu),
            ("GPU%", 0, 0, SortColumn::Gpu),
            ("MEM%", 0, 0, SortColumn::Memory),
            ("RSS", 0, 0, SortColumn::Memory),
            ("IO/s", 0, 0, SortColumn::DiskIo),
            ("UP", 0, 0, SortColumn::Uptime),
            ("COMMAND", 0, 0, SortColumn::Name),
        ] {
            let x = col_x_gpu(needle) + trim_left;
            let len = (needle.chars().count() as u16).saturating_sub(trim_left + trim_right);
            assert_eq!(
                header_click_sort(x, 0, true),
                Some(expected),
                "click at start of {needle:?} (x={x}) in {hdr_gpu:?}"
            );
            let end_x = x + len.saturating_sub(1);
            assert_eq!(
                header_click_sort(end_x, 0, true),
                Some(expected),
                "click at end of {needle:?} (x={end_x}) in {hdr_gpu:?}"
            );
        }
    }

    #[test]
    fn lineage_card_wrapped_lines_fit_within_full_width() {
        let theme = Theme::from_id(crate::ui::theme::ThemeId::CatppuccinMocha, false);
        let procs = vec![
            mk_proc(1, 0, "systemd", 0.1, 10, 0.0),
            mk_proc(100, 1, "display-manager", 0.1, 10, 0.0),
            mk_proc(200, 100, "compositor-shell", 0.1, 10, 0.0),
            mk_proc(300, 200, "terminal-emulator", 0.1, 10, 0.0),
            mk_proc(400, 300, "interactive-worker", 0.1, 10, 0.0),
        ];
        let full_w = 48usize;
        let rows = build_lineage_card(&procs[4], &procs, full_w, 12, false, &theme);
        let mut saw_wrap = false;
        for row in rows {
            if let InspRow::Spans(items) = row {
                let text: String = items.iter().map(|(s, _)| s.as_str()).collect();
                if text.starts_with("    › ") {
                    saw_wrap = true;
                }
                assert!(
                    text.chars().count() <= full_w,
                    "lineage line ({} chars) exceeded full_w={full_w}: {text:?}",
                    text.chars().count()
                );
            }
        }
        assert!(
            saw_wrap,
            "expected lineage to wrap onto a continuation line"
        );
    }

    #[test]
    fn lineage_subtree_and_wrap_helpers_handle_cycles_and_long_tokens() {
        let procs = vec![
            mk_proc(1, 0, "init", 0.5, 100, 0.0),
            mk_proc(10, 1, "shell", 2.0, 200, 0.0),
            mk_proc(20, 10, "worker", 15.0, 500, 0.0),
            mk_proc(21, 20, "child-a", 10.0, 300, 0.0),
            mk_proc(22, 21, "grandchild", 5.0, 150, 0.0),
            mk_proc(30, 31, "cyc-a", 1.0, 10, 0.0),
            mk_proc(31, 30, "cyc-b", 1.0, 10, 0.0),
        ];
        let chain = build_process_lineage(&procs[2], &procs);
        assert_eq!(
            chain,
            vec![
                (1, "init".to_string()),
                (10, "shell".to_string()),
                (20, "worker".to_string())
            ]
        );
        // Cycle terminates safely without repeating nodes.
        let cyc = build_process_lineage(&procs[5], &procs);
        assert_eq!(cyc.len(), 2);

        let stats = compute_subtree_stats(&procs[2], &procs);
        assert_eq!(stats.direct_children.len(), 1);
        assert_eq!(stats.direct_children[0].pid, 21);
        assert_eq!(stats.total_descendants, 2);
        assert!((stats.total_cpu_pct - 30.0).abs() < 1e-4);
        assert_eq!(stats.total_rss_bytes, 950);
        assert_eq!(stats.total_threads, 6);

        assert!(wrap_text("hello", 0).is_empty());
        assert_eq!(
            wrap_text("alpha beta gamma delta", 11),
            vec!["alpha beta", "gamma delta"]
        );
        assert_eq!(wrap_text("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
        assert_eq!(wrap_text("αβγδεζ", 3), vec!["αβγ", "δεζ"]);
    }

    #[test]
    fn tree_view_connectors_align_across_mixed_uptimes_and_high_cpu() {
        let theme = Theme::from_id(crate::ui::theme::ThemeId::CatppuccinMocha, false);
        let mut parent = mk_proc(1, 0, "parent", 5.0, 200, 0.0);
        parent.uptime_secs = 514_317; // "5d 22h" (6 chars)
        let mut child_a = mk_proc(10, 1, "child-a", 1250.0, 300, 0.0);
        child_a.uptime_secs = 28_229; // "07:50:29" (8 chars) + 1250% CPU (5 chars)
        let mut grandchild = mk_proc(20, 10, "grandchild", 2.0, 100, 0.0);
        grandchild.uptime_secs = 42; // "00:42" (5 chars)
        let mut child_b = mk_proc(30, 1, "child-b", 1.0, 150, 0.0);
        child_b.uptime_secs = 3_600; // "01:00:00" (8 chars)
        let procs = vec![parent, child_a, grandchild, child_b];

        let area = Rect::new(0, 0, 120, 10);
        let mut buf = Buffer::empty(area);
        let mut ui = ProcessUiState {
            tree_view: true,
            ..Default::default()
        };
        let mut anims = BarAnimations::new();
        render(
            &mut buf,
            area,
            &procs,
            &[],
            16,
            true,
            None,
            None,
            None,
            &InspectedEnv::Closed,
            None,
            &mut ui,
            &mut anims,
            Instant::now(),
            &theme,
        );

        let line_at = |y: u16| -> String { (0..120).map(|x| buf[(x, y)].symbol()).collect() };
        let col_of = |line: &str, ch: &str| -> usize {
            let byte_idx = line
                .find(ch)
                .unwrap_or_else(|| panic!("missing {ch:?} in {line:?}"));
            line[..byte_idx].chars().count()
        };
        let hdr = line_at(ui.header_row);
        let cmd_col = col_of(&hdr, "COMMAND");
        assert_eq!(cmd_col, 64);

        let body_y = ui.table_area.y;
        assert_eq!(col_of(&line_at(body_y), "/usr/bin/parent"), cmd_col);
        assert_eq!(col_of(&line_at(body_y + 1), "├"), cmd_col);
        assert_eq!(col_of(&line_at(body_y + 2), "│"), cmd_col);
        assert_eq!(col_of(&line_at(body_y + 2), "└"), cmd_col + 3);
        assert_eq!(col_of(&line_at(body_y + 3), "└"), cmd_col);
    }

    #[test]
    fn gpu_sort_and_inspector_gpu_card_behave_cleanly() {
        let theme = Theme::from_id(crate::ui::theme::ThemeId::CatppuccinMocha, false);
        let procs = vec![
            mk_proc(10, 1, "idle-cpu", 5.0, 100, 0.0),
            mk_proc(20, 1, "gpu-no-pct", 10.0, 200, 0.0),
            mk_proc(30, 1, "gpu-hot", 1.0, 300, 0.0),
            mk_proc(40, 1, "gpu-warm", 2.0, 400, 0.0),
        ];
        let mut gp20 = GpuProcessSnapshot::default();
        gp20.pid = 20;
        gp20.kind = GpuProcessKind::Compute;
        gp20.util_pct = None;
        gp20.mem_bytes = Some(512 * 1024 * 1024);

        let mut e_gfx = GpuEngineSnapshot::default();
        e_gfx.kind = GpuEngineKind::Graphics;
        e_gfx.name = "GFX".to_string();
        e_gfx.util_pct = 50.0;
        let mut e_comp = GpuEngineSnapshot::default();
        e_comp.kind = GpuEngineKind::Compute;
        e_comp.name = "Compute".to_string();
        e_comp.util_pct = 14.5;

        let mut gp30 = GpuProcessSnapshot::default();
        gp30.pid = 30;
        gp30.kind = GpuProcessKind::GraphicsAndCompute;
        gp30.util_pct = Some(64.5);
        gp30.mem_bytes = Some(1024 * 1024 * 1024);
        gp30.engines = vec![e_gfx, e_comp];

        let mut gp40 = GpuProcessSnapshot::default();
        gp40.pid = 40;
        gp40.kind = GpuProcessKind::Graphics;
        gp40.util_pct = Some(12.0);
        gp40.mem_bytes = Some(256 * 1024 * 1024);

        let mut gpu = GpuLiveSnapshot::default();
        gpu.name = "Test Adapter".to_string();
        gpu.suspended = false;
        gpu.vram_total_bytes = Some(4 * 1024 * 1024 * 1024);
        gpu.processes = vec![gp20, gp30, gp40];

        let mut ui = ProcessUiState::default();
        // When no GPU processes exist, cycling skips SortColumn::Gpu.
        ui.cycle_sort();
        assert_eq!(ui.sort, SortColumn::Memory);
        ui.cycle_sort_prev();
        assert_eq!(ui.sort, SortColumn::Cpu);

        // Selecting Gpu explicitly forces show_gpu_col and orders finite > active-None > non-GPU.
        ui.select_sort(SortColumn::Gpu);
        assert!(ui.show_gpu_col);
        let ordered: Vec<u32> = build_display_rows(&procs, &[gpu.clone()], &ui)
            .iter()
            .map(|r| r.proc.pid)
            .collect();
        assert_eq!(ordered, vec![30, 40, 20, 10]);

        // Inspector GPU card renders for GPU PIDs and stays empty for non-GPU PIDs.
        assert!(build_gpu_card(&procs[0], &[gpu.clone()], &theme).is_empty());
        let card = build_gpu_card(&procs[2], &[gpu], &theme);
        assert!(!card.is_empty());
        assert!(matches!(card[0], InspRow::Heading("GPU")));
    }

    #[test]
    fn env_sensitivity_sanitization_and_socket_endpoint_helpers() {
        for (key, val) in [
            ("API_KEY", "abc123"),
            ("GITHUB_TOKEN", "something"),
            ("DB_PASSWORD", "hunter2"),
            ("MY_CUSTOM_VAR", "ghp_0123456789abcdef"),
            ("OPENAI", "sk-live-secret-12345"),
            ("AWS_ID", "AKIAIOSFODNN7EXAMPLE"),
            ("URL", "postgres://user:pass@db.internal:5432/app"),
            ("AUTH", "Bearer eyJhbGciOiJIUzI1NiJ9.aaa.bbb"),
            ("CERT", "-----BEGIN PRIVATE KEY-----"),
            ("JWT_VAL", "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.sig"),
            ("CUSTOM_KEY", "xyz"),
            ("XDG_API_KEY", "secret-val"),
            ("XDG_SECRET_TOKEN", "secret-tok"),
            ("X-API-KEY", "abc"),
            ("API-KEY", "abc"),
            ("SESSION-ID", "abc"),
            ("app.access.key", "abc"),
            ("REDISCLI_AUTH", "pw"),
            ("COMPOSER_AUTH", "{}"),
            ("DOCKER_AUTH_CONFIG", "{}"),
        ] {
            assert!(
                is_sensitive_env_var(key, val),
                "expected sensitive for {key}={val}"
            );
        }
        for (key, val) in [
            ("API_KEY", ""),
            ("PATH", "/usr/bin:/bin"),
            ("HOME", "/home/alice"),
            ("SHELL", "/bin/zsh"),
            ("XDG_SESSION_TYPE", "wayland"),
            ("XDG_SESSION_ID", "3"),
            ("SSH_AUTH_SOCK", "/run/user/1000/ssh"),
            ("XAUTHORITY", "/run/user/1000/xauth"),
            ("DESKTOP_SESSION", "hyprland"),
            ("RUST_LOG", "info"),
        ] {
            assert!(
                !is_sensitive_env_var(key, val),
                "expected benign for {key}={val}"
            );
        }

        assert_eq!(sanitize_env_text("a\nb\rc\td\x1b[31m"), "a b c d [31m");
        assert_eq!(
            format_socket_endpoint("127.0.0.1".parse().unwrap(), 8080),
            "127.0.0.1:8080"
        );
        assert_eq!(
            format_socket_endpoint("::1".parse().unwrap(), 443),
            "[::1]:443"
        );

        // Wide CJK key and value wrap strictly within display-column budget.
        assert_eq!(display_width("日本語"), 6);
        assert!(display_width(&truncate_display_width("日本語テスト", 7)) <= 7);
        // Emoji presentation sequences and halfwidth katakana sound marks match ratatui's
        // rendered cell advance and never split clusters when truncating.
        let ratatui_advance = |sample: &str| -> usize {
            let mut probe = Buffer::empty(Rect::new(0, 0, 16, 1));
            let line = Line::from(vec![Span::raw(sample), Span::raw("X")]);
            probe.set_line(0, 0, &line, 16);
            (0..16u16)
                .find(|&x| probe[(x, 0)].symbol() == "X")
                .expect("sentinel X missing") as usize
        };
        assert_eq!(display_width("❤\u{fe0f}"), ratatui_advance("❤\u{fe0f}"));
        assert_eq!(display_width("ｶﾞ"), ratatui_advance("ｶﾞ"));
        assert_eq!(display_width("ﾊﾟ"), ratatui_advance("ﾊﾟ"));
        assert_eq!(display_width("❤\u{fe0f}"), 2);
        assert_eq!(truncate_display_width("❤\u{fe0f}x", 2), "…");
        assert_eq!(truncate_display_width("a❤\u{fe0f}b", 4), "a❤\u{fe0f}b");
        assert_eq!(truncate_display_width("a❤\u{fe0f}bc", 4), "a❤\u{fe0f}…");
        // Assert against ratatui's actual rendered advance (unicode-width 0.2.3 + ratatui-core's
        // U+FF9E/U+FF9F +1 compensation currently advances 3 cells for "ｶﾞ").
        let kata_w = display_width("ｶﾞ");
        assert_eq!(truncate_display_width("aｶﾞbc", 1 + kata_w + 1), "aｶﾞ…");
        let theme = Theme::from_id(crate::ui::theme::ThemeId::CatppuccinMocha, false);
        let p = mk_proc(77, 1, "cjk", 1.0, 100, 0.0);
        let env_vars: Vec<ProcessEnvVar> = serde_json::from_value(serde_json::json!([
            { "key": "日本語キー名", "value": "あいうえおかきくけこさしすせそ" }
        ]))
        .unwrap();
        let ui = ProcessUiState {
            show_env: true,
            ..Default::default()
        };
        let rows = build_env_card(
            &p,
            None,
            &InspectedEnv::Loaded(env_vars),
            Some((p.pid, p.start_id)),
            "",
            &ui,
            24,
            &theme,
        );
        let mut rendered_val = String::new();
        for row in rows.iter().skip(1) {
            if let InspRow::Spans(spans) = row {
                let line: String = spans.iter().map(|(t, _)| t.as_str()).collect();
                assert!(
                    display_width(&line) <= 24,
                    "wide env row exceeded 24 cols ({}): {line:?}",
                    display_width(&line)
                );
                if spans.len() == 2 {
                    rendered_val.push_str(&spans[1].0);
                }
            }
        }
        assert_eq!(rendered_val, "あいうえおかきくけこさしすせそ");
    }

    #[test]
    fn field_and_negation_process_filters_match_and_fall_back() {
        let mut p1 = mk_proc(101, 1, "nginx", 5.0, 200, 0.0);
        p1.user = "www".to_string();
        p1.state = ProcessState::Sleeping;
        p1.cmdline = "nginx: master 127.0.0.1:8080".to_string();

        let mut p2 = mk_proc(202, 1, "worker", 10.0, 300, 0.0);
        p2.user = "alice".to_string();
        p2.state = ProcessState::DiskSleep;
        p2.cmdline = "/usr/bin/worker --sync".to_string();

        let mut p3 = mk_proc(303, 1, "runner", 20.0, 400, 0.0);
        p3.user = "root".to_string();
        p3.state = ProcessState::Running;
        p3.cmdline = "/usr/bin/runner".to_string();

        assert!(matches_process_filter(&p1, "user:www state:s"));
        assert!(matches_process_filter(&p1, "u:ww pid:101 cmd:master"));
        assert!(!matches_process_filter(&p2, "state:s")); // Disk sleep does not match single-char `s`
        assert!(matches_process_filter(&p2, "state:d"));
        assert!(matches_process_filter(&p2, "state:disk"));
        assert!(matches_process_filter(&p3, "state:run !user:alice"));
        assert!(!matches_process_filter(&p3, "!name:runner"));
        assert!(matches_process_filter(&p1, "127.0.0.1:8080"));
        assert!(!matches_process_filter(&p1, "!127.0.0.1:8080"));
        assert!(matches_process_filter(&p2, "!127.0.0.1:8080"));
        // Lone `!` does not invert everything.
        assert!(!matches_process_filter(&p3, "!"));
    }

    #[test]
    fn collapsible_tree_subtrees_hide_descendants_safely_and_toggle_all() {
        let procs = vec![
            mk_proc(1, 0, "init", 1.0, 100, 0.0),
            mk_proc(10, 1, "parent", 5.0, 200, 0.0),
            mk_proc(11, 10, "child", 10.0, 300, 0.0),
            mk_proc(12, 11, "grandchild", 15.0, 400, 0.0),
            mk_proc(200, 201, "cyc-a", 3.0, 60, 0.0),
            mk_proc(201, 200, "cyc-b", 4.0, 70, 0.0),
        ];
        let mut ui = ProcessUiState {
            tree_view: true,
            selected_pid: Some(12), // leaf
            ..Default::default()
        };
        assert_eq!(toggle_collapse_selected(&procs, &[], &mut ui), None);

        // Collapse PID 10 -> hides 11 and 12 (2 descendants) and renders `▸ ... [+2]`.
        ui.selected_pid = Some(10);
        assert_eq!(
            toggle_collapse_selected(&procs, &[], &mut ui),
            Some((10, true))
        );
        let rows = build_display_rows(&procs, &[], &ui);
        let parent_row = rows.iter().find(|r| r.proc.pid == 10).unwrap();
        assert_eq!(parent_row.hidden_descendants, 2);
        assert!(!rows.iter().any(|r| r.proc.pid == 11 || r.proc.pid == 12));

        let theme = Theme::from_id(crate::ui::theme::ThemeId::CatppuccinMocha, false);
        let area = Rect::new(0, 0, 120, 12);
        let mut buf = Buffer::empty(area);
        let mut anims = BarAnimations::new();
        ui.collapsed_pids.insert(9999); // stale PID pruned during render
        render(
            &mut buf,
            area,
            &procs,
            &[],
            12,
            false,
            None,
            None,
            None,
            &InspectedEnv::Closed,
            None,
            &mut ui,
            &mut anims,
            Instant::now(),
            &theme,
        );
        assert!(!ui.collapsed_pids.contains(&9999));
        let rendered: String = (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains("▸ /usr/bin/parent [+2]"),
            "expected collapsed marker: {rendered}"
        );

        // Cycle safety: collapsing cyc-b (higher PID, sorts after cyc-a under PID asc) still hides cyc-a.
        ui.sort = SortColumn::Pid;
        ui.descending = false;
        ui.collapsed_pids.clear();
        ui.collapsed_pids.insert(201);
        let cyc_rows = build_display_rows(&procs, &[], &ui);
        let cyc_b = cyc_rows.iter().find(|r| r.proc.pid == 201).unwrap();
        assert_eq!(cyc_b.hidden_descendants, 1);
        assert!(!cyc_rows.iter().any(|r| r.proc.pid == 200));
        ui.sort = SortColumn::Cpu;
        ui.descending = true;

        // Childless collapsed PIDs are pruned in render and do not break toggle_collapse_all.
        ui.collapsed_pids.clear();
        ui.collapsed_pids.insert(12); // leaf (no children)
        assert!(toggle_collapse_all(&procs, &[], &mut ui));
        assert!(ui.collapsed_pids.contains(&1) && ui.collapsed_pids.contains(&10));
        assert!(!ui.collapsed_pids.contains(&12));

        // Collapse-all anchors a selected descendant to its visible root ancestor AND updates `selected` immediately.
        let mut two_roots = procs.clone();
        two_roots.push(mk_proc(50, 0, "second-root", 0.5, 50, 0.0));
        two_roots.push(mk_proc(51, 50, "second-child", 0.2, 20, 0.0));
        ui.collapsed_pids.clear();
        ui.selected = 5;
        ui.selected_pid = Some(51);
        assert!(toggle_collapse_all(&two_roots, &[], &mut ui));
        assert_eq!(ui.selected_pid, Some(50));
        let collapsed_rows = build_display_rows(&two_roots, &[], &ui);
        assert_eq!(collapsed_rows[ui.selected].proc.pid, 50);

        // With `selected_pid: None` (after movement before render), toggle_collapse_all still honors `ui.selected`.
        ui.collapsed_pids.clear();
        let expanded_rows = build_display_rows(&two_roots, &[], &ui);
        let child_idx = expanded_rows.iter().position(|r| r.proc.pid == 51).unwrap();
        ui.selected = child_idx;
        ui.selected_pid = None;
        assert!(toggle_collapse_all(&two_roots, &[], &mut ui));
        assert_eq!(ui.selected_pid, Some(50));

        // toggle_collapse_all expands when active parents are collapsed and updates `selected` immediately.
        assert!(!toggle_collapse_all(&two_roots, &[], &mut ui));
        assert!(ui.collapsed_pids.is_empty());
        let expanded_after = build_display_rows(&two_roots, &[], &ui);
        assert_eq!(expanded_after[ui.selected].proc.pid, 50);

        // 3-process fully collapsed cycle snaps a hidden selected PID to the actually emitted cycle member.
        let cyc3 = vec![
            mk_proc(300, 302, "c0", 10.0, 10, 0.0),
            mk_proc(301, 300, "c1", 5.0, 10, 0.0),
            mk_proc(302, 301, "c2", 1.0, 10, 0.0),
        ];
        let mut cyc3_ui = ProcessUiState {
            tree_view: true,
            selected_pid: Some(302),
            ..Default::default()
        };
        cyc3_ui.collapsed_pids.extend([300, 301, 302]);
        let cyc3_rows = build_display_rows(&cyc3, &[], &cyc3_ui);
        assert_eq!(cyc3_rows.len(), 1);
        let mut cyc3_buf = Buffer::empty(Rect::new(0, 0, 80, 10));
        render(
            &mut cyc3_buf,
            Rect::new(0, 0, 80, 10),
            &cyc3,
            &[],
            12,
            false,
            None,
            None,
            None,
            &InspectedEnv::Closed,
            None,
            &mut cyc3_ui,
            &mut anims,
            Instant::now(),
            &theme,
        );
        assert_eq!(cyc3_ui.selected_pid, Some(cyc3_rows[0].proc.pid));

        // Filter hiding `selected_pid` does NOT snap to collapsed ancestor or row 0.
        let mut flt_ui = ProcessUiState {
            tree_view: true,
            filter: "child".to_string(),
            selected: 1,
            selected_pid: Some(1), // hidden by filter, not collapse
            ..Default::default()
        };
        let mut flt_buf = Buffer::empty(Rect::new(0, 0, 80, 10));
        render(
            &mut flt_buf,
            Rect::new(0, 0, 80, 10),
            &procs,
            &[],
            12,
            false,
            None,
            None,
            None,
            &InspectedEnv::Closed,
            None,
            &mut flt_ui,
            &mut anims,
            Instant::now(),
            &theme,
        );
        assert_eq!(flt_ui.selected, 1);

        // Partial collapse (root 1 expanded, parent 10 collapsed) snaps hidden child 12 to 10, not 1.
        let mut part_ui = ProcessUiState {
            tree_view: true,
            selected: 0,
            selected_pid: Some(12),
            ..Default::default()
        };
        part_ui.collapsed_pids.insert(10);
        let mut part_buf = Buffer::empty(Rect::new(0, 0, 80, 10));
        render(
            &mut part_buf,
            Rect::new(0, 0, 80, 10),
            &procs,
            &[],
            12,
            false,
            None,
            None,
            None,
            &InspectedEnv::Closed,
            None,
            &mut part_ui,
            &mut anims,
            Instant::now(),
            &theme,
        );
        assert_eq!(part_ui.selected_pid, Some(10));

        // expand_ancestors unfolds collapsed parent chain (cycle-safe) so GPU-tab jump reveals target.
        let mut exp_ui = ProcessUiState {
            tree_view: true,
            ..Default::default()
        };
        exp_ui.collapsed_pids.extend([1, 10]);
        expand_ancestors(12, &procs, &mut exp_ui);
        assert!(!exp_ui.collapsed_pids.contains(&1));
        assert!(!exp_ui.collapsed_pids.contains(&10));
        exp_ui.collapsed_pids.extend([300, 301, 302]);
        expand_ancestors(302, &cyc3, &mut exp_ui);
        assert!(exp_ui.collapsed_pids.is_empty());

        // Narrow 80-col rows, exact-width rows, and wide CJK text preserve the `[+N]` fold count.
        let mut long_parent = mk_proc(
            10,
            1,
            "very-long-service-name-exceeding-terminal-width",
            5.0,
            200,
            0.0,
        );
        long_parent.cmdline = "日本語テストコマンド非常に長い名前 --with-args".to_string();
        let narrow_procs = vec![
            mk_proc(1, 0, "init", 1.0, 100, 0.0),
            long_parent,
            mk_proc(11, 10, "child-1", 1.0, 100, 0.0),
            mk_proc(12, 10, "child-2", 1.0, 100, 0.0),
        ];
        for width in [80u16, 74u16, 73u16] {
            let narrow_area = Rect::new(0, 0, width, 10);
            let mut narrow_buf = Buffer::empty(narrow_area);
            let mut narrow_ui = ProcessUiState {
                tree_view: true,
                ..Default::default()
            };
            narrow_ui.collapsed_pids.insert(10);
            render(
                &mut narrow_buf,
                narrow_area,
                &narrow_procs,
                &[],
                12,
                false,
                None,
                None,
                None,
                &InspectedEnv::Closed,
                None,
                &mut narrow_ui,
                &mut anims,
                Instant::now(),
                &theme,
            );
            let narrow_text: String = (0..narrow_area.height)
                .map(|y| {
                    (0..narrow_area.width)
                        .map(|x| narrow_buf[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                narrow_text.contains("[+2]"),
                "expected [+2] fold count preserved at {width} cols: {narrow_text}"
            );
        }
    }

    #[test]
    fn inspector_badges_sparklines_filter_and_yank_work_cleanly() {
        let theme = Theme::from_id(crate::ui::theme::ThemeId::CatppuccinMocha, false);
        let mut p = mk_proc(42, 1, "webapp", 25.0, 2048, 4096.0);
        p.cmdline = "/usr/bin/webapp --port 8080".to_string();
        let mut detail = ProcessDetail::default();
        detail.pid = 42;
        detail.ppid = 1;
        detail.start_id = p.start_id;
        detail.cwd = Some("/srv/webapp".to_string());
        detail.systemd_unit = Some("webapp.service".to_string());
        detail.container = Some("podman:web".to_string());
        detail.sockets = serde_json::from_value(serde_json::json!([
            {
                "protocol": "Tcp",
                "local_addr": "127.0.0.1",
                "local_port": 8080,
                "remote_addr": null,
                "remote_port": null,
                "state": "Listen"
            },
            {
                "protocol": "Udp",
                "local_addr": "0.0.0.0",
                "local_port": 5353,
                "remote_addr": null,
                "remote_port": null,
                "state": "Bound"
            }
        ]))
        .expect("ProcessSocket fixture");

        // Identity badges present when Some, omitted when None.
        let id_rows = build_identity_card(&p, std::slice::from_ref(&p), Some(&detail), &theme);
        let has_kv = |rows: &[InspRow], lbl: &str, val: &str| {
            rows.iter().any(
                |r| matches!(r, InspRow::Kv { label, value, .. } if *label == lbl && value == val),
            )
        };
        assert!(has_kv(&id_rows, "Unit", "webapp.service"));
        assert!(has_kv(&id_rows, "Container", "podman:web"));
        let id_empty = build_identity_card(&p, std::slice::from_ref(&p), None, &theme);
        assert!(!id_empty.iter().any(|r| matches!(
            r,
            InspRow::Kv {
                label: "Unit" | "Container",
                ..
            }
        )));

        // Sparklines render only for matching target with >= 2 samples.
        let mut hist = InspectedHistory::new();
        hist.reset(Some((p.pid, p.start_id)));
        hist.push_proc(&p);
        assert!(
            !build_cpu_card(&p, Some(&detail), Some(&hist), 12, false, &theme)
                .iter()
                .any(|r| matches!(r, InspRow::TrendKv { .. }))
        );
        hist.push_proc(&mk_proc(42, 1, "webapp", 55.0, 4096, 8192.0));
        assert!(
            build_cpu_card(&p, Some(&detail), Some(&hist), 12, false, &theme)
                .iter()
                .any(|r| matches!(r, InspRow::TrendKv { .. }))
        );
        assert!(
            build_memory_card(&p, Some(&detail), Some(&hist), &theme)
                .iter()
                .any(|r| matches!(r, InspRow::TrendKv { .. }))
        );
        assert!(
            build_io_card(&p, Some(&detail), Some(&hist), &theme)
                .iter()
                .any(|r| matches!(r, InspRow::TrendKv { .. }))
        );

        // Socket filtering.
        let sock_rows = build_network_card(Some(&detail), true, None, "8080", 80, &theme);
        assert!(matches!(
            &sock_rows[0],
            InspRow::HeadingWithMeta("Network & Sockets", meta) if meta == "(1/2 shown)"
        ));
        let sock_empty = build_network_card(Some(&detail), true, None, "no-such-port", 80, &theme);
        assert!(sock_empty.iter().any(|r| matches!(
            r,
            InspRow::Text { text, .. } if text.contains("No sockets matching")
        )));

        // Env filtering MUST NOT match masked secret values until reveal_env_secrets is true.
        let env_vars: Vec<ProcessEnvVar> = serde_json::from_value(serde_json::json!([
            { "key": "API_TOKEN", "value": "topsecretvalue123" },
            { "key": "APP_MODE", "value": "production" }
        ]))
        .unwrap();
        let env_loaded = InspectedEnv::Loaded(env_vars);
        let mut ui = ProcessUiState {
            show_env: true,
            reveal_env_secrets: false,
            ..Default::default()
        };
        let masked_search = build_env_card(
            &p,
            Some(&detail),
            &env_loaded,
            Some((p.pid, p.start_id)),
            "topsecret",
            &ui,
            80,
            &theme,
        );
        assert!(matches!(
            &masked_search[0],
            InspRow::HeadingWithMeta("Environment", meta) if meta.starts_with("(0/2 vars")
        ));
        // Key matching still works while masked.
        let key_search = build_env_card(
            &p,
            Some(&detail),
            &env_loaded,
            Some((p.pid, p.start_id)),
            "api_token",
            &ui,
            80,
            &theme,
        );
        assert!(matches!(
            &key_search[0],
            InspRow::HeadingWithMeta("Environment", meta) if meta.starts_with("(1/2 vars")
        ));
        // Once revealed, secret value matching is allowed.
        ui.reveal_env_secrets = true;
        let revealed_search = build_env_card(
            &p,
            Some(&detail),
            &env_loaded,
            Some((p.pid, p.start_id)),
            "topsecret",
            &ui,
            80,
            &theme,
        );
        assert!(matches!(
            &revealed_search[0],
            InspRow::HeadingWithMeta("Environment", meta) if meta.starts_with("(1/2 vars")
        ));

        // Yank text never includes environment variables.
        assert_eq!(
            build_inspector_yank_text(&p, Some(&detail), false),
            "/usr/bin/webapp --port 8080"
        );
        let summary = build_inspector_yank_text(&p, Some(&detail), true);
        assert!(summary.contains("PID=42"));
        assert!(summary.contains("name=webapp"));
        assert!(summary.contains("user=alice"));
        assert!(summary.contains("unit=webapp.service"));
        assert!(summary.contains("container=podman:web"));
        assert!(summary.contains("cwd=/srv/webapp"));
        assert!(summary.contains("cmd=/usr/bin/webapp --port 8080"));
        assert!(!summary.contains("topsecret"));
        assert!(!summary.contains("API_TOKEN"));
        let mut no_cmd = p.clone();
        no_cmd.cmdline.clear();
        assert_eq!(build_inspector_yank_text(&no_cmd, None, false), "webapp");
    }

    #[test]
    fn inspector_network_card_renders_and_filters_named_unix_sockets() {
        let theme = Theme::from_id(crate::ui::theme::ThemeId::CatppuccinMocha, false);
        let row_text = |r: &InspRow| -> String {
            match r {
                InspRow::Heading(h) => (*h).to_string(),
                InspRow::HeadingWithMeta(h, m) => format!("{h} {m}"),
                InspRow::Kv { label, value, .. } => format!("{label}: {value}"),
                InspRow::Text { text, .. } => text.clone(),
                InspRow::Spans(spans) => spans.iter().map(|(s, _)| s.as_str()).collect(),
                _ => String::new(),
            }
        };

        let mut detail = ProcessDetail::default();
        detail.sockets = serde_json::from_value(serde_json::json!([
            {
                "protocol": "Tcp",
                "local_addr": "127.0.0.1",
                "local_port": 8080,
                "remote_addr": null,
                "remote_port": null,
                "state": "Listen"
            }
        ]))
        .expect("ProcessSocket fixture");
        detail.unix_sockets = Some(12);
        detail.unix_socket_entries = serde_json::from_value(serde_json::json!([
            {
                "path": "/run/user/1000/wayland-0",
                "peer_path": null,
                "state": "Listen",
                "count": 1
            },
            {
                "path": "/run/user/1000/bus",
                "peer_path": null,
                "state": "Established",
                "count": 4
            },
            {
                "path": null,
                "peer_path": "/run/user/1000/pipewire-0",
                "state": "Established",
                "count": 1
            },
            {
                "path": "/tmp/client.sock",
                "peer_path": "/run/dbus/system_bus_socket",
                "state": "Established",
                "count": 1
            },
            {
                "path": "@/tmp/.X11-unix/\x1bX0",
                "peer_path": null,
                "state": "Listen",
                "count": 1
            }
        ]))
        .expect("ProcessUnixSocket fixture");

        let rows = build_network_card(Some(&detail), true, None, "", 90, &theme);
        let texts: Vec<String> = rows.iter().map(row_text).collect();
        assert!(
            texts
                .iter()
                .any(|t| t == "Summary: 1 listening · 12 Unix (8 named)"),
            "unexpected summary rows: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("UNIX")
                && t.contains("LISTEN")
                && t.contains("/run/user/1000/wayland-0")),
            "missing wayland listener: {texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|t| t.contains("UNIX") && t.contains("→ /run/user/1000/pipewire-0")),
            "missing client peer: {texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|t| t.contains("/tmp/client.sock → /run/dbus/system_bus_socket")),
            "missing dual local+peer: {texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|t| t.contains("@/tmp/.X11-unix/ X0") && !t.contains('\x1b')),
            "expected control chars sanitized in abstract socket: {texts:?}"
        );

        // Multiplicity suffix `(×4)` stays intact and within `full_w` on narrow and wide-char paths.
        let narrow = build_network_card(Some(&detail), true, None, "bus", 34, &theme);
        let narrow_texts: Vec<String> = narrow.iter().map(row_text).collect();
        let bus_row = narrow_texts
            .iter()
            .find(|t| t.contains("UNIX") && t.ends_with(" (×4)"))
            .expect("expected multiplicity preserved on narrow width");
        assert!(
            display_width(bus_row) <= 34,
            "narrow row exceeded full_w=34 ({} cols): {bus_row:?}",
            display_width(bus_row)
        );
        let mut wide_detail = ProcessDetail::default();
        wide_detail.unix_sockets = Some(4);
        wide_detail.unix_socket_entries = serde_json::from_value(serde_json::json!([
            {
                "path": "/tmp/日本語のとても長いソケット名/wayland-0",
                "peer_path": null,
                "state": "Established",
                "count": 4
            }
        ]))
        .expect("ProcessUnixSocket fixture");
        let wide_rows = build_network_card(Some(&wide_detail), true, None, "", 50, &theme);
        let wide_texts: Vec<String> = wide_rows.iter().map(row_text).collect();
        let wide_row = wide_texts
            .iter()
            .find(|t| t.contains("UNIX") && t.ends_with(" (×4)"))
            .expect("expected multiplicity preserved on wide-char path");
        assert!(
            display_width(wide_row) <= 50,
            "wide-char row exceeded full_w=50 ({} cols): {wide_row:?}",
            display_width(wide_row)
        );

        // Filtering covers "unix", path, peer_path, and state with exact shown/total counts.
        let q_unix = build_network_card(Some(&detail), true, None, "unix", 90, &theme);
        assert!(matches!(
            &q_unix[0],
            InspRow::HeadingWithMeta("Network & Sockets", meta) if meta == "(5/6 shown)"
        ));
        let q_wayland = build_network_card(Some(&detail), true, None, "wayland", 90, &theme);
        assert!(matches!(
            &q_wayland[0],
            InspRow::HeadingWithMeta("Network & Sockets", meta) if meta == "(1/6 shown)"
        ));
        let q_pipewire = build_network_card(Some(&detail), true, None, "pipewire", 90, &theme);
        assert!(matches!(
            &q_pipewire[0],
            InspRow::HeadingWithMeta("Network & Sockets", meta) if meta == "(1/6 shown)"
        ));
        let q_listen = build_network_card(Some(&detail), true, None, "listen", 90, &theme);
        assert!(matches!(
            &q_listen[0],
            InspRow::HeadingWithMeta("Network & Sockets", meta) if meta == "(3/6 shown)"
        ));

        // Unix-only process (no IP sockets) still renders Summary, UNIX rows, and `/` filtering.
        let mut unix_only = ProcessDetail::default();
        unix_only.unix_sockets = Some(3);
        unix_only.unix_socket_entries = serde_json::from_value(serde_json::json!([
            {
                "path": "/run/user/1000/wayland-0",
                "peer_path": null,
                "state": "Listen",
                "count": 1
            }
        ]))
        .expect("ProcessUnixSocket fixture");
        let u_rows = build_network_card(Some(&unix_only), true, None, "", 80, &theme);
        let u_texts: Vec<String> = u_rows.iter().map(row_text).collect();
        assert!(u_texts.iter().any(|t| t == "Summary: 3 Unix (1 named)"));
        assert!(
            u_texts
                .iter()
                .any(|t| t.contains("UNIX") && t.contains("wayland-0"))
        );
        let u_filtered = build_network_card(Some(&unix_only), true, None, "missing", 80, &theme);
        assert!(matches!(
            &u_filtered[0],
            InspRow::HeadingWithMeta("Network & Sockets", meta) if meta == "(0/1 shown)"
        ));

        // Over-cap (> 24) named Unix sockets are capped cleanly without crowding out TCP rows.
        let mut capped = ProcessDetail::default();
        capped.sockets = detail.sockets.clone();
        capped.unix_socket_entries = (0..27)
            .map(|i| {
                serde_json::from_value(serde_json::json!({
                    "path": format!("/tmp/svc-{i}.sock"),
                    "peer_path": null,
                    "state": "Listen",
                    "count": 1
                }))
                .expect("ProcessUnixSocket fixture")
            })
            .collect();
        capped.unix_sockets = Some(27);
        let cap_rows = build_network_card(Some(&capped), true, None, "", 80, &theme);
        let cap_texts: Vec<String> = cap_rows.iter().map(row_text).collect();
        assert!(
            cap_texts
                .iter()
                .any(|t| t.contains("TCP ") && t.contains("127.0.0.1:8080")),
            "TCP row must remain visible: {cap_texts:?}"
        );
        assert!(
            cap_texts
                .iter()
                .any(|t| t.contains("... +3 more Unix sockets")),
            "expected Unix cap marker: {cap_texts:?}"
        );
        assert_eq!(
            cap_texts.iter().filter(|t| t.starts_with("  UNIX")).count(),
            24
        );

        // Emoji presentation (U+FE0F) and halfwidth katakana dakuten/handakuten (U+FF9E/U+FF9F)
        // never push `(×4)` past `full_w` when rendered by ratatui.
        for path in [
            "/tmp/❤\u{fe0f}❤\u{fe0f}❤\u{fe0f}❤\u{fe0f}/s.sock",
            "/tmp/ｶﾞｷﾞｸﾞｹﾞｺﾞﾊﾟﾋﾟ/s.sock",
        ] {
            let mut uni_detail = ProcessDetail::default();
            uni_detail.unix_sockets = Some(4);
            uni_detail.unix_socket_entries = serde_json::from_value(serde_json::json!([
                {
                    "path": path,
                    "peer_path": null,
                    "state": "Established",
                    "count": 4
                }
            ]))
            .expect("ProcessUnixSocket fixture");
            let full_w = 38usize;
            let u_rows = build_network_card(Some(&uni_detail), true, None, "", full_w, &theme);
            let row = u_rows
                .iter()
                .find(|r| matches!(r, InspRow::Spans(_)) && row_text(r).contains("UNIX"))
                .expect("expected UNIX row");
            let txt = row_text(row);
            assert!(
                txt.ends_with(" (×4)"),
                "expected multiplicity preserved for {path:?}: {txt:?}"
            );
            assert!(
                display_width(&txt) <= full_w,
                "row exceeded full_w={full_w} ({} cols) for {path:?}: {txt:?}",
                display_width(&txt)
            );
            let mut buf = Buffer::empty(Rect::new(0, 0, full_w as u16, 1));
            let mut anims = BarAnimations::new();
            draw_insp_row(
                &mut buf,
                0,
                0,
                full_w,
                row,
                &mut anims,
                Instant::now(),
                &theme,
            );
            let rendered: String = (0..full_w as u16).map(|x| buf[(x, 0)].symbol()).collect();
            assert!(
                rendered.trim_end().ends_with("(×4)"),
                "ratatui clipped (×4) for {path:?} at width {full_w}: {rendered:?}"
            );
        }
    }

    #[test]
    fn inspector_cpu_and_lineage_cards_scale_for_solaris_and_irix_modes() {
        let theme = Theme::from_id(crate::ui::theme::ThemeId::CatppuccinMocha, false);
        let parent = mk_proc(100, 1, "builder", 287.0, 2048, 0.0);
        let child = mk_proc(101, 100, "rustc", 96.0, 1024, 0.0);
        let procs = vec![parent.clone(), child];

        let mut hist = InspectedHistory::new();
        hist.reset(Some((parent.pid, parent.start_id)));
        hist.push_proc(&mk_proc(100, 1, "builder", 96.0, 2048, 0.0));
        hist.push_proc(&parent);

        // Default Solaris mode on 12 logical cores: bar & readout reflect total CPU + core equiv.
        let solaris_rows = build_cpu_card(&parent, None, Some(&hist), 12, false, &theme);
        let solaris_bar = solaris_rows.iter().find_map(|r| match r {
            InspRow::BarKv {
                label: "CPU",
                pct,
                text,
                ..
            } => Some((*pct, text.clone())),
            _ => None,
        });
        let (sol_pct, sol_text) = solaris_bar.expect("missing Solaris CPU bar row");
        assert!((sol_pct - (287.0 / 12.0)).abs() < 1e-3);
        assert_eq!(sol_text, "23.9% (2.87/12c)");
        let sol_trend: String = solaris_rows
            .iter()
            .find_map(|r| match r {
                InspRow::TrendKv { peak_text, .. } => Some(peak_text.clone()),
                _ => None,
            })
            .expect("missing Solaris Trend row");
        assert_eq!(sol_trend, "pk 23.9% (2.87c)");

        // Irix mode keeps GlowBar scaled to total CPU (23.9%) while displaying ceiling context.
        let irix_rows = build_cpu_card(&parent, None, Some(&hist), 12, true, &theme);
        let irix_bar = irix_rows.iter().find_map(|r| match r {
            InspRow::BarKv {
                label: "CPU",
                pct,
                text,
                ..
            } => Some((*pct, text.clone())),
            _ => None,
        });
        let (irix_pct, irix_text) = irix_bar.expect("missing Irix CPU bar row");
        assert!((irix_pct - (287.0 / 12.0)).abs() < 1e-3);
        assert_eq!(irix_text, "287.0% / 1200% (23.9%)");
        let irix_trend: String = irix_rows
            .iter()
            .find_map(|r| match r {
                InspRow::TrendKv { peak_text, .. } => Some(peak_text.clone()),
                _ => None,
            })
            .expect("missing Irix Trend row");
        assert_eq!(irix_trend, "pk 287.0% / 1200%");

        // Lineage subtree (287 + 96 = 383% raw -> 31.9% total on 12 cores) and child (96% -> 8.0%).
        let lin_sol = build_lineage_card(&parent, &procs, 90, 12, false, &theme);
        assert!(lin_sol.iter().any(|r| matches!(
            r,
            InspRow::Kv { label: "Subtree", value, .. } if value.contains("31.9% CPU")
        )));
        assert!(lin_sol.iter().any(|r| matches!(
            r,
            InspRow::Text { text, .. } if text.contains("rustc") && text.contains("8.0%")
        )));

        let lin_irix = build_lineage_card(&parent, &procs, 90, 12, true, &theme);
        assert!(lin_irix.iter().any(|r| matches!(
            r,
            InspRow::Kv { label: "Subtree", value, .. } if value.contains("383.0% CPU")
        )));
        assert!(lin_irix.iter().any(|r| matches!(
            r,
            InspRow::Text { text, .. } if text.contains("rustc") && text.contains("96.0%")
        )));
    }

    #[test]
    fn inspector_network_card_renders_diag_metrics_header_and_empty_states() {
        let theme = Theme::from_id(crate::ui::theme::ThemeId::CatppuccinMocha, false);
        let row_text = |r: &InspRow| -> String {
            match r {
                InspRow::Heading(h) => (*h).to_string(),
                InspRow::HeadingWithMeta(h, m) => format!("{h} {m}"),
                InspRow::Kv { label, value, .. } => format!("{label}: {value}"),
                InspRow::Text { text, .. } => text.clone(),
                InspRow::Spans(spans) => spans.iter().map(|(s, _)| s.as_str()).collect(),
                InspRow::TrendKv {
                    label, peak_text, ..
                } => format!("{label}: {peak_text}"),
                _ => String::new(),
            }
        };

        // Unavailable detail once resolved vs loading (unresolved).
        assert!(build_network_card(None, false, None, "", 90, &theme).is_empty());
        let unavail = build_network_card(None, true, None, "", 90, &theme);
        assert!(matches!(
            &unavail[0],
            InspRow::HeadingWithMeta("Network & Sockets", meta) if meta == "(unavailable)"
        ));

        // Restricted vs 0 open vs legacy None readability.
        let mut restricted = ProcessDetail::default();
        restricted.sockets_readable = Some(false);
        let r_rows = build_network_card(Some(&restricted), true, None, "", 90, &theme);
        assert!(matches!(
            &r_rows[0],
            InspRow::HeadingWithMeta("Network & Sockets", meta) if meta == "(restricted)"
        ));

        let mut zero_open = ProcessDetail::default();
        zero_open.sockets_readable = Some(true);
        let z_rows = build_network_card(Some(&zero_open), true, None, "", 90, &theme);
        assert!(matches!(
            &z_rows[0],
            InspRow::HeadingWithMeta("Network & Sockets", meta) if meta == "(0 open)"
        ));

        let legacy_empty = ProcessDetail::default();
        assert!(build_network_card(Some(&legacy_empty), true, None, "", 90, &theme).is_empty());

        // Live TCP diag metrics, rate, trend, totals, health, and width-adaptive inline suffixes.
        let mut detail = ProcessDetail::default();
        detail.pid = 700;
        detail.start_id = 7000;
        detail.sockets_readable = Some(true);
        detail.sockets = serde_json::from_value(serde_json::json!([
            {
                "protocol": "Tcp",
                "local_addr": "10.0.0.2",
                "local_port": 51000,
                "remote_addr": "10.0.0.1",
                "remote_port": 443,
                "state": "Established",
                "bytes_sent": 1024,
                "bytes_received": 4096,
                "rtt_us": 8500,
                "retransmits": 2,
                "recv_queue_bytes": 16,
                "send_queue_bytes": 32
            },
            {
                "protocol": "Tcp",
                "local_addr": "10.0.0.2",
                "local_port": 51001,
                "remote_addr": "10.0.0.9",
                "remote_port": 443,
                "state": "Established",
                "bytes_sent": 2048,
                "bytes_received": 8192,
                "rtt_us": 120000,
                "retransmits": 0,
                "recv_queue_bytes": 0,
                "send_queue_bytes": 0
            }
        ]))
        .expect("ProcessSocket fixture");

        let t0 = Instant::now();
        let mut hist = InspectedHistory::new();
        hist.reset(Some((700, 7000)));
        hist.push_detail(&detail, t0);
        let mut detail2 = detail.clone();
        detail2.sockets = serde_json::from_value(serde_json::json!([
            {
                "protocol": "Tcp",
                "local_addr": "10.0.0.2",
                "local_port": 51000,
                "remote_addr": "10.0.0.1",
                "remote_port": 443,
                "state": "Established",
                "bytes_sent": 2024,
                "bytes_received": 6096,
                "rtt_us": 8500,
                "retransmits": 2,
                "recv_queue_bytes": 16,
                "send_queue_bytes": 32
            },
            {
                "protocol": "Tcp",
                "local_addr": "10.0.0.2",
                "local_port": 51001,
                "remote_addr": "10.0.0.9",
                "remote_port": 443,
                "state": "Established",
                "bytes_sent": 2048,
                "bytes_received": 8192,
                "rtt_us": 120000,
                "retransmits": 0,
                "recv_queue_bytes": 0,
                "send_queue_bytes": 0
            }
        ]))
        .expect("ProcessSocket fixture");
        hist.push_detail(&detail2, t0 + std::time::Duration::from_secs(1));
        hist.push_detail(&detail2, t0 + std::time::Duration::from_secs(2));

        let wide_rows = build_network_card(Some(&detail2), true, Some(&hist), "", 110, &theme);
        let wide_texts: Vec<String> = wide_rows.iter().map(row_text).collect();
        assert!(
            wide_texts
                .iter()
                .any(|t| t.contains("TCP Rate") && t.contains("TX ") && t.contains("RX ")),
            "missing TCP Rate row: {wide_texts:?}"
        );
        assert!(
            wide_texts
                .iter()
                .any(|t| t.starts_with("Trend:") && t.contains("pk ")),
            "missing Trend row: {wide_texts:?}"
        );
        assert!(
            wide_texts
                .iter()
                .any(|t| t.contains("TCP Totals") && t.contains("TX ") && t.contains("RX ")),
            "missing TCP Totals row: {wide_texts:?}"
        );
        assert!(
            wide_texts.iter().any(|t| t.contains("TCP Health")
                && t.contains("RTT 8.5ms–120ms")
                && t.contains("2 retrans")
                && t.contains("Q RX 16B TX 32B")),
            "missing TCP Health row: {wide_texts:?}"
        );
        assert!(
            wide_texts.iter().any(|t| t.contains("↑")
                && t.contains("↓")
                && t.contains("8.5ms")
                && t.contains("r2")),
            "missing inline socket metrics: {wide_texts:?}"
        );
        for t in &wide_texts {
            assert!(
                display_width(t) <= 110,
                "wide row exceeded 110 cols ({}): {t:?}",
                display_width(t)
            );
        }

        // Narrow width drops inline suffix cleanly while preserving endpoint.
        let narrow_rows = build_network_card(Some(&detail2), true, Some(&hist), "", 60, &theme);
        let narrow_texts: Vec<String> = narrow_rows.iter().map(row_text).collect();
        assert!(
            narrow_texts
                .iter()
                .any(|t| t.contains("10.0.0.2:51000") && !t.contains(" r2")),
            "expected narrow width to omit inline suffix: {narrow_texts:?}"
        );

        // Queue-only fallback when no RTT/retransmits exist.
        let mut q_only = ProcessDetail::default();
        q_only.sockets_readable = Some(true);
        q_only.sockets = serde_json::from_value(serde_json::json!([
            {
                "protocol": "Udp",
                "local_addr": "127.0.0.1",
                "local_port": 5353,
                "remote_addr": null,
                "remote_port": null,
                "state": "Bound",
                "recv_queue_bytes": 128,
                "send_queue_bytes": 64
            }
        ]))
        .expect("ProcessSocket fixture");
        let q_texts: Vec<String> = build_network_card(Some(&q_only), true, None, "", 90, &theme)
            .iter()
            .map(row_text)
            .collect();
        assert!(
            q_texts
                .iter()
                .any(|t| t.contains("Queues") && t.contains("RX 128 B") && t.contains("TX 64 B")),
            "missing Queues fallback row: {q_texts:?}"
        );
        assert!(
            q_texts.iter().any(|t| t.contains("Q 128B/64B")),
            "missing inline Q suffix: {q_texts:?}"
        );

        // Above-the-fold Inspector header summary helper (stale positive rates never mask empty/error states).
        let mut stale_hist = InspectedHistory::new();
        stale_hist.net_tx_bytes_per_sec = Some(1024.0);
        stale_hist.net_rx_bytes_per_sec = Some(2048.0);
        let hdr_active: String =
            build_inspector_net_header(Some(&detail2), true, Some(&hist), &theme)
                .into_iter()
                .map(|(s, _)| s)
                .collect();
        assert!(hdr_active.contains("net ") && hdr_active.contains("TCP"));
        let hdr_live: String =
            build_inspector_net_header(Some(&detail2), true, Some(&stale_hist), &theme)
                .into_iter()
                .map(|(s, _)| s)
                .collect();
        assert!(
            hdr_live.contains("net ↑") && hdr_live.contains("↓"),
            "expected live header rate when sockets exist: {hdr_live:?}"
        );
        let hdr_rest: String =
            build_inspector_net_header(Some(&restricted), true, Some(&stale_hist), &theme)
                .into_iter()
                .map(|(s, _)| s)
                .collect();
        assert_eq!(hdr_rest, "  net restricted");
        let hdr_unavail: String = build_inspector_net_header(None, true, Some(&stale_hist), &theme)
            .into_iter()
            .map(|(s, _)| s)
            .collect();
        assert_eq!(hdr_unavail, "  net unavailable");
        let hdr_zero: String =
            build_inspector_net_header(Some(&zero_open), true, Some(&stale_hist), &theme)
                .into_iter()
                .map(|(s, _)| s)
                .collect();
        assert_eq!(hdr_zero, "  net 0 sock");
    }
}

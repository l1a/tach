// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Detailed GPU/NPU tab (`3`): per-GPU utilization/VRAM waves, per-engine breakdown, live NPU
//! utilization wave, clocks, power, D3cold, and Battery telemetry.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;
use retch_sysinfo::{
    GpuEngineKind, GpuLiveSnapshot, GpuProcessKind, GpuProcessSnapshot, NpuLiveSnapshot,
    ProcessSnapshot,
};

use crate::collector::TelemetryState;
use crate::format::{
    format_battery_state, format_bytes, format_bytes_compact, format_duration, format_freq_mhz,
    format_pct, format_temp, format_watts, graph_horizon_secs, scale_proc_cpu_pct,
    truncate_ellipsis,
};
use crate::history::{effective_gpu_util_pct, gpu_identity_key};
use crate::ui::theme::{GradientRamp, Theme};
use crate::ui::widgets::braille_wave::BrailleWavePanel;
use crate::ui::widgets::chrome::{
    draw_section_header, draw_section_header_full, draw_vertical_scrollbar, format_scroll_badge,
};
use crate::ui::widgets::glow_bar::{BarAnimations, GlowBar};

/// Aggregated per-PID GPU utilization and memory across all non-suspended adapters.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct PidGpuSummary {
    pub util_pct: Option<f32>,
    pub mem_bytes: Option<u64>,
}

/// Summarizes live GPU usage per PID across non-suspended adapters (`max` util, summed VRAM).
pub(crate) fn build_pid_gpu_summary(gpus: &[GpuLiveSnapshot]) -> HashMap<u32, PidGpuSummary> {
    let mut map: HashMap<u32, PidGpuSummary> = HashMap::new();
    for gpu in gpus {
        if gpu.suspended {
            continue;
        }
        for gp in &gpu.processes {
            let entry = map.entry(gp.pid).or_default();
            if let Some(u) = gp.util_pct.filter(|v| v.is_finite()) {
                entry.util_pct = Some(entry.util_pct.map_or(u, |cur| cur.max(u)));
            }
            if let Some(m) = gp.mem_bytes {
                entry.mem_bytes = Some(entry.mem_bytes.unwrap_or(0).saturating_add(m));
            }
        }
    }
    map
}

/// Compact context-kind label used in the `GPU Processes` table and Inspector.
pub(crate) fn format_gpu_proc_kind(kind: GpuProcessKind) -> &'static str {
    match kind {
        GpuProcessKind::Graphics => "Gfx",
        GpuProcessKind::Compute => "Comp",
        GpuProcessKind::GraphicsAndCompute => "Both",
        _ => "--",
    }
}

/// Supported sort columns for the `GPU Processes` table on tab `3 GPU/NPU`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GpuProcSort {
    #[default]
    Gpu,
    Vram,
    Cpu,
    Pid,
    Name,
}

impl GpuProcSort {
    /// Steps forward across sort columns.
    pub const fn next(self) -> Self {
        match self {
            Self::Gpu => Self::Vram,
            Self::Vram => Self::Cpu,
            Self::Cpu => Self::Pid,
            Self::Pid => Self::Name,
            Self::Name => Self::Gpu,
        }
    }

    /// Steps backward across sort columns.
    pub const fn prev(self) -> Self {
        match self {
            Self::Gpu => Self::Name,
            Self::Vram => Self::Gpu,
            Self::Cpu => Self::Vram,
            Self::Pid => Self::Cpu,
            Self::Name => Self::Pid,
        }
    }

    /// Short header badge label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Gpu => "GPU%",
            Self::Vram => "VRAM",
            Self::Cpu => "CPU%",
            Self::Pid => "PID",
            Self::Name => "NAME",
        }
    }

    /// Natural default sort direction (`true` = descending).
    pub const fn default_descending(self) -> bool {
        !matches!(self, Self::Pid | Self::Name)
    }
}

/// Interactive scroll, selection, sort, and hitbox state for `3 GPU/NPU`.
#[derive(Debug, Clone)]
pub struct GpuUiState {
    pub sort: GpuProcSort,
    pub descending: bool,
    pub selected: usize,
    pub scroll: usize,
    pub selected_pid: Option<(usize, u32)>,
    pub table_area: Rect,
    pub header_row: u16,
    pub total_rows: usize,
    pub visible_rows: usize,
    pub multi_gpu: bool,
    pub show_cpu_col: bool,
    pub seen_gpu_procs: bool,
}

impl Default for GpuUiState {
    fn default() -> Self {
        Self {
            sort: GpuProcSort::Gpu,
            descending: true,
            selected: 0,
            scroll: 0,
            selected_pid: None,
            table_area: Rect::default(),
            header_row: 0,
            total_rows: 0,
            visible_rows: 0,
            multi_gpu: false,
            show_cpu_col: false,
            seen_gpu_procs: false,
        }
    }
}

impl GpuUiState {
    /// Selects `col` (reversing direction if already active) and resets selection to the top.
    pub fn select_sort(&mut self, col: GpuProcSort) {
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

    /// Cycles to the next sort column with its default direction.
    pub fn cycle_sort(&mut self) {
        self.sort = self.sort.next();
        self.descending = self.sort.default_descending();
        self.selected = 0;
        self.scroll = 0;
        self.selected_pid = None;
    }

    /// Cycles to the previous sort column with its default direction.
    pub fn cycle_sort_prev(&mut self) {
        self.sort = self.sort.prev();
        self.descending = self.sort.default_descending();
        self.selected = 0;
        self.scroll = 0;
        self.selected_pid = None;
    }

    /// Reverses the active sort direction.
    pub fn toggle_sort_order(&mut self) {
        self.descending = !self.descending;
        self.selected = 0;
        self.scroll = 0;
        self.selected_pid = None;
    }

    /// Returns `true` when at least one GPU process row is present.
    pub fn has_processes(&self) -> bool {
        self.total_rows > 0
    }

    /// Returns `true` when the `GPU Processes` table overflows its viewport.
    pub fn overflows(&self) -> bool {
        self.visible_rows > 0 && self.total_rows > self.visible_rows
    }
}

/// Joined view row pairing a [`GpuProcessSnapshot`] with its host [`ProcessSnapshot`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct GpuProcRow<'a> {
    pub gpu_idx: usize,
    pub gpu_proc: &'a GpuProcessSnapshot,
    pub proc_info: Option<&'a ProcessSnapshot>,
}

/// Builds sorted GPU process rows across active adapters (and runtime-suspended integrated GPUs)
/// joined with `procs`. Discrete D3cold adapters remain excluded.
pub(crate) fn build_gpu_proc_rows<'a>(
    gpus: &'a [GpuLiveSnapshot],
    procs: &'a [ProcessSnapshot],
    static_gpus: &[retch_sysinfo::GpuInfo],
    ui: &GpuUiState,
) -> Vec<GpuProcRow<'a>> {
    let by_pid: HashMap<u32, &'a ProcessSnapshot> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut rows = Vec::new();
    for (gpu_idx, gpu) in gpus.iter().enumerate() {
        if gpu.suspended && !is_integrated_gpu(gpu, static_gpus) {
            continue;
        }
        for gp in &gpu.processes {
            rows.push(GpuProcRow {
                gpu_idx,
                gpu_proc: gp,
                proc_info: by_pid.get(&gp.pid).copied(),
            });
        }
    }
    rows.sort_by(|a, b| compare_gpu_proc_rows(a, b, ui.sort, ui.descending));
    rows
}

fn compare_gpu_proc_rows(
    a: &GpuProcRow<'_>,
    b: &GpuProcRow<'_>,
    col: GpuProcSort,
    desc: bool,
) -> Ordering {
    let ord = match col {
        GpuProcSort::Gpu => {
            let ua = a
                .gpu_proc
                .util_pct
                .filter(|v| v.is_finite())
                .unwrap_or(-1.0);
            let ub = b
                .gpu_proc
                .util_pct
                .filter(|v| v.is_finite())
                .unwrap_or(-1.0);
            ua.total_cmp(&ub).then_with(|| {
                a.gpu_proc
                    .mem_bytes
                    .unwrap_or(0)
                    .cmp(&b.gpu_proc.mem_bytes.unwrap_or(0))
            })
        }
        GpuProcSort::Vram => a
            .gpu_proc
            .mem_bytes
            .unwrap_or(0)
            .cmp(&b.gpu_proc.mem_bytes.unwrap_or(0))
            .then_with(|| {
                let ua = a
                    .gpu_proc
                    .util_pct
                    .filter(|v| v.is_finite())
                    .unwrap_or(-1.0);
                let ub = b
                    .gpu_proc
                    .util_pct
                    .filter(|v| v.is_finite())
                    .unwrap_or(-1.0);
                ua.total_cmp(&ub)
            }),
        GpuProcSort::Cpu => {
            let ca = a.proc_info.map(|p| p.cpu_pct).unwrap_or(-1.0);
            let cb = b.proc_info.map(|p| p.cpu_pct).unwrap_or(-1.0);
            ca.total_cmp(&cb)
        }
        GpuProcSort::Pid => a.gpu_proc.pid.cmp(&b.gpu_proc.pid),
        GpuProcSort::Name => {
            let na = a
                .proc_info
                .map(|p| p.name.to_ascii_lowercase())
                .unwrap_or_default();
            let nb = b
                .proc_info
                .map(|p| p.name.to_ascii_lowercase())
                .unwrap_or_default();
            na.cmp(&nb)
        }
    };
    let ord = if desc { ord.reverse() } else { ord };
    ord.then_with(|| a.gpu_proc.pid.cmp(&b.gpu_proc.pid))
        .then_with(|| a.gpu_idx.cmp(&b.gpu_idx))
}

/// Returns the PID of the currently selected GPU process row, if any.
pub(crate) fn selected_gpu_proc_pid(
    gpus: &[GpuLiveSnapshot],
    procs: &[ProcessSnapshot],
    static_gpus: &[retch_sysinfo::GpuInfo],
    ui: &GpuUiState,
) -> Option<u32> {
    let rows = build_gpu_proc_rows(gpus, procs, static_gpus, ui);
    if rows.is_empty() {
        return None;
    }
    if let Some((g_idx, pid)) = ui.selected_pid
        && let Some(row) = rows
            .iter()
            .find(|r| r.gpu_idx == g_idx && r.gpu_proc.pid == pid)
    {
        return Some(row.gpu_proc.pid);
    }
    rows.get(ui.selected.min(rows.len() - 1))
        .map(|r| r.gpu_proc.pid)
}

/// Maps a clicked X column on the `GPU Processes` header row to a [`GpuProcSort`].
pub(crate) fn gpu_header_click_sort(
    x: u16,
    area_x: u16,
    multi_gpu: bool,
    show_cpu_col: bool,
) -> Option<GpuProcSort> {
    let rel = x.checked_sub(area_x)?;
    // Layout: " " (1) + PID (7) + " " (1) + USER (10) + " " (1)
    //         [+ GPU (4) + " " (1)] + TYPE (4) + " " (1)
    //         + GPU% (6) + " " (1) + VRAM (7) + " " (1)
    //         [+ CPU% (6) + " " (1)] + " " (1) + COMMAND
    if rel <= 8 {
        return Some(GpuProcSort::Pid);
    }
    if rel <= 19 {
        return None; // USER column is display-only
    }
    let mut cur = 20u16;
    if multi_gpu {
        // 4-char GPU col + 1-char gap
        if rel < cur + 5 {
            return None;
        }
        cur += 5;
    }
    // TYPE (4) + gap (1)
    if rel < cur + 5 {
        return None;
    }
    cur += 5;
    // GPU% (6) + gap (1)
    if rel < cur + 7 {
        return Some(GpuProcSort::Gpu);
    }
    cur += 7;
    // VRAM (7) + gap (1)
    if rel < cur + 8 {
        return Some(GpuProcSort::Vram);
    }
    cur += 8;
    if show_cpu_col {
        // CPU% (6) + gap (1)
        if rel < cur + 7 {
            return Some(GpuProcSort::Cpu);
        }
    }
    Some(GpuProcSort::Name)
}

/// Splits `3 GPU/NPU` vertical height into `(gpu_cards_h, gpu_procs_h, npu_h, bat_h)`.
pub(crate) fn gpu_tab_layout_heights(
    area_h: u16,
    gpu_count: usize,
    has_live_npu: bool,
    has_static_npu: bool,
    has_battery: bool,
    gpu_proc_count: usize,
) -> (u16, u16, u16, u16) {
    let bat_h = if has_battery { 2u16 } else { 0u16 };
    let avail = area_h.saturating_sub(bat_h);
    let npu_h = if has_live_npu {
        if gpu_count == 0 {
            avail.saturating_sub(3).max(5).min(avail)
        } else if gpu_proc_count > 0 {
            (avail / 4).clamp(5, 7).min(avail.saturating_sub(5))
        } else {
            (avail / 3).clamp(5, 9).min(avail.saturating_sub(5))
        }
    } else if has_static_npu {
        2u16.min(avail.saturating_sub(4))
    } else {
        0u16
    };
    let rem = area_h.saturating_sub(bat_h + npu_h);
    let min_cards_h = (gpu_count.min(3) as u16) * 6;
    let gpu_procs_h = if gpu_proc_count > 0 && gpu_count > 0 && rem >= min_cards_h + 4 {
        let desired = (rem / 3).clamp(6, 10);
        desired.min(rem - min_cards_h)
    } else {
        0
    };
    let gpu_cards_h = rem.saturating_sub(gpu_procs_h);
    (gpu_cards_h, gpu_procs_h, npu_h, bat_h)
}

/// Returns balanced `(cols, rows)` for a multi-column GPU engine bar grid with no row cap.
pub(crate) fn gpu_engine_grid_dims(width: u16, engine_count: usize) -> (usize, usize) {
    if engine_count == 0 {
        return (1, 0);
    }
    const MIN_COL_W: usize = 24;
    let max_cols = (usize::from(width) / MIN_COL_W).clamp(1, 5);
    let rows = engine_count.div_ceil(max_cols);
    let cols = engine_count.div_ceil(rows);
    (cols, rows)
}

/// Computes `(engine_h, show_divider)` for a GPU card body, dropping the divider before any
/// engine row so engines never collapse to an inline text summary.
pub(crate) fn gpu_card_engine_height(body_w: u16, body_h: u16, engine_count: usize) -> (u16, bool) {
    if engine_count == 0 || body_h < 3 {
        return (0, false);
    }
    let needed = gpu_engine_grid_dims(body_w, engine_count).1 as u16;
    const MIN_TOP_BODY_H: u16 = 2;
    if body_h >= needed.saturating_add(1).saturating_add(MIN_TOP_BODY_H) {
        (needed + 1, true)
    } else if body_h >= needed.saturating_add(MIN_TOP_BODY_H) {
        (needed, false)
    } else {
        (body_h.saturating_sub(MIN_TOP_BODY_H), false)
    }
}

/// Allocates vertical heights across GPU cards in four tiers:
/// 1. Full engine grids with divider rows plus evenly shared wave height.
/// 2. Full engine grids without divider rows, awarding leftover rows as dividers to denser cards.
/// 3. Minimum 3-row cards (header + 2 top body rows), allocating leftover rows to the largest
///    remaining engine deficits first.
/// 4. Even split fallback when `total_h < 3 * n`, awarding remainders to denser cards first.
pub(crate) fn gpu_card_slot_heights(total_h: u16, needed_eng_rows: &[u16]) -> Vec<u16> {
    if needed_eng_rows.is_empty() {
        return Vec::new();
    }
    let n = needed_eng_rows.len();
    let total = usize::from(total_h);
    let mut dense_order: Vec<usize> = (0..n).collect();
    dense_order.sort_by(|&a, &b| {
        needed_eng_rows[b]
            .cmp(&needed_eng_rows[a])
            .then_with(|| a.cmp(&b))
    });

    let full_no_div: Vec<usize> = needed_eng_rows
        .iter()
        .map(|&r| 3 + usize::from(r))
        .collect();
    let full_with_div: Vec<usize> = needed_eng_rows
        .iter()
        .map(|&r| 3 + if r > 0 { usize::from(r) + 1 } else { 0 })
        .collect();
    let sum_no_div: usize = full_no_div.iter().sum();
    let sum_with_div: usize = full_with_div.iter().sum();

    let heights: Vec<usize> = if total >= sum_with_div {
        let wave_pool = total - sum_with_div;
        let per_card = wave_pool / n;
        let rem = wave_pool % n;
        let mut h: Vec<usize> = full_with_div.iter().map(|&b| b + per_card).collect();
        for idx in dense_order.into_iter().take(rem) {
            h[idx] += 1;
        }
        h
    } else if total >= sum_no_div {
        let leftover = total - sum_no_div;
        let mut h = full_no_div;
        for idx in dense_order
            .into_iter()
            .filter(|&i| needed_eng_rows[i] > 0)
            .take(leftover)
        {
            h[idx] += 1;
        }
        h
    } else if total >= 3 * n {
        let mut leftover = total - 3 * n;
        let mut h = vec![3usize; n];
        let mut deficits: Vec<usize> = needed_eng_rows.iter().map(|&r| usize::from(r)).collect();
        while leftover > 0 {
            let Some(idx) =
                (0..n).max_by(|&a, &b| deficits[a].cmp(&deficits[b]).then_with(|| b.cmp(&a)))
            else {
                break;
            };
            h[idx] += 1;
            deficits[idx] = deficits[idx].saturating_sub(1);
            leftover -= 1;
        }
        h
    } else {
        let per_card = total / n;
        let rem = total % n;
        let mut h = vec![per_card; n];
        for idx in dense_order.into_iter().take(rem) {
            h[idx] += 1;
        }
        h
    };
    heights.into_iter().map(|h| h as u16).collect()
}

/// Lightweight internal view row mapped from `retch_sysinfo::GpuEngineSnapshot`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EngineRow<'a> {
    pub name: &'a str,
    pub kind: GpuEngineKind,
    pub util_pct: f32,
}

pub(crate) fn engine_ramp(kind: GpuEngineKind, theme: &Theme) -> GradientRamp {
    match kind {
        GpuEngineKind::Graphics | GpuEngineKind::Tiler => theme.gpu_ramp,
        GpuEngineKind::Compute => theme.accent_ramp,
        GpuEngineKind::Copy => theme.disk_r_ramp,
        GpuEngineKind::Video | GpuEngineKind::VideoDecode => theme.net_rx_ramp,
        GpuEngineKind::VideoEncode | GpuEngineKind::VideoEnhance | GpuEngineKind::Jpeg => {
            theme.net_tx_ramp
        }
        _ => theme.good_ramp,
    }
}

/// Renders the `3 GPU/NPU` deep-dive view.
#[allow(clippy::too_many_arguments)]
pub fn render(
    buf: &mut Buffer,
    area: Rect,
    state: &TelemetryState,
    scroll_frac: f64,
    irix_mode: bool,
    gpu_ui: &mut GpuUiState,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    if area.width < 12 || area.height < 6 {
        gpu_ui.table_area = Rect::default();
        gpu_ui.header_row = 0;
        gpu_ui.total_rows = 0;
        gpu_ui.visible_rows = 0;
        return;
    }

    let gpus = state.snapshot.gpus.as_deref().unwrap_or(&[]);
    let procs = state.snapshot.processes.as_deref().unwrap_or(&[]);
    let live_npus = state.snapshot.npus.as_deref().unwrap_or(&[]);
    let has_static_npu = live_npus.is_empty() && !state.static_hw.npus.is_empty();
    let gpu_proc_rows = build_gpu_proc_rows(gpus, procs, &state.static_hw.gpus, gpu_ui);
    if gpus.is_empty() {
        gpu_ui.seen_gpu_procs = false;
    } else if !gpu_proc_rows.is_empty() {
        gpu_ui.seen_gpu_procs = true;
    }
    gpu_ui.total_rows = gpu_proc_rows.len();
    let layout_proc_count = if !gpu_proc_rows.is_empty() {
        gpu_proc_rows.len()
    } else if gpu_ui.seen_gpu_procs {
        1
    } else {
        0
    };
    let (gpu_h, gpu_procs_h, npu_h, bat_h) = gpu_tab_layout_heights(
        area.height,
        gpus.len(),
        !live_npus.is_empty(),
        has_static_npu,
        state.snapshot.battery.is_some(),
        layout_proc_count,
    );
    let gpu_area = Rect::new(area.x, area.y, area.width, gpu_h);

    if gpus.is_empty() {
        if gpu_area.height >= 1 {
            draw_section_header(
                buf,
                Rect::new(gpu_area.x, gpu_area.y, gpu_area.width, 1),
                "GPU",
                "none detected",
                theme.gpu,
                theme,
            );
        }
        if gpu_area.height >= 3 {
            buf.set_string(
                gpu_area.x + 2,
                gpu_area.y + 2,
                truncate_ellipsis(
                    "No live GPU telemetry reported on this host.",
                    gpu_area.width.saturating_sub(3) as usize,
                ),
                Style::default().fg(theme.fg_muted),
            );
        }
    } else {
        let count = gpus.len().min(3);
        let needed_eng_rows: Vec<u16> = gpus
            .iter()
            .take(count)
            .enumerate()
            .map(|(i, gpu)| {
                let key = gpu_identity_key(i, gpu.card_id.as_deref(), &gpu.name);
                let known = state
                    .history
                    .gpu_known_engines
                    .get(&key)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let eng_count = resolve_gpu_engines(gpu, known).len();
                gpu_engine_grid_dims(gpu_area.width, eng_count).1 as u16
            })
            .collect();
        let slot_heights = gpu_card_slot_heights(gpu_area.height, &needed_eng_rows);
        let mut y = gpu_area.y;
        for (i, (gpu, slot_h)) in gpus.iter().take(count).zip(slot_heights).enumerate() {
            let h = slot_h.min(gpu_area.bottom().saturating_sub(y));
            if h == 0 {
                break;
            }
            let slot = Rect::new(gpu_area.x, y, gpu_area.width, h);
            render_gpu_card(buf, slot, i, gpu, state, scroll_frac, anims, now, theme);
            y = y.saturating_add(h);
        }
    }

    let gpu_procs_area = Rect::new(area.x, gpu_area.bottom(), area.width, gpu_procs_h);
    if gpu_procs_h >= 4 && !gpu_proc_rows.is_empty() {
        render_gpu_processes_table(
            buf,
            gpu_procs_area,
            &gpu_proc_rows,
            gpus.len() > 1,
            state.logical_cores(),
            irix_mode,
            gpu_ui,
            theme,
        );
    } else if gpu_procs_h >= 4 && gpu_ui.seen_gpu_procs {
        draw_section_header(
            buf,
            Rect::new(gpu_procs_area.x, gpu_procs_area.y, gpu_procs_area.width, 1),
            "GPU Processes",
            "0 active",
            theme.fg_dim,
            theme,
        );
        buf.set_string(
            gpu_procs_area.x + 2,
            gpu_procs_area.y + 2,
            truncate_ellipsis(
                "No active GPU processes.",
                gpu_procs_area.width.saturating_sub(3) as usize,
            ),
            Style::default().fg(theme.fg_muted),
        );
        gpu_ui.table_area = Rect::default();
        gpu_ui.header_row = 0;
        gpu_ui.visible_rows = 0;
    } else {
        gpu_ui.table_area = Rect::default();
        gpu_ui.header_row = 0;
        gpu_ui.visible_rows = 0;
    }

    let npu_area = Rect::new(area.x, gpu_procs_area.bottom(), area.width, npu_h);
    if !live_npus.is_empty() && npu_area.height >= 2 {
        render_npu_section(
            buf,
            npu_area,
            live_npus,
            state,
            scroll_frac,
            anims,
            now,
            theme,
        );
    } else if has_static_npu && npu_area.height >= 2 {
        draw_section_header(
            buf,
            Rect::new(npu_area.x, npu_area.y, npu_area.width, 1),
            "NPU",
            "no live counter",
            theme.fg_dim,
            theme,
        );
        buf.set_string(
            npu_area.x + 2,
            npu_area.y + 1,
            truncate_ellipsis(
                &state.static_hw.npus.join(", "),
                npu_area.width.saturating_sub(3) as usize,
            ),
            Style::default().fg(theme.fg_muted),
        );
    }

    if let Some(ref bat) = state.snapshot.battery
        && bat_h >= 2
    {
        let b_area = Rect::new(area.x, npu_area.bottom(), area.width, bat_h);
        let bat_color = if bat.percentage < 15.0 {
            theme.crit
        } else if bat.percentage < 30.0 {
            theme.warn
        } else {
            theme.good
        };
        draw_section_header(
            buf,
            Rect::new(b_area.x, b_area.y, b_area.width, 1),
            "Battery",
            "",
            bat_color,
            theme,
        );
        let mut bat_parts = vec![format!(
            "BAT: {:>5.1}% ({})",
            bat.percentage,
            format_battery_state(bat.state)
        )];
        if let Some(w) = bat.power_watts {
            bat_parts.push(format_watts(f64::from(w)));
        }
        if let Some(secs) = bat.time_remaining_secs {
            bat_parts.push(format!("ETA {}", format_duration(secs)));
        }
        if let Some(h) = bat.health_pct {
            bat_parts.push(format!("health {}", format_pct(h)));
        }
        if let Some(c) = bat.cycle_count {
            bat_parts.push(format!("{c} cycles"));
        }
        let line = bat_parts.join("  ");
        let style = if theme.no_color {
            Style::default()
        } else {
            Style::default().fg(bat_color)
        };
        buf.set_string(
            b_area.x + 2,
            b_area.y + 1,
            truncate_ellipsis(&line, b_area.width.saturating_sub(3) as usize),
            style,
        );
    }
}

/// Merges previously observed engines with the latest snapshot so the engines section keeps a
/// stable layout across runtime-suspend and `fdinfo` warm-up ticks.
pub(crate) fn resolve_gpu_engines<'a>(
    gpu: &'a retch_sysinfo::GpuLiveSnapshot,
    known: &'a [(String, GpuEngineKind)],
) -> Vec<EngineRow<'a>> {
    let mut rows: Vec<EngineRow<'a>> = Vec::with_capacity(known.len().max(gpu.engines.len()));
    for (name, kind) in known {
        let util_pct = if gpu.suspended {
            0.0
        } else {
            gpu.engines
                .iter()
                .find(|e| e.kind == *kind && e.name == *name)
                .map(|e| e.util_pct)
                .unwrap_or(0.0)
        };
        rows.push(EngineRow {
            name: name.as_str(),
            kind: *kind,
            util_pct,
        });
    }
    for e in &gpu.engines {
        if !rows.iter().any(|r| r.kind == e.kind && r.name == e.name) {
            rows.push(EngineRow {
                name: e.name.as_str(),
                kind: e.kind,
                util_pct: if gpu.suspended { 0.0 } else { e.util_pct },
            });
        }
    }
    rows.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.name.cmp(b.name)));
    rows
}

/// Returns the static hardware descriptor matching `gpu`, if detected.
pub(crate) fn find_static_gpu<'a>(
    gpu: &GpuLiveSnapshot,
    static_gpus: &'a [retch_sysinfo::GpuInfo],
) -> Option<&'a retch_sysinfo::GpuInfo> {
    static_gpus.iter().find(|s| s.name == gpu.name)
}

/// Returns `true` when `gpu` matches a static descriptor typed as `"Integrated"`.
pub(crate) fn is_integrated_gpu(
    gpu: &GpuLiveSnapshot,
    static_gpus: &[retch_sysinfo::GpuInfo],
) -> bool {
    find_static_gpu(gpu, static_gpus).and_then(|s| s.gpu_type.as_deref()) == Some("Integrated")
}

/// Returns the header badge for a runtime-suspended GPU (`[suspended]` for integrated
/// adapters, `[D3cold]` for discrete or unknown adapters).
pub(crate) fn gpu_suspended_badge(
    gpu: &GpuLiveSnapshot,
    static_gpus: &[retch_sysinfo::GpuInfo],
) -> &'static str {
    if is_integrated_gpu(gpu, static_gpus) {
        "[suspended]"
    } else {
        "[D3cold]"
    }
}

#[allow(clippy::too_many_arguments)]
fn render_gpu_card(
    buf: &mut Buffer,
    area: Rect,
    idx: usize,
    gpu: &retch_sysinfo::GpuLiveSnapshot,
    state: &TelemetryState,
    scroll_frac: f64,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    let mut right_parts = Vec::new();
    if gpu.suspended {
        right_parts.push(gpu_suspended_badge(gpu, &state.static_hw.gpus).to_string());
    }
    if let Some(vendor) = gpu.vendor.as_deref().filter(|v| !v.is_empty()) {
        right_parts.push(vendor.to_string());
    }
    if let Some(t) = gpu.temp_c {
        right_parts.push(format_temp(t));
    }
    if let Some(w) = gpu.power_watts {
        right_parts.push(format_watts(f64::from(w)));
    }
    let right = right_parts.join("  ");
    draw_section_header(
        buf,
        Rect::new(area.x, area.y, area.width, 1),
        &format!("GPU {idx}: {}", gpu.name),
        &right,
        if gpu.suspended {
            theme.fg_dim
        } else {
            theme.gpu
        },
        theme,
    );

    let body = Rect::new(
        area.x,
        area.y + 1,
        area.width,
        area.height.saturating_sub(1),
    );
    if body.height < 2 {
        return;
    }

    let key = gpu_identity_key(idx, gpu.card_id.as_deref(), &gpu.name);
    let known = state
        .history
        .gpu_known_engines
        .get(&key)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let engine_rows = resolve_gpu_engines(gpu, known);
    let (engine_h, show_engine_divider) =
        gpu_card_engine_height(body.width, body.height, engine_rows.len());

    let top_body = Rect::new(
        body.x,
        body.y,
        body.width,
        body.height.saturating_sub(engine_h),
    );

    let util_hist = state
        .history
        .gpu_util
        .get(&key)
        .map(|s| s.to_vec())
        .unwrap_or_default();
    let vram_hist = state
        .history
        .gpu_vram_pct
        .get(&key)
        .map(|s| s.to_vec())
        .unwrap_or_default();

    let has_vram_pct = gpu.mem_util_pct.is_some()
        || (gpu.vram_used_bytes.is_some() && gpu.vram_total_bytes.is_some())
        || state.history.gpu_has_vram_pct.contains(&key);
    let (util_area, vram_area, info) = if has_vram_pct {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(38),
                Constraint::Percentage(38),
                Constraint::Percentage(24),
            ])
            .split(top_body);
        (cols[0], Some(cols[1]), cols[2])
    } else {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(76), Constraint::Percentage(24)])
            .split(top_body);
        (cols[0], None, cols[1])
    };
    let horizon = (top_body.height >= 4)
        .then(|| graph_horizon_secs(state.history.capacity(), state.sample_interval));

    BrailleWavePanel {
        samples: &util_hist,
        window: state.history.capacity(),
        max_val: 100.0,
        scroll_frac,
        ramp: theme.gpu_ramp,
        label_max: "100%".to_string(),
        label_mid: "Util".to_string(),
        label_mid_style: (!theme.no_color)
            .then(|| Style::default().fg(theme.gpu).add_modifier(Modifier::BOLD)),
        label_min: "0%".to_string(),
        min_label_width: 0,
        horizon_secs: horizon,
        axis_style: Style::default().fg(theme.fg_dim),
        no_color: theme.no_color,
    }
    .render(util_area, buf);

    if let Some(va) = vram_area {
        BrailleWavePanel {
            samples: &vram_hist,
            window: state.history.capacity(),
            max_val: 100.0,
            scroll_frac,
            ramp: theme.vram_ramp,
            label_max: "100%".to_string(),
            label_mid: "VRAM".to_string(),
            label_mid_style: (!theme.no_color)
                .then(|| Style::default().fg(theme.vram).add_modifier(Modifier::BOLD)),
            label_min: "0%".to_string(),
            min_label_width: 0,
            horizon_secs: horizon,
            axis_style: Style::default().fg(theme.fg_dim),
            no_color: theme.no_color,
        }
        .render(va, buf);
    }

    let mut y = info.y;
    let util_v = effective_gpu_util_pct(gpu).unwrap_or(0.0);
    let util_anim = anims.sample(&format!("gpu.{idx}.util"), util_v, now);
    put_bar_row(
        buf,
        info.x + 1,
        y,
        info.width.saturating_sub(2),
        "Util",
        util_anim,
        theme.gpu_ramp,
        theme,
    );
    y += 1;

    if has_vram_pct && y < info.bottom() {
        let vram_v = gpu.mem_util_pct.map(|v| v as f32).unwrap_or(0.0);
        let vram_anim = anims.sample(&format!("gpu.{idx}.vram"), vram_v, now);
        put_bar_row(
            buf,
            info.x + 1,
            y,
            info.width.saturating_sub(2),
            "VRAM",
            vram_anim,
            theme.vram_ramp,
            theme,
        );
        y += 1;
    }

    let static_gpu = find_static_gpu(gpu, &state.static_hw.gpus);
    if y < info.bottom() {
        let is_integrated = static_gpu.and_then(|s| s.gpu_type.as_deref()) == Some("Integrated");
        let mem_line = match (gpu.vram_used_bytes, gpu.vram_total_bytes) {
            (Some(u), Some(t)) => Some(format!("{} / {}", format_bytes(u), format_bytes(t))),
            (Some(u), None) => Some(format!("VRAM {}", format_bytes(u))),
            (None, Some(t)) => Some(format!("total {}", format_bytes(t))),
            (None, None) if is_integrated => Some("shared memory".to_string()),
            (None, None) => None,
        };
        if let Some(text) = mem_line {
            buf.set_string(
                info.x + 1,
                y,
                truncate_ellipsis(&text, info.width.saturating_sub(2) as usize),
                Style::default().fg(theme.fg_muted),
            );
            y += 1;
        }
    }
    if y < info.bottom() {
        let clk_line = match (gpu.clock_mhz, gpu.mem_clock_mhz) {
            (Some(c), Some(m)) => Some(format!(
                "clk {} / {}",
                format_freq_mhz(u64::from(c)),
                format_freq_mhz(u64::from(m))
            )),
            (Some(c), None) => Some(format!("clk {}", format_freq_mhz(u64::from(c)))),
            (None, Some(m)) => Some(format!("mem clk {}", format_freq_mhz(u64::from(m)))),
            (None, None) => static_gpu
                .and_then(|s| s.clock_mhz)
                .map(|c| format!("max clk {}", format_freq_mhz(u64::from(c)))),
        };
        if let Some(text) = clk_line {
            buf.set_string(
                info.x + 1,
                y,
                truncate_ellipsis(&text, info.width.saturating_sub(2) as usize),
                Style::default().fg(theme.fg_dim),
            );
            y += 1;
        }
    }
    if y < info.bottom()
        && let Some(cores) = static_gpu.and_then(|s| s.cores)
    {
        buf.set_string(
            info.x + 1,
            y,
            truncate_ellipsis(
                &format!("{cores} cores"),
                info.width.saturating_sub(2) as usize,
            ),
            Style::default().fg(theme.fg_dim),
        );
        y += 1;
    }
    if y < info.bottom() {
        let extra = match (gpu.mem_bus_util_pct, gpu.fan_rpm) {
            (Some(bus), Some(rpm)) => Some(format!("bus {bus}%  fan {rpm} RPM")),
            (Some(bus), None) => Some(format!("mem bus {bus}%")),
            (None, Some(rpm)) => Some(format!("fan {rpm} RPM")),
            (None, None) => None,
        };
        if let Some(text) = extra {
            buf.set_string(
                info.x + 1,
                y,
                truncate_ellipsis(&text, info.width.saturating_sub(2) as usize),
                Style::default().fg(theme.fg_dim),
            );
            y += 1;
        }
    }
    if gpu.suspended && y < info.bottom() {
        buf.set_string(
            info.x + 1,
            y,
            truncate_ellipsis("runtime-suspended", info.width.saturating_sub(2) as usize),
            Style::default().fg(theme.fg_dim),
        );
    }

    if engine_h > 0 {
        let engine_area = Rect::new(body.x, top_body.bottom(), body.width, engine_h);
        render_gpu_engines_with_divider(
            buf,
            engine_area,
            idx,
            &engine_rows,
            gpu.suspended,
            show_engine_divider,
            anims,
            now,
            theme,
        );
    }
}

/// Renders the multi-column animated GPU engine grid with a subtle divider row.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_gpu_engines(
    buf: &mut Buffer,
    area: Rect,
    gpu_idx: usize,
    engines: &[EngineRow<'_>],
    suspended: bool,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    render_gpu_engines_with_divider(
        buf, area, gpu_idx, engines, suspended, true, anims, now, theme,
    );
}

#[allow(clippy::too_many_arguments)]
fn render_gpu_engines_with_divider(
    buf: &mut Buffer,
    area: Rect,
    gpu_idx: usize,
    engines: &[EngineRow<'_>],
    suspended: bool,
    show_divider: bool,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    let min_h = if show_divider { 2 } else { 1 };
    if area.width < 12 || area.height < min_h || engines.is_empty() {
        return;
    }
    if show_divider {
        let y0 = area.y;
        let label = " Engines ";
        buf.set_string(area.x, y0, label, Style::default().fg(theme.fg_dim));
        let rule_style = Style::default().fg(theme.rule);
        for x in (area.x + label.chars().count() as u16)..area.right() {
            buf[(x, y0)].set_char('─').set_style(rule_style);
        }
    }

    let (eng_cols, _) = gpu_engine_grid_dims(area.width, engines.len());
    let bars_y = area.y + u16::from(show_divider);
    let rows_avail = area.height.saturating_sub(u16::from(show_divider)) as usize;
    let max_engines = rows_avail.saturating_mul(eng_cols);
    let col_w = area.width / eng_cols as u16;

    for (e_idx, eng) in engines.iter().take(max_engines).enumerate() {
        let row = e_idx / eng_cols;
        let col = e_idx % eng_cols;
        let x = area.x + col as u16 * col_w + 1;
        let y = bars_y + row as u16;
        let w = if col + 1 == eng_cols {
            area.right().saturating_sub(x + 1)
        } else {
            col_w.saturating_sub(2)
        };
        if w < 10 || y >= area.bottom() {
            continue;
        }
        let ramp = engine_ramp(eng.kind, theme);
        let target = if suspended { 0.0 } else { eng.util_pct };
        let anim_v = anims.sample(
            &format!("gpu.{gpu_idx}.eng.{:?}.{}", eng.kind, eng.name),
            target,
            now,
        );
        let short = truncate_ellipsis(eng.name, 8);
        put_engine_bar_row(buf, x, y, w, &short, anim_v, ramp, suspended, theme);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_npu_section(
    buf: &mut Buffer,
    area: Rect,
    npus: &[NpuLiveSnapshot],
    state: &TelemetryState,
    scroll_frac: f64,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    let count = npus.len().min(2);
    let slot_h = (area.height / count as u16).max(2);
    for (i, npu) in npus.iter().take(count).enumerate() {
        let y = area.y + i as u16 * slot_h;
        let h = slot_h.min(area.bottom().saturating_sub(y));
        if h < 2 {
            break;
        }
        render_npu_card(
            buf,
            Rect::new(area.x, y, area.width, h),
            i,
            npu,
            state,
            scroll_frac,
            anims,
            now,
            theme,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_npu_card(
    buf: &mut Buffer,
    area: Rect,
    idx: usize,
    npu: &NpuLiveSnapshot,
    state: &TelemetryState,
    scroll_frac: f64,
    anims: &mut BarAnimations,
    now: Instant,
    theme: &Theme,
) {
    let right = if npu.suspended {
        "[suspended]".to_string()
    } else {
        let mut parts = Vec::new();
        if let Some(u) = npu.util_pct {
            parts.push(format!("{u}%"));
        }
        if let Some(f) = npu.freq_mhz {
            parts.push(format_freq_mhz(f));
        }
        if let Some(m) = npu.mem_used_bytes.filter(|&b| b > 0) {
            parts.push(format_bytes_compact(m));
        }
        parts.join("  ")
    };
    draw_section_header(
        buf,
        Rect::new(area.x, area.y, area.width, 1),
        &format!("NPU {idx}: {}", npu.name),
        &right,
        if npu.suspended {
            theme.fg_dim
        } else {
            theme.accent
        },
        theme,
    );

    let body = Rect::new(
        area.x,
        area.y + 1,
        area.width,
        area.height.saturating_sub(1),
    );
    if body.height == 0 {
        return;
    }

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(76), Constraint::Percentage(24)])
        .split(body);

    let key = format!("{idx}:{}", npu.name);
    let hist = state
        .history
        .npu_util
        .get(&key)
        .map(|s| s.to_vec())
        .unwrap_or_default();
    let horizon = (cols[0].height >= 4)
        .then(|| graph_horizon_secs(state.history.capacity(), state.sample_interval));

    BrailleWavePanel {
        samples: &hist,
        window: state.history.capacity(),
        max_val: 100.0,
        scroll_frac,
        ramp: theme.accent_ramp,
        label_max: "100%".to_string(),
        label_mid: "NPU".to_string(),
        label_mid_style: (!theme.no_color).then(|| {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        }),
        label_min: "0%".to_string(),
        min_label_width: 0,
        horizon_secs: horizon,
        axis_style: Style::default().fg(theme.fg_dim),
        no_color: theme.no_color,
    }
    .render(cols[0], buf);

    let info = cols[1];
    let mut y = info.y;
    let util_v = npu.util_pct.map(|v| v as f32).unwrap_or(0.0);
    let util_anim = anims.sample(&format!("npu.{idx}.util"), util_v, now);
    put_bar_row(
        buf,
        info.x + 1,
        y,
        info.width.saturating_sub(2),
        "Util",
        util_anim,
        theme.accent_ramp,
        theme,
    );
    y += 1;

    if y < info.bottom() && npu.suspended {
        buf.set_string(
            info.x + 1,
            y,
            truncate_ellipsis("runtime-suspended", info.width.saturating_sub(2) as usize),
            Style::default().fg(theme.fg_dim),
        );
        y += 1;
    }
    if y < info.bottom()
        && let Some(freq) = npu.freq_mhz
    {
        buf.set_string(
            info.x + 1,
            y,
            truncate_ellipsis(
                &format!("clk {}", format_freq_mhz(freq)),
                info.width.saturating_sub(2) as usize,
            ),
            Style::default().fg(theme.fg_dim),
        );
        y += 1;
    }
    if y < info.bottom()
        && let Some(mem) = npu.mem_used_bytes.filter(|&b| b > 0)
    {
        buf.set_string(
            info.x + 1,
            y,
            truncate_ellipsis(
                &format!("mem {}", format_bytes(mem)),
                info.width.saturating_sub(2) as usize,
            ),
            Style::default().fg(theme.fg_muted),
        );
        y += 1;
    }
    if y < info.bottom()
        && let Some(dev) = npu.device_id.as_deref()
    {
        buf.set_string(
            info.x + 1,
            y,
            truncate_ellipsis(&format!("dev {dev}"), info.width.saturating_sub(2) as usize),
            Style::default().fg(theme.fg_dim),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn put_bar_row(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    w: u16,
    label: &str,
    pct: f32,
    ramp: GradientRamp,
    theme: &Theme,
) {
    if w < 10 {
        return;
    }
    let val = format!(" {pct:>3.0}%");
    let lbl = format!("{label:<4} ");
    let bar_w = w.saturating_sub(lbl.len() as u16 + val.len() as u16);
    let lbl_style = if theme.no_color {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(ramp.at(0.0))
            .add_modifier(Modifier::BOLD)
    };
    buf.set_string(x, y, &lbl, lbl_style);
    if bar_w > 0 {
        GlowBar {
            pct,
            ramp,
            track_style: Style::default().fg(theme.rule),
            no_color: theme.no_color,
        }
        .render(Rect::new(x + lbl.len() as u16, y, bar_w, 1), buf);
    }
    buf.set_string(
        x + lbl.len() as u16 + bar_w,
        y,
        &val,
        Style::default().fg(theme.fg),
    );
}

#[allow(clippy::too_many_arguments)]
fn put_engine_bar_row(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    w: u16,
    label: &str,
    pct: f32,
    ramp: GradientRamp,
    suspended: bool,
    theme: &Theme,
) {
    if w < 10 {
        return;
    }
    let val = format!(" {pct:>3.0}%");
    let lbl = format!("{label:<8} ");
    let lbl_w = lbl.chars().count() as u16;
    let bar_w = w.saturating_sub(lbl_w + val.len() as u16);
    let lbl_style = if suspended {
        Style::default().fg(theme.fg_dim)
    } else if theme.no_color {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(ramp.at(0.0))
            .add_modifier(Modifier::BOLD)
    };
    let val_style = if suspended {
        Style::default().fg(theme.fg_dim)
    } else {
        Style::default().fg(theme.fg)
    };
    buf.set_string(x, y, &lbl, lbl_style);
    if bar_w > 0 {
        GlowBar {
            pct,
            ramp,
            track_style: Style::default().fg(theme.rule),
            no_color: theme.no_color,
        }
        .render(Rect::new(x + lbl_w, y, bar_w, 1), buf);
    }
    buf.set_string(x + lbl_w + bar_w, y, &val, val_style);
}

fn format_gpu_pct_col(pct: Option<f32>) -> String {
    match pct.filter(|v| v.is_finite()) {
        Some(val) if val >= 999.95 => truncate_ellipsis(&format!("{val:.0}%"), 6),
        Some(val) => format!("{:.1}%", val.max(0.0)),
        None => "--".to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_gpu_processes_table(
    buf: &mut Buffer,
    area: Rect,
    rows: &[GpuProcRow<'_>],
    multi_gpu: bool,
    logical_cores: usize,
    irix_mode: bool,
    ui: &mut GpuUiState,
    theme: &Theme,
) {
    if area.width < 24 || area.height < 4 || rows.is_empty() {
        ui.table_area = Rect::default();
        ui.header_row = 0;
        ui.visible_rows = 0;
        return;
    }
    if let Some((g_idx, pid)) = ui.selected_pid
        && let Some(pos) = rows
            .iter()
            .position(|r| r.gpu_idx == g_idx && r.gpu_proc.pid == pid)
    {
        ui.selected = pos;
    }
    ui.selected = ui.selected.min(rows.len() - 1);
    ui.selected_pid = Some((rows[ui.selected].gpu_idx, rows[ui.selected].gpu_proc.pid));

    let show_cpu_col = area.width >= 76;
    ui.multi_gpu = multi_gpu;
    ui.show_cpu_col = show_cpu_col;

    let body = Rect::new(area.x, area.y + 2, area.width, area.height - 2);
    ui.table_area = body;
    ui.header_row = area.y + 1;
    let visible = body.height as usize;
    ui.visible_rows = visible;

    let max_scroll = rows.len().saturating_sub(visible);
    if ui.selected < ui.scroll {
        ui.scroll = ui.selected;
    } else if visible > 0 && ui.selected >= ui.scroll + visible {
        ui.scroll = ui.selected + 1 - visible;
    }
    ui.scroll = ui.scroll.min(max_scroll);

    let arrow = if ui.descending { "▼" } else { "▲" };
    let metric = format!("{} active  sort {} {arrow}", rows.len(), ui.sort.label());
    let has_scroll = rows.len() > visible && visible > 0;
    if let Some(badge) = has_scroll
        .then(|| format_scroll_badge(ui.scroll, visible, rows.len()))
        .flatten()
    {
        draw_section_header_full(
            buf,
            Rect::new(area.x, area.y, area.width, 1),
            "GPU Processes",
            &[(&metric, theme.gpu)],
            &[(&badge, theme.gpu)],
            theme.gpu,
            theme,
        );
    } else {
        draw_section_header(
            buf,
            Rect::new(area.x, area.y, area.width, 1),
            "GPU Processes",
            &metric,
            theme.gpu,
            theme,
        );
    }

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
    let active_hdr_style = if theme.no_color {
        Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED | Modifier::REVERSED)
    } else if theme.surface == Color::Reset {
        Style::default()
            .fg(theme.gpu)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        Style::default()
            .bg(theme.surface)
            .fg(theme.gpu)
            .add_modifier(Modifier::BOLD)
    };
    for x in area.x..area.right() {
        buf[(x, ui.header_row)].set_char(' ').set_style(hdr_style);
    }
    let col_style = |col: GpuProcSort| {
        if ui.sort == col {
            active_hdr_style
        } else {
            hdr_style
        }
    };
    let lbl = |text: &str, col: GpuProcSort, width: usize| -> String {
        if ui.sort == col {
            format!("{:>width$}", format!("{text}{arrow}"))
        } else {
            format!("{:>width$}", text)
        }
    };
    let mut spans = vec![
        Span::styled(" ", hdr_style),
        Span::styled(lbl("PID", GpuProcSort::Pid, 7), col_style(GpuProcSort::Pid)),
        Span::styled(format!(" {:<10} ", "USER"), hdr_style),
    ];
    if multi_gpu {
        spans.push(Span::styled(format!("{:<4} ", "GPU"), hdr_style));
    }
    spans.push(Span::styled(format!("{:<4} ", "TYPE"), hdr_style));
    spans.push(Span::styled(
        lbl("GPU%", GpuProcSort::Gpu, 6),
        col_style(GpuProcSort::Gpu),
    ));
    spans.push(Span::styled(" ", hdr_style));
    spans.push(Span::styled(
        lbl("VRAM", GpuProcSort::Vram, 7),
        col_style(GpuProcSort::Vram),
    ));
    spans.push(Span::styled(" ", hdr_style));
    if show_cpu_col {
        spans.push(Span::styled(
            lbl("CPU%", GpuProcSort::Cpu, 6),
            col_style(GpuProcSort::Cpu),
        ));
        spans.push(Span::styled(" ", hdr_style));
    }
    let cmd_lbl = if ui.sort == GpuProcSort::Name {
        format!("COMMAND {arrow}")
    } else {
        "COMMAND".to_string()
    };
    spans.push(Span::styled(" ", hdr_style));
    spans.push(Span::styled(cmd_lbl, col_style(GpuProcSort::Name)));
    buf.set_line(area.x, ui.header_row, &Line::from(spans), area.width);

    let row_area = if has_scroll {
        Rect::new(body.x, body.y, body.width.saturating_sub(2), body.height)
    } else {
        body
    };
    for (offset, row) in rows.iter().skip(ui.scroll).take(visible).enumerate() {
        let idx = ui.scroll + offset;
        let y = body.y + offset as u16;
        let is_sel = idx == ui.selected;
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
        } else if row.gpu_proc.util_pct.is_some_and(|u| u >= 50.0) && !theme.no_color {
            Style::default().fg(theme.warn)
        } else {
            Style::default().fg(theme.fg)
        };
        if is_sel {
            for x in row_area.x..row_area.right() {
                buf[(x, y)].set_char(' ').set_style(row_style);
            }
        }
        let user = row
            .proc_info
            .map(|p| p.user.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("--");
        let cmd = row
            .proc_info
            .map(|p| {
                if p.cmdline.is_empty() {
                    p.name.as_str()
                } else {
                    p.cmdline.as_str()
                }
            })
            .unwrap_or("--");
        let vram_str = row
            .gpu_proc
            .mem_bytes
            .map(format_bytes_compact)
            .unwrap_or_else(|| "--".to_string());
        let mut line = format!(
            " {:>7} {:<10} ",
            row.gpu_proc.pid,
            truncate_ellipsis(user, 10)
        );
        if multi_gpu {
            line.push_str(&format!("gpu{} ", row.gpu_idx));
        }
        line.push_str(&format!(
            "{:<4} {:>6} {:>7} ",
            format_gpu_proc_kind(row.gpu_proc.kind),
            format_gpu_pct_col(row.gpu_proc.util_pct),
            vram_str
        ));
        if show_cpu_col {
            let cpu_s = row
                .proc_info
                .map(|p| {
                    format_gpu_pct_col(Some(scale_proc_cpu_pct(
                        p.cpu_pct,
                        logical_cores,
                        irix_mode,
                    )))
                })
                .unwrap_or_else(|| "--".to_string());
            line.push_str(&format!("{:>6} ", cpu_s));
        }
        line.push(' ');
        line.push_str(cmd);
        buf.set_string(
            row_area.x,
            y,
            truncate_ellipsis(&line, row_area.width as usize),
            row_style,
        );
    }
    if has_scroll {
        draw_vertical_scrollbar(buf, body, ui.scroll, visible, rows.len(), theme);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_gpu_with_procs(idx: usize, procs: Vec<GpuProcessSnapshot>) -> GpuLiveSnapshot {
        // Build via default + direct public fields (GpuLiveSnapshot is Serialize-only).
        let mut g = GpuLiveSnapshot::default();
        g.name = format!("GPU {idx}");
        g.card_id = Some(format!("card{idx}"));
        g.vendor = Some("AMD".to_string());
        g.processes = procs;
        g
    }

    fn mk_gpu_proc(
        pid: u32,
        kind: GpuProcessKind,
        util_pct: Option<f32>,
        mem_bytes: Option<u64>,
    ) -> GpuProcessSnapshot {
        let mut p = GpuProcessSnapshot::default();
        p.pid = pid;
        p.kind = kind;
        p.util_pct = util_pct;
        p.mem_bytes = mem_bytes;
        p
    }

    #[test]
    fn gpu_tab_layout_heights_allocates_safely_across_terminal_sizes() {
        // 80x24 -> content ~21 rows; single GPU + 5 procs -> allocates procs pane.
        let (cards, procs, npu, bat) = gpu_tab_layout_heights(21, 1, false, false, false, 5);
        assert!(cards >= 6 && procs >= 5);
        assert_eq!(cards + procs + npu + bat, 21);

        // Multi-GPU on tight 21-row viewport omits procs table to keep cards unclipped.
        let (cards2, procs2, _, _) = gpu_tab_layout_heights(21, 3, false, false, false, 5);
        assert_eq!(procs2, 0);
        assert_eq!(cards2, 21);

        // 120x36 -> content ~33 rows with live NPU + battery still leaves room for GPU procs.
        let (c3, p3, n3, b3) = gpu_tab_layout_heights(33, 1, true, false, true, 8);
        assert!(c3 >= 6 && p3 >= 5 && n3 >= 5 && b3 == 2);
        assert_eq!(c3 + p3 + n3 + b3, 33);

        // Zero GPU processes leaves full space for GPU/NPU cards.
        let (_, p4, _, _) = gpu_tab_layout_heights(33, 1, true, false, true, 0);
        assert_eq!(p4, 0);

        // Multi-GPU pane height stays constant across active process count changes.
        let h1 = gpu_tab_layout_heights(31, 2, false, false, true, 1);
        let h6 = gpu_tab_layout_heights(31, 2, false, false, true, 6);
        let h8 = gpu_tab_layout_heights(31, 2, false, false, true, 8);
        let h12 = gpu_tab_layout_heights(31, 2, false, false, true, 12);
        assert_eq!(h1, h6);
        assert_eq!(h6, h8);
        assert_eq!(h8, h12);
        assert_eq!(h8.0 + h8.1 + h8.2 + h8.3, 31);
    }

    #[test]
    fn pid_gpu_summary_and_rows_join_sort_and_skip_suspended() {
        let g0 = mk_gpu_with_procs(
            0,
            vec![
                mk_gpu_proc(100, GpuProcessKind::Graphics, Some(15.0), Some(1000)),
                mk_gpu_proc(200, GpuProcessKind::Compute, Some(60.0), Some(500)),
            ],
        );
        let mut g1 = mk_gpu_with_procs(
            1,
            vec![mk_gpu_proc(
                100,
                GpuProcessKind::Compute,
                Some(40.0),
                Some(2000),
            )],
        );
        let mut susp = mk_gpu_with_procs(
            2,
            vec![mk_gpu_proc(
                300,
                GpuProcessKind::Graphics,
                Some(99.0),
                Some(9999),
            )],
        );
        susp.suspended = true;
        let gpus = [g0, g1.clone(), susp];

        let summary = build_pid_gpu_summary(&gpus);
        assert_eq!(summary.len(), 2);
        assert_eq!(summary[&100].util_pct, Some(40.0));
        assert_eq!(summary[&100].mem_bytes, Some(3000));
        assert!(!summary.contains_key(&300));

        g1.processes
            .push(mk_gpu_proc(200, GpuProcessKind::Graphics, None, Some(200)));
        let ui = GpuUiState::default();
        let rows = build_gpu_proc_rows(&gpus, &[], &[], &ui);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].gpu_proc.pid, 200);
        assert_eq!(rows[1].gpu_proc.pid, 100);
        assert_eq!(rows[2].gpu_proc.pid, 100);

        // Integrated suspended GPU keeps rows visible when static metadata marks it Integrated.
        let mut susp_igpu_info = retch_sysinfo::GpuInfo::default();
        susp_igpu_info.name = "GPU 2".to_string();
        susp_igpu_info.gpu_type = Some("Integrated".to_string());
        let rows_with_igpu = build_gpu_proc_rows(&gpus, &[], &[susp_igpu_info], &ui);
        assert_eq!(rows_with_igpu.len(), 4);
        assert!(rows_with_igpu.iter().any(|r| r.gpu_proc.pid == 300));
    }

    #[test]
    fn gpu_header_click_sort_matches_rendered_columns() {
        use crate::ui::theme::ThemeId;
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let mut ui = GpuUiState::default();
        let gpus = [mk_gpu_with_procs(
            0,
            vec![mk_gpu_proc(
                123,
                GpuProcessKind::Graphics,
                Some(12.0),
                Some(1024),
            )],
        )];
        let rows = build_gpu_proc_rows(&gpus, &[], &[], &ui);

        for (multi, w) in [(false, 80u16), (true, 100u16)] {
            let mut buf = Buffer::empty(Rect::new(0, 0, w, 6));
            render_gpu_processes_table(
                &mut buf,
                Rect::new(0, 0, w, 6),
                &rows,
                multi,
                12,
                false,
                &mut ui,
                &theme,
            );
            let hdr: String = (0..w).map(|x| buf[(x, 1)].symbol()).collect();
            for (lbl, expected) in [
                ("PID", GpuProcSort::Pid),
                ("GPU%", GpuProcSort::Gpu),
                ("VRAM", GpuProcSort::Vram),
                ("CPU%", GpuProcSort::Cpu),
                ("COMMAND", GpuProcSort::Name),
            ] {
                let pos = hdr
                    .find(lbl)
                    .unwrap_or_else(|| panic!("missing {lbl} in {hdr:?}"));
                let col_x = hdr[..pos].chars().count() as u16;
                assert_eq!(
                    gpu_header_click_sort(col_x, 0, multi, ui.show_cpu_col),
                    Some(expected),
                    "click mismatch for {lbl} (multi={multi}) at x={col_x} in {hdr:?}"
                );
            }
        }
    }

    #[test]
    fn gpu_suspended_badge_distinguishes_integrated_discrete_and_unknown() {
        let mut igpu_info = retch_sysinfo::GpuInfo::default();
        igpu_info.name = "Integrated GPU".to_string();
        igpu_info.gpu_type = Some("Integrated".to_string());
        let mut dgpu_info = retch_sysinfo::GpuInfo::default();
        dgpu_info.name = "Discrete GPU".to_string();
        dgpu_info.gpu_type = Some("Discrete".to_string());
        let static_gpus = [igpu_info, dgpu_info];

        let mut igpu = GpuLiveSnapshot::default();
        igpu.name = "Integrated GPU".to_string();
        let mut dgpu = GpuLiveSnapshot::default();
        dgpu.name = "Discrete GPU".to_string();
        let mut unknown = GpuLiveSnapshot::default();
        unknown.name = "Unknown GPU".to_string();

        assert_eq!(gpu_suspended_badge(&igpu, &static_gpus), "[suspended]");
        assert_eq!(gpu_suspended_badge(&dgpu, &static_gpus), "[D3cold]");
        assert_eq!(gpu_suspended_badge(&unknown, &static_gpus), "[D3cold]");
    }

    #[test]
    fn gpu_render_retains_placeholder_pane_when_seen_gpu_procs_drops_to_zero() {
        use crate::ui::theme::ThemeId;
        let theme = Theme::from_id(ThemeId::None, false);
        let area = Rect::new(0, 0, 100, 28);
        let mut buf = Buffer::empty(area);
        let mut anims = BarAnimations::default();
        let mut ui = GpuUiState {
            seen_gpu_procs: true,
            table_area: Rect::new(0, 10, 100, 4),
            header_row: 9,
            visible_rows: 4,
            ..Default::default()
        };
        let mut snap = retch_sysinfo::LiveSnapshot::default();
        snap.gpus = Some(vec![mk_gpu_with_procs(0, vec![])]);
        let state = TelemetryState {
            static_hw: std::sync::Arc::new(retch_sysinfo::StaticHardware::default()),
            snapshot: snap,
            history: crate::history::TelemetryHistory::new(30),
            scroll: crate::history::GraphScroll::new(std::time::Duration::from_secs(1)),
            last_sample_at: Instant::now(),
            sample_interval: std::time::Duration::from_secs(1),
            sample_count: 1,
            paused: false,
            inspected_target: None,
            inspected_detail: None,
            inspected_history: crate::collector::InspectedHistory::new(),
            inspected_env_target: None,
            inspected_env: crate::collector::InspectedEnv::Closed,
        };
        render(
            &mut buf,
            area,
            &state,
            0.0,
            false,
            &mut ui,
            &mut anims,
            Instant::now(),
            &theme,
        );
        let txt: String = buf.content().iter().map(|c| c.symbol()).collect();
        assert!(txt.contains("GPU Processes"), "{txt}");
        assert!(txt.contains("0 active"), "{txt}");
        assert!(txt.contains("No active GPU processes."), "{txt}");
        assert_eq!(ui.table_area, Rect::default());
        assert_eq!(ui.header_row, 0);
        assert_eq!(ui.visible_rows, 0);
    }

    #[test]
    fn gpu_engine_grid_and_slot_heights_keep_all_engines_visible() {
        // Zero engines need zero rows.
        assert_eq!(gpu_engine_grid_dims(80, 0), (1, 0));
        assert_eq!(gpu_engine_grid_dims(120, 0), (1, 0));

        // Every engine count fits without a 3-row cap and keeps columns balanced.
        for width in [48u16, 80, 120] {
            for count in [3usize, 4, 5, 6, 7, 8, 10] {
                let (cols, rows) = gpu_engine_grid_dims(width, count);
                assert!(
                    (1..=5).contains(&cols),
                    "cols={cols} for w={width} n={count}"
                );
                assert!(rows >= 1, "rows={rows} for w={width} n={count}");
                assert!(
                    cols * rows >= count,
                    "grid {cols}x{rows} too small for {count} engines at w={width}"
                );
                assert!(
                    (cols - 1) * rows < count,
                    "grid {cols}x{rows} not balanced for {count} engines at w={width}"
                );
            }
        }
        assert_eq!(gpu_engine_grid_dims(80, 10), (3, 4));
        assert_eq!(gpu_engine_grid_dims(120, 7), (4, 2));
        assert_eq!(gpu_engine_grid_dims(120, 10), (5, 2));
        assert_eq!(gpu_engine_grid_dims(48, 7), (2, 4));

        // Divider is dropped before engine rows when height is tight.
        assert_eq!(gpu_card_engine_height(80, 2, 7), (0, false));
        assert_eq!(gpu_card_engine_height(80, 6, 7), (4, true));
        assert_eq!(gpu_card_engine_height(80, 5, 7), (3, false));
        assert_eq!(gpu_card_engine_height(80, 4, 7), (2, false));
        assert_eq!(gpu_card_engine_height(80, 6, 0), (0, false));

        // Slot height allocation preserves total height and awards remainders to denser cards.
        assert_eq!(gpu_card_slot_heights(20, &[]), Vec::<u16>::new());
        let h_120 = gpu_card_slot_heights(21, &[1, 2]);
        assert_eq!(h_120.iter().sum::<u16>(), 21);
        assert_eq!(h_120, vec![10, 11]);
        let h_80 = gpu_card_slot_heights(13, &[1, 3]);
        assert_eq!(h_80.iter().sum::<u16>(), 13);
        assert_eq!(h_80, vec![5, 8]);
        let h_tight = gpu_card_slot_heights(9, &[1, 3]);
        assert_eq!(h_tight.iter().sum::<u16>(), 9);
        assert_eq!(h_tight, vec![4, 5]);
        let h_even = gpu_card_slot_heights(10, &[2, 2]);
        assert_eq!(h_even, vec![5, 5]);
        assert_eq!(gpu_card_slot_heights(10, &[0, 4]), vec![3, 7]);
        assert_eq!(gpu_card_slot_heights(11, &[1, 3]), vec![4, 7]);
        assert_eq!(gpu_card_slot_heights(10, &[0, 3]), vec![3, 7]);
        assert_eq!(gpu_card_slot_heights(5, &[0, 4]), vec![2, 3]);
    }

    #[test]
    fn gpu_render_short_zero_engine_slot_does_not_hide_later_gpu() {
        use crate::ui::theme::ThemeId;
        let mk_eng = |name: &str, kind: GpuEngineKind, util_pct: f32| {
            let mut e = retch_sysinfo::GpuEngineSnapshot::default();
            e.name = name.to_string();
            e.kind = kind;
            e.util_pct = util_pct;
            e
        };
        let theme = Theme::from_id(ThemeId::CatppuccinMocha, false);
        let g0 = mk_gpu_with_procs(0, vec![]);
        let mut g1 = mk_gpu_with_procs(1, vec![]);
        g1.engines = vec![
            mk_eng("GFX", GpuEngineKind::Graphics, 25.0),
            mk_eng("Compute", GpuEngineKind::Compute, 12.0),
            mk_eng("Copy", GpuEngineKind::Copy, 4.0),
            mk_eng("Decode", GpuEngineKind::VideoDecode, 0.0),
            mk_eng("Encode", GpuEngineKind::VideoEncode, 0.0),
            mk_eng("JPEG", GpuEngineKind::Jpeg, 0.0),
            mk_eng("VPE", GpuEngineKind::VideoEnhance, 0.0),
        ];
        let mut snap = retch_sysinfo::LiveSnapshot::default();
        snap.gpus = Some(vec![g0, g1]);
        let state = TelemetryState {
            static_hw: std::sync::Arc::new(retch_sysinfo::StaticHardware::default()),
            snapshot: snap,
            history: crate::history::TelemetryHistory::new(30),
            scroll: crate::history::GraphScroll::new(std::time::Duration::from_secs(1)),
            last_sample_at: Instant::now(),
            sample_interval: std::time::Duration::from_secs(1),
            sample_count: 1,
            paused: false,
            inspected_target: None,
            inspected_detail: None,
            inspected_history: crate::collector::InspectedHistory::new(),
            inspected_env_target: None,
            inspected_env: crate::collector::InspectedEnv::Closed,
        };
        let area = Rect::new(0, 0, 80, 10);
        let mut buf = Buffer::empty(area);
        let mut ui = GpuUiState::default();
        let mut anims = BarAnimations::default();
        render(
            &mut buf,
            area,
            &state,
            0.0,
            false,
            &mut ui,
            &mut anims,
            Instant::now(),
            &theme,
        );
        let rendered = (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains("GPU 0:"),
            "missing GPU 0 header:\n{rendered}"
        );
        assert!(
            rendered.contains("GPU 1:"),
            "short GPU 0 slot hid GPU 1:\n{rendered}"
        );
        for label in ["GFX", "Compute", "Copy", "Decode", "Encode", "JPEG", "VPE"] {
            let needle = format!("{label:<8} ");
            let count: usize = rendered
                .lines()
                .filter(|l| l.contains('▃'))
                .map(|l| l.matches(&needle).count())
                .sum();
            assert_eq!(
                count, 1,
                "expected bar row for {label:?} on GPU 1 in 80x10 area:\n{rendered}"
            );
        }
    }
}

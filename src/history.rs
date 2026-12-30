// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Fixed-capacity telemetry ring buffers and smooth decaying Y-axis ceilings.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

/// Bounded oldest-to-newest sample ring buffer.
#[derive(Debug, Clone)]
pub struct RingSeries {
    cap: usize,
    data: VecDeque<f64>,
}

impl RingSeries {
    /// Creates an empty ring buffer holding at most `cap` samples (minimum 1).
    pub fn new(cap: usize) -> Self {
        let cap = cap.max(1);
        Self {
            cap,
            data: VecDeque::with_capacity(cap),
        }
    }

    /// Appends a sample, evicting the oldest when full. Non-finite values map to `0.0`.
    pub fn push(&mut self, value: f64) {
        let v = if value.is_finite() {
            value.max(0.0)
        } else {
            0.0
        };
        if self.data.len() == self.cap {
            self.data.pop_front();
        }
        self.data.push_back(v);
    }

    /// Number of stored samples.
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// Configured ring capacity.
    pub fn capacity(&self) -> usize {
        self.cap
    }

    /// Returns `true` when no samples have been recorded yet.
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Most recently pushed sample.
    pub fn latest(&self) -> Option<f64> {
        self.data.back().copied()
    }

    /// Maximum sample currently retained, or `0.0` when empty.
    pub fn max(&self) -> f64 {
        self.data.iter().copied().fold(0.0_f64, f64::max)
    }

    /// Copies samples oldest-to-newest into a contiguous `Vec<f64>`.
    pub fn to_vec(&self) -> Vec<f64> {
        self.data.iter().copied().collect()
    }

    /// Returns an iterator from oldest to newest sample.
    pub fn iter(&self) -> impl Iterator<Item = f64> + '_ {
        self.data.iter().copied()
    }
}

const GRAPH_SCALE_UP_TRANSITION: Duration = Duration::from_millis(1200);
const GRAPH_SCALE_DOWN_HOLD: Duration = Duration::from_secs(5);
const GRAPH_SCALE_DOWN_TRANSITION: Duration = Duration::from_secs(6);

/// Stable power-of-two graph ceiling with eased transitions and a downward hold period
/// so brief peaks do not collapse the Y-axis scale erratically as they leave the window.
#[derive(Debug, Clone)]
pub struct GraphScale {
    minimum: u64,
    transition_from: f64,
    target: u64,
    transition_started: Instant,
    transition_duration: Duration,
    lower_since: Option<Instant>,
}

impl GraphScale {
    /// Creates a scale floored at `minimum` (clamped to at least `1`).
    pub fn new(minimum: u64) -> Self {
        let minimum = minimum.max(1);
        Self {
            minimum,
            transition_from: minimum as f64,
            target: minimum,
            transition_started: Instant::now(),
            transition_duration: GRAPH_SCALE_UP_TRANSITION,
            lower_since: None,
        }
    }

    fn target_for_peak(&self, peak: u64) -> u64 {
        peak.max(self.minimum)
            .checked_next_power_of_two()
            .unwrap_or(u64::MAX)
    }

    /// Evaluates the eased ceiling at instant `now`.
    pub fn ceiling_at(&self, now: Instant) -> f64 {
        let progress = now
            .saturating_duration_since(self.transition_started)
            .as_secs_f64()
            / self.transition_duration.as_secs_f64();
        let progress = progress.clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - progress).powi(3);
        self.transition_from + (self.target as f64 - self.transition_from) * eased
    }

    /// Returns the eased ceiling clamped so visible `window_peak` values are never clipped.
    pub fn ceiling_with_peak_at(&self, window_peak: f64, now: Instant) -> f64 {
        let peak = if window_peak.is_finite() {
            window_peak.max(0.0)
        } else {
            0.0
        };
        self.ceiling_at(now).max(peak).max(self.minimum as f64)
    }

    /// Returns the snapped power-of-two target ceiling without easing, clamped so visible
    /// `window_peak` values are never clipped (preserving the 5 s downward hold hysteresis).
    pub fn snapped_ceiling_with_peak(&self, window_peak: f64) -> f64 {
        let peak = if window_peak.is_finite() {
            window_peak.max(0.0)
        } else {
            0.0
        };
        (self.target as f64).max(peak).max(self.minimum as f64)
    }

    /// Updates the target scale from `window_peak` at instant `now`.
    pub fn update_peak_at(&mut self, window_peak: f64, now: Instant) {
        let peak = if window_peak.is_finite() && window_peak > 0.0 {
            window_peak.ceil() as u64
        } else {
            0
        };
        let target = self.target_for_peak(peak);
        if target >= self.target {
            self.lower_since = None;
            if target == self.target {
                return;
            }
        } else {
            let since = *self.lower_since.get_or_insert(now);
            if now.saturating_duration_since(since) < GRAPH_SCALE_DOWN_HOLD {
                return;
            }
            self.lower_since = None;
        }
        let current = self.ceiling_at(now);
        self.transition_from = current;
        self.target = target;
        self.transition_started = now;
        self.transition_duration = if target as f64 >= current {
            GRAPH_SCALE_UP_TRANSITION
        } else {
            GRAPH_SCALE_DOWN_TRANSITION
        };
    }

    /// Updates the target scale from `window_peak` using `Instant::now()`.
    pub fn update_peak(&mut self, window_peak: f64) {
        self.update_peak_at(window_peak, Instant::now());
    }

    /// Returns `true` while the scale is actively easing between power-of-two targets.
    pub fn is_transitioning(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.transition_started) < self.transition_duration
            && (self.target as f64 - self.transition_from).abs() > 0.5
    }
}

/// Returns the canonical series map key for a GPU adapter (`"{idx}:{name}"`).
pub fn gpu_series_key(idx: usize, name: &str) -> String {
    format!("{idx}:{name}")
}

/// Returns a stable per-GPU history key preferring `card_id` over `name` so driver/udev
/// name transitions across D3cold suspend do not reset waves or lose known engines.
pub fn gpu_identity_key(idx: usize, card_id: Option<&str>, name: &str) -> String {
    match card_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => format!("card:{id}"),
        None => gpu_series_key(idx, name),
    }
}

fn effective_gpu_util_from_engines(
    suspended: bool,
    util_pct: Option<u32>,
    engines: impl Iterator<Item = f32>,
) -> Option<f32> {
    if suspended {
        return None;
    }
    if let Some(u) = util_pct {
        return Some((u as f32).clamp(0.0, 100.0));
    }
    engines
        .filter(|u| u.is_finite())
        .map(|u| u.clamp(0.0, 100.0))
        .reduce(f32::max)
}

/// Returns reported GPU utilization, falling back to the busiest live engine when unavailable.
///
/// Returns `None` while suspended or when neither `util_pct` nor finite engine samples exist.
pub fn effective_gpu_util_pct(gpu: &retch_sysinfo::GpuLiveSnapshot) -> Option<f32> {
    effective_gpu_util_from_engines(
        gpu.suspended,
        gpu.util_pct,
        gpu.engines.iter().map(|e| e.util_pct),
    )
}

fn merge_known_engines<'a>(
    known: &mut Vec<(String, retch_sysinfo::GpuEngineKind)>,
    observed: impl Iterator<Item = (&'a str, retch_sysinfo::GpuEngineKind)>,
) {
    let mut changed = false;
    for (name, kind) in observed {
        if !known.iter().any(|(n, k)| *k == kind && n == name) {
            known.push((name.to_string(), kind));
            changed = true;
        }
    }
    if changed {
        known.sort_by(|(na, ka), (nb, kb)| ka.cmp(kb).then_with(|| na.cmp(nb)));
    }
}

/// Resolved dual-channel I/O wave series (either pinned to one device or aggregate).
#[derive(Debug, Clone)]
pub struct DualIoSeries {
    pub upper: Vec<f64>,
    pub lower: Vec<f64>,
    pub upper_max: f64,
    pub lower_max: f64,
    pub upper_now: f64,
    pub lower_now: f64,
    pub pinned_name: Option<String>,
}

/// Rolling time-series history across all telemetry subsystems.
#[derive(Debug, Clone)]
pub struct TelemetryHistory {
    cap: usize,
    pub cpu_total: RingSeries,
    pub cpu_user: RingSeries,
    pub cpu_sys: RingSeries,
    pub cpu_iowait: RingSeries,
    pub per_core: Vec<RingSeries>,
    pub mem_used_pct: RingSeries,
    pub mem_swap_pct: RingSeries,
    pub gpu_util: HashMap<String, RingSeries>,
    pub gpu_vram_pct: HashMap<String, RingSeries>,
    pub gpu_has_vram_pct: HashSet<String>,
    pub gpu_known_engines: HashMap<String, Vec<(String, retch_sysinfo::GpuEngineKind)>>,
    pub npu_util: HashMap<String, RingSeries>,
    pub net_rx_total: RingSeries,
    pub net_tx_total: RingSeries,
    pub net_rx_ceil: GraphScale,
    pub net_tx_ceil: GraphScale,
    pub net_iface_rx: HashMap<String, RingSeries>,
    pub net_iface_tx: HashMap<String, RingSeries>,
    pub net_iface_rx_ceil: HashMap<String, GraphScale>,
    pub net_iface_tx_ceil: HashMap<String, GraphScale>,
    pub disk_read_total: RingSeries,
    pub disk_write_total: RingSeries,
    pub disk_read_ceil: GraphScale,
    pub disk_write_ceil: GraphScale,
    pub disk_dev_read: HashMap<String, RingSeries>,
    pub disk_dev_write: HashMap<String, RingSeries>,
    pub disk_dev_read_ceil: HashMap<String, GraphScale>,
    pub disk_dev_write_ceil: HashMap<String, GraphScale>,
    pub sensor_temps: HashMap<String, RingSeries>,
}

impl TelemetryHistory {
    /// Creates an empty history with capacity `cap` samples per series.
    pub fn new(cap: usize) -> Self {
        let cap = cap.max(10);
        Self {
            cap,
            cpu_total: RingSeries::new(cap),
            cpu_user: RingSeries::new(cap),
            cpu_sys: RingSeries::new(cap),
            cpu_iowait: RingSeries::new(cap),
            per_core: Vec::new(),
            mem_used_pct: RingSeries::new(cap),
            mem_swap_pct: RingSeries::new(cap),
            gpu_util: HashMap::new(),
            gpu_vram_pct: HashMap::new(),
            gpu_has_vram_pct: HashSet::new(),
            gpu_known_engines: HashMap::new(),
            npu_util: HashMap::new(),
            net_rx_total: RingSeries::new(cap),
            net_tx_total: RingSeries::new(cap),
            net_rx_ceil: GraphScale::new(1024),
            net_tx_ceil: GraphScale::new(1024),
            net_iface_rx: HashMap::new(),
            net_iface_tx: HashMap::new(),
            net_iface_rx_ceil: HashMap::new(),
            net_iface_tx_ceil: HashMap::new(),
            disk_read_total: RingSeries::new(cap),
            disk_write_total: RingSeries::new(cap),
            disk_read_ceil: GraphScale::new(4096),
            disk_write_ceil: GraphScale::new(4096),
            disk_dev_read: HashMap::new(),
            disk_dev_write: HashMap::new(),
            disk_dev_read_ceil: HashMap::new(),
            disk_dev_write_ceil: HashMap::new(),
            sensor_temps: HashMap::new(),
        }
    }

    /// Configured capacity per ring series.
    pub fn capacity(&self) -> usize {
        self.cap
    }

    /// Pushes updated CPU readings into total, breakdown, and per-core rings.
    pub fn push_cpu(&mut self, cpu: &retch_sysinfo::CpuSnapshot) {
        self.cpu_total.push(f64::from(cpu.total.total_pct));
        let user_total = (cpu.total.user_pct.unwrap_or(0.0) + cpu.total.nice_pct.unwrap_or(0.0))
            .clamp(0.0, 100.0);
        self.cpu_user.push(f64::from(user_total));
        self.cpu_sys
            .push(f64::from(cpu.total.system_pct.unwrap_or(0.0)));
        self.cpu_iowait
            .push(f64::from(cpu.total.iowait_pct.unwrap_or(0.0)));
        if self.per_core.len() != cpu.cores.len() {
            self.per_core = (0..cpu.cores.len())
                .map(|_| RingSeries::new(self.cap))
                .collect();
        }
        for (idx, core) in cpu.cores.iter().enumerate() {
            self.per_core[idx].push(f64::from(core.usage.total_pct));
        }
    }

    /// Pushes memory and swap utilization percentages.
    pub fn push_memory(&mut self, mem: &retch_sysinfo::MemorySnapshot) {
        let ram_pct = if mem.total_bytes > 0 {
            (mem.used_bytes as f64 / mem.total_bytes as f64) * 100.0
        } else {
            0.0
        };
        let swap_pct = if mem.swap_total_bytes > 0 {
            (mem.swap_used_bytes as f64 / mem.swap_total_bytes as f64) * 100.0
        } else {
            0.0
        };
        self.mem_used_pct.push(ram_pct.clamp(0.0, 100.0));
        self.mem_swap_pct.push(swap_pct.clamp(0.0, 100.0));
    }

    /// Pushes per-GPU utilization and VRAM occupancy readings and remembers observed engines.
    pub fn push_gpus(&mut self, gpus: &[retch_sysinfo::GpuLiveSnapshot]) {
        for (i, g) in gpus.iter().enumerate() {
            let key = gpu_identity_key(i, g.card_id.as_deref(), &g.name);
            let util = effective_gpu_util_pct(g).map(f64::from).unwrap_or(0.0);
            let vram = g.mem_util_pct.map(f64::from).unwrap_or(0.0);
            self.gpu_util
                .entry(key.clone())
                .or_insert_with(|| RingSeries::new(self.cap))
                .push(util);
            self.gpu_vram_pct
                .entry(key.clone())
                .or_insert_with(|| RingSeries::new(self.cap))
                .push(vram);
            if g.mem_util_pct.is_some()
                || (g.vram_used_bytes.is_some() && g.vram_total_bytes.is_some())
            {
                self.gpu_has_vram_pct.insert(key.clone());
            }
            if !g.engines.is_empty() {
                let known = self.gpu_known_engines.entry(key).or_default();
                merge_known_engines(known, g.engines.iter().map(|e| (e.name.as_str(), e.kind)));
            }
        }
    }

    /// Pushes per-NPU utilization readings.
    pub fn push_npus(&mut self, npus: &[retch_sysinfo::NpuLiveSnapshot]) {
        for (i, n) in npus.iter().enumerate() {
            let key = format!("{i}:{}", n.name);
            let util = n.util_pct.map(f64::from).unwrap_or(0.0);
            self.npu_util
                .entry(key)
                .or_insert_with(|| RingSeries::new(self.cap))
                .push(util);
        }
    }

    /// Pushes aggregate and per-interface network RX/TX rates and updates ceilings.
    pub fn push_net(&mut self, nets: &[retch_sysinfo::NetIoSnapshot]) {
        let mut rx_sum = 0.0;
        let mut tx_sum = 0.0;
        for n in nets {
            rx_sum += n.rx_bytes_per_sec.max(0.0);
            tx_sum += n.tx_bytes_per_sec.max(0.0);
            let rx_max = {
                let s = self
                    .net_iface_rx
                    .entry(n.interface.clone())
                    .or_insert_with(|| RingSeries::new(self.cap));
                s.push(n.rx_bytes_per_sec);
                s.max()
            };
            self.net_iface_rx_ceil
                .entry(n.interface.clone())
                .or_insert_with(|| GraphScale::new(1024))
                .update_peak(rx_max);
            let tx_max = {
                let s = self
                    .net_iface_tx
                    .entry(n.interface.clone())
                    .or_insert_with(|| RingSeries::new(self.cap));
                s.push(n.tx_bytes_per_sec);
                s.max()
            };
            self.net_iface_tx_ceil
                .entry(n.interface.clone())
                .or_insert_with(|| GraphScale::new(1024))
                .update_peak(tx_max);
        }
        let seen: HashSet<&str> = nets.iter().map(|n| n.interface.as_str()).collect();
        self.net_iface_rx.retain(|k, _| seen.contains(k.as_str()));
        self.net_iface_tx.retain(|k, _| seen.contains(k.as_str()));
        self.net_iface_rx_ceil
            .retain(|k, _| seen.contains(k.as_str()));
        self.net_iface_tx_ceil
            .retain(|k, _| seen.contains(k.as_str()));
        self.net_rx_total.push(rx_sum);
        self.net_tx_total.push(tx_sum);
        self.net_rx_ceil.update_peak(self.net_rx_total.max());
        self.net_tx_ceil.update_peak(self.net_tx_total.max());
    }

    /// Pushes aggregate and per-device disk read/write rates and updates ceilings.
    pub fn push_disk(&mut self, disks: &[retch_sysinfo::DiskIoSnapshot]) {
        let mut r_sum = 0.0;
        let mut w_sum = 0.0;
        for d in disks {
            r_sum += d.read_bytes_per_sec.max(0.0);
            w_sum += d.write_bytes_per_sec.max(0.0);
            let r_max = {
                let s = self
                    .disk_dev_read
                    .entry(d.device.clone())
                    .or_insert_with(|| RingSeries::new(self.cap));
                s.push(d.read_bytes_per_sec);
                s.max()
            };
            self.disk_dev_read_ceil
                .entry(d.device.clone())
                .or_insert_with(|| GraphScale::new(4096))
                .update_peak(r_max);
            let w_max = {
                let s = self
                    .disk_dev_write
                    .entry(d.device.clone())
                    .or_insert_with(|| RingSeries::new(self.cap));
                s.push(d.write_bytes_per_sec);
                s.max()
            };
            self.disk_dev_write_ceil
                .entry(d.device.clone())
                .or_insert_with(|| GraphScale::new(4096))
                .update_peak(w_max);
        }
        let seen: HashSet<&str> = disks.iter().map(|d| d.device.as_str()).collect();
        self.disk_dev_read.retain(|k, _| seen.contains(k.as_str()));
        self.disk_dev_write.retain(|k, _| seen.contains(k.as_str()));
        self.disk_dev_read_ceil
            .retain(|k, _| seen.contains(k.as_str()));
        self.disk_dev_write_ceil
            .retain(|k, _| seen.contains(k.as_str()));
        self.disk_read_total.push(r_sum);
        self.disk_write_total.push(w_sum);
        self.disk_read_ceil.update_peak(self.disk_read_total.max());
        self.disk_write_ceil
            .update_peak(self.disk_write_total.max());
    }

    fn net_series_inner(&self, pinned: Option<&str>, now: Option<Instant>) -> DualIoSeries {
        let eval = |c: &GraphScale, peak: f64| match now {
            Some(t) => c.ceiling_with_peak_at(peak, t),
            None => c.snapped_ceiling_with_peak(peak),
        };
        if let Some(name) = pinned
            && let (Some(tx), Some(rx)) = (self.net_iface_tx.get(name), self.net_iface_rx.get(name))
        {
            let tx_peak = tx.max();
            let rx_peak = rx.max();
            return DualIoSeries {
                upper: tx.to_vec(),
                lower: rx.to_vec(),
                upper_max: self
                    .net_iface_tx_ceil
                    .get(name)
                    .map_or(tx_peak.max(1024.0), |c| eval(c, tx_peak)),
                lower_max: self
                    .net_iface_rx_ceil
                    .get(name)
                    .map_or(rx_peak.max(1024.0), |c| eval(c, rx_peak)),
                upper_now: tx.latest().unwrap_or(0.0),
                lower_now: rx.latest().unwrap_or(0.0),
                pinned_name: Some(name.to_string()),
            };
        }
        DualIoSeries {
            upper: self.net_tx_total.to_vec(),
            lower: self.net_rx_total.to_vec(),
            upper_max: eval(&self.net_tx_ceil, self.net_tx_total.max()),
            lower_max: eval(&self.net_rx_ceil, self.net_rx_total.max()),
            upper_now: self.net_tx_total.latest().unwrap_or(0.0),
            lower_now: self.net_rx_total.latest().unwrap_or(0.0),
            pinned_name: None,
        }
    }

    /// Resolves network TX (upper) and RX (lower) series for a pinned interface or aggregate.
    pub fn net_series(&self, pinned: Option<&str>, now: Instant) -> DualIoSeries {
        self.net_series_inner(pinned, Some(now))
    }

    /// Resolves network TX (upper) and RX (lower) series with snapped power-of-two ceilings.
    pub fn net_series_snapped(&self, pinned: Option<&str>) -> DualIoSeries {
        self.net_series_inner(pinned, None)
    }

    fn disk_series_inner(&self, pinned: Option<&str>, now: Option<Instant>) -> DualIoSeries {
        let eval = |c: &GraphScale, peak: f64| match now {
            Some(t) => c.ceiling_with_peak_at(peak, t),
            None => c.snapped_ceiling_with_peak(peak),
        };
        if let Some(name) = pinned
            && let (Some(read), Some(write)) =
                (self.disk_dev_read.get(name), self.disk_dev_write.get(name))
        {
            let r_peak = read.max();
            let w_peak = write.max();
            return DualIoSeries {
                upper: read.to_vec(),
                lower: write.to_vec(),
                upper_max: self
                    .disk_dev_read_ceil
                    .get(name)
                    .map_or(r_peak.max(4096.0), |c| eval(c, r_peak)),
                lower_max: self
                    .disk_dev_write_ceil
                    .get(name)
                    .map_or(w_peak.max(4096.0), |c| eval(c, w_peak)),
                upper_now: read.latest().unwrap_or(0.0),
                lower_now: write.latest().unwrap_or(0.0),
                pinned_name: Some(name.to_string()),
            };
        }
        DualIoSeries {
            upper: self.disk_read_total.to_vec(),
            lower: self.disk_write_total.to_vec(),
            upper_max: eval(&self.disk_read_ceil, self.disk_read_total.max()),
            lower_max: eval(&self.disk_write_ceil, self.disk_write_total.max()),
            upper_now: self.disk_read_total.latest().unwrap_or(0.0),
            lower_now: self.disk_write_total.latest().unwrap_or(0.0),
            pinned_name: None,
        }
    }

    /// Resolves disk read (upper) and write (lower) series for a pinned device or aggregate.
    pub fn disk_series(&self, pinned: Option<&str>, now: Instant) -> DualIoSeries {
        self.disk_series_inner(pinned, Some(now))
    }

    /// Resolves disk read (upper) and write (lower) series with snapped power-of-two ceilings.
    pub fn disk_series_snapped(&self, pinned: Option<&str>) -> DualIoSeries {
        self.disk_series_inner(pinned, None)
    }

    /// Returns `true` when any auto-scaled I/O ceiling is mid-transition at `now`.
    pub fn is_scale_transitioning(&self, now: Instant) -> bool {
        self.net_rx_ceil.is_transitioning(now)
            || self.net_tx_ceil.is_transitioning(now)
            || self.disk_read_ceil.is_transitioning(now)
            || self.disk_write_ceil.is_transitioning(now)
            || self
                .net_iface_rx_ceil
                .values()
                .any(|s| s.is_transitioning(now))
            || self
                .net_iface_tx_ceil
                .values()
                .any(|s| s.is_transitioning(now))
            || self
                .disk_dev_read_ceil
                .values()
                .any(|s| s.is_transitioning(now))
            || self
                .disk_dev_write_ceil
                .values()
                .any(|s| s.is_transitioning(now))
    }

    /// Pushes sensor temperature readings keyed by `"{chip}:{label}"`.
    pub fn push_sensors(&mut self, sensors: &retch_sysinfo::SensorsSnapshot) {
        for t in &sensors.temperatures {
            let key = format!("{}:{}", t.chip, t.label);
            self.sensor_temps
                .entry(key)
                .or_insert_with(|| RingSeries::new(self.cap))
                .push(f64::from(t.temp_c));
        }
    }
}

/// Phase-continuous horizontal scroll tracker for time-series braille waves.
///
/// The returned phase lives in `[-2.0, 0.0]` (normally gliding monotonically from `-1.0` to `0.0`
/// over one sampling interval). On every new sample after the first, `phase` steps back by `1.0`
/// from the current visual phase so `(samples.len() - 1) + phase` is strictly continuous across
/// sample arrivals and ring evictions without ever extrapolating past the newest sample.
#[derive(Debug, Clone, Copy)]
pub struct GraphScroll {
    newest_at: Option<Instant>,
    pace: Duration,
    phase: f64,
    paused_at: Option<Instant>,
}

impl GraphScroll {
    /// Creates a new scroll tracker seeded with the configured sampling `interval`.
    pub fn new(interval: Duration) -> Self {
        Self {
            newest_at: None,
            pace: interval.max(Duration::from_millis(1)),
            phase: 0.0,
            paused_at: None,
        }
    }

    /// Records a newly appended sample at `now`, stepping phase back by `1.0` after the first.
    pub fn record_sample(&mut self, now: Instant, configured_interval: Duration) {
        let cfg = configured_interval.max(Duration::from_millis(1));
        if self.paused_at.is_some() {
            self.newest_at = Some(now);
            self.pace = cfg;
            self.phase = 0.0;
            self.paused_at = Some(now);
            return;
        }
        if let Some(prev) = self.newest_at {
            let cur = self.fraction_at(now);
            let measured = now.saturating_duration_since(prev);
            let min_p = cfg.mul_f64(0.5).max(Duration::from_millis(50));
            let max_p = cfg.mul_f64(2.0).max(min_p);
            self.pace = measured.clamp(min_p, max_p);
            self.phase = (cur - 1.0).clamp(-2.0, 0.0);
            self.newest_at = Some(now);
        } else {
            self.newest_at = Some(now);
            self.pace = cfg;
            self.phase = 0.0;
        }
    }

    /// Freezes or resumes horizontal scrolling without jumping the visual phase.
    pub fn set_paused(&mut self, paused: bool, now: Instant, configured_interval: Duration) {
        if paused && self.paused_at.is_none() {
            self.paused_at = Some(now);
        } else if !paused && self.paused_at.is_some() {
            let frozen = self.fraction_at(now);
            self.paused_at = None;
            self.phase = frozen;
            self.pace = configured_interval.max(Duration::from_millis(1));
            if self.newest_at.is_some() {
                self.newest_at = Some(now);
            }
        }
    }

    /// Updates the pacing interval while preserving the current visual phase.
    pub fn set_interval(&mut self, configured_interval: Duration, now: Instant) {
        if self.newest_at.is_some() && self.paused_at.is_none() {
            self.phase = self.fraction_at(now);
            self.newest_at = Some(now);
        }
        self.pace = configured_interval.max(Duration::from_millis(1));
    }

    /// Returns the continuous scroll phase in `[-2.0, 0.0]` at instant `now`.
    pub fn fraction_at(&self, now: Instant) -> f64 {
        let Some(newest_at) = self.newest_at else {
            return 0.0;
        };
        let t = self.paused_at.unwrap_or(now);
        let elapsed = t.saturating_duration_since(newest_at).as_secs_f64();
        let step = self.pace.as_secs_f64();
        if !step.is_finite() || step <= 0.0 {
            return 0.0;
        }
        let speed = (-self.phase).max(1.0);
        (self.phase + (elapsed / step) * speed).min(0.0)
    }

    /// Returns `true` while the wave is actively gliding toward `0.0`.
    pub fn is_scrolling(&self, now: Instant) -> bool {
        self.paused_at.is_none() && self.newest_at.is_some() && self.fraction_at(now) < -1e-6
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_series_evicts_oldest_and_sanitizes_non_finite() {
        let mut r = RingSeries::new(3);
        assert!(r.is_empty());
        r.push(1.0);
        r.push(f64::NAN);
        r.push(5.0);
        r.push(2.0);
        assert_eq!(r.len(), 3);
        assert_eq!(r.to_vec(), vec![0.0, 5.0, 2.0]);
        assert_eq!(r.latest(), Some(2.0));
        assert_eq!(r.max(), 5.0);
    }

    #[test]
    fn graph_scale_uses_power_of_two_steps_holds_and_eases() {
        let t0 = Instant::now();
        let mut s = GraphScale::new(100);
        assert!(!s.is_transitioning(t0));

        // 500 rounds up to the next power of two (512) and eases upward over 1.2s.
        s.update_peak_at(500.0, t0);
        assert!(s.is_transitioning(t0 + Duration::from_millis(600)));
        let mid_up = s.ceiling_at(t0 + Duration::from_millis(600));
        assert!(mid_up > 100.0 && mid_up < 512.0, "got {mid_up}");
        assert_eq!(
            s.ceiling_with_peak_at(500.0, t0 + Duration::from_millis(100)),
            500.0
        );
        let settled_up = t0 + Duration::from_millis(1300);
        assert_eq!(s.ceiling_at(settled_up), 512.0);
        assert!(!s.is_transitioning(settled_up));

        // Downward drop holds for 5s before easing downward over 6s.
        s.update_peak_at(0.0, settled_up);
        let during_hold = settled_up + Duration::from_secs(4);
        s.update_peak_at(0.0, during_hold);
        assert_eq!(s.ceiling_at(during_hold), 512.0);
        assert!(!s.is_transitioning(during_hold));

        let start_down = settled_up + Duration::from_secs(5);
        s.update_peak_at(0.0, start_down);
        assert!(s.is_transitioning(start_down + Duration::from_secs(3)));
        let mid_down = s.ceiling_at(start_down + Duration::from_secs(3));
        assert!(mid_down < 512.0 && mid_down > 100.0, "got {mid_down}");
        let settled_down = start_down + Duration::from_secs(6);
        assert_eq!(s.ceiling_at(settled_down), 128.0);
        assert!(!s.is_transitioning(settled_down));
    }

    #[test]
    fn graph_scale_snapped_ceiling_jumps_to_target_and_keeps_hold() {
        let t0 = Instant::now();
        let mut s = GraphScale::new(100);
        s.update_peak_at(500.0, t0);
        // Immediately returns target 512.0 without waiting for 1.2 s ease-up.
        assert_eq!(s.snapped_ceiling_with_peak(500.0), 512.0);
        assert_eq!(s.snapped_ceiling_with_peak(0.0), 512.0);

        // Downward hold for 5 s stays at 512.0, then snaps straight to 128.0.
        let t1 = t0 + Duration::from_millis(1300);
        s.update_peak_at(0.0, t1);
        s.update_peak_at(0.0, t1 + Duration::from_secs(4));
        assert_eq!(s.snapped_ceiling_with_peak(0.0), 512.0);

        s.update_peak_at(0.0, t1 + Duration::from_secs(5));
        assert_eq!(s.snapped_ceiling_with_peak(0.0), 128.0);

        let mut hist = TelemetryHistory::new(10);
        let mut net = retch_sysinfo::NetIoSnapshot::default();
        net.interface = "eth0".to_string();
        net.tx_bytes_per_sec = 5_000.0;
        net.rx_bytes_per_sec = 9_000.0;
        hist.push_net(&[net]);
        let mut disk = retch_sysinfo::DiskIoSnapshot::default();
        disk.device = "nvme0n1".to_string();
        disk.read_bytes_per_sec = 20_000.0;
        disk.write_bytes_per_sec = 50_000.0;
        hist.push_disk(&[disk]);

        let net_agg = hist.net_series_snapped(None);
        assert_eq!(net_agg.upper_max, 8192.0);
        assert_eq!(net_agg.lower_max, 16384.0);
        let net_pin = hist.net_series_snapped(Some("eth0"));
        assert_eq!(net_pin.upper_max, 8192.0);
        assert_eq!(net_pin.lower_max, 16384.0);

        let disk_agg = hist.disk_series_snapped(None);
        assert_eq!(disk_agg.upper_max, 32768.0);
        assert_eq!(disk_agg.lower_max, 65536.0);
        let disk_pin = hist.disk_series_snapped(Some("nvme0n1"));
        assert_eq!(disk_pin.upper_max, 32768.0);
        assert_eq!(disk_pin.lower_max, 65536.0);
    }

    #[test]
    fn graph_scroll_first_sample_is_static() {
        let interval = Duration::from_secs(1);
        let t0 = Instant::now();
        let mut scroll = GraphScroll::new(interval);
        assert_eq!(scroll.fraction_at(t0), 0.0);
        assert!(!scroll.is_scrolling(t0));
        scroll.record_sample(t0, interval);
        assert_eq!(scroll.fraction_at(t0), 0.0);
        assert_eq!(scroll.fraction_at(t0 + Duration::from_millis(500)), 0.0);
        assert!(!scroll.is_scrolling(t0));
    }

    #[test]
    fn graph_scroll_glides_monotonically_and_settles_at_zero() {
        let interval = Duration::from_secs(1);
        let t0 = Instant::now();
        let mut scroll = GraphScroll::new(interval);
        scroll.record_sample(t0, interval);
        let t1 = t0 + interval;
        scroll.record_sample(t1, interval);

        let f_start = scroll.fraction_at(t1);
        let f_mid = scroll.fraction_at(t1 + Duration::from_millis(500));
        let f_end = scroll.fraction_at(t1 + interval);
        let f_late = scroll.fraction_at(t1 + Duration::from_secs(5));

        assert!((f_start - (-1.0)).abs() < 1e-12);
        assert!((f_mid - (-0.5)).abs() < 1e-12);
        assert!((f_end - 0.0).abs() < 1e-12);
        assert_eq!(f_late, 0.0);
        assert!(scroll.is_scrolling(t1 + Duration::from_millis(100)));
        assert!(!scroll.is_scrolling(t1 + interval));
    }

    #[test]
    fn graph_scroll_early_arrival_preserves_coordinate_continuity() {
        let interval = Duration::from_secs(1);
        let t0 = Instant::now();
        let mut scroll = GraphScroll::new(interval);
        scroll.record_sample(t0, interval);
        let t1 = t0 + interval;
        scroll.record_sample(t1, interval);

        let n_before = 2usize;
        let t2 = t1 + Duration::from_millis(600);
        let frac_before = scroll.fraction_at(t2);
        let coord_before = (n_before - 1) as f64 + frac_before;

        scroll.record_sample(t2, interval);
        let n_after = 3usize;
        let frac_after = scroll.fraction_at(t2);
        let coord_after = (n_after - 1) as f64 + frac_after;

        assert!(
            (coord_before - coord_after).abs() < 1e-12,
            "before={coord_before} after={coord_after}"
        );
        // Catches up monotonically to 0.0.
        let mut prev = frac_after;
        for ms in [100u64, 200, 300, 400, 600, 1000] {
            let cur = scroll.fraction_at(t2 + Duration::from_millis(ms));
            assert!(cur >= prev - 1e-12, "phase moved backward: {prev} -> {cur}");
            prev = cur;
        }
        assert_eq!(prev, 0.0);
    }

    #[test]
    fn graph_scroll_pause_freezes_and_resumes_without_jumping() {
        let interval = Duration::from_secs(1);
        let t0 = Instant::now();
        let mut scroll = GraphScroll::new(interval);
        scroll.record_sample(t0, interval);
        let t1 = t0 + interval;
        scroll.record_sample(t1, interval);

        let t_pause = t1 + Duration::from_millis(400);
        let expected_frozen = scroll.fraction_at(t_pause);
        scroll.set_paused(true, t_pause, interval);
        assert!(!scroll.is_scrolling(t_pause));
        assert_eq!(
            scroll.fraction_at(t_pause + Duration::from_secs(5)),
            expected_frozen
        );

        let t_resume = t_pause + Duration::from_secs(5);
        scroll.set_paused(false, t_resume, interval);
        assert!(
            (scroll.fraction_at(t_resume) - expected_frozen).abs() < 1e-12,
            "resume jumped from {expected_frozen}"
        );
        assert!(scroll.is_scrolling(t_resume));
        let later = scroll.fraction_at(t_resume + Duration::from_millis(200));
        assert!(later > expected_frozen);
        assert_eq!(scroll.fraction_at(t_resume + Duration::from_secs(2)), 0.0);
    }

    #[test]
    fn push_npus_records_per_device_series() {
        let mut hist = TelemetryHistory::new(10);
        let mut n0 = retch_sysinfo::NpuLiveSnapshot::default();
        n0.name = "AMD NPU".to_string();
        n0.util_pct = Some(37);
        let mut n1 = retch_sysinfo::NpuLiveSnapshot::default();
        n1.name = "Idle NPU".to_string();
        n1.util_pct = None;
        hist.push_npus(&[n0, n1]);
        assert_eq!(hist.npu_util.get("0:AMD NPU").unwrap().latest(), Some(37.0));
        assert_eq!(hist.npu_util.get("1:Idle NPU").unwrap().latest(), Some(0.0));
    }

    #[test]
    fn gpu_effective_util_and_known_engines_survive_suspend() {
        let mut hist = TelemetryHistory::new(10);
        assert_eq!(
            effective_gpu_util_from_engines(false, None, [12.0, 34.5, f32::NAN].into_iter()),
            Some(34.5)
        );
        assert_eq!(
            effective_gpu_util_from_engines(false, Some(42), [10.0, 90.0].into_iter()),
            Some(42.0)
        );
        assert_eq!(
            effective_gpu_util_from_engines(false, Some(150), [].into_iter()),
            Some(100.0)
        );
        assert_eq!(
            effective_gpu_util_from_engines(true, Some(50), [80.0].into_iter()),
            None
        );

        let key = gpu_series_key(0, "Intel Iris Xe");
        let known = hist.gpu_known_engines.entry(key.clone()).or_default();
        merge_known_engines(
            known,
            [
                ("Media", retch_sysinfo::GpuEngineKind::Video),
                ("GFX", retch_sysinfo::GpuEngineKind::Graphics),
            ]
            .into_iter(),
        );
        assert_eq!(
            known,
            &vec![
                ("GFX".to_string(), retch_sysinfo::GpuEngineKind::Graphics),
                ("Media".to_string(), retch_sysinfo::GpuEngineKind::Video),
            ]
        );

        // Suspended tick returns None effective util and preserves known engines.
        let mut susp = retch_sysinfo::GpuLiveSnapshot::default();
        susp.name = "Intel Iris Xe".to_string();
        susp.suspended = true;
        assert_eq!(effective_gpu_util_pct(&susp), None);

        hist.push_gpus(&[susp]);
        assert_eq!(hist.gpu_util.get(&key).unwrap().latest(), Some(0.0));
        assert_eq!(hist.gpu_known_engines.get(&key).unwrap().len(), 2);

        // Merging a later tick with an extra engine keeps all observed engines sorted and deduped.
        let known = hist.gpu_known_engines.entry(key.clone()).or_default();
        merge_known_engines(
            known,
            [
                ("Copy", retch_sysinfo::GpuEngineKind::Copy),
                ("GFX", retch_sysinfo::GpuEngineKind::Graphics),
            ]
            .into_iter(),
        );
        let known = hist.gpu_known_engines.get(&key).unwrap();
        assert_eq!(known.len(), 3);
        assert_eq!(known[0].0, "GFX");
        assert_eq!(known[1].0, "Copy");
        assert_eq!(known[2].0, "Media");
    }

    #[test]
    fn dual_io_series_returns_pinned_device_and_falls_back_to_aggregate() {
        let mut hist = TelemetryHistory::new(10);
        let mut eth0 = retch_sysinfo::NetIoSnapshot::default();
        eth0.interface = "eth0".to_string();
        eth0.rx_bytes_per_sec = 100.0;
        eth0.tx_bytes_per_sec = 200.0;
        let mut wlan0 = retch_sysinfo::NetIoSnapshot::default();
        wlan0.interface = "wlan0".to_string();
        wlan0.rx_bytes_per_sec = 500.0;
        wlan0.tx_bytes_per_sec = 300.0;
        hist.push_net(&[eth0, wlan0]);

        let mut nvme = retch_sysinfo::DiskIoSnapshot::default();
        nvme.device = "nvme0n1".to_string();
        nvme.read_bytes_per_sec = 1_000.0;
        nvme.write_bytes_per_sec = 2_000.0;
        let mut sda = retch_sysinfo::DiskIoSnapshot::default();
        sda.device = "sda".to_string();
        sda.read_bytes_per_sec = 300.0;
        sda.write_bytes_per_sec = 400.0;
        hist.push_disk(&[nvme, sda]);

        let now = Instant::now();
        let net_agg = hist.net_series(None, now);
        assert_eq!(net_agg.pinned_name, None);
        assert_eq!(net_agg.upper_now, 500.0);
        assert_eq!(net_agg.lower_now, 600.0);

        let net_pin = hist.net_series(Some("eth0"), now);
        assert_eq!(net_pin.pinned_name.as_deref(), Some("eth0"));
        assert_eq!(net_pin.upper_now, 200.0);
        assert_eq!(net_pin.lower_now, 100.0);

        let net_missing = hist.net_series(Some("missing0"), now);
        assert_eq!(net_missing.pinned_name, None);
        assert_eq!(net_missing.upper_now, 500.0);

        let disk_agg = hist.disk_series(None, now);
        assert_eq!(disk_agg.pinned_name, None);
        assert_eq!(disk_agg.upper_now, 1_300.0);
        assert_eq!(disk_agg.lower_now, 2_400.0);

        let disk_pin = hist.disk_series(Some("nvme0n1"), now);
        assert_eq!(disk_pin.pinned_name.as_deref(), Some("nvme0n1"));
        assert_eq!(disk_pin.upper_now, 1_000.0);
        assert_eq!(disk_pin.lower_now, 2_000.0);

        let disk_missing = hist.disk_series(Some("nope"), now);
        assert_eq!(disk_missing.pinned_name, None);
        assert_eq!(disk_missing.lower_now, 2_400.0);

        // Next tick without `eth0` or `nvme0n1` prunes stale entries and falls back to aggregate.
        let mut wlan_only = retch_sysinfo::NetIoSnapshot::default();
        wlan_only.interface = "wlan0".to_string();
        wlan_only.rx_bytes_per_sec = 700.0;
        wlan_only.tx_bytes_per_sec = 400.0;
        hist.push_net(&[wlan_only]);

        let mut sda_only = retch_sysinfo::DiskIoSnapshot::default();
        sda_only.device = "sda".to_string();
        sda_only.read_bytes_per_sec = 800.0;
        sda_only.write_bytes_per_sec = 900.0;
        hist.push_disk(&[sda_only]);

        let eth_gone = hist.net_series(Some("eth0"), now);
        assert_eq!(eth_gone.pinned_name, None);
        assert_eq!(eth_gone.upper_now, 400.0);
        assert_eq!(eth_gone.lower_now, 700.0);

        let nvme_gone = hist.disk_series(Some("nvme0n1"), now);
        assert_eq!(nvme_gone.pinned_name, None);
        assert_eq!(nvme_gone.upper_now, 800.0);
        assert_eq!(nvme_gone.lower_now, 900.0);
    }

    #[test]
    fn gpu_identity_key_prefers_card_id_over_driver_name() {
        assert_eq!(
            gpu_identity_key(0, Some("card0"), "NVIDIA GeForce MX550"),
            "card:card0"
        );
        assert_eq!(
            gpu_identity_key(0, Some(" card0 "), "TU117M [GeForce MX550]"),
            "card:card0"
        );
        assert_eq!(
            gpu_identity_key(1, Some(""), "Fallback GPU"),
            gpu_series_key(1, "Fallback GPU")
        );
        assert_eq!(
            gpu_identity_key(1, None, "Fallback GPU"),
            gpu_series_key(1, "Fallback GPU")
        );
    }
}

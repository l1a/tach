// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Fixed-capacity telemetry ring buffers and smooth decaying Y-axis ceilings.

use std::collections::{HashMap, VecDeque};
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

/// Smoothly decaying graph ceiling so transient spikes expand headroom immediately
/// and settle back gently instead of snapping erratically.
#[derive(Debug, Clone)]
pub struct DecayingCeiling {
    current: f64,
    floor: f64,
    headroom: f64,
    decay: f64,
}

impl DecayingCeiling {
    /// Creates a ceiling starting at `floor` with peak headroom factor and per-tick decay.
    pub fn new(floor: f64, headroom: f64, decay: f64) -> Self {
        let floor = floor.max(1.0);
        Self {
            current: floor,
            floor,
            headroom: headroom.max(1.0),
            decay: decay.clamp(0.01, 0.99),
        }
    }

    /// Updates the ceiling using the latest observed value and current window peak.
    pub fn update(&mut self, latest: f64, window_peak: f64) -> f64 {
        let sample = if latest.is_finite() {
            latest.max(0.0)
        } else {
            0.0
        };
        let peak = if window_peak.is_finite() {
            window_peak.max(0.0)
        } else {
            0.0
        };
        let target = (peak.max(sample) * self.headroom).max(self.floor);
        if target >= self.current {
            self.current = target;
        } else {
            self.current = (self.current * self.decay + target * (1.0 - self.decay)).max(target);
        }
        self.current
    }

    /// Current ceiling value (always positive and finite).
    pub fn value(&self) -> f64 {
        self.current
    }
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
    pub net_rx_total: RingSeries,
    pub net_tx_total: RingSeries,
    pub net_rx_ceil: DecayingCeiling,
    pub net_tx_ceil: DecayingCeiling,
    pub net_iface_rx: HashMap<String, RingSeries>,
    pub net_iface_tx: HashMap<String, RingSeries>,
    pub disk_read_total: RingSeries,
    pub disk_write_total: RingSeries,
    pub disk_read_ceil: DecayingCeiling,
    pub disk_write_ceil: DecayingCeiling,
    pub disk_dev_read: HashMap<String, RingSeries>,
    pub disk_dev_write: HashMap<String, RingSeries>,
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
            net_rx_total: RingSeries::new(cap),
            net_tx_total: RingSeries::new(cap),
            net_rx_ceil: DecayingCeiling::new(64.0 * 1024.0, 1.15, 0.88),
            net_tx_ceil: DecayingCeiling::new(64.0 * 1024.0, 1.15, 0.88),
            net_iface_rx: HashMap::new(),
            net_iface_tx: HashMap::new(),
            disk_read_total: RingSeries::new(cap),
            disk_write_total: RingSeries::new(cap),
            disk_read_ceil: DecayingCeiling::new(256.0 * 1024.0, 1.15, 0.88),
            disk_write_ceil: DecayingCeiling::new(256.0 * 1024.0, 1.15, 0.88),
            disk_dev_read: HashMap::new(),
            disk_dev_write: HashMap::new(),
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
        self.cpu_user.push(f64::from(cpu.total.user_pct));
        self.cpu_sys.push(f64::from(cpu.total.system_pct));
        self.cpu_iowait.push(f64::from(cpu.total.iowait_pct));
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

    /// Pushes per-GPU utilization and VRAM occupancy readings.
    pub fn push_gpus(&mut self, gpus: &[retch_sysinfo::GpuLiveSnapshot]) {
        for (i, g) in gpus.iter().enumerate() {
            let key = format!("{i}:{}", g.name);
            let util = g.util_pct.map(f64::from).unwrap_or(0.0);
            let vram = g.mem_util_pct.map(f64::from).unwrap_or(0.0);
            self.gpu_util
                .entry(key.clone())
                .or_insert_with(|| RingSeries::new(self.cap))
                .push(util);
            self.gpu_vram_pct
                .entry(key)
                .or_insert_with(|| RingSeries::new(self.cap))
                .push(vram);
        }
    }

    /// Pushes aggregate and per-interface network RX/TX rates and updates ceilings.
    pub fn push_net(&mut self, nets: &[retch_sysinfo::NetIoSnapshot]) {
        let mut rx_sum = 0.0;
        let mut tx_sum = 0.0;
        for n in nets {
            rx_sum += n.rx_bytes_per_sec.max(0.0);
            tx_sum += n.tx_bytes_per_sec.max(0.0);
            self.net_iface_rx
                .entry(n.interface.clone())
                .or_insert_with(|| RingSeries::new(self.cap))
                .push(n.rx_bytes_per_sec);
            self.net_iface_tx
                .entry(n.interface.clone())
                .or_insert_with(|| RingSeries::new(self.cap))
                .push(n.tx_bytes_per_sec);
        }
        self.net_rx_total.push(rx_sum);
        self.net_tx_total.push(tx_sum);
        self.net_rx_ceil.update(rx_sum, self.net_rx_total.max());
        self.net_tx_ceil.update(tx_sum, self.net_tx_total.max());
    }

    /// Pushes aggregate and per-device disk read/write rates and updates ceilings.
    pub fn push_disk(&mut self, disks: &[retch_sysinfo::DiskIoSnapshot]) {
        let mut r_sum = 0.0;
        let mut w_sum = 0.0;
        for d in disks {
            r_sum += d.read_bytes_per_sec.max(0.0);
            w_sum += d.write_bytes_per_sec.max(0.0);
            self.disk_dev_read
                .entry(d.device.clone())
                .or_insert_with(|| RingSeries::new(self.cap))
                .push(d.read_bytes_per_sec);
            self.disk_dev_write
                .entry(d.device.clone())
                .or_insert_with(|| RingSeries::new(self.cap))
                .push(d.write_bytes_per_sec);
        }
        self.disk_read_total.push(r_sum);
        self.disk_write_total.push(w_sum);
        self.disk_read_ceil
            .update(r_sum, self.disk_read_total.max());
        self.disk_write_ceil
            .update(w_sum, self.disk_write_total.max());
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

/// Computes continuous sub-sample horizontal scroll phase in `[0.0, 1.0)`.
pub fn scroll_frac(now: Instant, last_sample_at: Instant, interval: Duration, paused: bool) -> f64 {
    if paused || interval.is_zero() {
        return 0.0;
    }
    let elapsed = now.saturating_duration_since(last_sample_at).as_secs_f64();
    let step = interval.as_secs_f64();
    if !step.is_finite() || step <= 0.0 {
        return 0.0;
    }
    (elapsed / step).clamp(0.0, 0.999)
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
    fn decaying_ceiling_jumps_up_and_decays_smoothly() {
        let mut c = DecayingCeiling::new(100.0, 1.15, 0.5);
        assert_eq!(c.update(500.0, 500.0), 575.0);
        let next = c.update(10.0, 10.0);
        assert!(next < 575.0 && next > 100.0);
        for _ in 0..30 {
            c.update(0.0, 0.0);
        }
        assert!((c.value() - 100.0).abs() < 1.0);
    }

    #[test]
    fn scroll_frac_stays_bounded_and_zero_when_paused() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(500);
        let frac = scroll_frac(t1, t0, Duration::from_secs(1), false);
        assert!((frac - 0.5).abs() < 0.01);
        assert_eq!(scroll_frac(t1, t0, Duration::from_secs(1), true), 0.0);
        let t_late = t0 + Duration::from_secs(5);
        assert!(scroll_frac(t_late, t0, Duration::from_secs(1), false) < 1.0);
    }
}

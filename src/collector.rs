// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! Background live-telemetry collector thread publishing immutable snapshots to the UI.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use retch_sysinfo::{
    GpuLiveSnapshot, LiveCollector, LiveMask, LiveOptions, LiveSnapshot, ProcessDetail,
    ProcessEnvVar, ProcessSnapshot, SocketProtocol, SocketState, StaticHardware, inspect_process,
    inspect_process_env,
};

use crate::history::{GraphScroll, RingSeries, TelemetryHistory};

const INSPECT_HISTORY_CAP: usize = 40;

type TcpSocketKey = (
    SocketProtocol,
    std::net::IpAddr,
    u16,
    Option<std::net::IpAddr>,
    Option<u16>,
);

/// Bounded per-process live history ring buffers scoped to the currently inspected `(pid, start_id)`.
#[derive(Debug, Clone)]
pub struct InspectedHistory {
    pub target: Option<(u32, u64)>,
    pub cpu_pct: RingSeries,
    pub mem_rss_bytes: RingSeries,
    pub io_bytes_per_sec: RingSeries,
    pub net_tx_bytes_per_sec: Option<f64>,
    pub net_rx_bytes_per_sec: Option<f64>,
    pub net_bytes_per_sec: RingSeries,
    net_prev_at: Option<Instant>,
    net_prev_counters: HashMap<TcpSocketKey, (u64, u64, Instant)>,
    net_prev_seen_keys: HashSet<TcpSocketKey>,
    net_prev_diag_valid: bool,
    net_seen_any_counters: bool,
}

impl Default for InspectedHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl InspectedHistory {
    /// Creates an empty per-process history buffer with no active target.
    pub fn new() -> Self {
        Self {
            target: None,
            cpu_pct: RingSeries::new(INSPECT_HISTORY_CAP),
            mem_rss_bytes: RingSeries::new(INSPECT_HISTORY_CAP),
            io_bytes_per_sec: RingSeries::new(INSPECT_HISTORY_CAP),
            net_tx_bytes_per_sec: None,
            net_rx_bytes_per_sec: None,
            net_bytes_per_sec: RingSeries::new(INSPECT_HISTORY_CAP),
            net_prev_at: None,
            net_prev_counters: HashMap::new(),
            net_prev_seen_keys: HashSet::new(),
            net_prev_diag_valid: false,
            net_seen_any_counters: false,
        }
    }

    /// Clears all retained series and binds the buffer to `target`.
    pub fn reset(&mut self, target: Option<(u32, u64)>) {
        self.target = target;
        self.cpu_pct = RingSeries::new(INSPECT_HISTORY_CAP);
        self.mem_rss_bytes = RingSeries::new(INSPECT_HISTORY_CAP);
        self.io_bytes_per_sec = RingSeries::new(INSPECT_HISTORY_CAP);
        self.net_tx_bytes_per_sec = None;
        self.net_rx_bytes_per_sec = None;
        self.net_bytes_per_sec = RingSeries::new(INSPECT_HISTORY_CAP);
        self.net_prev_at = None;
        self.net_prev_counters.clear();
        self.net_prev_seen_keys.clear();
        self.net_prev_diag_valid = false;
        self.net_seen_any_counters = false;
    }

    /// Appends one telemetry sample when `proc` matches the bound `(pid, start_id)` target.
    pub fn push_proc(&mut self, proc: &ProcessSnapshot) {
        if self.target != Some((proc.pid, proc.start_id)) {
            return;
        }
        self.cpu_pct.push(f64::from(proc.cpu_pct));
        self.mem_rss_bytes.push(proc.mem_rss_bytes as f64);
        if proc.disk_read_bytes_per_sec.is_some() || proc.disk_write_bytes_per_sec.is_some() {
            let r = proc.disk_read_bytes_per_sec.unwrap_or(0.0).max(0.0);
            let w = proc.disk_write_bytes_per_sec.unwrap_or(0.0).max(0.0);
            self.io_bytes_per_sec.push(r + w);
        }
    }

    /// Clears live TCP rate readouts and baselines (for example when inspection fails or becomes restricted).
    pub fn clear_live_net_rate(&mut self) {
        self.net_tx_bytes_per_sec = None;
        self.net_rx_bytes_per_sec = None;
        self.net_prev_at = None;
        self.net_prev_counters.clear();
        self.net_prev_seen_keys.clear();
        self.net_prev_diag_valid = false;
    }

    /// Updates per-process TCP TX/RX byte rates and trend history from one [`ProcessDetail`] snapshot.
    pub fn push_detail(&mut self, detail: &ProcessDetail, now: Instant) {
        if self.target != Some((detail.pid, detail.start_id)) {
            return;
        }
        if detail.sockets_readable == Some(false) {
            self.clear_live_net_rate();
            return;
        }
        let mut curr_counters: HashMap<TcpSocketKey, (u64, u64)> = HashMap::new();
        let mut curr_seen_keys: HashSet<TcpSocketKey> = HashSet::new();
        let mut all_time_wait = true;
        let mut saw_non_listen_tcp = false;
        let mut has_non_timewait_missing_counters = false;

        for sock in &detail.sockets {
            if !matches!(sock.protocol, SocketProtocol::Tcp | SocketProtocol::Tcp6)
                || sock.state == SocketState::Listen
            {
                continue;
            }
            saw_non_listen_tcp = true;
            if sock.state != SocketState::TimeWait {
                all_time_wait = false;
            }
            let key: TcpSocketKey = (
                sock.protocol,
                sock.local_addr,
                sock.local_port,
                sock.remote_addr,
                sock.remote_port,
            );
            curr_seen_keys.insert(key);
            if sock.bytes_sent.is_some() || sock.bytes_received.is_some() {
                let tx = sock.bytes_sent.unwrap_or(0);
                let rx = sock.bytes_received.unwrap_or(0);
                let entry = curr_counters.entry(key).or_insert((0, 0));
                entry.0 = entry.0.max(tx);
                entry.1 = entry.1.max(rx);
            } else if sock.state != SocketState::TimeWait {
                has_non_timewait_missing_counters = true;
            }
        }
        let all_time_wait = saw_non_listen_tcp && all_time_wait;

        if !curr_counters.is_empty() {
            self.net_seen_any_counters = true;
            let mut tx_bps_sum = 0.0f64;
            let mut rx_bps_sum = 0.0f64;
            let mut saw_window = self.net_prev_at.is_some_and(|t| now > t);
            for (&key, &(tx, rx)) in &curr_counters {
                if let Some(&(ptx, prx, sock_prev_at)) = self.net_prev_counters.get(&key) {
                    let sock_dt = now.saturating_duration_since(sock_prev_at).as_secs_f64();
                    if sock_dt > 0.0 {
                        saw_window = true;
                        if tx >= ptx {
                            tx_bps_sum += (tx - ptx) as f64 / sock_dt;
                        }
                        if rx >= prx {
                            rx_bps_sum += (rx - prx) as f64 / sock_dt;
                        }
                    }
                } else if self.net_prev_diag_valid
                    && !self.net_prev_seen_keys.contains(&key)
                    && let Some(prev_at) = self.net_prev_at
                {
                    let dt = now.saturating_duration_since(prev_at).as_secs_f64();
                    if dt > 0.0 {
                        tx_bps_sum += tx as f64 / dt;
                        rx_bps_sum += rx as f64 / dt;
                    }
                }
            }
            if saw_window {
                self.net_tx_bytes_per_sec = Some(tx_bps_sum);
                self.net_rx_bytes_per_sec = Some(rx_bps_sum);
                self.net_bytes_per_sec.push(tx_bps_sum + rx_bps_sum);
            }
            // Prune closed sockets while preserving baselines of still-open sockets temporarily missing counters.
            self.net_prev_counters
                .retain(|k, _| curr_seen_keys.contains(k));
            for (key, (tx, rx)) in curr_counters {
                self.net_prev_counters.insert(key, (tx, rx, now));
            }
            self.net_prev_at = Some(now);
            self.net_prev_seen_keys = curr_seen_keys;
            self.net_prev_diag_valid = !has_non_timewait_missing_counters;
        } else if curr_seen_keys.is_empty() || all_time_wait {
            if self.net_seen_any_counters && detail.sockets_readable == Some(true) {
                if self
                    .net_prev_at
                    .is_some_and(|t| now.saturating_duration_since(t).as_secs_f64() > 0.0)
                {
                    self.net_tx_bytes_per_sec = Some(0.0);
                    self.net_rx_bytes_per_sec = Some(0.0);
                    self.net_bytes_per_sec.push(0.0);
                }
                self.net_prev_at = Some(now);
                self.net_prev_counters.clear();
                self.net_prev_seen_keys = curr_seen_keys;
                self.net_prev_diag_valid = true;
            } else {
                self.net_prev_at = Some(now);
                self.net_prev_counters.clear();
                self.net_prev_seen_keys = curr_seen_keys;
                self.net_prev_diag_valid = detail.sockets_readable == Some(true);
            }
        } else {
            self.net_prev_counters
                .retain(|k, _| curr_seen_keys.contains(k));
            self.net_prev_seen_keys.extend(curr_seen_keys);
            self.net_prev_diag_valid = false;
        }
    }
}

/// On-demand environment variable fetch state for the currently inspected process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum InspectedEnv {
    #[default]
    Closed,
    Unavailable,
    Loaded(Vec<ProcessEnvVar>),
}

/// Immutable telemetry state published atomically to the UI thread on each sample tick.
#[derive(Debug)]
pub struct TelemetryState {
    pub static_hw: Arc<StaticHardware>,
    pub snapshot: LiveSnapshot,
    pub history: TelemetryHistory,
    pub scroll: GraphScroll,
    pub last_sample_at: Instant,
    pub sample_interval: Duration,
    pub sample_count: u64,
    pub paused: bool,
    pub inspected_target: Option<(u32, u64)>,
    pub inspected_detail: Option<ProcessDetail>,
    pub inspected_history: InspectedHistory,
    pub inspected_env_target: Option<(u32, u64)>,
    pub inspected_env: InspectedEnv,
}

impl TelemetryState {
    /// Returns the effective logical CPU core count (`>= 1`) for process CPU% scaling,
    /// preferring live per-core telemetry over startup topology so CPU hot-plug/offline
    /// changes stay reflected.
    pub fn logical_cores(&self) -> usize {
        if let Some(live) = self
            .snapshot
            .cpu
            .as_ref()
            .map(|c| c.cores.len())
            .filter(|&n| n > 0)
        {
            live
        } else {
            self.static_hw.cpu_topology.logical_cores.max(1)
        }
    }
}

/// Control messages sent from the UI thread to the background collector.
#[derive(Debug, Clone, Copy)]
pub enum CollectorCommand {
    SetInterval(Duration),
    SetPaused(bool),
    ForceRefresh,
    SetActiveTab(usize),
    SetInspectTarget(Option<(u32, u64)>),
    SetEnvTarget(Option<(u32, u64)>),
    Shutdown,
}

/// Handle to the background collector thread.
pub struct CollectorHandle {
    shared: Arc<Mutex<Arc<TelemetryState>>>,
    tx: Sender<CollectorCommand>,
    join: Option<JoinHandle<()>>,
}

impl CollectorHandle {
    /// Spawns the background collector thread and warms an initial baseline snapshot.
    pub fn spawn(
        interval: Duration,
        history_len: usize,
        include_fuse: bool,
        include_loopback: bool,
    ) -> Self {
        Self::spawn_inner(interval, history_len, include_fuse, include_loopback, None)
    }

    /// Spawns the background collector thread, calling `wakeup` after each published state update.
    pub fn spawn_with_wakeup(
        interval: Duration,
        history_len: usize,
        include_fuse: bool,
        include_loopback: bool,
        wakeup: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self::spawn_inner(
            interval,
            history_len,
            include_fuse,
            include_loopback,
            Some(Arc::new(wakeup)),
        )
    }

    fn spawn_inner(
        interval: Duration,
        history_len: usize,
        include_fuse: bool,
        include_loopback: bool,
        wakeup: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        let static_hw = Arc::new(StaticHardware::detect());
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let static_hw_bg = Arc::clone(&static_hw);

        let join = thread::Builder::new()
            .name("tach-collector".to_string())
            .spawn(move || {
                // Construct `LiveCollector` inside the collector thread so OS handles
                // (e.g. dynamic NVML library handles) never need to cross thread boundaries.
                let options = LiveOptions::new()
                    .with_include_fuse(include_fuse)
                    .with_include_loopback(include_loopback);
                let mut collector = LiveCollector::with_options(options);
                let first = collector.sample_masked(LiveMask::ALL);
                // Leave history empty until the first warmed delta sample arrives so
                // rate/CPU baselines of 0.0 never pollute the visible graphs.
                let history = TelemetryHistory::new(history_len);

                let initial_state = Arc::new(TelemetryState {
                    static_hw: static_hw_bg,
                    snapshot: first,
                    history,
                    scroll: GraphScroll::new(interval),
                    last_sample_at: Instant::now(),
                    sample_interval: interval,
                    sample_count: 0,
                    paused: false,
                    inspected_target: None,
                    inspected_detail: None,
                    inspected_history: InspectedHistory::new(),
                    inspected_env_target: None,
                    inspected_env: InspectedEnv::Closed,
                });
                let shared = Arc::new(Mutex::new(Arc::clone(&initial_state)));
                let _ = ready_tx.send(Arc::clone(&shared));

                collector_loop(collector, initial_state, shared, rx, interval, wakeup);
            })
            .expect("failed to spawn tach-collector thread");

        let shared = ready_rx
            .recv()
            .expect("collector failed to initialize state");
        Self {
            shared,
            tx,
            join: Some(join),
        }
    }

    /// Returns a cheap cloned `Arc` to the latest published [`TelemetryState`].
    pub fn latest(&self) -> Arc<TelemetryState> {
        let guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(&guard)
    }

    /// Sends a non-blocking control command to the background thread.
    pub fn send(&self, cmd: CollectorCommand) {
        let _ = self.tx.send(cmd);
    }
}

impl Drop for CollectorHandle {
    fn drop(&mut self) {
        let _ = self.tx.send(CollectorCommand::Shutdown);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

fn collector_loop(
    mut collector: LiveCollector,
    initial: Arc<TelemetryState>,
    shared: Arc<Mutex<Arc<TelemetryState>>>,
    rx: Receiver<CollectorCommand>,
    mut interval: Duration,
    wakeup: Option<Arc<dyn Fn() + Send + Sync>>,
) {
    let static_hw = Arc::clone(&initial.static_hw);
    let mut history = initial.history.clone();
    let mut last_snapshot = initial.snapshot.clone();
    let mut sample_count = initial.sample_count;
    let mut scroll = initial.scroll;
    let mut first_warm_pending = true;
    let mut paused = false;
    let mut active_tab = 0usize;
    let mut last_slow_at = Instant::now();
    let mut last_sampled_mask = LiveMask::ALL;
    let mut last_sample_at = initial.last_sample_at;
    let mut gpu_empty_grace: HashMap<String, u8> = HashMap::new();
    let mut inspect_target: Option<(u32, u64)> = None;
    let mut inspected_detail: Option<ProcessDetail> = None;
    let mut inspected_history = InspectedHistory::new();
    let mut env_target: Option<(u32, u64)> = None;
    let mut inspected_env = InspectedEnv::Closed;

    loop {
        let target = if first_warm_pending {
            interval.min(Duration::from_millis(200))
        } else {
            interval
        };
        let multi_gpu = last_snapshot
            .gpus
            .as_deref()
            .map_or(static_hw.gpus.len(), |g| g.len())
            > 1;

        let mut force = false;
        let mut state_changed = false;
        let recv_res = if paused {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            let wait = target.saturating_sub(last_sample_at.elapsed());
            rx.recv_timeout(wait)
        };
        match recv_res {
            Ok(cmd) => {
                if handle_cmd(
                    cmd,
                    &mut interval,
                    &mut paused,
                    &mut active_tab,
                    &mut inspect_target,
                    &mut inspected_detail,
                    &mut inspected_history,
                    &last_snapshot,
                    &mut env_target,
                    &mut inspected_env,
                    &mut force,
                    &mut scroll,
                    last_sampled_mask,
                    multi_gpu,
                    &mut state_changed,
                ) {
                    return;
                }
                while let Ok(extra) = rx.try_recv() {
                    if handle_cmd(
                        extra,
                        &mut interval,
                        &mut paused,
                        &mut active_tab,
                        &mut inspect_target,
                        &mut inspected_detail,
                        &mut inspected_history,
                        &last_snapshot,
                        &mut env_target,
                        &mut inspected_env,
                        &mut force,
                        &mut scroll,
                        last_sampled_mask,
                        multi_gpu,
                        &mut state_changed,
                    ) {
                        return;
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }

        if state_changed {
            publish_state(
                &shared,
                &static_hw,
                &last_snapshot,
                &history,
                scroll,
                last_sample_at,
                interval,
                sample_count,
                paused,
                inspect_target,
                inspected_detail.clone(),
                &inspected_history,
                env_target,
                inspected_env.clone(),
                wakeup.as_deref(),
            );
        }

        if paused && !force {
            continue;
        }
        let target = if first_warm_pending {
            interval.min(Duration::from_millis(200))
        } else {
            interval
        };
        if !force && last_sample_at.elapsed() < target {
            continue;
        }

        let now = Instant::now();
        let slow_due = force
            || matches!(active_tab, 3 | 5)
            || now.saturating_duration_since(last_slow_at) >= Duration::from_secs(3);
        let mask = adaptive_sample_mask(active_tab, slow_due, multi_gpu);
        if slow_due {
            last_slow_at = now;
        }

        let fresh = collector.sample_masked(mask);
        last_sampled_mask = mask;
        let mut merged = merge_snapshot(&last_snapshot, fresh);
        if let Some(ref mut gpus) = merged.gpus {
            stabilize_gpus(last_snapshot.gpus.as_deref(), gpus, &mut gpu_empty_grace);
            if mask.contains(LiveMask::GPU) && !mask.contains(LiveMask::GPU_PROCESSES) {
                carry_forward_gpu_processes(last_snapshot.gpus.as_deref(), gpus);
            }
            preserve_suspended_igpu_processes(
                last_snapshot.gpus.as_deref(),
                gpus,
                &static_hw.gpus,
                merged.processes.as_deref(),
            );
        }
        record_history(&mut history, &merged);
        if let Some((pid, start_id)) = inspect_target {
            inspected_detail = inspect_process(pid, Some(start_id));
            if inspected_history.target != Some((pid, start_id)) {
                inspected_history.reset(Some((pid, start_id)));
            }
            if let Some(ref d) = inspected_detail {
                inspected_history.push_detail(d, Instant::now());
            } else {
                inspected_history.clear_live_net_rate();
            }
            if mask.contains(LiveMask::PROCESSES)
                && let Some(proc) = merged
                    .processes
                    .as_deref()
                    .and_then(|ps| ps.iter().find(|p| p.pid == pid && p.start_id == start_id))
            {
                inspected_history.push_proc(proc);
            }
            // Do not poll process environment on periodic ticks; only re-read on explicit force refresh.
            if force && env_target == Some((pid, start_id)) {
                inspected_env = fetch_sorted_env(pid, start_id);
            }
        } else {
            inspected_detail = None;
            env_target = None;
            inspected_env = InspectedEnv::Closed;
            if inspected_history.target.is_some() {
                inspected_history.reset(None);
            }
        }
        last_snapshot = merged.clone();
        let sample_time = Instant::now();
        scroll.record_sample(sample_time, interval);
        first_warm_pending = false;
        last_sample_at = sample_time;
        sample_count = sample_count.saturating_add(1);

        let next = Arc::new(TelemetryState {
            static_hw: Arc::clone(&static_hw),
            snapshot: merged,
            history: history.clone(),
            scroll,
            last_sample_at,
            sample_interval: interval,
            sample_count,
            paused,
            inspected_target: inspect_target,
            inspected_detail: inspected_detail.clone(),
            inspected_history: inspected_history.clone(),
            inspected_env_target: env_target,
            inspected_env: inspected_env.clone(),
        });
        {
            let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
            *guard = next;
        }
        if let Some(ref wake) = wakeup {
            wake();
        }
    }
}

fn fetch_sorted_env(pid: u32, start_id: u64) -> InspectedEnv {
    match inspect_process_env(pid, Some(start_id)) {
        Some(mut vars) => {
            vars.sort_by(|a, b| {
                a.key
                    .to_ascii_lowercase()
                    .cmp(&b.key.to_ascii_lowercase())
                    .then_with(|| a.key.cmp(&b.key))
            });
            InspectedEnv::Loaded(vars)
        }
        None => InspectedEnv::Unavailable,
    }
}

/// Computes the minimal [`LiveMask`] required for `active_tab` while keeping core wave series live.
pub(crate) fn adaptive_sample_mask(active_tab: usize, slow_due: bool, multi_gpu: bool) -> LiveMask {
    let mut mask = LiveMask::CPU
        | LiveMask::MEMORY
        | LiveMask::GPU
        | LiveMask::DISK_IO
        | LiveMask::NET_IO
        | LiveMask::PRESSURE;
    if active_tab == 2 || slow_due {
        mask = mask | LiveMask::NPU;
    }
    if matches!(active_tab, 0 | 1 | 2 | 4) {
        mask = mask | LiveMask::PROCESSES;
    }
    if matches!(active_tab, 2 | 4) || (active_tab == 0 && multi_gpu && slow_due) {
        mask = mask | LiveMask::GPU_PROCESSES;
    }
    if slow_due {
        mask = mask | LiveMask::FILESYSTEMS | LiveMask::SENSORS | LiveMask::BATTERY;
    }
    mask
}

#[allow(clippy::too_many_arguments)]
fn handle_cmd(
    cmd: CollectorCommand,
    interval: &mut Duration,
    paused: &mut bool,
    active_tab: &mut usize,
    inspect_target: &mut Option<(u32, u64)>,
    inspected_detail: &mut Option<ProcessDetail>,
    inspected_history: &mut InspectedHistory,
    last_snapshot: &LiveSnapshot,
    env_target: &mut Option<(u32, u64)>,
    inspected_env: &mut InspectedEnv,
    force: &mut bool,
    scroll: &mut GraphScroll,
    last_sampled_mask: LiveMask,
    multi_gpu: bool,
    state_changed: &mut bool,
) -> bool {
    match cmd {
        CollectorCommand::SetInterval(d) => {
            if d != *interval {
                *interval = d;
                scroll.set_interval(*interval, Instant::now());
                *state_changed = true;
            }
        }
        CollectorCommand::SetPaused(p) => {
            if p != *paused {
                *paused = p;
                scroll.set_paused(*paused, Instant::now(), *interval);
                *state_changed = true;
            }
        }
        CollectorCommand::ForceRefresh => *force = true,
        CollectorCommand::SetActiveTab(tab) => {
            if tab != *active_tab {
                *active_tab = tab;
                let needed = adaptive_sample_mask(tab, false, multi_gpu);
                if !*paused && !last_sampled_mask.contains(needed) {
                    *force = true;
                }
            }
        }
        CollectorCommand::SetInspectTarget(target) => {
            if target != *inspect_target {
                *inspect_target = target;
                *inspected_detail = target.and_then(|(pid, sid)| inspect_process(pid, Some(sid)));
                inspected_history.reset(target);
                if let Some(ref d) = *inspected_detail {
                    inspected_history.push_detail(d, Instant::now());
                }
                if let Some((pid, sid)) = target
                    && let Some(proc) = last_snapshot
                        .processes
                        .as_deref()
                        .and_then(|ps| ps.iter().find(|p| p.pid == pid && p.start_id == sid))
                {
                    inspected_history.push_proc(proc);
                }
                if *env_target != target {
                    *env_target = None;
                    *inspected_env = InspectedEnv::Closed;
                }
                *state_changed = true;
            }
        }
        CollectorCommand::SetEnvTarget(target) => {
            if target != *env_target {
                *env_target = target;
                *inspected_env = match target {
                    Some((pid, sid)) => fetch_sorted_env(pid, sid),
                    None => InspectedEnv::Closed,
                };
                *state_changed = true;
            }
        }
        CollectorCommand::Shutdown => return true,
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn publish_state(
    shared: &Arc<Mutex<Arc<TelemetryState>>>,
    static_hw: &Arc<StaticHardware>,
    snapshot: &LiveSnapshot,
    history: &TelemetryHistory,
    scroll: GraphScroll,
    last_sample_at: Instant,
    sample_interval: Duration,
    sample_count: u64,
    paused: bool,
    inspected_target: Option<(u32, u64)>,
    inspected_detail: Option<ProcessDetail>,
    inspected_history: &InspectedHistory,
    inspected_env_target: Option<(u32, u64)>,
    inspected_env: InspectedEnv,
    wakeup: Option<&(dyn Fn() + Send + Sync)>,
) {
    let next = Arc::new(TelemetryState {
        static_hw: Arc::clone(static_hw),
        snapshot: snapshot.clone(),
        history: history.clone(),
        scroll,
        last_sample_at,
        sample_interval,
        sample_count,
        paused,
        inspected_target,
        inspected_detail,
        inspected_history: inspected_history.clone(),
        inspected_env_target,
        inspected_env,
    });
    {
        *shared.lock().unwrap_or_else(|e| e.into_inner()) = next;
    }
    if let Some(wake) = wakeup {
        wake();
    }
}

fn merge_snapshot(prev: &LiveSnapshot, mut fresh: LiveSnapshot) -> LiveSnapshot {
    if fresh.cpu.is_none() {
        fresh.cpu = prev.cpu.clone();
    }
    if fresh.memory.is_none() {
        fresh.memory = prev.memory.clone();
    }
    if fresh.gpus.is_none() {
        fresh.gpus = prev.gpus.clone();
    }
    if fresh.npus.is_none() {
        fresh.npus = prev.npus.clone();
    }
    if fresh.disk_io.is_none() {
        fresh.disk_io = prev.disk_io.clone();
    }
    if fresh.filesystems.is_none() {
        fresh.filesystems = prev.filesystems.clone();
    }
    if fresh.net_io.is_none() {
        fresh.net_io = prev.net_io.clone();
    }
    if fresh.sensors.is_none() {
        fresh.sensors = prev.sensors.clone();
    }
    if fresh.battery.is_none() {
        fresh.battery = prev.battery.clone();
    }
    if fresh.processes.is_none() {
        fresh.processes = prev.processes.clone();
    }
    if fresh.pressure.is_none() {
        fresh.pressure = prev.pressure.clone();
    }
    fresh
}

fn same_gpu(a: &GpuLiveSnapshot, b: &GpuLiveSnapshot) -> bool {
    let a_id = a
        .card_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let b_id = b
        .card_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (a_id, b_id) {
        (Some(id_a), Some(id_b)) => id_a == id_b,
        _ => a.name == b.name,
    }
}

fn gpu_grace_key(gpu: &GpuLiveSnapshot) -> String {
    match gpu
        .card_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(id) => format!("card:{id}"),
        None => gpu.name.clone(),
    }
}

/// Carries forward prior `processes` for active GPUs after [`stabilize_gpus`] when
/// `LiveMask::GPU` was sampled without `LiveMask::GPU_PROCESSES`.
fn carry_forward_gpu_processes(prev: Option<&[GpuLiveSnapshot]>, fresh: &mut [GpuLiveSnapshot]) {
    let Some(prev_gpus) = prev else {
        return;
    };
    for g in fresh.iter_mut() {
        if !g.suspended
            && g.processes.is_empty()
            && let Some(p) = prev_gpus.iter().find(|p| same_gpu(p, g))
        {
            g.processes = p.processes.clone();
        }
    }
}

/// Keeps alive client processes (zeroed to `0.0%` utilization) and last known VRAM on
/// runtime-suspended integrated GPUs so idle iGPU PM cycles do not collapse the GPU process table.
/// Discrete GPUs in D3cold are left untouched.
fn preserve_suspended_igpu_processes(
    prev: Option<&[GpuLiveSnapshot]>,
    fresh: &mut [GpuLiveSnapshot],
    static_gpus: &[retch_sysinfo::GpuInfo],
    live_procs: Option<&[ProcessSnapshot]>,
) {
    let Some(prev_gpus) = prev else {
        return;
    };
    let live_pids: Option<HashSet<u32>> =
        live_procs.map(|procs| procs.iter().map(|p| p.pid).collect());
    for g in fresh.iter_mut() {
        if !g.suspended
            || !g.processes.is_empty()
            || !crate::ui::views::gpu::is_integrated_gpu(g, static_gpus)
        {
            continue;
        }
        let Some(p) = prev_gpus.iter().find(|p| same_gpu(p, g)) else {
            continue;
        };
        let retained: Vec<_> = p
            .processes
            .iter()
            .filter(|gp| live_pids.as_ref().is_none_or(|pids| pids.contains(&gp.pid)))
            .map(|gp| {
                let mut cloned = gp.clone();
                cloned.util_pct = Some(0.0);
                for eng in &mut cloned.engines {
                    eng.util_pct = 0.0;
                }
                cloned
            })
            .collect();
        if !retained.is_empty() {
            g.processes = retained;
            if g.vram_used_bytes.is_none() {
                g.vram_used_bytes = p.vram_used_bytes;
            }
        }
    }
}

fn is_empty_active_gpu(gpu: &GpuLiveSnapshot) -> bool {
    !gpu.suspended
        && gpu.util_pct.is_none()
        && gpu.mem_util_pct.is_none()
        && gpu.vram_used_bytes.is_none()
        && gpu.temp_c.is_none()
        && gpu.power_watts.is_none()
        && gpu.clock_mhz.is_none()
        && gpu.mem_clock_mhz.is_none()
        && gpu.fan_rpm.is_none()
        && gpu.engines.is_empty()
        && gpu.processes.is_empty()
}

/// Bridges a single-tick empty active GPU frame (such as first wake tick while `fdinfo`
/// re-warms) without sticking permanently on adapters that genuinely expose no live counters,
/// and preserves the active driver name across D3cold udev fallbacks on matching `card_id`.
fn stabilize_gpus(
    prev: Option<&[GpuLiveSnapshot]>,
    fresh: &mut [GpuLiveSnapshot],
    empty_grace: &mut HashMap<String, u8>,
) {
    for g in fresh.iter_mut() {
        let key = gpu_grace_key(g);
        let prev_gpu = prev.and_then(|list| list.iter().find(|p| same_gpu(p, g)));
        if g.suspended {
            empty_grace.remove(&key);
            if let Some(p) = prev_gpu
                && g.card_id
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|s| !s.is_empty())
                && !p.name.trim().is_empty()
                && p.name != g.name
            {
                g.name = p.name.clone();
            }
            continue;
        }
        if !is_empty_active_gpu(g) {
            empty_grace.remove(&key);
            continue;
        }
        if let Some(p) = prev_gpu
            && (p.suspended || !is_empty_active_gpu(p))
        {
            let count = empty_grace.entry(key).or_insert(0);
            if *count < 1 {
                *count += 1;
                *g = p.clone();
            }
        }
    }
}

pub fn record_history(history: &mut TelemetryHistory, snap: &LiveSnapshot) {
    if let Some(ref cpu) = snap.cpu {
        history.push_cpu(cpu);
    }
    if let Some(ref mem) = snap.memory {
        history.push_memory(mem);
    }
    if let Some(ref gpus) = snap.gpus {
        history.push_gpus(gpus);
    }
    if let Some(ref npus) = snap.npus {
        history.push_npus(npus);
    }
    if let Some(ref net) = snap.net_io {
        history.push_net(net);
    }
    if let Some(ref disk) = snap.disk_io {
        history.push_disk(disk);
    }
    if let Some(ref sensors) = snap.sensors {
        history.push_sensors(sensors);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_gpu(name: &str, suspended: bool, util_pct: Option<u32>) -> GpuLiveSnapshot {
        let mut g = GpuLiveSnapshot::default();
        g.name = name.to_string();
        g.card_id = Some("card1".to_string());
        g.vendor = Some("Intel".to_string());
        g.suspended = suspended;
        g.util_pct = util_pct;
        g
    }

    #[test]
    fn stabilize_gpus_bridges_single_empty_transition_without_sticking() {
        let mut grace = HashMap::new();
        let active_prev = vec![mk_gpu("Intel Iris Xe", false, Some(24))];

        // First empty active tick holds previous active GPU.
        let mut tick1 = vec![mk_gpu("Intel Iris Xe", false, None)];
        stabilize_gpus(Some(&active_prev), &mut tick1, &mut grace);
        assert_eq!(tick1[0].util_pct, Some(24));

        // Second consecutive empty active tick is allowed through so truly empty GPUs don't stick.
        let mut tick2 = vec![mk_gpu("Intel Iris Xe", false, None)];
        stabilize_gpus(Some(&tick1), &mut tick2, &mut grace);
        assert_eq!(tick2[0].util_pct, None);

        // Real data clears grace so a future single-tick wake glitch is bridged again.
        let mut tick3 = active_prev.clone();
        stabilize_gpus(Some(&tick2), &mut tick3, &mut grace);
        assert!(grace.is_empty());

        let susp_prev = vec![mk_gpu("Intel Iris Xe", true, None)];
        let mut wake_empty = vec![mk_gpu("Intel Iris Xe", false, None)];
        stabilize_gpus(Some(&susp_prev), &mut wake_empty, &mut grace);
        assert!(wake_empty[0].suspended);
    }

    #[test]
    fn adaptive_sample_mask_scopes_heavy_probes_by_tab() {
        let always = LiveMask::CPU
            | LiveMask::MEMORY
            | LiveMask::GPU
            | LiveMask::DISK_IO
            | LiveMask::NET_IO
            | LiveMask::PRESSURE;
        let slow = LiveMask::FILESYSTEMS | LiveMask::SENSORS | LiveMask::BATTERY | LiveMask::NPU;

        for tab in 0..=5 {
            let fast_mask = adaptive_sample_mask(tab, false, false);
            let slow_mask = adaptive_sample_mask(tab, true, false);
            let slow_multi_mask = adaptive_sample_mask(tab, true, true);
            assert!(fast_mask.contains(always), "tab {tab} missing core mask");
            assert!(slow_mask.contains(always), "tab {tab} missing core mask");
            assert!(slow_mask.contains(slow), "tab {tab} slow missing slow mask");

            match tab {
                0 => {
                    assert!(fast_mask.contains(LiveMask::PROCESSES));
                    assert!(!fast_mask.contains(LiveMask::GPU_PROCESSES));
                    assert!(!slow_mask.contains(LiveMask::GPU_PROCESSES));
                    assert!(slow_multi_mask.contains(LiveMask::GPU_PROCESSES));
                    assert!(!fast_mask.contains(LiveMask::NPU));
                }
                1 => {
                    assert!(fast_mask.contains(LiveMask::PROCESSES));
                    assert!(!fast_mask.contains(LiveMask::GPU_PROCESSES));
                    assert!(!slow_mask.contains(LiveMask::GPU_PROCESSES));
                    assert!(!slow_multi_mask.contains(LiveMask::GPU_PROCESSES));
                    assert!(!fast_mask.contains(LiveMask::NPU));
                }
                2 => {
                    assert!(fast_mask.contains(LiveMask::PROCESSES));
                    assert!(fast_mask.contains(LiveMask::GPU_PROCESSES));
                    assert!(fast_mask.contains(LiveMask::NPU));
                }
                4 => {
                    assert!(fast_mask.contains(LiveMask::PROCESSES));
                    assert!(fast_mask.contains(LiveMask::GPU_PROCESSES));
                    assert!(!fast_mask.contains(LiveMask::NPU));
                }
                3 | 5 => {
                    assert!(!fast_mask.contains(LiveMask::PROCESSES));
                    assert!(!slow_mask.contains(LiveMask::PROCESSES));
                    assert!(!fast_mask.contains(LiveMask::GPU_PROCESSES));
                    assert!(!slow_mask.contains(LiveMask::GPU_PROCESSES));
                    assert!(!fast_mask.contains(LiveMask::NPU));
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn merge_snapshot_preserves_pressure_when_absent() {
        let mut prev = LiveSnapshot::default();
        let mut pressure = retch_sysinfo::PressureSnapshot::default();
        let mut cpu_psi = retch_sysinfo::PsiResource::default();
        cpu_psi.some.avg10 = 1.5;
        pressure.cpu = Some(cpu_psi);
        prev.pressure = Some(pressure.clone());

        let merged = merge_snapshot(&prev, LiveSnapshot::default());
        assert_eq!(merged.pressure, Some(pressure));
    }

    #[test]
    fn stabilize_and_carry_forward_gpu_processes_preserve_empty_bridge() {
        let mut gp = retch_sysinfo::GpuProcessSnapshot::default();
        gp.pid = 4242;
        gp.util_pct = Some(12.0);
        let mut prev_gpu = mk_gpu("Intel Iris Xe", false, Some(20));
        prev_gpu.processes = vec![gp];
        let prev_gpus = vec![prev_gpu];

        // 1. Single-tick empty active frame is still bridged by `stabilize_gpus` before carry-forward.
        let mut grace = HashMap::new();
        let mut empty_tick = vec![mk_gpu("Intel Iris Xe", false, None)];
        stabilize_gpus(Some(&prev_gpus), &mut empty_tick, &mut grace);
        carry_forward_gpu_processes(Some(&prev_gpus), &mut empty_tick);
        assert_eq!(empty_tick[0].util_pct, Some(20));
        assert_eq!(empty_tick[0].processes.len(), 1);
        assert_eq!(empty_tick[0].processes[0].pid, 4242);

        // 2. Non-empty active frame without GPU_PROCESSES retains prior process list.
        let mut active_tick = vec![mk_gpu("Intel Iris Xe", false, Some(15))];
        stabilize_gpus(Some(&prev_gpus), &mut active_tick, &mut grace);
        carry_forward_gpu_processes(Some(&prev_gpus), &mut active_tick);
        assert_eq!(active_tick[0].util_pct, Some(15));
        assert_eq!(active_tick[0].processes.len(), 1);
        assert_eq!(active_tick[0].processes[0].pid, 4242);

        // 3. Newly suspended GPU clears processes even when GPU_PROCESSES is unsampled.
        let mut susp_tick = vec![mk_gpu("Intel Iris Xe", true, None)];
        stabilize_gpus(Some(&prev_gpus), &mut susp_tick, &mut grace);
        carry_forward_gpu_processes(Some(&prev_gpus), &mut susp_tick);
        assert!(susp_tick[0].processes.is_empty());
    }

    #[test]
    fn inspected_history_tracks_target_and_resets_on_change() {
        let mk = |pid: u32, sid: u64, cpu: f32, rss: u64, r: Option<f64>, w: Option<f64>| {
            let mut p = ProcessSnapshot::default();
            p.pid = pid;
            p.start_id = sid;
            p.cpu_pct = cpu;
            p.mem_rss_bytes = rss;
            p.disk_read_bytes_per_sec = r;
            p.disk_write_bytes_per_sec = w;
            p
        };

        let mut hist = InspectedHistory::new();
        assert_eq!(hist.target, None);
        hist.push_proc(&mk(10, 100, 12.5, 4096, Some(100.0), Some(50.0)));
        assert!(hist.cpu_pct.is_empty());

        hist.reset(Some((10, 100)));
        // Mismatched PID or start_id is ignored.
        hist.push_proc(&mk(10, 999, 99.0, 9999, Some(999.0), None));
        hist.push_proc(&mk(11, 100, 99.0, 9999, Some(999.0), None));
        assert!(hist.cpu_pct.is_empty());

        hist.push_proc(&mk(10, 100, 12.5, 4096, None, None));
        hist.push_proc(&mk(10, 100, 25.0, 8192, Some(100.0), Some(50.0)));
        assert_eq!(hist.cpu_pct.to_vec(), vec![12.5, 25.0]);
        assert_eq!(hist.mem_rss_bytes.to_vec(), vec![4096.0, 8192.0]);
        assert_eq!(hist.io_bytes_per_sec.to_vec(), vec![150.0]);

        // Switching target clears prior samples.
        hist.reset(Some((20, 200)));
        assert_eq!(hist.target, Some((20, 200)));
        assert!(hist.cpu_pct.is_empty());
        assert!(hist.mem_rss_bytes.is_empty());
        assert!(hist.io_bytes_per_sec.is_empty());

        // Capacity is bounded at INSPECT_HISTORY_CAP.
        for i in 0..(INSPECT_HISTORY_CAP + 5) {
            hist.push_proc(&mk(
                20,
                200,
                i as f32,
                1024 + i as u64,
                Some(i as f64),
                None,
            ));
        }
        assert_eq!(hist.cpu_pct.len(), INSPECT_HISTORY_CAP);
        assert_eq!(
            hist.cpu_pct.latest(),
            Some((INSPECT_HISTORY_CAP + 4) as f64)
        );
    }

    #[test]
    fn stabilize_gpus_matches_by_card_id_and_preserves_active_name_on_d3cold() {
        let mut grace = HashMap::new();
        let mut active = mk_gpu("Discrete Driver Name", false, Some(18));
        active.card_id = Some("card0".to_string());
        active.vendor = Some("NVIDIA".to_string());
        let prev = vec![active];

        // Suspended fallback reports a udev name for the same `card0`: keep the active name.
        let mut suspended = mk_gpu("PCI Fallback [Discrete]", true, None);
        suspended.card_id = Some("card0".to_string());
        suspended.vendor = Some("NVIDIA".to_string());
        let mut fresh = vec![suspended];
        stabilize_gpus(Some(&prev), &mut fresh, &mut grace);
        assert!(fresh[0].suspended);
        assert_eq!(fresh[0].name, "Discrete Driver Name");
        assert!(grace.is_empty());

        // Single-tick empty active wake frame still bridges by `card_id` even if name changed.
        let mut wake_empty = mk_gpu("PCI Fallback [Discrete]", false, None);
        wake_empty.card_id = Some("card0".to_string());
        let mut wake_fresh = vec![wake_empty];
        stabilize_gpus(Some(&prev), &mut wake_fresh, &mut grace);
        assert_eq!(wake_fresh[0].util_pct, Some(18));
        assert_eq!(wake_fresh[0].name, "Discrete Driver Name");
    }

    #[test]
    fn preserve_suspended_igpu_processes_keeps_alive_pids_at_zero_and_skips_discrete() {
        let mut igpu_info = retch_sysinfo::GpuInfo::default();
        igpu_info.name = "Integrated GPU".to_string();
        igpu_info.gpu_type = Some("Integrated".to_string());
        let mut dgpu_info = retch_sysinfo::GpuInfo::default();
        dgpu_info.name = "Discrete GPU".to_string();
        dgpu_info.gpu_type = Some("Discrete".to_string());
        let static_gpus = [dgpu_info, igpu_info];

        let mut eng = retch_sysinfo::GpuEngineSnapshot::default();
        eng.name = "GFX".to_string();
        eng.kind = retch_sysinfo::GpuEngineKind::Graphics;
        eng.util_pct = 27.5;

        let mut gp_alive = retch_sysinfo::GpuProcessSnapshot::default();
        gp_alive.pid = 100;
        gp_alive.kind = retch_sysinfo::GpuProcessKind::Graphics;
        gp_alive.util_pct = Some(27.5);
        gp_alive.mem_bytes = Some(2048);
        gp_alive.engines = vec![eng.clone()];

        let mut gp_dead = retch_sysinfo::GpuProcessSnapshot::default();
        gp_dead.pid = 200;
        gp_dead.kind = retch_sysinfo::GpuProcessKind::Compute;
        gp_dead.util_pct = Some(9.0);
        gp_dead.mem_bytes = Some(1024);

        let mut prev_dgpu = mk_gpu("Discrete GPU", false, Some(40));
        prev_dgpu.card_id = Some("card0".to_string());
        prev_dgpu.processes = vec![gp_alive.clone()];

        let mut prev_igpu = mk_gpu("Integrated GPU", false, Some(28));
        prev_igpu.card_id = Some("card1".to_string());
        prev_igpu.vram_used_bytes = Some(654_321);
        prev_igpu.processes = vec![gp_alive, gp_dead];

        let mut fresh_dgpu = mk_gpu("Discrete GPU", true, None);
        fresh_dgpu.card_id = Some("card0".to_string());
        let mut fresh_igpu = mk_gpu("Integrated GPU", true, None);
        fresh_igpu.card_id = Some("card1".to_string());

        let mut alive_proc = ProcessSnapshot::default();
        alive_proc.pid = 100;

        let mut fresh = vec![fresh_dgpu, fresh_igpu];
        preserve_suspended_igpu_processes(
            Some(&[prev_dgpu, prev_igpu]),
            &mut fresh,
            &static_gpus,
            Some(&[alive_proc]),
        );

        // Discrete D3cold stays empty.
        assert!(fresh[0].processes.is_empty());
        assert_eq!(fresh[0].vram_used_bytes, None);

        // Integrated GPU retains only alive PID 100, zeroed to 0.0% while keeping VRAM and kind.
        assert_eq!(fresh[1].vram_used_bytes, Some(654_321));
        assert_eq!(fresh[1].processes.len(), 1);
        assert_eq!(fresh[1].processes[0].pid, 100);
        assert_eq!(fresh[1].processes[0].util_pct, Some(0.0));
        assert_eq!(fresh[1].processes[0].mem_bytes, Some(2048));
        assert_eq!(
            fresh[1].processes[0].kind,
            retch_sysinfo::GpuProcessKind::Graphics
        );
        assert_eq!(fresh[1].processes[0].engines[0].util_pct, 0.0);
    }

    #[test]
    fn inspected_history_push_detail_tracks_tcp_rates_and_handles_edge_cases() {
        let mk_sock = |local_port: u16,
                       remote_port: u16,
                       state: SocketState,
                       tx: Option<u64>,
                       rx: Option<u64>|
         -> retch_sysinfo::ProcessSocket {
            serde_json::from_value(serde_json::json!({
                "protocol": "Tcp",
                "local_addr": "10.0.0.2",
                "local_port": local_port,
                "remote_addr": "10.0.0.1",
                "remote_port": remote_port,
                "state": state,
                "bytes_sent": tx,
                "bytes_received": rx,
            }))
            .expect("ProcessSocket fixture")
        };
        let mk_detail = |pid: u32,
                         sid: u64,
                         readable: Option<bool>,
                         socks: Vec<retch_sysinfo::ProcessSocket>|
         -> ProcessDetail {
            let mut d = ProcessDetail::default();
            d.pid = pid;
            d.start_id = sid;
            d.sockets_readable = readable;
            d.sockets = socks;
            d
        };

        let t0 = Instant::now();
        let mut hist = InspectedHistory::new();
        hist.reset(Some((42, 420)));

        // Mismatched target ignored.
        hist.push_detail(
            &mk_detail(
                99,
                420,
                Some(true),
                vec![mk_sock(
                    50000,
                    443,
                    SocketState::Established,
                    Some(100),
                    Some(200),
                )],
            ),
            t0,
        );
        assert_eq!(hist.net_tx_bytes_per_sec, None);

        // Warm-up tick seeds baseline without emitting a rate.
        hist.push_detail(
            &mk_detail(
                42,
                420,
                Some(true),
                vec![
                    mk_sock(50000, 443, SocketState::Established, Some(1000), Some(2000)),
                    mk_sock(50001, 443, SocketState::Established, Some(500), Some(500)),
                ],
            ),
            t0,
        );
        assert_eq!(hist.net_tx_bytes_per_sec, None);
        assert_eq!(hist.net_rx_bytes_per_sec, None);
        assert!(hist.net_bytes_per_sec.is_empty());

        // Second tick: socket 50000 grows by +1000/+3000, socket 50001 closed (no drop glitch),
        // and new socket 50002 opened after valid baseline contributes +400/+600.
        let t1 = t0 + Duration::from_secs(1);
        hist.push_detail(
            &mk_detail(
                42,
                420,
                Some(true),
                vec![
                    mk_sock(50000, 443, SocketState::Established, Some(2000), Some(5000)),
                    mk_sock(50002, 443, SocketState::Established, Some(400), Some(600)),
                ],
            ),
            t1,
        );
        assert_eq!(hist.net_tx_bytes_per_sec, Some(1400.0));
        assert_eq!(hist.net_rx_bytes_per_sec, Some(3600.0));
        assert_eq!(hist.net_bytes_per_sec.to_vec(), vec![5000.0]);

        // Transient diag gap on non-TimeWait TCP socket preserves previous rate & baseline.
        let t2 = t1 + Duration::from_secs(1);
        hist.push_detail(
            &mk_detail(
                42,
                420,
                Some(true),
                vec![mk_sock(50000, 443, SocketState::Established, None, None)],
            ),
            t2,
        );
        assert_eq!(hist.net_tx_bytes_per_sec, Some(1400.0));
        assert_eq!(hist.net_bytes_per_sec.len(), 1);

        // Next valid tick after transient gap measures socket 50000 from t1 (2s elapsed: +2000/+2000)
        // and ignores socket 50003 because `net_prev_diag_valid` was false after the invalid gap.
        let t3 = t2 + Duration::from_secs(1);
        hist.push_detail(
            &mk_detail(
                42,
                420,
                Some(true),
                vec![
                    mk_sock(50000, 443, SocketState::Established, Some(4000), Some(7000)),
                    mk_sock(50003, 443, SocketState::Established, Some(9999), Some(9999)),
                ],
            ),
            t3,
        );
        // Socket 50003 is ignored while `net_prev_diag_valid` is false; socket 50000 delta is 2000/2000 over 2s.
        assert_eq!(hist.net_tx_bytes_per_sec, Some(1000.0));
        assert_eq!(hist.net_rx_bytes_per_sec, Some(1000.0));

        // Partial per-socket counter gap: socket 50000 stays valid while socket 50003 loses counters
        // for one tick, then returns with +600/+1200 over 2s (300/600 bps) without dropping traffic.
        let t3_gap = t3 + Duration::from_secs(1);
        hist.push_detail(
            &mk_detail(
                42,
                420,
                Some(true),
                vec![
                    mk_sock(50000, 443, SocketState::Established, Some(4500), Some(7200)),
                    mk_sock(50003, 443, SocketState::Established, None, None),
                ],
            ),
            t3_gap,
        );
        assert_eq!(hist.net_tx_bytes_per_sec, Some(500.0));
        assert_eq!(hist.net_rx_bytes_per_sec, Some(200.0));

        let t3_back = t3_gap + Duration::from_secs(1);
        hist.push_detail(
            &mk_detail(
                42,
                420,
                Some(true),
                vec![
                    mk_sock(50000, 443, SocketState::Established, Some(4600), Some(7300)),
                    mk_sock(
                        50003,
                        443,
                        SocketState::Established,
                        Some(10599),
                        Some(11199),
                    ),
                ],
            ),
            t3_back,
        );
        assert_eq!(hist.net_tx_bytes_per_sec, Some(400.0));
        assert_eq!(hist.net_rx_bytes_per_sec, Some(700.0));

        // Becoming unreadable clears cached live rates immediately.
        let t3_restricted = t3_back + Duration::from_secs(1);
        hist.push_detail(&mk_detail(42, 420, Some(false), vec![]), t3_restricted);
        assert_eq!(hist.net_tx_bytes_per_sec, None);
        assert_eq!(hist.net_rx_bytes_per_sec, None);

        // Restore valid counters, then verify clear_live_net_rate clears rates cleanly.
        let t3_restore = t3_restricted + Duration::from_secs(1);
        hist.push_detail(
            &mk_detail(
                42,
                420,
                Some(true),
                vec![mk_sock(
                    50000,
                    443,
                    SocketState::Established,
                    Some(5000),
                    Some(8000),
                )],
            ),
            t3_restore,
        );
        let t3_restore2 = t3_restore + Duration::from_secs(1);
        hist.push_detail(
            &mk_detail(
                42,
                420,
                Some(true),
                vec![mk_sock(
                    50000,
                    443,
                    SocketState::Established,
                    Some(5500),
                    Some(8500),
                )],
            ),
            t3_restore2,
        );
        assert_eq!(hist.net_tx_bytes_per_sec, Some(500.0));
        hist.clear_live_net_rate();
        assert_eq!(hist.net_tx_bytes_per_sec, None);
        assert_eq!(hist.net_rx_bytes_per_sec, None);

        // Re-seed counters, then transition to all-TIME_WAIT emits 0 bps since counters were seen.
        let t3_seed = t3_restore2 + Duration::from_secs(1);
        hist.push_detail(
            &mk_detail(
                42,
                420,
                Some(true),
                vec![mk_sock(
                    50000,
                    443,
                    SocketState::Established,
                    Some(6000),
                    Some(9000),
                )],
            ),
            t3_seed,
        );
        let t4 = t3_seed + Duration::from_secs(1);
        hist.push_detail(
            &mk_detail(
                42,
                420,
                Some(true),
                vec![mk_sock(50000, 443, SocketState::TimeWait, None, None)],
            ),
            t4,
        );
        assert_eq!(hist.net_tx_bytes_per_sec, Some(0.0));
        assert_eq!(hist.net_rx_bytes_per_sec, Some(0.0));

        // Process with no diag counters (e.g. macOS/Windows) keeps rates `None`.
        hist.reset(Some((55, 550)));
        hist.push_detail(
            &mk_detail(
                55,
                550,
                Some(true),
                vec![mk_sock(50000, 443, SocketState::Established, None, None)],
            ),
            t0,
        );
        hist.push_detail(
            &mk_detail(
                55,
                550,
                Some(true),
                vec![mk_sock(50000, 443, SocketState::Established, None, None)],
            ),
            t1,
        );
        assert_eq!(hist.net_tx_bytes_per_sec, None);
        assert_eq!(hist.net_rx_bytes_per_sec, None);
        assert!(hist.net_bytes_per_sec.is_empty());

        // Reset clears all retained network state.
        hist.reset(Some((66, 660)));
        assert_eq!(hist.net_tx_bytes_per_sec, None);
        assert_eq!(hist.net_rx_bytes_per_sec, None);
        assert!(hist.net_bytes_per_sec.is_empty());
    }
}

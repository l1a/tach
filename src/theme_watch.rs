// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! OS-native filesystem watcher (`inotify` / `FSEvents` / `ReadDirectoryChangesW`) for live theme reloads.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock, mpsc};
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(80);
const RETRY_DELAY: Duration = Duration::from_millis(250);
const MAX_RETRIES: u8 = 2;

fn paths_equivalent(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

/// Returns `true` when `event` represents a non-access mutation relevant to any path in `targets`.
pub fn event_matches_targets(event: &Event, targets: &[PathBuf]) -> bool {
    match event.kind {
        EventKind::Access(_) => return false,
        EventKind::Create(_)
        | EventKind::Modify(_)
        | EventKind::Remove(_)
        | EventKind::Any
        | EventKind::Other => {}
    }
    if event.paths.is_empty() {
        // Kernel rescan/overflow notification without specific paths: conservatively reload.
        return true;
    }
    for ev_path in &event.paths {
        for target in targets {
            if paths_equivalent(ev_path, target) {
                return true;
            }
            if let (Some(ev_name), Some(t_name), Some(ev_parent), Some(t_parent)) = (
                ev_path.file_name(),
                target.file_name(),
                ev_path.parent(),
                target.parent(),
            ) && ev_name == t_name
                && paths_equivalent(ev_parent, t_parent)
            {
                return true;
            }
            if target
                .ancestors()
                .skip(1)
                .take(2)
                .any(|anc| !anc.as_os_str().is_empty() && paths_equivalent(ev_path, anc))
            {
                return true;
            }
        }
    }
    false
}

fn watch_dir_for_target(target: &Path) -> Option<PathBuf> {
    let parent = target.parent()?;
    if !parent.as_os_str().is_empty() && parent.is_dir() {
        return Some(parent.to_path_buf());
    }
    let grandparent = parent.parent()?;
    if !grandparent.as_os_str().is_empty() && grandparent.is_dir() {
        return Some(grandparent.to_path_buf());
    }
    None
}

#[derive(Debug, Default)]
struct ReloadState {
    pending_since: Option<Instant>,
    retry_at: Option<Instant>,
    retry_count: u8,
}

impl ReloadState {
    fn note_event(&mut self, ev_time: Instant) {
        self.pending_since = Some(ev_time);
        self.retry_at = None;
        self.retry_count = 0;
    }

    fn poll_ready(&mut self, now: Instant) -> bool {
        if let Some(t) = self.pending_since
            && now.saturating_duration_since(t) >= DEBOUNCE_WINDOW
        {
            self.pending_since = None;
            return true;
        }
        if let Some(at) = self.retry_at
            && now >= at
        {
            self.retry_at = None;
            return true;
        }
        false
    }

    fn schedule_retry(&mut self, now: Instant) {
        if self.retry_count < MAX_RETRIES {
            self.retry_count += 1;
            self.retry_at = Some(now + RETRY_DELAY);
        }
    }

    fn clear_retry(&mut self) {
        self.retry_at = None;
        self.retry_count = 0;
    }
}

/// Watches config and theme file parent directories via OS notifications (`RecursiveMode::NonRecursive`)
/// so atomic renames, direct edits, deletes, and newly created files trigger debounced reloads.
pub struct ThemeWatcher {
    watcher: RecommendedWatcher,
    watched_dirs: HashSet<PathBuf>,
    targets: Arc<RwLock<Vec<PathBuf>>>,
    rx: mpsc::Receiver<Instant>,
    reload: ReloadState,
}

impl ThemeWatcher {
    /// Creates a new OS-native watcher for `initial_targets`, returning `None` if initialization fails.
    pub fn new(initial_targets: &[PathBuf]) -> Option<Self> {
        let targets = Arc::new(RwLock::new(initial_targets.to_vec()));
        let shared = Arc::clone(&targets);
        let (tx, rx) = mpsc::channel();
        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(event) = res {
                let matched = shared
                    .read()
                    .map(|list| event_matches_targets(&event, &list))
                    .unwrap_or(false);
                if matched {
                    let _ = tx.send(Instant::now());
                }
            }
        })
        .ok()?;
        let mut this = Self {
            watcher,
            watched_dirs: HashSet::new(),
            targets,
            rx,
            reload: ReloadState::default(),
        };
        this.update_targets(initial_targets);
        Some(this)
    }

    /// Updates the watched target paths, adding new parent directories and dropping unused ones.
    pub fn update_targets(&mut self, new_targets: &[PathBuf]) {
        if let Ok(mut guard) = self.targets.write() {
            *guard = new_targets.to_vec();
        }
        let desired: HashSet<PathBuf> = new_targets
            .iter()
            .filter_map(|p| watch_dir_for_target(p))
            .collect();
        for dir in &desired {
            if !self.watched_dirs.contains(dir)
                && self.watcher.watch(dir, RecursiveMode::NonRecursive).is_ok()
            {
                self.watched_dirs.insert(dir.clone());
            }
        }
        let stale: Vec<PathBuf> = self.watched_dirs.difference(&desired).cloned().collect();
        for dir in stale {
            let _ = self.watcher.unwatch(&dir);
            self.watched_dirs.remove(&dir);
        }
    }

    /// Drains queued OS notifications and returns `true` once the debounce or retry window expires.
    pub fn poll_reload_ready(&mut self, now: Instant) -> bool {
        while let Ok(ev_time) = self.rx.try_recv() {
            self.reload.note_event(ev_time);
        }
        self.reload.poll_ready(now)
    }

    /// Schedules a bounded retry after a transient parse failure (e.g. non-atomic mid-write save).
    pub fn schedule_retry(&mut self, now: Instant) {
        self.reload.schedule_retry(now);
    }

    /// Clears retry state after a successful reload.
    pub fn clear_retry(&mut self) {
        self.reload.clear_retry();
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use notify::event::{AccessKind, CreateKind, DataChange, ModifyKind, RemoveKind};
    use ratatui::style::Color;

    use super::*;
    use crate::cli::Cli;
    use crate::config::{reload_theme, resolve_config};
    use clap::Parser;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "tach-theme-watch-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn event_matches_targets_filters_access_siblings_and_ancestors() {
        let dir = TempDir::new("match");
        let themes_dir = dir.0.join("themes");
        fs::create_dir_all(&themes_dir).unwrap();
        let target = themes_dir.join("noctalia.toml");
        let targets = vec![target.clone()];

        let access = Event {
            kind: EventKind::Access(AccessKind::Read),
            paths: vec![target.clone()],
            attrs: Default::default(),
        };
        assert!(!event_matches_targets(&access, &targets));

        let modify = Event {
            kind: EventKind::Modify(ModifyKind::Data(DataChange::Content)),
            paths: vec![target.clone()],
            attrs: Default::default(),
        };
        assert!(event_matches_targets(&modify, &targets));

        let sibling = Event {
            kind: EventKind::Create(CreateKind::File),
            paths: vec![themes_dir.join("other.toml")],
            attrs: Default::default(),
        };
        assert!(!event_matches_targets(&sibling, &targets));

        let remove = Event {
            kind: EventKind::Remove(RemoveKind::File),
            paths: vec![target],
            attrs: Default::default(),
        };
        assert!(event_matches_targets(&remove, &targets));

        let create_themes_dir = Event {
            kind: EventKind::Create(CreateKind::Folder),
            paths: vec![themes_dir],
            attrs: Default::default(),
        };
        assert!(event_matches_targets(&create_themes_dir, &targets));

        let rescan = Event {
            kind: EventKind::Other,
            paths: Vec::new(),
            attrs: Default::default(),
        };
        assert!(event_matches_targets(&rescan, &targets));
    }

    #[test]
    fn reload_state_debounces_and_bounds_retries() {
        let mut state = ReloadState::default();
        let t0 = Instant::now();
        state.note_event(t0);
        assert!(!state.poll_ready(t0 + Duration::from_millis(40)));
        // Burst event resets the debounce window.
        state.note_event(t0 + Duration::from_millis(50));
        assert!(!state.poll_ready(t0 + Duration::from_millis(100)));
        assert!(state.poll_ready(t0 + Duration::from_millis(135)));
        assert!(!state.poll_ready(t0 + Duration::from_millis(200)));

        // At most MAX_RETRIES (2) retries are scheduled.
        state.schedule_retry(t0);
        assert!(!state.poll_ready(t0 + Duration::from_millis(200)));
        assert!(state.poll_ready(t0 + Duration::from_millis(260)));
        state.schedule_retry(t0 + Duration::from_millis(260));
        assert!(state.poll_ready(t0 + Duration::from_millis(520)));
        state.schedule_retry(t0 + Duration::from_millis(520));
        assert!(!state.poll_ready(t0 + Duration::from_secs(2)));
    }

    #[test]
    fn watcher_detects_atomic_rename_and_reloads_theme() {
        let dir = TempDir::new("atomic");
        let themes_dir = dir.0.join("themes");
        fs::create_dir_all(&themes_dir).unwrap();
        let cfg_path = dir.0.join("config.toml");
        let theme_path = themes_dir.join("noctalia.toml");

        fs::write(&cfg_path, "include_optional = \"themes/noctalia.toml\"\n").unwrap();
        fs::write(
            &theme_path,
            "[colors]\nname = \"noctalia\"\naccent = \"#112233\"\n",
        )
        .unwrap();

        let cli = Cli::try_parse_from(["tach", "--config", cfg_path.to_str().unwrap()]).unwrap();
        let cfg = resolve_config(&cli).unwrap();
        assert_eq!(cfg.resolved_theme.accent, Color::Rgb(0x11, 0x22, 0x33));

        let mut watcher =
            ThemeWatcher::new(&cfg.theme_reload.watch_targets).expect("init ThemeWatcher");

        // Give the OS watcher backend a moment to register before writing.
        std::thread::sleep(Duration::from_millis(50));

        let staged = themes_dir.join(".noctalia.toml.tmp");
        fs::write(
            &staged,
            "[colors]\nname = \"noctalia\"\naccent = \"#44aa88\"\n",
        )
        .unwrap();
        fs::rename(&staged, &theme_path).unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut ready = false;
        while Instant::now() < deadline {
            if watcher.poll_reload_ready(Instant::now()) {
                ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(ready, "expected watcher to fire after atomic rename");

        let (reloaded, custom, targets) = reload_theme(&cfg.theme_reload).unwrap();
        assert!(custom.is_some());
        assert_eq!(reloaded.accent, Color::Rgb(0x44, 0xaa, 0x88));
        assert!(targets.iter().any(|p| p == &theme_path));
    }
}

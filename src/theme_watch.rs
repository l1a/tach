// SPDX-FileCopyrightText: 2026 Ken Tobias
// SPDX-License-Identifier: GPL-3.0-or-later

//! OS-native filesystem watcher (`inotify` / `FSEvents` / `ReadDirectoryChangesW`) for live theme reloads.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, mpsc};
use std::time::{Duration, Instant};

use notify::event::{ModifyKind, RemoveKind};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(80);
const RETRY_DELAY: Duration = Duration::from_millis(250);
const MAX_RETRIES: u8 = 2;

fn path_eq_platform(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        normalize_windows_cmp_key(a) == normalize_windows_cmp_key(b)
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

fn os_str_eq_platform(a: &std::ffi::OsStr, b: &std::ffi::OsStr) -> bool {
    #[cfg(windows)]
    {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

fn dir_watch_key(dir: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(normalize_windows_cmp_key(dir))
    }
    #[cfg(not(windows))]
    {
        dir.to_path_buf()
    }
}

fn paths_equivalent(a: &Path, b: &Path) -> bool {
    if path_eq_platform(a, b) {
        return true;
    }
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(ca), Ok(cb)) => path_eq_platform(&ca, &cb),
        _ => false,
    }
}

/// Returns `true` when `event` represents a non-access, non-metadata mutation relevant to any path in `targets`.
pub fn event_matches_targets(event: &Event, targets: &[PathBuf]) -> bool {
    match event.kind {
        EventKind::Access(_) | EventKind::Modify(ModifyKind::Metadata(_)) => return false,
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
            ) && os_str_eq_platform(ev_name, t_name)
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

fn event_may_invalidate_watch(event: &Event, targets: &[PathBuf]) -> bool {
    if event.paths.is_empty() {
        return true;
    }
    match event.kind {
        EventKind::Remove(RemoveKind::Folder | RemoveKind::Any | RemoveKind::Other)
        | EventKind::Modify(ModifyKind::Name(_)) => event.paths.iter().any(|ev_path| {
            targets.iter().any(|target| {
                target
                    .ancestors()
                    .skip(1)
                    .take(2)
                    .any(|anc| !anc.as_os_str().is_empty() && paths_equivalent(ev_path, anc))
            })
        }),
        _ => false,
    }
}

#[cfg(any(windows, test))]
fn strip_windows_verbatim(path: &Path) -> PathBuf {
    if let Some(s) = path.to_str()
        && let Some(rest) = s.strip_prefix(r"\\?\")
        && !rest.starts_with(r"UNC\")
    {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

#[cfg(any(windows, test))]
fn normalize_windows_cmp_key(path: &Path) -> String {
    strip_windows_verbatim(path)
        .to_string_lossy()
        .replace('/', "\\")
        .to_lowercase()
}

fn normalize_canonical(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        strip_windows_verbatim(&path)
    }
    #[cfg(not(windows))]
    {
        path
    }
}

fn expand_targets(raw_targets: &[PathBuf]) -> Vec<PathBuf> {
    let mut expanded: Vec<PathBuf> = Vec::with_capacity(raw_targets.len());
    let mut push_unique = |path: PathBuf| {
        if !expanded
            .iter()
            .any(|existing| path_eq_platform(existing, &path))
        {
            expanded.push(path);
        }
    };
    for raw in raw_targets {
        let abs = std::path::absolute(raw).unwrap_or_else(|_| raw.clone());
        let canonical = std::fs::canonicalize(&abs).ok().map(normalize_canonical);
        push_unique(abs.clone());
        if let Some(canon) = canonical
            && canon != abs
        {
            push_unique(canon);
        }
    }
    expanded
}

fn watch_dirs_for_target(target: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() && parent.is_dir() {
            dirs.push(parent.to_path_buf());
        }
        // Also watch the grandparent when it exists so directory remove+recreate cycles
        // remain observable even before the parent directory is replaced.
        if let Some(grandparent) = parent.parent()
            && !grandparent.as_os_str().is_empty()
            && grandparent.is_dir()
        {
            dirs.push(grandparent.to_path_buf());
        }
    }
    dirs
}

#[cfg(unix)]
fn dir_identity(dir: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(dir).ok()?;
    Some((meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
fn dir_identity(_dir: &Path) -> Option<(u64, u64)> {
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

    fn next_deadline(&self) -> Option<Instant> {
        let debounce = self.pending_since.map(|t| t + DEBOUNCE_WINDOW);
        match (debounce, self.retry_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

/// Watches config and theme file parent directories via OS notifications (`RecursiveMode::NonRecursive`)
/// so atomic renames, direct edits, deletes, and newly created files trigger debounced reloads.
pub struct ThemeWatcher {
    watcher: RecommendedWatcher,
    watched_dirs: HashMap<PathBuf, (PathBuf, Option<(u64, u64)>)>,
    raw_targets: Vec<PathBuf>,
    targets: Arc<RwLock<Vec<PathBuf>>>,
    rewatch_pending: Arc<AtomicBool>,
    rx: mpsc::Receiver<Instant>,
    reload: ReloadState,
}

impl ThemeWatcher {
    /// Creates a new OS-native watcher for `initial_targets`, returning `None` if initialization fails.
    pub fn new(initial_targets: &[PathBuf]) -> Option<Self> {
        Self::new_with_wakeup(initial_targets, || {})
    }

    /// Creates a new OS-native watcher that invokes `wakeup` after queuing each matching event.
    pub fn new_with_wakeup(
        initial_targets: &[PathBuf],
        wakeup: impl Fn() + Send + Sync + 'static,
    ) -> Option<Self> {
        let initial_expanded = expand_targets(initial_targets);
        let targets = Arc::new(RwLock::new(initial_expanded));
        let shared = Arc::clone(&targets);
        let rewatch_pending = Arc::new(AtomicBool::new(false));
        let rewatch_flag = Arc::clone(&rewatch_pending);
        let (tx, rx) = mpsc::channel();
        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(event) = res {
                let (matched, invalidates) = shared
                    .read()
                    .map(|list| {
                        let m = event_matches_targets(&event, &list);
                        let inv = m && event_may_invalidate_watch(&event, &list);
                        (m, inv)
                    })
                    .unwrap_or((false, false));
                if matched {
                    if invalidates {
                        rewatch_flag.store(true, Ordering::Release);
                    }
                    let _ = tx.send(Instant::now());
                    wakeup();
                }
            }
        })
        .ok()?;
        let mut this = Self {
            watcher,
            watched_dirs: HashMap::new(),
            raw_targets: initial_targets.to_vec(),
            targets,
            rewatch_pending,
            rx,
            reload: ReloadState::default(),
        };
        this.sync_watches(false);
        Some(this)
    }

    /// Updates the watched target paths, adding new parent directories, re-watching replaced
    /// directories, and dropping unused ones.
    pub fn update_targets(&mut self, new_targets: &[PathBuf]) {
        self.raw_targets = new_targets.to_vec();
        self.sync_watches(false);
    }

    /// Re-syncs OS directory watches against the current targets (e.g. after a failed reload
    /// or a directory/symlink replacement), forcing re-registration even if directory identity
    /// was reused by the filesystem.
    pub fn refresh_watches(&mut self) {
        self.sync_watches(true);
    }

    fn sync_watches(&mut self, force_rewatch: bool) {
        let rewatch_all = force_rewatch || self.rewatch_pending.swap(false, Ordering::AcqRel);
        let expanded = expand_targets(&self.raw_targets);
        if let Ok(mut guard) = self.targets.write() {
            *guard = expanded.clone();
        }
        let mut desired: HashMap<PathBuf, PathBuf> = HashMap::new();
        for dir in expanded.iter().flat_map(|p| watch_dirs_for_target(p)) {
            desired.entry(dir_watch_key(&dir)).or_insert(dir);
        }
        let stale: Vec<PathBuf> = self
            .watched_dirs
            .keys()
            .filter(|key| !desired.contains_key(*key))
            .cloned()
            .collect();
        for key in stale {
            if let Some((orig_dir, _)) = self.watched_dirs.remove(&key) {
                let _ = self.watcher.unwatch(&orig_dir);
            }
        }
        for (key, dir) in desired {
            let id = dir_identity(&dir);
            match self.watched_dirs.get(&key).cloned() {
                None => {
                    if self
                        .watcher
                        .watch(&dir, RecursiveMode::NonRecursive)
                        .is_ok()
                    {
                        self.watched_dirs.insert(key, (dir, id));
                    }
                }
                Some((orig_dir, prev_id)) if rewatch_all || prev_id != id => {
                    let _ = self.watcher.unwatch(&orig_dir);
                    if self
                        .watcher
                        .watch(&dir, RecursiveMode::NonRecursive)
                        .is_ok()
                    {
                        self.watched_dirs.insert(key, (dir, id));
                    } else {
                        self.watched_dirs.remove(&key);
                    }
                }
                Some(_) => {}
            }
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

    /// Returns the earliest pending debounce or retry deadline, if any.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.reload.next_deadline()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use notify::event::{AccessKind, CreateKind, DataChange, MetadataKind, ModifyKind, RemoveKind};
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

        let metadata = Event {
            kind: EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)),
            paths: vec![target.clone()],
            attrs: Default::default(),
        };
        assert!(!event_matches_targets(&metadata, &targets));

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
            paths: vec![themes_dir.clone()],
            attrs: Default::default(),
        };
        assert!(event_matches_targets(&create_themes_dir, &targets));

        let remove_themes_dir = Event {
            kind: EventKind::Remove(RemoveKind::Folder),
            paths: vec![themes_dir.clone()],
            attrs: Default::default(),
        };
        assert!(event_may_invalidate_watch(&remove_themes_dir, &targets));

        let remove_themes_dir_any = Event {
            kind: EventKind::Remove(RemoveKind::Any),
            paths: vec![themes_dir.clone()],
            attrs: Default::default(),
        };
        assert!(event_may_invalidate_watch(&remove_themes_dir_any, &targets));

        for kind in [RemoveKind::Any, RemoveKind::Other] {
            let remove_file_coarse = Event {
                kind: EventKind::Remove(kind),
                paths: vec![targets[0].clone()],
                attrs: Default::default(),
            };
            assert!(event_matches_targets(&remove_file_coarse, &targets));
            assert!(!event_may_invalidate_watch(&remove_file_coarse, &targets));
        }

        let rename_themes_dir = Event {
            kind: EventKind::Modify(ModifyKind::Name(notify::event::RenameMode::Any)),
            paths: vec![themes_dir],
            attrs: Default::default(),
        };
        assert!(event_may_invalidate_watch(&rename_themes_dir, &targets));

        let rename_file = Event {
            kind: EventKind::Modify(ModifyKind::Name(notify::event::RenameMode::To)),
            paths: vec![targets[0].clone()],
            attrs: Default::default(),
        };
        assert!(!event_may_invalidate_watch(&rename_file, &targets));

        let rescan = Event {
            kind: EventKind::Other,
            paths: Vec::new(),
            attrs: Default::default(),
        };
        assert!(event_matches_targets(&rescan, &targets));
        assert!(event_may_invalidate_watch(&rescan, &targets));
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

    #[test]
    fn expand_targets_absolutizes_relative_paths() {
        let rel = PathBuf::from("config.toml");
        let expected = std::path::absolute(&rel).unwrap();
        let expanded = expand_targets(&[rel]);
        assert!(expanded.contains(&expected));
        assert!(expanded[0].is_absolute());
    }

    #[cfg(unix)]
    #[test]
    fn watcher_detects_symlink_target_edit() {
        let dir = TempDir::new("symlink");
        let link_dir = dir.0.join("cfg");
        let target_dir = dir.0.join("real");
        fs::create_dir_all(&link_dir).unwrap();
        fs::create_dir_all(&target_dir).unwrap();

        let real_theme = target_dir.join("noctalia.toml");
        let link_theme = link_dir.join("noctalia.toml");
        fs::write(
            &real_theme,
            "[colors]\nname = \"noctalia\"\naccent = \"#112233\"\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(&real_theme, &link_theme).unwrap();

        let expanded = expand_targets(std::slice::from_ref(&link_theme));
        assert!(expanded.contains(&link_theme));
        assert!(expanded.contains(&real_theme.canonicalize().unwrap()));

        let mut watcher =
            ThemeWatcher::new(std::slice::from_ref(&link_theme)).expect("init ThemeWatcher");
        std::thread::sleep(Duration::from_millis(50));

        let staged = target_dir.join(".noctalia.toml.tmp");
        fs::write(
            &staged,
            "[colors]\nname = \"noctalia\"\naccent = \"#77cc99\"\n",
        )
        .unwrap();
        fs::rename(&staged, &real_theme).unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut ready = false;
        while Instant::now() < deadline {
            if watcher.poll_reload_ready(Instant::now()) {
                ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(ready, "expected watcher to fire on symlink target rename");
    }

    #[test]
    fn watcher_recovers_after_directory_remove_and_recreate() {
        let dir = TempDir::new("recreate");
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
        let mut watcher =
            ThemeWatcher::new(&cfg.theme_reload.watch_targets).expect("init ThemeWatcher");
        std::thread::sleep(Duration::from_millis(50));

        // Remove and immediately recreate `themes/` so the directory identity changes before
        // draining events, exercising inode-aware re-watching.
        fs::remove_dir_all(&themes_dir).unwrap();
        fs::create_dir_all(&themes_dir).unwrap();
        let drain_deadline = Instant::now() + Duration::from_millis(250);
        while Instant::now() < drain_deadline {
            let _ = watcher.poll_reload_ready(Instant::now());
            std::thread::sleep(Duration::from_millis(20));
        }
        watcher.refresh_watches();
        assert!(
            watcher
                .watched_dirs
                .contains_key(&dir_watch_key(&themes_dir)),
            "expected themes dir to be re-watched after refresh_watches"
        );
        std::thread::sleep(Duration::from_millis(50));

        fs::write(
            &theme_path,
            "[colors]\nname = \"noctalia\"\naccent = \"#5599ff\"\n",
        )
        .unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut ready = false;
        while Instant::now() < deadline {
            if watcher.poll_reload_ready(Instant::now()) {
                ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            ready,
            "expected watcher to recover after directory remove and recreate"
        );
    }

    #[test]
    fn reload_state_next_deadline_tracks_debounce_and_retry() {
        let t0 = Instant::now();
        let mut state = ReloadState::default();
        assert_eq!(state.next_deadline(), None);

        state.note_event(t0);
        assert_eq!(state.next_deadline(), Some(t0 + DEBOUNCE_WINDOW));
        assert!(!state.poll_ready(t0 + DEBOUNCE_WINDOW - Duration::from_millis(1)));
        assert!(state.poll_ready(t0 + DEBOUNCE_WINDOW));
        assert_eq!(state.next_deadline(), None);

        state.schedule_retry(t0);
        assert_eq!(state.next_deadline(), Some(t0 + RETRY_DELAY));
        state.clear_retry();
        assert_eq!(state.next_deadline(), None);
    }

    #[test]
    fn windows_cmp_key_normalizes_verbatim_slashes_and_case() {
        assert_eq!(
            normalize_windows_cmp_key(Path::new(r"\\?\C:\Users\Alice/AppData\tach\Noctalia.TOML")),
            r"c:\users\alice\appdata\tach\noctalia.toml"
        );
        assert_eq!(
            normalize_windows_cmp_key(Path::new(r"\\?\UNC\Server\Share\Theme.toml")),
            r"\\?\unc\server\share\theme.toml"
        );
    }

    #[cfg(windows)]
    #[test]
    fn event_matches_targets_is_case_insensitive_on_windows() {
        let dir = TempDir::new("win-case");
        let target = dir.0.join("Themes").join("Noctalia.toml");
        let targets = vec![target];

        let raw_dir = dir.0.to_string_lossy().to_lowercase().replace('/', "\\");
        let ev_path = PathBuf::from(format!(r"{raw_dir}\themes\noctalia.toml"));
        let ev = Event {
            kind: EventKind::Create(CreateKind::File),
            paths: vec![ev_path],
            attrs: Default::default(),
        };
        assert!(event_matches_targets(&ev, &targets));
    }
}

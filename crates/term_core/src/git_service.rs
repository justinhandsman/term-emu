use crate::git::{GitRepoSnapshot, git_repo_root, git_status_snapshot, resolve_git_dir_fast};
use crate::workspace::detect_git_context;
use foldhash::{HashMap, HashMapExt, HashSet, HashSetExt};
use notify::{Config, Event, EventKindMask, PathOp, RecommendedWatcher, RecursiveMode, WatchPathConfig, Watcher};
use parking_lot::{Condvar, Mutex};
use std::collections::HashSet as StdHashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

/// Maximum number of warm repository snapshots retained in the process-wide LRU cache.
pub const KEEP: usize = 64;

/// Minimum periodic polling interval for unwatched repositories.
pub const BASE_POLL: Duration = Duration::from_secs(10);

/// Cost-proportional polling multiplier: a repo whose `git status` takes `T` is polled
/// no faster than `max(BASE_POLL, T * POLL_SHARE)`, capping background Git CPU share at <= 5%.
pub const POLL_SHARE: u32 = 20;

/// Debounce window applied to OS `.git` filesystem watch notifications before marking a repo dirty.
pub const WATCH_DEBOUNCE: Duration = Duration::from_millis(150);

/// Upper bound on cached path -> canonical repo root mappings to prevent unbounded growth.
const MAX_ROOT_CACHE_ENTRIES: usize = 1024;

/// Computes the cost-proportional polling interval `max(BASE_POLL, last_took * POLL_SHARE)`.
pub fn poll_interval_for(last_took: Duration) -> Duration {
    BASE_POLL.max(last_took.saturating_mul(POLL_SHARE))
}

/// Filters filesystem event paths to ONLY meaningful `.git` state files/subtrees:
/// accepts `index`, `HEAD`, `MERGE_HEAD`, `REBASE_HEAD`, `CHERRY_PICK_HEAD`, `packed-refs`,
/// `refs/**`, `worktrees/**`, and `info/**`, while ignoring noisy `.git/objects/**`,
/// `.git/logs/**`, `.git/hooks/**`, and lock files (`*.lock`, `*.tmp`).
pub fn is_git_state_path(path: &Path) -> bool {
    let comps: Vec<&str> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(os) => os.to_str(),
            _ => None,
        })
        .collect();

    let Some(git_idx) = comps.iter().rposition(|&c| c == ".git") else {
        return false;
    };
    let after = &comps[git_idx + 1..];
    if after.is_empty() {
        return false;
    }

    // Reject lock files and temp files anywhere under `.git`.
    if let Some(&last) = after.last()
        && (last.ends_with(".lock") || last.ends_with(".tmp"))
    {
        return false;
    }

    // Reject noisy directories even if nested (e.g., `.git/worktrees/<name>/logs/HEAD`).
    if after
        .iter()
        .any(|&c| matches!(c, "objects" | "logs" | "hooks"))
    {
        return false;
    }

    match after[0] {
        "index" | "HEAD" | "MERGE_HEAD" | "REBASE_HEAD" | "CHERRY_PICK_HEAD" | "packed-refs" => {
            after.len() == 1
        }
        "refs" | "worktrees" | "info" => true,
        _ => false,
    }
}

/// Cached repository snapshot returned by [`GitStatusService`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitServiceSnapshot {
    pub repo_root: PathBuf,
    pub snapshot: GitRepoSnapshot,
    pub dirty_count: usize,
    pub captured_at: Instant,
    pub refresh_duration: Duration,
    pub generation: u64,
}

impl GitServiceSnapshot {
    /// Collects all modified/untracked file paths AND their ancestor directories relative to
    /// `caller_root`, preserving `caller_root`'s path prefix (even across symlinks like `/var` vs `/private/var`).
    pub fn modified_paths_for(&self, caller_root: &Path) -> StdHashSet<PathBuf> {
        let mut modified = StdHashSet::new();
        if self.snapshot.changes.is_empty() {
            return modified;
        }
        let canon_caller =
            fs::canonicalize(caller_root).unwrap_or_else(|_| caller_root.to_path_buf());
        let canon_repo =
            fs::canonicalize(&self.repo_root).unwrap_or_else(|_| self.repo_root.clone());

        for change in &self.snapshot.changes {
            if change.path.is_empty() {
                continue;
            }
            let abs = canon_repo.join(&change.path);
            let Ok(rel) = abs.strip_prefix(&canon_caller) else {
                continue;
            };
            if rel.as_os_str().is_empty() {
                continue;
            }
            let full = caller_root.join(rel);
            modified.insert(full.clone());
            let mut cur = full.parent();
            while let Some(parent) = cur {
                if !parent.starts_with(caller_root) || parent == caller_root {
                    break;
                }
                modified.insert(parent.to_path_buf());
                cur = parent.parent();
            }
        }
        modified
    }
}

/// Diagnostic counters exposed by [`GitStatusService::stats`] for observing deduplication,
/// backoff skips, OS watcher filtering, and LRU cache behavior.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitServiceStats {
    pub refreshes_executed: u64,
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub skipped_by_backoff: u64,
    pub skipped_by_watch: u64,
    pub deduplicated_in_flight: u64,
    pub watch_events_received: u64,
    pub watch_events_ignored: u64,
    pub watch_dirty_marks: u64,
    pub cached_repos: usize,
    pub watched_repos: usize,
    pub lru_evictions: u64,
}

#[derive(Debug, Clone)]
struct RepoCacheEntry {
    snapshot: GitServiceSnapshot,
    last_refreshed: Instant,
    last_took: Duration,
    last_accessed: u64,
    invalidated: bool,
}

#[derive(Debug, Clone)]
struct WatchedRepoEntry {
    watched_paths: Vec<PathBuf>,
}

struct ServiceInner {
    /// Cached mapping from caller-supplied directory paths (and their canonicalized forms)
    /// to canonical git repository root paths.
    dir_to_root: HashMap<PathBuf, PathBuf>,
    /// Warm LRU snapshot cache capped at [`KEEP`] repositories.
    entries: HashMap<PathBuf, RepoCacheEntry>,
    /// Canonical roots that currently have an active `git status` invocation running.
    in_flight: HashSet<PathBuf>,
    /// Actively watched repositories (canonical root -> watched `.git` paths).
    watched_repos: HashMap<PathBuf, WatchedRepoEntry>,
    /// Reverse index from watched filesystem path (e.g., `/repo/.git`, `/repo/.git/refs`)
    /// to canonical repo roots interested in events under that path.
    watched_path_owners: HashMap<PathBuf, Vec<PathBuf>>,
    /// Repositories marked dirty by debounced OS `.git` watcher notifications.
    dirty_from_watch: HashSet<PathBuf>,
    access_seq: u64,
    generation_seq: u64,
    stats: GitServiceStats,
}

impl ServiceInner {
    fn new() -> Self {
        Self {
            dir_to_root: HashMap::new(),
            entries: HashMap::new(),
            in_flight: HashSet::new(),
            watched_repos: HashMap::new(),
            watched_path_owners: HashMap::new(),
            dirty_from_watch: HashSet::new(),
            access_seq: 0,
            generation_seq: 0,
            stats: GitServiceStats::default(),
        }
    }

    fn next_access(&mut self) -> u64 {
        self.access_seq = self.access_seq.wrapping_add(1);
        self.access_seq
    }

    fn next_generation(&mut self) -> u64 {
        self.generation_seq = self.generation_seq.wrapping_add(1);
        self.generation_seq
    }

    fn cache_root_mapping(&mut self, from: PathBuf, canon_root: PathBuf) {
        if self.dir_to_root.len() >= MAX_ROOT_CACHE_ENTRIES {
            self.dir_to_root.clear();
        }
        self.dir_to_root.insert(from, canon_root);
    }

    fn insert_snapshot_entry(
        &mut self,
        canon_root: PathBuf,
        snapshot: GitRepoSnapshot,
        captured_at: Instant,
        refresh_duration: Duration,
    ) -> GitServiceSnapshot {
        let dirty_count = count_unique_dirty_paths(&snapshot);
        let generation = self.next_generation();
        let access = self.next_access();
        let svc_snap = GitServiceSnapshot {
            repo_root: canon_root.clone(),
            snapshot,
            dirty_count,
            captured_at,
            refresh_duration,
            generation,
        };
        let entry = RepoCacheEntry {
            snapshot: svc_snap.clone(),
            last_refreshed: captured_at,
            last_took: refresh_duration,
            last_accessed: access,
            invalidated: false,
        };
        self.entries.insert(canon_root, entry);
        self.enforce_lru_cap();
        svc_snap
    }

    fn enforce_lru_cap(&mut self) {
        while self.entries.len() > KEEP {
            // Prefer evicting an idle, unwatched entry first; fall back to pure LRU if all are watched.
            let candidate = self
                .entries
                .iter()
                .filter(|(k, _)| !self.in_flight.contains(*k) && !self.watched_repos.contains_key(*k))
                .min_by_key(|(_, v)| v.last_accessed)
                .or_else(|| {
                    self.entries
                        .iter()
                        .filter(|(k, _)| !self.in_flight.contains(*k))
                        .min_by_key(|(_, v)| v.last_accessed)
                })
                .map(|(k, _)| k.clone());

            let Some(evict_key) = candidate else {
                break;
            };
            self.entries.remove(&evict_key);
            self.stats.lru_evictions += 1;
        }
    }
}

fn count_unique_dirty_paths(snapshot: &GitRepoSnapshot) -> usize {
    if snapshot.changes.is_empty() {
        return 0;
    }
    let mut seen: HashSet<&str> = HashSet::with_capacity(snapshot.changes.len());
    for change in &snapshot.changes {
        seen.insert(change.path.as_str());
    }
    seen.len()
}

struct WatcherRuntime {
    watcher: Option<RecommendedWatcher>,
    pump_thread: Option<thread::JoinHandle<()>>,
}

impl WatcherRuntime {
    fn shutdown(&mut self) {
        // Drop the watcher first so its sender closes and the pump thread exits cleanly.
        let _ = self.watcher.take();
        if let Some(handle) = self.pump_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WatcherRuntime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct InFlightGuard<'a> {
    inner: &'a Mutex<ServiceInner>,
    cvar: &'a Condvar,
    canon_root: PathBuf,
    released: bool,
}

impl<'a> InFlightGuard<'a> {
    fn finish(mut self) {
        let mut guard = self.inner.lock();
        guard.in_flight.remove(&self.canon_root);
        self.released = true;
        drop(guard);
        self.cvar.notify_all();
    }
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        if !self.released {
            let mut guard = self.inner.lock();
            guard.in_flight.remove(&self.canon_root);
            drop(guard);
            self.cvar.notify_all();
        }
    }
}

/// Process-wide deduplicated, cost-proportional Git status service with OS `.git` watching.
///
/// Multiple terminal panes, agent panes, File Explorer views, and Git panels targeting the same
/// checkout (or any subdirectory/symlink of it) resolve to one canonical repository root and
/// share a single warm LRU snapshot cache, single-flight execution guard, cost-proportional
/// backoff schedule, and OS FSEvents watcher.
pub struct GitStatusService {
    inner: Arc<Mutex<ServiceInner>>,
    in_flight_cvar: Arc<Condvar>,
    watcher_runtime: Mutex<Option<WatcherRuntime>>,
}

impl Default for GitStatusService {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for GitStatusService {
    fn drop(&mut self) {
        if let Some(mut runtime) = self.watcher_runtime.lock().take() {
            runtime.shutdown();
        }
    }
}

static GLOBAL_GIT_SERVICE: OnceLock<GitStatusService> = OnceLock::new();

/// Returns the process-wide singleton [`GitStatusService`].
pub fn global_git_service() -> &'static GitStatusService {
    GLOBAL_GIT_SERVICE.get_or_init(GitStatusService::new)
}

impl GitStatusService {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(ServiceInner::new())),
            in_flight_cvar: Arc::new(Condvar::new()),
            watcher_runtime: Mutex::new(None),
        }
    }

    /// Resolves `dir` (file, subdirectory, symlink, or worktree) to its canonical git repo root,
    /// caching the resolution in an in-memory map for zero-syscall repeat lookups.
    pub fn resolve_canonical_root(&self, dir: &Path) -> Option<PathBuf> {
        {
            let inner = self.inner.lock();
            if let Some(cached) = inner.dir_to_root.get(dir) {
                return Some(cached.clone());
            }
        }

        let target = if dir.is_file() {
            dir.parent().unwrap_or(dir)
        } else {
            dir
        };
        let canon_dir = fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());

        {
            let mut inner = self.inner.lock();
            if let Some(cached) = inner.dir_to_root.get(&canon_dir).cloned() {
                inner.cache_root_mapping(dir.to_path_buf(), cached.clone());
                return Some(cached);
            }
        }

        // Fast zero-subprocess ancestor walk first; only fall back to `git rev-parse` if `GIT_DIR` is set.
        let raw_root = if let Some(ctx) = detect_git_context(&canon_dir) {
            ctx.repo_root
        } else if std::env::var_os("GIT_DIR").is_some() {
            git_repo_root(&canon_dir)?
        } else {
            return None;
        };

        let canon_root = fs::canonicalize(&raw_root).unwrap_or(raw_root);
        let mut inner = self.inner.lock();
        inner.cache_root_mapping(dir.to_path_buf(), canon_root.clone());
        inner.cache_root_mapping(canon_dir, canon_root.clone());
        inner.cache_root_mapping(canon_root.clone(), canon_root.clone());
        Some(canon_root)
    }

    /// Immediately returns the warm cached snapshot for `dir`'s canonical repository, if present,
    /// with zero subprocess or filesystem I/O (ideal for instant UI renders on `cd` / tab switch).
    pub fn cached_snapshot(&self, dir: &Path) -> Option<GitServiceSnapshot> {
        let canon_root = self.resolve_canonical_root(dir)?;
        let mut inner = self.inner.lock();
        let access = inner.next_access();
        if let Some(entry) = inner.entries.get_mut(&canon_root) {
            entry.last_accessed = access;
            let snap = entry.snapshot.clone();
            inner.stats.cache_hits += 1;
            Some(snap)
        } else {
            inner.stats.cache_misses += 1;
            None
        }
    }

    /// Immediately returns the warm cached dirty file count for `dir`'s canonical repository, if present.
    pub fn cached_dirty_count(&self, dir: &Path) -> Option<usize> {
        self.cached_snapshot(dir).map(|s| s.dirty_count)
    }

    /// Returns whether `dir`'s canonical repository currently has an active OS `.git` watcher.
    pub fn is_watched(&self, dir: &Path) -> bool {
        let Some(canon_root) = self.resolve_canonical_root(dir) else {
            return false;
        };
        let inner = self.inner.lock();
        inner.watched_repos.contains_key(&canon_root)
    }

    /// Returns whether the OS `.git` watcher has recorded a debounced state change since the last refresh.
    pub fn is_dirty_from_watch(&self, dir: &Path) -> bool {
        let Some(canon_root) = self.resolve_canonical_root(dir) else {
            return false;
        };
        let inner = self.inner.lock();
        inner.dirty_from_watch.contains(&canon_root)
    }

    /// Returns whether a periodic background poller should skip polling `dir` right now
    /// (true if actively watched with no pending watch dirty event, or still within its
    /// cost-proportional backoff window).
    pub fn should_skip_poll(&self, dir: &Path) -> bool {
        let Some(canon_root) = self.resolve_canonical_root(dir) else {
            return false;
        };
        let inner = self.inner.lock();
        let Some(entry) = inner.entries.get(&canon_root) else {
            return false;
        };
        if entry.invalidated || inner.dirty_from_watch.contains(&canon_root) {
            return false;
        }
        if inner.watched_repos.contains_key(&canon_root) {
            return true;
        }
        let backoff = poll_interval_for(entry.last_took);
        Instant::now().saturating_duration_since(entry.last_refreshed) < backoff
    }

    /// Starts watching the repository's `.git` directory (non-recursively on `.git` plus
    /// recursively on `.git/refs` if present) using the platform's [`RecommendedWatcher`]
    /// (FSEvents on macOS). Idempotent per canonical repository root.
    pub fn watch_repo(&self, dir: &Path) -> Result<(), String> {
        let canon_root = self
            .resolve_canonical_root(dir)
            .ok_or_else(|| format!("Not inside a git repository: {}", dir.display()))?;

        // Fast idempotency check.
        {
            let inner = self.inner.lock();
            if inner.watched_repos.contains_key(&canon_root) {
                return Ok(());
            }
        }

        let watch_targets = resolve_git_watch_targets(&canon_root)?;
        if watch_targets.is_empty() {
            return Err(format!(
                "Could not resolve .git directory to watch for {}",
                canon_root.display()
            ));
        }

        // Compute which paths are newly registered on the underlying OS watcher so linked
        // worktrees sharing `<main>/.git/refs` never clobber each other's watches.
        let mut ops = Vec::new();
        let mut watched_paths = Vec::with_capacity(watch_targets.len());
        {
            let mut inner = self.inner.lock();
            if inner.watched_repos.contains_key(&canon_root) {
                return Ok(());
            }
            for (path, mode) in &watch_targets {
                watched_paths.push(path.clone());
                let owners = inner.watched_path_owners.entry(path.clone()).or_default();
                let needs_os_watch = owners.is_empty();
                if !owners.contains(&canon_root) {
                    owners.push(canon_root.clone());
                }
                if needs_os_watch {
                    ops.push(PathOp::Watch(path.clone(), WatchPathConfig::new(*mode)));
                }
            }
            inner
                .watched_repos
                .insert(canon_root.clone(), WatchedRepoEntry { watched_paths: watched_paths.clone() });
        }

        // Apply OS watcher operations outside `self.inner` lock to prevent any lock inversion.
        let apply_result = self.apply_watcher_ops(ops);
        if let Err(err) = apply_result {
            // Roll back registry state on OS watcher error.
            let mut inner = self.inner.lock();
            inner.watched_repos.remove(&canon_root);
            for path in &watched_paths {
                if let Some(owners) = inner.watched_path_owners.get_mut(path) {
                    owners.retain(|r| r != &canon_root);
                    if owners.is_empty() {
                        inner.watched_path_owners.remove(path);
                    }
                }
            }
            return Err(err);
        }

        Ok(())
    }

    /// Stops watching `dir`'s canonical repository. Returns `true` if it was actively watched.
    pub fn unwatch_repo(&self, dir: &Path) -> bool {
        let Some(canon_root) = self.resolve_canonical_root(dir) else {
            return false;
        };

        let mut ops = Vec::new();
        {
            let mut inner = self.inner.lock();
            let Some(watched) = inner.watched_repos.remove(&canon_root) else {
                return false;
            };
            inner.dirty_from_watch.remove(&canon_root);
            for path in watched.watched_paths {
                if let Some(owners) = inner.watched_path_owners.get_mut(&path) {
                    owners.retain(|r| r != &canon_root);
                    if owners.is_empty() {
                        inner.watched_path_owners.remove(&path);
                        ops.push(PathOp::Unwatch(path));
                    }
                }
            }
        }

        if !ops.is_empty() {
            let mut rt_guard = self.watcher_runtime.lock();
            if let Some(runtime) = rt_guard.as_mut()
                && let Some(watcher) = runtime.watcher.as_mut()
            {
                let _ = watcher.update_paths(ops);
            }
        }
        true
    }

    fn apply_watcher_ops(&self, ops: Vec<PathOp>) -> Result<(), String> {
        let mut rt_guard = self.watcher_runtime.lock();
        if rt_guard.is_none() {
            let runtime = start_watcher_runtime(Arc::clone(&self.inner))?;
            *rt_guard = Some(runtime);
        }
        if ops.is_empty() {
            return Ok(());
        }
        let watcher = rt_guard
            .as_mut()
            .and_then(|rt| rt.watcher.as_mut())
            .ok_or_else(|| "Git watcher runtime is not initialized".to_string())?;
        watcher
            .update_paths(ops)
            .map_err(|e| format!("Failed to update git watcher paths: {e}"))
    }

    /// Marks `dir`'s canonical repository stale so the next `get_or_refresh_snapshot` call
    /// performs a fresh `git status` even if watched or within the backoff window.
    pub fn invalidate(&self, dir: &Path) {
        if let Some(canon_root) = self.resolve_canonical_root(dir) {
            let mut inner = self.inner.lock();
            if let Some(entry) = inner.entries.get_mut(&canon_root) {
                entry.invalidated = true;
            }
            inner.dirty_from_watch.remove(&canon_root);
            // Evict cached path mappings pointing to this root only if root no longer exists.
            if !canon_root.exists() {
                inner.dir_to_root.retain(|_, v| v != &canon_root);
            }
        }
    }

    /// Returns a warm cached snapshot when still fresh (or watched & clean, or another caller
    /// already has an in-flight refresh), or runs a deduplicated `git status` refresh when due
    /// or `force == true`.
    pub fn get_or_refresh_snapshot(
        &self,
        dir: &Path,
        force: bool,
    ) -> Result<GitServiceSnapshot, String> {
        let canon_root = self
            .resolve_canonical_root(dir)
            .ok_or_else(|| format!("Not inside a git repository: {}", dir.display()))?;

        // Single-flight + cache/watch/backoff gate.
        {
            let mut inner = self.inner.lock();
            let mut waited_cold = false;
            loop {
                if !force {
                    if inner.in_flight.contains(&canon_root) {
                        inner.stats.deduplicated_in_flight += 1;
                        let access = inner.next_access();
                        if let Some(entry) = inner.entries.get_mut(&canon_root) {
                            entry.last_accessed = access;
                            let snap = entry.snapshot.clone();
                            inner.stats.cache_hits += 1;
                            return Ok(snap);
                        }
                        if !waited_cold {
                            waited_cold = true;
                            self.in_flight_cvar.wait(&mut inner);
                            let access = inner.next_access();
                            if let Some(entry) = inner.entries.get_mut(&canon_root) {
                                entry.last_accessed = access;
                                let snap = entry.snapshot.clone();
                                inner.stats.cache_hits += 1;
                                return Ok(snap);
                            }
                            continue;
                        }
                    }

                    let dirty_from_watch = inner.dirty_from_watch.contains(&canon_root);
                    let watched = inner.watched_repos.contains_key(&canon_root);
                    let now = Instant::now();

                    if !dirty_from_watch {
                        let access = inner.next_access();
                        if let Some(entry) = inner.entries.get_mut(&canon_root)
                            && !entry.invalidated
                        {
                            if watched {
                                entry.last_accessed = access;
                                let snap = entry.snapshot.clone();
                                inner.stats.skipped_by_watch += 1;
                                inner.stats.cache_hits += 1;
                                return Ok(snap);
                            }
                            let backoff = poll_interval_for(entry.last_took);
                            if now.saturating_duration_since(entry.last_refreshed) < backoff {
                                entry.last_accessed = access;
                                let snap = entry.snapshot.clone();
                                inner.stats.skipped_by_backoff += 1;
                                inner.stats.cache_hits += 1;
                                return Ok(snap);
                            }
                        }
                    }
                } else if inner.in_flight.contains(&canon_root) {
                    // Explicit force refresh waits for any currently executing run so we never
                    // run two overlapping `git status` processes on the same checkout.
                    inner.stats.deduplicated_in_flight += 1;
                    self.in_flight_cvar.wait(&mut inner);
                    continue;
                }

                // Claim single-flight slot and clear dirty/invalidated flags BEFORE spawning git,
                // so any watch event arriving during `git status` is preserved for the next poll.
                inner.in_flight.insert(canon_root.clone());
                inner.dirty_from_watch.remove(&canon_root);
                if let Some(entry) = inner.entries.get_mut(&canon_root) {
                    entry.invalidated = false;
                }
                break;
            }
        }

        let guard = InFlightGuard {
            inner: &self.inner,
            cvar: &self.in_flight_cvar,
            canon_root: canon_root.clone(),
            released: false,
        };

        let started = Instant::now();
        let raw_snapshot = git_status_snapshot(&canon_root)?;
        let took = started.elapsed();
        let captured_at = Instant::now();

        let svc_snap = {
            let mut inner = self.inner.lock();
            inner.stats.refreshes_executed += 1;
            inner.insert_snapshot_entry(canon_root, raw_snapshot, captured_at, took)
        };

        guard.finish();
        Ok(svc_snap)
    }

    /// Returns a point-in-time snapshot of service diagnostics & counters.
    pub fn stats(&self) -> GitServiceStats {
        let inner = self.inner.lock();
        let mut s = inner.stats.clone();
        s.cached_repos = inner.entries.len();
        s.watched_repos = inner.watched_repos.len();
        s
    }

    #[cfg(test)]
    fn seed_cache_entry_for_test(
        &self,
        canon_root: PathBuf,
        dirty_count_files: usize,
        last_refreshed: Instant,
        last_took: Duration,
    ) {
        let mut snap = GitRepoSnapshot {
            repo_root: canon_root.clone(),
            branch: Some("main".to_string()),
            ..Default::default()
        };
        for i in 0..dirty_count_files {
            snap.changes.push(crate::git::GitChangeEntry {
                path: format!("file_{i}.rs"),
                orig_path: None,
                group: crate::git::GitChangeGroup::Unstaged,
                status: crate::files::GitFileStatus::Modified,
                additions: 1,
                deletions: 0,
            });
        }
        let mut inner = self.inner.lock();
        inner.cache_root_mapping(canon_root.clone(), canon_root.clone());
        let _ = inner.insert_snapshot_entry(canon_root.clone(), snap, last_refreshed, last_took);
        if let Some(entry) = inner.entries.get_mut(&canon_root) {
            entry.last_refreshed = last_refreshed;
            entry.last_took = last_took;
        }
    }
}

/// Resolves the canonical `.git` watch targets for `canon_root`:
/// - `.git` (or linked worktree gitdir) with [`RecursiveMode::NonRecursive`]
/// - `.git/refs` (and `<commondir>/refs` for linked worktrees) with [`RecursiveMode::Recursive`] if present.
fn resolve_git_watch_targets(canon_root: &Path) -> Result<Vec<(PathBuf, RecursiveMode)>, String> {
    let git_dir = resolve_git_dir_fast(canon_root)
        .ok_or_else(|| format!("Failed to locate .git directory for {}", canon_root.display()))?;
    let canon_git_dir = fs::canonicalize(&git_dir).unwrap_or(git_dir);

    let mut targets = Vec::new();
    if canon_git_dir.is_dir() {
        targets.push((canon_git_dir.clone(), RecursiveMode::NonRecursive));
    }

    let refs_dir = canon_git_dir.join("refs");
    if refs_dir.is_dir() {
        let canon_refs = fs::canonicalize(&refs_dir).unwrap_or(refs_dir);
        targets.push((canon_refs, RecursiveMode::Recursive));
    }

    // Linked worktree support: `<main>/.git/worktrees/<name>/commondir` points to `<main>/.git`.
    let commondir_file = canon_git_dir.join("commondir");
    if commondir_file.is_file()
        && let Ok(raw) = fs::read_to_string(&commondir_file)
    {
        let rel = raw.trim();
        if !rel.is_empty() {
            let p = PathBuf::from(rel);
            let common = if p.is_absolute() {
                p
            } else {
                canon_git_dir.join(p)
            };
            let canon_common = fs::canonicalize(&common).unwrap_or(common);
            if canon_common.is_dir() && !targets.iter().any(|(t, _)| t == &canon_common) {
                targets.push((canon_common.clone(), RecursiveMode::NonRecursive));
            }
            let common_refs = canon_common.join("refs");
            if common_refs.is_dir() {
                let canon_common_refs = fs::canonicalize(&common_refs).unwrap_or(common_refs);
                if !targets.iter().any(|(t, _)| t == &canon_common_refs) {
                    targets.push((canon_common_refs, RecursiveMode::Recursive));
                }
            }
        }
    }

    Ok(targets)
}

fn start_watcher_runtime(inner: Arc<Mutex<ServiceInner>>) -> Result<WatcherRuntime, String> {
    let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
    let config = Config::default()
        .with_event_kinds(EventKindMask::CORE)
        .with_fsevent_latency(Duration::from_millis(25));
    let watcher = RecommendedWatcher::new(tx, config)
        .map_err(|e| format!("Failed to create OS git watcher: {e}"))?;

    let pump_thread = thread::Builder::new()
        .name("termemu-git-watch".to_string())
        .spawn(move || run_watch_debounce_loop(rx, inner))
        .map_err(|e| format!("Failed to spawn git watch debounce thread: {e}"))?;

    Ok(WatcherRuntime {
        watcher: Some(watcher),
        pump_thread: Some(pump_thread),
    })
}

fn run_watch_debounce_loop(
    rx: mpsc::Receiver<notify::Result<Event>>,
    inner: Arc<Mutex<ServiceInner>>,
) {
    let mut pending: HashMap<PathBuf, Instant> = HashMap::new();

    loop {
        let next_event = if pending.is_empty() {
            match rx.recv() {
                Ok(ev) => Some(ev),
                Err(_) => break,
            }
        } else {
            let now = Instant::now();
            let earliest = pending.values().copied().min().unwrap_or(now);
            let wait = earliest.saturating_duration_since(now);
            match rx.recv_timeout(wait) {
                Ok(ev) => Some(ev),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        };

        if let Some(Ok(event)) = next_event {
            handle_raw_watch_event(&event, &inner, &mut pending);
        }

        if !pending.is_empty() {
            flush_debounced_dirty(&inner, &mut pending, Instant::now());
        }
    }
}

fn handle_raw_watch_event(
    event: &Event,
    inner: &Mutex<ServiceInner>,
    pending: &mut HashMap<PathBuf, Instant>,
) {
    let mut matched_paths = Vec::new();
    let mut ignored = 0u64;
    for path in &event.paths {
        if is_git_state_path(path) {
            matched_paths.push(path);
        } else {
            ignored += 1;
        }
    }

    let mut guard = inner.lock();
    guard.stats.watch_events_ignored += ignored;
    if matched_paths.is_empty() {
        return;
    }
    guard.stats.watch_events_received += matched_paths.len() as u64;

    let deadline = Instant::now() + WATCH_DEBOUNCE;
    for path in matched_paths {
        let mut matched_any = false;
        for (watched_path, owners) in &guard.watched_path_owners {
            if path.starts_with(watched_path) {
                for owner in owners {
                    pending.insert(owner.clone(), deadline);
                }
                matched_any = true;
            }
        }
        if !matched_any {
            // Fallback for symlinked parent paths (e.g. `/var` vs `/private/var`).
            if let Some(parent) = path.parent()
                && let Ok(canon_parent) = fs::canonicalize(parent)
                && let Some(name) = path.file_name()
            {
                let canon_ev = canon_parent.join(name);
                for (watched_path, owners) in &guard.watched_path_owners {
                    if canon_ev.starts_with(watched_path) {
                        for owner in owners {
                            pending.insert(owner.clone(), deadline);
                        }
                    }
                }
            }
        }
    }
}

fn flush_debounced_dirty(
    inner: &Mutex<ServiceInner>,
    pending: &mut HashMap<PathBuf, Instant>,
    now: Instant,
) {
    let mut expired = Vec::new();
    pending.retain(|root, deadline| {
        if *deadline <= now {
            expired.push(root.clone());
            false
        } else {
            true
        }
    });

    if expired.is_empty() {
        return;
    }

    let mut guard = inner.lock();
    for root in expired {
        if guard.watched_repos.contains_key(&root) {
            if guard.dirty_from_watch.insert(root) {
                guard.stats.watch_dirty_marks += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{git_commit, git_stage_all};
    use std::process::Command;
    use std::sync::Barrier;
    use uuid::Uuid;

    struct TempGitRepo {
        path: PathBuf,
    }

    impl TempGitRepo {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("termemu-git-service-test-{}", Uuid::new_v4()));
            fs::create_dir_all(&path).expect("create temp git repo dir");
            let run = |args: &[&str]| {
                let out = Command::new("git")
                    .arg("-C")
                    .arg(&path)
                    .args(args)
                    .output()
                    .expect("spawn git");
                assert!(out.status.success(), "git {:?} failed", args);
            };
            run(&["init"]);
            run(&["config", "user.name", "TermEmu Test"]);
            run(&["config", "user.email", "test@termemu.local"]);
            Self { path }
        }

        fn write_file(&self, rel: &str, content: &str) {
            let full = self.path.join(rel);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent).expect("create parent dirs");
            }
            fs::write(full, content).expect("write file");
        }
    }

    impl Drop for TempGitRepo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn canonical_root_deduplicates_across_subdirectories_and_symlinks() {
        let repo = TempGitRepo::new();
        repo.write_file("crates/a/src/lib.rs", "pub fn a() {}\n");
        repo.write_file("crates/b/src/main.rs", "fn main() {}\n");
        git_stage_all(&repo.path).expect("stage");
        git_commit(&repo.path, "init", false).expect("commit");

        // Add one dirty file so dirty_count == 1 across all subdirectories.
        repo.write_file("crates/a/src/lib.rs", "pub fn a() -> i32 { 42 }\n");

        let sub_a = repo.path.join("crates/a/src");
        let sub_b = repo.path.join("crates/b");

        #[cfg(unix)]
        let symlink_path =
            std::env::temp_dir().join(format!("termemu-git-svc-symlink-{}", Uuid::new_v4()));
        #[cfg(unix)]
        std::os::unix::fs::symlink(&sub_a, &symlink_path).expect("create symlink");

        let svc = GitStatusService::new();
        let root_main = svc.resolve_canonical_root(&repo.path).expect("root");
        let root_a = svc.resolve_canonical_root(&sub_a).expect("root a");
        let root_b = svc.resolve_canonical_root(&sub_b).expect("root b");
        assert_eq!(root_main, root_a);
        assert_eq!(root_main, root_b);

        #[cfg(unix)]
        {
            let root_sym = svc.resolve_canonical_root(&symlink_path).expect("root sym");
            assert_eq!(root_main, root_sym);
        }

        // First call executes git status once.
        let snap1 = svc
            .get_or_refresh_snapshot(&sub_a, false)
            .expect("first refresh");
        assert_eq!(snap1.dirty_count, 1);
        assert_eq!(svc.stats().refreshes_executed, 1);

        // Second call from a completely different subdirectory hits the warm deduplicated cache!
        let snap2 = svc
            .get_or_refresh_snapshot(&sub_b, false)
            .expect("deduplicated refresh");
        assert_eq!(snap2.generation, snap1.generation);
        assert_eq!(svc.stats().refreshes_executed, 1);
        assert_eq!(svc.stats().skipped_by_backoff, 1);
        assert_eq!(svc.cached_dirty_count(&repo.path), Some(1));

        // Explicit `force: true` bypasses backoff and refreshes.
        repo.write_file("crates/b/src/main.rs", "fn main() { println!(\"hi\"); }\n");
        let snap3 = svc
            .get_or_refresh_snapshot(&repo.path, true)
            .expect("forced refresh");
        assert_eq!(snap3.dirty_count, 2);
        assert_eq!(svc.stats().refreshes_executed, 2);
        assert!(snap3.generation > snap1.generation);

        #[cfg(unix)]
        let _ = fs::remove_file(&symlink_path);
    }

    #[test]
    fn cost_proportional_backoff_math_and_enforcement() {
        assert_eq!(poll_interval_for(Duration::from_millis(0)), BASE_POLL);
        assert_eq!(poll_interval_for(Duration::from_millis(50)), BASE_POLL);
        assert_eq!(poll_interval_for(Duration::from_millis(500)), BASE_POLL);
        // 1s status -> 20s poll interval (5% CPU share)
        assert_eq!(
            poll_interval_for(Duration::from_secs(1)),
            Duration::from_secs(20)
        );
        // 2s monorepo status -> 40s poll interval (5% CPU share)
        assert_eq!(
            poll_interval_for(Duration::from_secs(2)),
            Duration::from_secs(40)
        );

        let repo = TempGitRepo::new();
        repo.write_file("a.txt", "hello\n");
        git_stage_all(&repo.path).expect("stage");
        git_commit(&repo.path, "init", false).expect("commit");

        let svc = GitStatusService::new();
        let canon = svc.resolve_canonical_root(&repo.path).expect("canon");

        // Simulate a slow 2s monorepo last refreshed 25s ago:
        // 25s > BASE_POLL (10s), BUT 25s < 2s * 20 (40s) => MUST skip poll!
        let now = Instant::now();
        svc.seed_cache_entry_for_test(
            canon.clone(),
            3,
            now - Duration::from_secs(25),
            Duration::from_secs(2),
        );
        assert!(svc.should_skip_poll(&repo.path));
        let cached = svc
            .get_or_refresh_snapshot(&repo.path, false)
            .expect("backoff returns warm snapshot");
        assert_eq!(cached.dirty_count, 3);
        assert_eq!(svc.stats().refreshes_executed, 0);
        assert_eq!(svc.stats().skipped_by_backoff, 1);

        // Simulate 45s elapsed (> 40s backoff): must refresh now!
        svc.seed_cache_entry_for_test(
            canon,
            3,
            now - Duration::from_secs(45),
            Duration::from_secs(2),
        );
        assert!(!svc.should_skip_poll(&repo.path));
        let refreshed = svc
            .get_or_refresh_snapshot(&repo.path, false)
            .expect("refresh after backoff");
        assert_eq!(refreshed.dirty_count, 0);
        assert_eq!(svc.stats().refreshes_executed, 1);
    }

    #[test]
    fn is_git_state_path_filters_state_vs_noisy_paths() {
        // Accepted state paths
        assert!(is_git_state_path(Path::new(".git/index")));
        assert!(is_git_state_path(Path::new("/repo/.git/index")));
        assert!(is_git_state_path(Path::new(".git/HEAD")));
        assert!(is_git_state_path(Path::new("/repo/.git/HEAD")));
        assert!(is_git_state_path(Path::new(".git/MERGE_HEAD")));
        assert!(is_git_state_path(Path::new(".git/REBASE_HEAD")));
        assert!(is_git_state_path(Path::new(".git/CHERRY_PICK_HEAD")));
        assert!(is_git_state_path(Path::new(".git/packed-refs")));
        assert!(is_git_state_path(Path::new(".git/refs")));
        assert!(is_git_state_path(Path::new(".git/refs/heads/main")));
        assert!(is_git_state_path(Path::new(
            "/work/app/.git/refs/remotes/origin/feature/x"
        )));
        assert!(is_git_state_path(Path::new(
            ".git/worktrees/feat-branch/HEAD"
        )));
        assert!(is_git_state_path(Path::new(
            ".git/worktrees/feat-branch/index"
        )));
        assert!(is_git_state_path(Path::new(".git/info/exclude")));

        // Rejected noisy & lock paths
        assert!(!is_git_state_path(Path::new(".git")));
        assert!(!is_git_state_path(Path::new(".git/objects/ab/1234567890")));
        assert!(!is_git_state_path(Path::new(
            "/repo/.git/objects/pack/pack-abc.idx"
        )));
        assert!(!is_git_state_path(Path::new(".git/logs/HEAD")));
        assert!(!is_git_state_path(Path::new(".git/logs/refs/heads/main")));
        assert!(!is_git_state_path(Path::new(".git/hooks/pre-commit")));
        assert!(!is_git_state_path(Path::new(".git/index.lock")));
        assert!(!is_git_state_path(Path::new("/repo/.git/HEAD.lock")));
        assert!(!is_git_state_path(Path::new(".git/refs/heads/main.lock")));
        assert!(!is_git_state_path(Path::new(
            ".git/worktrees/feat/index.lock"
        )));
        assert!(!is_git_state_path(Path::new(
            ".git/worktrees/feat/logs/HEAD"
        )));
        assert!(!is_git_state_path(Path::new(".git/COMMIT_EDITMSG")));
        assert!(!is_git_state_path(Path::new("/repo/src/index")));
        assert!(!is_git_state_path(Path::new("/repo/src/refs/main.rs")));
    }

    #[test]
    fn warm_cache_hits_and_lru_eviction_at_keep_cap() {
        let svc = GitStatusService::new();
        let now = Instant::now();

        // Populate exactly KEEP = 64 repos.
        for i in 0..KEEP {
            let p = PathBuf::from(format!("/virtual/repo_{i:03}"));
            svc.seed_cache_entry_for_test(p, i, now, Duration::from_millis(10));
        }
        assert_eq!(svc.stats().cached_repos, KEEP);
        assert_eq!(svc.stats().lru_evictions, 0);

        // Touch repo_000 so it becomes MRU; repo_001 is now the LRU victim!
        let repo0 = PathBuf::from("/virtual/repo_000");
        let repo1 = PathBuf::from("/virtual/repo_001");
        assert_eq!(svc.cached_dirty_count(&repo0), Some(0));
        assert!(svc.stats().cache_hits >= 1);

        // Insert a 65th repo -> must evict repo_001 and keep repo_000!
        let repo64 = PathBuf::from("/virtual/repo_064");
        svc.seed_cache_entry_for_test(repo64.clone(), 64, now, Duration::from_millis(10));

        assert_eq!(svc.stats().cached_repos, KEEP);
        assert_eq!(svc.stats().lru_evictions, 1);
        assert_eq!(svc.cached_dirty_count(&repo0), Some(0));
        assert_eq!(svc.cached_dirty_count(&repo64), Some(64));
        assert_eq!(svc.cached_snapshot(&repo1), None);
    }

    #[test]
    fn single_flight_deduplicates_concurrent_callers() {
        let repo = TempGitRepo::new();
        repo.write_file("a.txt", "hello\n");
        git_stage_all(&repo.path).expect("stage");
        git_commit(&repo.path, "init", false).expect("commit");

        let svc = Arc::new(GitStatusService::new());
        let threads = 4;
        let barrier = Arc::new(Barrier::new(threads));
        let mut handles = Vec::with_capacity(threads);

        for _ in 0..threads {
            let svc = Arc::clone(&svc);
            let barrier = Arc::clone(&barrier);
            let path = repo.path.clone();
            handles.push(thread::spawn(move || {
                barrier.wait();
                svc.get_or_refresh_snapshot(&path, false)
                    .expect("concurrent refresh")
            }));
        }

        let results: Vec<GitServiceSnapshot> = handles
            .into_iter()
            .map(|h| h.join().expect("join"))
            .collect();
        assert_eq!(results.len(), threads);
        let gen0 = results[0].generation;
        assert!(results.iter().all(|r| r.generation == gen0));

        let stats = svc.stats();
        assert_eq!(stats.refreshes_executed, 1);
        assert_eq!(
            stats.deduplicated_in_flight + stats.skipped_by_backoff,
            (threads - 1) as u64
        );
    }

    #[test]
    fn watch_repo_skips_polling_and_debounces_git_state_events() {
        let repo = TempGitRepo::new();
        repo.write_file("file.txt", "v1\n");
        git_stage_all(&repo.path).expect("stage");
        git_commit(&repo.path, "init", false).expect("commit");

        let svc = GitStatusService::new();
        let canon = svc.resolve_canonical_root(&repo.path).expect("canon");
        let _ = svc
            .get_or_refresh_snapshot(&repo.path, false)
            .expect("initial snapshot");
        assert_eq!(svc.stats().refreshes_executed, 1);

        // Start OS `.git` watcher.
        svc.watch_repo(&repo.path).expect("watch repo");
        assert!(svc.is_watched(&repo.path));
        assert!(svc.should_skip_poll(&repo.path));

        // Even if the cached timestamp is artificially old, watched + clean skips polling completely!
        svc.seed_cache_entry_for_test(
            canon.clone(),
            0,
            Instant::now() - Duration::from_secs(120),
            Duration::from_millis(5),
        );
        assert!(svc.should_skip_poll(&repo.path));
        let _ = svc
            .get_or_refresh_snapshot(&repo.path, false)
            .expect("watched skip");
        assert_eq!(svc.stats().refreshes_executed, 1);
        assert_eq!(svc.stats().skipped_by_watch, 1);

        // Verify deterministic debounce + filter logic directly:
        // 1. Noisy `.git/objects/...` and `.git/index.lock` are ignored.
        let mut pending = HashMap::new();
        let noisy_event = Event::new(notify::EventKind::Any)
            .add_path(canon.join(".git/objects/ab/1234"))
            .add_path(canon.join(".git/index.lock"));
        handle_raw_watch_event(&noisy_event, &svc.inner, &mut pending);
        assert!(pending.is_empty());
        assert_eq!(svc.stats().watch_events_ignored, 2);

        // 2. Real `.git/index` event schedules a 150ms debounce and marks dirty once elapsed.
        let index_event = Event::new(notify::EventKind::Any).add_path(canon.join(".git/index"));
        handle_raw_watch_event(&index_event, &svc.inner, &mut pending);
        assert_eq!(pending.len(), 1);
        assert!(!svc.is_dirty_from_watch(&repo.path));
        flush_debounced_dirty(&svc.inner, &mut pending, Instant::now() + WATCH_DEBOUNCE + Duration::from_millis(5));
        assert!(svc.is_dirty_from_watch(&repo.path));
        assert!(!svc.should_skip_poll(&repo.path));

        // Next non-forced call refreshes because `dirty_from_watch == true`, then clears the flag.
        repo.write_file("file.txt", "v2\n");
        git_stage_all(&repo.path).expect("stage v2");
        let refreshed = svc
            .get_or_refresh_snapshot(&repo.path, false)
            .expect("refresh on watch dirty");
        assert_eq!(refreshed.dirty_count, 1);
        assert_eq!(svc.stats().refreshes_executed, 2);
        assert!(!svc.is_dirty_from_watch(&repo.path));

        // Unwatch cleanly.
        assert!(svc.unwatch_repo(&repo.path));
        assert!(!svc.is_watched(&repo.path));
        assert!(!svc.unwatch_repo(&repo.path));
    }

    #[test]
    fn invalidate_forces_refresh_and_global_singleton_is_stable() {
        let g1 = global_git_service() as *const GitStatusService;
        let g2 = global_git_service() as *const GitStatusService;
        assert_eq!(g1, g2);

        let repo = TempGitRepo::new();
        repo.write_file("x.txt", "one\n");
        git_stage_all(&repo.path).expect("stage");
        git_commit(&repo.path, "init", false).expect("commit");

        let svc = GitStatusService::new();
        let s1 = svc.get_or_refresh_snapshot(&repo.path, false).expect("s1");
        assert_eq!(s1.dirty_count, 0);

        repo.write_file("x.txt", "two\n");
        // Without invalidation, backoff returns cached snapshot.
        let s2 = svc.get_or_refresh_snapshot(&repo.path, false).expect("s2");
        assert_eq!(s2.dirty_count, 0);
        assert_eq!(svc.stats().refreshes_executed, 1);

        // After invalidate, next non-forced call refreshes immediately.
        svc.invalidate(&repo.path);
        let s3 = svc.get_or_refresh_snapshot(&repo.path, false).expect("s3");
        assert_eq!(s3.dirty_count, 1);
        assert_eq!(svc.stats().refreshes_executed, 2);
    }

    #[test]
    fn live_os_git_watcher_marks_dirty_after_debounce_on_stage() {
        let repo = TempGitRepo::new();
        repo.write_file("watched.txt", "v1\n");
        git_stage_all(&repo.path).expect("stage initial");
        git_commit(&repo.path, "init", false).expect("commit initial");

        let svc = GitStatusService::new();
        let _ = svc
            .get_or_refresh_snapshot(&repo.path, false)
            .expect("initial");
        svc.watch_repo(&repo.path).expect("start os watcher");

        // Give FSEvents stream a brief moment to settle, then mutate `.git/index` via `git add`.
        thread::sleep(Duration::from_millis(80));
        repo.write_file("watched.txt", "v2\n");
        git_stage_all(&repo.path).expect("stage v2");

        let deadline = Instant::now() + Duration::from_secs(3);
        while !svc.is_dirty_from_watch(&repo.path) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(25));
        }

        assert!(
            svc.is_dirty_from_watch(&repo.path),
            "expected live OS .git watcher to mark repo dirty after staging (stats: {:?})",
            svc.stats()
        );
        let snap = svc
            .get_or_refresh_snapshot(&repo.path, false)
            .expect("refresh after os watch");
        assert_eq!(snap.dirty_count, 1);
        assert!(!svc.is_dirty_from_watch(&repo.path));
        assert!(svc.unwatch_repo(&repo.path));
    }
}

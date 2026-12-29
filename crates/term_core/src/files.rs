use anyhow::{Context, Result};
use parking_lot::{Condvar, Mutex};
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

const MAX_VIEWER_BYTES: usize = 512 * 1024;

/// Maximum number of relative workspace file paths stored in a [`PathIndex`].
pub const MAX_PATHS: usize = 200_000;

/// APFS-tuned walker concurrency cap: on macOS APFS, 4 threads outperform 8 threads by
/// ~1.75x wall time and ~4x sys time due to directory-lock contention in the kernel.
#[cfg(target_os = "macos")]
pub const WALK_THREADS: usize = 4;
#[cfg(not(target_os = "macos"))]
pub const WALK_THREADS: usize = 8;

const OFFSET_MASK: u32 = 0x7FFF_FFFF;
const FLAG_SYMLINK: u32 = 0x8000_0000;
const DP_MAX_WINDOW: usize = 512;

static NEXT_PATH_INDEX_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitFileStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
}

impl GitFileStatus {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Untracked => "U",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitDiffLineKind {
    HunkHeader,
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitDiffLine {
    pub kind: GitDiffLineKind,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitFileDiff {
    pub path: String,
    pub status: GitFileStatus,
    pub added: usize,
    pub removed: usize,
    pub lines: Vec<GitDiffLine>,
    pub is_binary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub git_modified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileViewerContent {
    Text {
        text: String,
        language: Option<String>,
        line_count: usize,
        size_bytes: u64,
        truncated: bool,
    },
    Directory {
        entries: Vec<FileEntry>,
        total_dirs: usize,
        total_files: usize,
    },
    Binary {
        size_bytes: u64,
        hint: String,
    },
}

/// Collects git-modified/untracked file paths AND their ancestor directories relative to `root`
/// so the File Explorer lights up subtle amber status dots on modified files and parent folders.
///
/// Uses the shared canonical root cache from [`crate::git_service::global_git_service`] to avoid
/// spawning `git` on non-git directories, and runs a fast NUL-safe `--no-renames` status scan so
/// freshly edited files are always reflected accurately without O(N^2) rename detection overhead.
pub fn collect_git_modified_paths(root: &Path) -> HashSet<PathBuf> {
    let mut modified = HashSet::new();
    let Some(canon_repo_root) =
        crate::git_service::global_git_service().resolve_canonical_root(root)
    else {
        return modified;
    };
    let Ok(output) = Command::new("git")
        .arg("-C")
        .arg(&canon_repo_root)
        .args([
            "--no-optional-locks",
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "-uall",
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .output()
    else {
        return modified;
    };
    if !output.status.success() {
        return modified;
    }

    let canon_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let stdout = &output.stdout;
    let mut pos = 0usize;
    while pos < stdout.len() {
        let end = memchr::memchr(0, &stdout[pos..])
            .map(|off| pos + off)
            .unwrap_or(stdout.len());
        let record = &stdout[pos..end];
        pos = end.saturating_add(1);
        if record.len() < 4 {
            continue;
        }
        let is_rename_or_copy =
            matches!(record[0], b'R' | b'C') || matches!(record[1], b'R' | b'C');
        let rel = String::from_utf8_lossy(&record[3..]);
        if is_rename_or_copy && pos < stdout.len() {
            let next_end = memchr::memchr(0, &stdout[pos..])
                .map(|off| pos + off)
                .unwrap_or(stdout.len());
            pos = next_end.saturating_add(1);
        }
        if rel.is_empty() {
            continue;
        }
        let abs_canon = canon_repo_root.join(rel.as_ref());
        let Ok(rel_from_caller) = abs_canon.strip_prefix(&canon_root) else {
            continue;
        };
        if rel_from_caller.as_os_str().is_empty() {
            continue;
        }
        let full = root.join(rel_from_caller);
        modified.insert(full.clone());
        let mut cur = full.parent();
        while let Some(parent) = cur {
            if !parent.starts_with(root) || parent == root {
                break;
            }
            modified.insert(parent.to_path_buf());
            cur = parent.parent();
        }
    }
    modified
}

/// Warm-cache variant of [`collect_git_modified_paths`] that returns immediately from
/// [`crate::git_service::global_git_service`] when a warm snapshot exists (zero subprocess / UI
/// stall), falling back to [`collect_git_modified_paths`] on cache miss.
pub fn collect_git_modified_paths_cached(root: &Path) -> HashSet<PathBuf> {
    if let Some(snap) = crate::git_service::global_git_service().cached_snapshot(root) {
        return snap.modified_paths_for(root);
    }
    collect_git_modified_paths(root)
}

/// Lists directory contents (directories first, then files, case-insensitive alphabetical).
pub fn list_directory(
    dir: &Path,
    show_hidden: bool,
    modified: &HashSet<PathBuf>,
) -> Vec<FileEntry> {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        if name == ".git" {
            continue;
        }
        let path = entry.path();
        let meta = entry.metadata().ok();
        let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
        let size_bytes = meta.as_ref().map_or(0, |m| m.len());
        let git_modified = modified.contains(&path);
        entries.push(FileEntry {
            name,
            path,
            is_dir,
            size_bytes,
            git_modified,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    entries
}

pub fn language_for_extension(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "rs" => Some("Rust"),
        "ts" | "tsx" => Some("TypeScript"),
        "js" | "jsx" | "mjs" | "cjs" => Some("JavaScript"),
        "py" => Some("Python"),
        "toml" => Some("TOML"),
        "json" | "jsonc" => Some("JSON"),
        "md" | "markdown" => Some("Markdown"),
        "yml" | "yaml" => Some("YAML"),
        "sh" | "zsh" | "bash" => Some("Shell"),
        "css" | "scss" => Some("CSS"),
        "html" | "htm" => Some("HTML"),
        "svg" | "xml" => Some("XML"),
        "go" => Some("Go"),
        "swift" => Some("Swift"),
        "c" | "h" => Some("C"),
        "cc" | "cpp" | "hpp" => Some("C++"),
        "sql" => Some("SQL"),
        _ => None,
    }
}

pub fn load_directory_for_viewer(path: &Path, show_hidden: bool) -> Result<FileViewerContent> {
    let meta = fs::metadata(path)
        .with_context(|| format!("failed to stat {}", path.display()))?;
    if !meta.is_dir() {
        return load_file_for_viewer(path);
    }
    let modified = collect_git_modified_paths(path);
    let entries = list_directory(path, show_hidden, &modified);
    let total_dirs = entries.iter().filter(|e| e.is_dir).count();
    let total_files = entries.len().saturating_sub(total_dirs);
    Ok(FileViewerContent::Directory {
        entries,
        total_dirs,
        total_files,
    })
}

pub fn load_file_for_viewer(path: &Path) -> Result<FileViewerContent> {
    let meta = fs::metadata(path)
        .with_context(|| format!("failed to stat {}", path.display()))?;
    if meta.is_dir() {
        return load_directory_for_viewer(path, false);
    }
    if !meta.is_file() {
        return Ok(FileViewerContent::Binary {
            size_bytes: meta.len(),
            hint: "Special file".to_string(),
        });
    }
    let size_bytes = meta.len();
    let mut raw = Vec::with_capacity((size_bytes as usize).min(MAX_VIEWER_BYTES + 1));
    fs::File::open(path)
        .with_context(|| format!("failed to open {}", path.display()))?
        .take((MAX_VIEWER_BYTES + 1) as u64)
        .read_to_end(&mut raw)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let truncated = raw.len() > MAX_VIEWER_BYTES;
    let slice = if truncated {
        &raw[..MAX_VIEWER_BYTES]
    } else {
        &raw[..]
    };

    // Detect NUL bytes -> binary
    if slice.iter().take(8192).any(|&b| b == 0) {
        let hint = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!("Binary .{} file", e.to_lowercase()))
            .unwrap_or_else(|| "Binary file".to_string());
        return Ok(FileViewerContent::Binary { size_bytes, hint });
    }

    let text = String::from_utf8_lossy(slice).into_owned();
    let line_count = text.lines().count().max(1);
    let language = language_for_extension(path).map(str::to_string);
    Ok(FileViewerContent::Text {
        text,
        language,
        line_count,
        size_bytes,
        truncated,
    })
}

/// Parses unified `git diff` output (`--no-color --unified=3`) into structured per-file diffs
/// with accurate old/new line numbers per hunk.
pub fn parse_unified_git_diff(raw: &str) -> Vec<GitFileDiff> {
    let mut files: Vec<GitFileDiff> = Vec::new();
    let mut cur: Option<GitFileDiff> = None;
    let mut old_ln: usize = 0;
    let mut new_ln: usize = 0;

    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(prev) = cur.take() {
                files.push(prev);
            }
            let path = rest
                .split(" b/")
                .nth(1)
                .map(|s| s.trim_matches('"').to_string())
                .unwrap_or_else(|| rest.trim().to_string());
            cur = Some(GitFileDiff {
                path,
                status: GitFileStatus::Modified,
                added: 0,
                removed: 0,
                lines: Vec::new(),
                is_binary: false,
            });
            old_ln = 0;
            new_ln = 0;
            continue;
        }
        let Some(file) = cur.as_mut() else {
            continue;
        };
        if line.starts_with("new file mode") {
            file.status = GitFileStatus::Added;
        } else if line.starts_with("deleted file mode") {
            file.status = GitFileStatus::Deleted;
        } else if line.starts_with("rename from ") {
            file.status = GitFileStatus::Renamed;
        } else if let Some(p) = line.strip_prefix("rename to ") {
            file.path = p.trim().trim_matches('"').to_string();
        } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
            file.is_binary = true;
        } else if line.starts_with("@@ ") {
            if let Some((o, n)) = parse_hunk_header_starts(line) {
                old_ln = o;
                new_ln = n;
            }
            file.lines.push(GitDiffLine {
                kind: GitDiffLineKind::HunkHeader,
                old_line: None,
                new_line: None,
                text: line.to_string(),
            });
        } else if line.starts_with("+++ ") || line.starts_with("--- ") || line.starts_with("index ")
        {
            continue;
        } else if let Some(body) = line.strip_prefix('+') {
            file.added += 1;
            file.lines.push(GitDiffLine {
                kind: GitDiffLineKind::Added,
                old_line: None,
                new_line: Some(new_ln),
                text: body.to_string(),
            });
            new_ln += 1;
        } else if let Some(body) = line.strip_prefix('-') {
            file.removed += 1;
            file.lines.push(GitDiffLine {
                kind: GitDiffLineKind::Removed,
                old_line: Some(old_ln),
                new_line: None,
                text: body.to_string(),
            });
            old_ln += 1;
        } else if let Some(body) = line.strip_prefix(' ') {
            file.lines.push(GitDiffLine {
                kind: GitDiffLineKind::Context,
                old_line: Some(old_ln),
                new_line: Some(new_ln),
                text: body.to_string(),
            });
            old_ln += 1;
            new_ln += 1;
        }
    }

    if let Some(last) = cur.take() {
        files.push(last);
    }
    files
}

fn parse_hunk_header_starts(header: &str) -> Option<(usize, usize)> {
    // Format: @@ -12,7 +14,9 @@ optional context
    let inner = header.strip_prefix("@@ ")?.split(" @@").next()?;
    let mut parts = inner.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let old_start = old_part.split(',').next()?.parse::<usize>().ok()?;
    let new_start = new_part.split(',').next()?.parse::<usize>().ok()?;
    Some((old_start, new_start))
}

/// Collects live working-tree diffs (`git diff HEAD` plus untracked text files) for `root`.
pub fn collect_git_working_diffs(root: &Path) -> Vec<GitFileDiff> {
    let diff_out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["--no-optional-locks", "diff", "HEAD", "--no-color", "--unified=3"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .or_else(|| {
            Command::new("git")
                .arg("-C")
                .arg(root)
                .args(["--no-optional-locks", "diff", "--no-color", "--unified=3"])
                .output()
                .ok()
                .filter(|o| o.status.success())
        });

    let mut files = diff_out
        .map(|o| parse_unified_git_diff(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();

    let seen: HashSet<String> = files.iter().map(|f| f.path.clone()).collect();
    if let Ok(untracked) = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["--no-optional-locks", "ls-files", "--others", "--exclude-standard"])
        .output()
        && untracked.status.success()
    {
        for rel in String::from_utf8_lossy(&untracked.stdout)
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .take(40)
        {
            if seen.contains(rel) {
                continue;
            }
            let full = root.join(rel);
            let Ok(meta) = fs::metadata(&full) else {
                continue;
            };
            if !meta.is_file() || meta.len() > 256 * 1024 {
                files.push(GitFileDiff {
                    path: rel.to_string(),
                    status: GitFileStatus::Untracked,
                    added: 0,
                    removed: 0,
                    is_binary: true,
                    lines: Vec::new(),
                });
                continue;
            }
            let Ok(bytes) = fs::read(&full) else {
                continue;
            };
            if bytes.len() > 256 * 1024 || bytes.iter().take(4096).any(|&b| b == 0) {
                files.push(GitFileDiff {
                    path: rel.to_string(),
                    status: GitFileStatus::Untracked,
                    added: 0,
                    removed: 0,
                    lines: Vec::new(),
                    is_binary: true,
                });
                continue;
            }
            let text = String::from_utf8_lossy(&bytes);
            let mut lines = Vec::new();
            let mut added = 0usize;
            for (idx, l) in text.lines().take(500).enumerate() {
                added += 1;
                lines.push(GitDiffLine {
                    kind: GitDiffLineKind::Added,
                    old_line: None,
                    new_line: Some(idx + 1),
                    text: l.to_string(),
                });
            }
            files.push(GitFileDiff {
                path: rel.to_string(),
                status: GitFileStatus::Untracked,
                added,
                removed: 0,
                lines,
                is_binary: false,
            });
        }
    }

    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

// ---------------------------------------------------------------------------
// 4-Thread APFS-Tuned `d_type` Parallel Path Indexer
// ---------------------------------------------------------------------------

#[inline]
fn should_skip_entry_name(name: &str) -> bool {
    matches!(
        name,
        ".git" | "node_modules" | "target" | ".DS_Store" | ".venv" | "__pycache__"
    )
}

struct WorkerShard {
    buf: Vec<u8>,
    offsets: Vec<u32>,
}

impl WorkerShard {
    fn new() -> Self {
        Self {
            buf: Vec::new(),
            offsets: vec![0],
        }
    }

    #[inline]
    fn len(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    #[inline]
    fn push(&mut self, rel: &str, is_symlink: bool) {
        let bytes = rel.as_bytes();
        let new_end = self.buf.len().saturating_add(bytes.len());
        if new_end > OFFSET_MASK as usize {
            return;
        }
        if is_symlink && let Some(last) = self.offsets.last_mut() {
            *last |= FLAG_SYMLINK;
        }
        self.buf.extend_from_slice(bytes);
        self.offsets.push(new_end as u32);
    }
}

struct WalkQueue {
    dirs: VecDeque<String>,
    active: usize,
    done: bool,
}

fn scan_dir_into(
    root: &Path,
    rel_dir: &str,
    shard: &mut WorkerShard,
    subdirs_out: &mut Vec<String>,
    rel_buf: &mut String,
    total_files: &AtomicUsize,
) {
    if total_files.load(Ordering::Relaxed) >= MAX_PATHS {
        return;
    }
    let abs_dir = if rel_dir.is_empty() {
        root.to_path_buf()
    } else {
        root.join(rel_dir)
    };
    let Ok(read_dir) = fs::read_dir(&abs_dir) else {
        return;
    };

    for entry in read_dir.flatten() {
        if total_files.load(Ordering::Relaxed) >= MAX_PATHS {
            return;
        }
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if should_skip_entry_name(name) {
            continue;
        }
        // `DirEntry::file_type()` reads `d_type` directly from `readdir` without extra `stat()` syscalls.
        let Ok(ft) = entry.file_type() else {
            continue;
        };

        rel_buf.clear();
        if !rel_dir.is_empty() {
            rel_buf.push_str(rel_dir);
            rel_buf.push('/');
        }
        rel_buf.push_str(name);

        if ft.is_dir() {
            subdirs_out.push(rel_buf.clone());
        } else if ft.is_file() {
            if total_files.fetch_add(1, Ordering::Relaxed) < MAX_PATHS {
                shard.push(rel_buf, false);
            } else {
                return;
            }
        } else if ft.is_symlink() {
            // Never traverse symlinked directories (prevents infinite symlink cycles);
            // only index symlinks whose target resolves to a regular file.
            if entry.path().metadata().is_ok_and(|m| m.is_file()) {
                if total_files.fetch_add(1, Ordering::Relaxed) < MAX_PATHS {
                    shard.push(rel_buf, true);
                } else {
                    return;
                }
            }
        }
    }
}

/// Compact contiguous index of relative workspace file paths.
///
/// All relative paths are packed into a single contiguous `Vec<u8>` paired with a compact
/// `Vec<u32>` of offset+flag entries (bit 31 = symlink flag, low 31 bits = byte offset).
/// Built via a parallel BFS/work-stealing `d_type` directory walker capped at
/// [`WALK_THREADS`] (4 on macOS APFS, 8 elsewhere) and bounded at [`MAX_PATHS`].
#[derive(Debug, Clone)]
pub struct PathIndex {
    id: u64,
    buf: Vec<u8>,
    offsets: Vec<u32>,
}

impl Default for PathIndex {
    fn default() -> Self {
        Self::empty()
    }
}

impl PathIndex {
    pub fn empty() -> Self {
        Self {
            id: NEXT_PATH_INDEX_ID.fetch_add(1, Ordering::Relaxed),
            buf: Vec::new(),
            offsets: vec![0],
        }
    }

    /// Builds a [`PathIndex`] directly from an iterator of relative path strings.
    pub fn from_paths<I, S>(paths: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut shard = WorkerShard::new();
        for p in paths.into_iter().take(MAX_PATHS) {
            shard.push(p.as_ref(), false);
        }
        Self {
            id: NEXT_PATH_INDEX_ID.fetch_add(1, Ordering::Relaxed),
            buf: shard.buf,
            offsets: shard.offsets,
        }
    }

    /// Walks `root` in parallel (using `d_type` without extra `stat()` syscalls) and returns
    /// a packed [`PathIndex`] skipping `.git`, `node_modules`, `target`, `.DS_Store`, `.venv`,
    /// and `__pycache__`.
    pub fn build(root: &Path) -> Self {
        if !root.is_dir() {
            return Self::empty();
        }

        let total_files = AtomicUsize::new(0);
        let mut root_shard = WorkerShard::new();
        let mut root_subdirs = Vec::new();
        let mut rel_buf = String::with_capacity(256);

        scan_dir_into(
            root,
            "",
            &mut root_shard,
            &mut root_subdirs,
            &mut rel_buf,
            &total_files,
        );

        if root_subdirs.is_empty() || total_files.load(Ordering::Relaxed) >= MAX_PATHS {
            return Self::merge_shards(vec![root_shard]);
        }

        let worker_count = root_subdirs.len().min(WALK_THREADS).max(1);
        let queue = Mutex::new(WalkQueue {
            dirs: VecDeque::from(root_subdirs),
            active: 0,
            done: false,
        });
        let cvar = Condvar::new();
        let shards_out: Mutex<Vec<WorkerShard>> = Mutex::new(Vec::with_capacity(worker_count + 1));
        shards_out.lock().push(root_shard);

        let run_worker = || {
            let mut local_shard = WorkerShard::new();
            let mut discovered = Vec::new();
            let mut local_rel_buf = String::with_capacity(256);
            let mut local_dir: Option<String> = None;
            let mut holding_active = false;

            loop {
                if local_dir.is_none() {
                    let mut q = queue.lock();
                    if std::mem::take(&mut holding_active) {
                        q.active -= 1;
                    }
                    loop {
                        if q.done || total_files.load(Ordering::Relaxed) >= MAX_PATHS {
                            q.done = true;
                            cvar.notify_all();
                            drop(q);
                            if local_shard.len() > 0 {
                                shards_out.lock().push(local_shard);
                            }
                            return;
                        }
                        if let Some(next_dir) = q.dirs.pop_front() {
                            q.active += 1;
                            holding_active = true;
                            local_dir = Some(next_dir);
                            break;
                        }
                        if q.active == 0 {
                            q.done = true;
                            cvar.notify_all();
                            drop(q);
                            if local_shard.len() > 0 {
                                shards_out.lock().push(local_shard);
                            }
                            return;
                        }
                        cvar.wait(&mut q);
                    }
                }

                let cur_dir = local_dir.take().expect("local_dir checked above");
                discovered.clear();
                scan_dir_into(
                    root,
                    &cur_dir,
                    &mut local_shard,
                    &mut discovered,
                    &mut local_rel_buf,
                    &total_files,
                );

                if total_files.load(Ordering::Relaxed) >= MAX_PATHS {
                    let mut q = queue.lock();
                    q.done = true;
                    cvar.notify_all();
                    continue;
                }

                if !discovered.is_empty() {
                    let mut iter = discovered.drain(..);
                    // Keep the first child directory locally to avoid lock round-trips on deep trees.
                    local_dir = iter.next();
                    if iter.len() > 0 {
                        let mut q = queue.lock();
                        q.dirs.extend(iter);
                        cvar.notify_all();
                    }
                }
            }
        };

        std::thread::scope(|scope| {
            for _ in 1..worker_count {
                scope.spawn(|| run_worker());
            }
            run_worker();
        });

        let collected = shards_out.into_inner();
        Self::merge_shards(collected)
    }

    fn merge_shards(shards: Vec<WorkerShard>) -> Self {
        let total_entries: usize = shards.iter().map(WorkerShard::len).sum::<usize>().min(MAX_PATHS);
        let total_bytes: usize = shards.iter().map(|s| s.buf.len()).sum();

        let mut buf = Vec::with_capacity(total_bytes);
        let mut offsets = Vec::with_capacity(total_entries + 1);
        offsets.push(0);

        let mut count = 0usize;
        for shard in shards {
            let shard_len = shard.len();
            if shard_len == 0 || count >= MAX_PATHS {
                continue;
            }
            let remaining = MAX_PATHS - count;
            if shard_len <= remaining && buf.len().saturating_add(shard.buf.len()) <= OFFSET_MASK as usize
            {
                let base = buf.len() as u32;
                buf.extend_from_slice(&shard.buf);
                // Transfer flags from `shard.offsets[0]` onto our current sentinel offset.
                if let Some(last) = offsets.last_mut() {
                    *last = (*last & OFFSET_MASK) | (shard.offsets[0] & FLAG_SYMLINK);
                }
                for &raw in &shard.offsets[1..] {
                    let off = (raw & OFFSET_MASK) + base;
                    let flag = raw & FLAG_SYMLINK;
                    offsets.push(off | flag);
                }
                count += shard_len;
            } else {
                for i in 0..shard_len.min(remaining) {
                    let start = (shard.offsets[i] & OFFSET_MASK) as usize;
                    let end = (shard.offsets[i + 1] & OFFSET_MASK) as usize;
                    let is_sym = (shard.offsets[i] & FLAG_SYMLINK) != 0;
                    let slice = &shard.buf[start..end];
                    let new_end = buf.len().saturating_add(slice.len());
                    if new_end > OFFSET_MASK as usize {
                        break;
                    }
                    if is_sym && let Some(last) = offsets.last_mut() {
                        *last |= FLAG_SYMLINK;
                    }
                    buf.extend_from_slice(slice);
                    offsets.push(new_end as u32);
                    count += 1;
                }
            }
        }

        // Clear any stray flag bit on the trailing sentinel.
        if let Some(last) = offsets.last_mut() {
            *last &= OFFSET_MASK;
        }

        Self {
            id: NEXT_PATH_INDEX_ID.fetch_add(1, Ordering::Relaxed),
            buf,
            offsets,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn byte_len(&self) -> usize {
        self.buf.len()
    }

    #[inline]
    pub fn get_bytes(&self, idx: usize) -> Option<&[u8]> {
        if idx >= self.len() {
            return None;
        }
        let start = (self.offsets[idx] & OFFSET_MASK) as usize;
        let end = (self.offsets[idx + 1] & OFFSET_MASK) as usize;
        self.buf.get(start..end)
    }

    #[inline]
    pub fn get(&self, idx: usize) -> Option<&str> {
        let bytes = self.get_bytes(idx)?;
        std::str::from_utf8(bytes).ok()
    }

    #[inline]
    pub fn is_symlink(&self, idx: usize) -> bool {
        if idx >= self.len() {
            return false;
        }
        (self.offsets[idx] & FLAG_SYMLINK) != 0
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        (0..self.len()).filter_map(|i| self.get(i))
    }

    pub fn to_vec(&self) -> Vec<String> {
        self.iter().map(str::to_string).collect()
    }
}

// ---------------------------------------------------------------------------
// Incremental Prefix-Narrowing SIMD Fuzzy Path Filter
// ---------------------------------------------------------------------------

const SCORE_EXACT_FILENAME_PREFIX: i32 = 10_000;
const SCORE_EXACT_FILENAME_MATCH: i32 = 2_000;
const SCORE_EXACT_STEM_BOUNDARY: i32 = 800;
const SCORE_CHAR_BASE: i32 = 16;
const BONUS_EXACT_CASE: i32 = 2;
const BONUS_IN_FILENAME: i32 = 30;
const BONUS_FILENAME_START: i32 = 140;
const BONUS_SEPARATOR: i32 = 120;
const BONUS_SLASH: i32 = 115;
const BONUS_CAMEL: i32 = 95;
const BONUS_CONSECUTIVE: i32 = 100;
const GAP_PENALTY: i32 = 6;
const NEG_INF: i32 = i32::MIN / 4;

#[inline]
fn find_byte_ci(lo: u8, hi: u8, haystack: &[u8]) -> Option<usize> {
    if lo == hi {
        memchr::memchr(lo, haystack)
    } else {
        memchr::memchr2(lo, hi, haystack)
    }
}

#[inline]
fn rfind_byte_ci(lo: u8, hi: u8, haystack: &[u8]) -> Option<usize> {
    if lo == hi {
        memchr::memrchr(lo, haystack)
    } else {
        memchr::memrchr2(lo, hi, haystack)
    }
}

#[inline]
fn char_match_score(haystack: &[u8], idx: usize, filename_start: usize, needle_raw: u8) -> i32 {
    let ch = haystack[idx];
    let mut score = SCORE_CHAR_BASE;
    if ch == needle_raw {
        score += BONUS_EXACT_CASE;
    }
    if idx >= filename_start {
        score += BONUS_IN_FILENAME;
    }
    if idx == filename_start {
        score += BONUS_FILENAME_START;
    } else if idx == 0 {
        score += BONUS_SLASH;
    } else {
        let prev = haystack[idx - 1];
        if prev == b'/' || prev == b'\\' {
            score += BONUS_SLASH;
        } else if matches!(prev, b'_' | b'-' | b'.' | b' ') {
            score += BONUS_SEPARATOR;
        } else if (prev.is_ascii_lowercase() && ch.is_ascii_uppercase())
            || (prev.is_ascii_digit() && ch.is_ascii_alphabetic())
        {
            score += BONUS_CAMEL;
        }
    }
    score
}

#[derive(Debug, Default)]
struct MatcherScratch {
    needle_raw: Vec<u8>,
    needle_lo: Vec<u8>,
    needle_hi: Vec<u8>,
    dp_prev: Vec<i32>,
    dp_curr: Vec<i32>,
}

impl MatcherScratch {
    fn prepare_needle(&mut self, query: &str) {
        self.needle_raw.clear();
        self.needle_lo.clear();
        self.needle_hi.clear();
        for &b in query.as_bytes() {
            self.needle_raw.push(b);
            self.needle_lo.push(b.to_ascii_lowercase());
            self.needle_hi.push(b.to_ascii_uppercase());
        }
    }

    /// Stage 1: SIMD `memchr`/`memchr2` ASCII case-insensitive subsequence & tight-window pre-check.
    /// Stage 2: Exact filename prefix fast-path, else zero-alloc 2-row DP alignment scorer
    /// enforcing: exact filename prefix > boundary match > camelCase/slash boundary > subsequence.
    fn score_path(&mut self, haystack: &[u8]) -> Option<i32> {
        let m = self.needle_lo.len();
        if m == 0 {
            return Some(0);
        }
        if m > haystack.len() {
            return None;
        }

        // Stage 1: SIMD forward subsequence check via `memchr` / `memchr2`.
        let mut pos = 0usize;
        let mut first_pos = 0usize;
        for i in 0..m {
            let off = find_byte_ci(self.needle_lo[i], self.needle_hi[i], &haystack[pos..])?;
            let abs = pos + off;
            if i == 0 {
                first_pos = abs;
            }
            pos = abs + 1;
        }

        let filename_start = memchr::memrchr(b'/', haystack).map_or(0, |p| p + 1);
        let fname = &haystack[filename_start..];

        // Fast-path tier 1: Exact filename prefix match (case-insensitive).
        if fname.len() >= m
            && fname[..m]
                .iter()
                .zip(&self.needle_lo)
                .all(|(&h, &n)| h.to_ascii_lowercase() == n)
        {
            let mut score = SCORE_EXACT_FILENAME_PREFIX;
            if fname.len() == m {
                score += SCORE_EXACT_FILENAME_MATCH;
            } else if matches!(fname[m], b'.' | b'_' | b'-') {
                score += SCORE_EXACT_STEM_BOUNDARY;
            }
            for (&h, &nr) in fname[..m].iter().zip(&self.needle_raw) {
                if h == nr {
                    score += BONUS_EXACT_CASE;
                }
            }
            score -= (fname.len() - m) as i32 * 2;
            score -= (haystack.len() as i32) / 2;
            return Some(score);
        }

        // Tighten the candidate window using SIMD reverse search for the last needle byte.
        let last_pos = first_pos
            + rfind_byte_ci(
                self.needle_lo[m - 1],
                self.needle_hi[m - 1],
                &haystack[first_pos..],
            )
            .unwrap_or(pos - 1 - first_pos);

        let win = &haystack[first_pos..=last_pos];
        let w = win.len();

        // Fallback greedy tight-window scorer only for extraordinarily wide paths (> 512 bytes).
        if w > DP_MAX_WINDOW {
            return Some(self.score_greedy_tight(haystack, filename_start, pos));
        }

        // Stage 2: Zero-allocation 2-row optimal boundary-aware DP over `&haystack[first_pos..=last_pos]`.
        self.dp_prev.clear();
        self.dp_prev.resize(w, NEG_INF);
        self.dp_curr.clear();
        self.dp_curr.resize(w, NEG_INF);

        let n0_lo = self.needle_lo[0];
        let n0_hi = self.needle_hi[0];
        let n0_raw = self.needle_raw[0];
        let mut scan = 0usize;
        while let Some(off) = find_byte_ci(n0_lo, n0_hi, &win[scan..]) {
            let j = scan + off;
            self.dp_prev[j] = char_match_score(haystack, first_pos + j, filename_start, n0_raw);
            scan = j + 1;
        }

        for i in 1..m {
            let ni_lo = self.needle_lo[i];
            let ni_raw = self.needle_raw[i];
            self.dp_curr.fill(NEG_INF);
            let mut best_gap = NEG_INF;

            for j in 0..w {
                if best_gap > NEG_INF {
                    best_gap -= GAP_PENALTY;
                }
                if j >= 2 && self.dp_prev[j - 2] > NEG_INF {
                    best_gap = best_gap.max(self.dp_prev[j - 2] - GAP_PENALTY);
                }
                if win[j].to_ascii_lowercase() == ni_lo {
                    let consec = if j >= 1 && self.dp_prev[j - 1] > NEG_INF {
                        self.dp_prev[j - 1] + BONUS_CONSECUTIVE
                    } else {
                        NEG_INF
                    };
                    let best_prev = consec.max(best_gap);
                    if best_prev > NEG_INF {
                        self.dp_curr[j] = best_prev
                            + char_match_score(haystack, first_pos + j, filename_start, ni_raw);
                    }
                }
            }
            std::mem::swap(&mut self.dp_prev, &mut self.dp_curr);
        }

        let best_dp = self.dp_prev.iter().copied().max().unwrap_or(NEG_INF);
        if best_dp == NEG_INF {
            return None;
        }
        Some(best_dp - haystack.len() as i32 - ((haystack.len() - filename_start) as i32 / 2))
    }

    fn score_greedy_tight(&self, haystack: &[u8], filename_start: usize, forward_end: usize) -> i32 {
        let m = self.needle_lo.len();
        let mut cursor = forward_end;
        let mut prev_pos: Option<usize> = None;
        let mut score = 0i32;
        for i in (0..m).rev() {
            if let Some(p) = rfind_byte_ci(self.needle_lo[i], self.needle_hi[i], &haystack[..cursor])
            {
                score += char_match_score(haystack, p, filename_start, self.needle_raw[i]);
                if let Some(next_p) = prev_pos {
                    if next_p == p + 1 {
                        score += BONUS_CONSECUTIVE;
                    } else {
                        score -= (next_p - p - 1) as i32 * GAP_PENALTY;
                    }
                }
                prev_pos = Some(p);
                cursor = p;
            }
        }
        score - haystack.len() as i32
    }
}

/// Incremental prefix-narrowing fuzzy path filter with reusable scratch buffers
/// (zero per-path heap allocations).
///
/// When a new query extends the previous query (`new_query.starts_with(&last_query)`),
/// narrows **only** over `last_hits` instead of rescanning the full [`PathIndex`].
#[derive(Debug, Default)]
pub struct IncrementalPathFilter {
    last_query: String,
    last_raw_query: String,
    last_hits: Vec<(u32, i32)>,
    scratch_hits: Vec<(u32, i32)>,
    scratch: MatcherScratch,
    last_index_id: u64,
    has_cached_hits: bool,
    last_candidates_scanned: usize,
}

impl IncrementalPathFilter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.last_query.clear();
        self.last_raw_query.clear();
        self.last_hits.clear();
        self.scratch_hits.clear();
        self.has_cached_hits = false;
        self.last_candidates_scanned = 0;
    }

    pub fn last_query(&self) -> &str {
        &self.last_query
    }

    pub fn last_hits(&self) -> &[(u32, i32)] {
        &self.last_hits
    }

    /// Number of candidate paths inspected during the most recent [`Self::filter`] call.
    pub fn last_candidates_scanned(&self) -> usize {
        self.last_candidates_scanned
    }

    /// Filters `index` by `query` and returns sorted `(path_index, score)` pairs (highest score first).
    pub fn filter(&mut self, index: &PathIndex, query: &str) -> &[(u32, i32)] {
        self.scratch.prepare_needle(query);

        if query.is_empty() {
            if self.has_cached_hits
                && self.last_index_id == index.id
                && self.last_raw_query.is_empty()
            {
                self.last_candidates_scanned = 0;
                return &self.last_hits;
            }
            self.last_hits.clear();
            self.last_hits.reserve(index.len());
            for i in 0..index.len() {
                self.last_hits.push((i as u32, 0));
            }
            self.last_query.clear();
            self.last_raw_query.clear();
            self.last_index_id = index.id;
            self.has_cached_hits = true;
            self.last_candidates_scanned = index.len();
            return &self.last_hits;
        }

        if self.has_cached_hits && self.last_index_id == index.id && query == self.last_raw_query {
            self.last_candidates_scanned = 0;
            return &self.last_hits;
        }

        let can_narrow = self.has_cached_hits
            && self.last_index_id == index.id
            && !self.last_query.is_empty()
            && self
                .scratch
                .needle_lo
                .starts_with(self.last_query.as_bytes());

        if can_narrow {
            self.last_candidates_scanned = self.last_hits.len();
            self.scratch_hits.clear();
            for &(idx, _) in &self.last_hits {
                if let Some(bytes) = index.get_bytes(idx as usize)
                    && let Some(score) = self.scratch.score_path(bytes)
                {
                    self.scratch_hits.push((idx, score));
                }
            }
            std::mem::swap(&mut self.last_hits, &mut self.scratch_hits);
            self.scratch_hits.clear();
        } else {
            self.last_candidates_scanned = index.len();
            self.last_hits.clear();
            for idx in 0..index.len() {
                if let Some(bytes) = index.get_bytes(idx)
                    && let Some(score) = self.scratch.score_path(bytes)
                {
                    self.last_hits.push((idx as u32, score));
                }
            }
        }

        self.last_hits.sort_unstable_by(|&(idx_a, score_a), &(idx_b, score_b)| {
            score_b.cmp(&score_a).then_with(|| {
                let a = index.get_bytes(idx_a as usize).unwrap_or(&[]);
                let b = index.get_bytes(idx_b as usize).unwrap_or(&[]);
                a.len().cmp(&b.len()).then_with(|| a.cmp(b))
            })
        });

        self.last_query.clear();
        if let Ok(lower_str) = std::str::from_utf8(&self.scratch.needle_lo) {
            self.last_query.push_str(lower_str);
        }
        self.last_raw_query.clear();
        self.last_raw_query.push_str(query);
        self.last_index_id = index.id;
        self.has_cached_hits = true;
        &self.last_hits
    }

    /// Convenience helper returning up to `limit` top-ranked matching path strings.
    pub fn filter_paths<'a>(
        &mut self,
        index: &'a PathIndex,
        query: &str,
        limit: usize,
    ) -> Vec<&'a str> {
        let hits = self.filter(index, query);
        hits.iter()
            .take(limit)
            .filter_map(|&(idx, _)| index.get(idx as usize))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_directory_sorts_dirs_first_and_filters_dotfiles() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("src")).unwrap();
        fs::write(dir.path().join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        fs::write(dir.path().join(".env"), "SECRET=1").unwrap();

        let hidden_off = list_directory(dir.path(), false, &HashSet::new());
        assert_eq!(hidden_off.len(), 2);
        assert_eq!(hidden_off[0].name, "src");
        assert!(hidden_off[0].is_dir);
        assert_eq!(hidden_off[1].name, "Cargo.toml");

        let hidden_on = list_directory(dir.path(), true, &HashSet::new());
        assert_eq!(hidden_on.len(), 3);
    }

    #[test]
    fn viewer_loads_text_and_detects_binary() {
        let dir = tempfile::tempdir().unwrap();
        let rs_file = dir.path().join("main.rs");
        fs::write(&rs_file, "fn main() {\n    println!(\"hi\");\n}\n").unwrap();
        let loaded = load_file_for_viewer(&rs_file).unwrap();
        assert!(matches!(
            loaded,
            FileViewerContent::Text {
                language: Some(ref lang),
                line_count: 3,
                truncated: false,
                ..
            } if lang == "Rust"
        ));

        let bin_file = dir.path().join("img.bin");
        fs::write(&bin_file, [0u8, 1, 2, 3, 0, 255]).unwrap();
        assert!(matches!(
            load_file_for_viewer(&bin_file).unwrap(),
            FileViewerContent::Binary { .. }
        ));

        fs::create_dir(dir.path().join("nested")).unwrap();
        let dir_loaded = load_file_for_viewer(dir.path()).unwrap();
        assert!(matches!(
            dir_loaded,
            FileViewerContent::Directory {
                total_dirs: 1,
                total_files: 2,
                ..
            }
        ));
    }

    #[test]
    fn parses_unified_git_diff_with_line_numbers_and_stats() {
        let sample = "\
diff --git a/src/app.rs b/src/app.rs
index 1111111..2222222 100644
--- a/src/app.rs
+++ b/src/app.rs
@@ -10,3 +10,4 @@ fn main() {
 let a = 1;
-let b = 2;
+let b = 3;
+let c = 4;
";
        let diffs = parse_unified_git_diff(sample);
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "src/app.rs");
        assert_eq!(diffs[0].status, GitFileStatus::Modified);
        assert_eq!(diffs[0].added, 2);
        assert_eq!(diffs[0].removed, 1);
        assert_eq!(diffs[0].lines.len(), 5);
        assert_eq!(diffs[0].lines[1].old_line, Some(10));
        assert_eq!(diffs[0].lines[1].new_line, Some(10));
        assert_eq!(diffs[0].lines[2].kind, GitDiffLineKind::Removed);
        assert_eq!(diffs[0].lines[2].old_line, Some(11));
        assert_eq!(diffs[0].lines[3].kind, GitDiffLineKind::Added);
        assert_eq!(diffs[0].lines[3].new_line, Some(11));
        assert_eq!(diffs[0].lines[4].new_line, Some(12));
    }

    #[test]
    fn path_index_build_skips_ignored_and_handles_symlinks_without_cycles() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let write = |rel: &str| {
            let full = root.join(rel);
            if let Some(p) = full.parent() {
                fs::create_dir_all(p).unwrap();
            }
            fs::write(full, "ok").unwrap();
        };

        // Regular workspace files across multiple top-level subdirs (exercises parallel BFS).
        write("Cargo.toml");
        write("src/main.rs");
        write("src/git_service.rs");
        write("crates/core/src/files.rs");
        write("docs/guide/readme.md");

        // Ignored directories & files that MUST be skipped.
        write(".git/HEAD");
        write(".git/objects/ab/1234");
        write("node_modules/pkg/index.js");
        write("target/debug/app");
        write(".DS_Store");
        write("src/.DS_Store");
        write(".venv/bin/python");
        write("scripts/__pycache__/mod.pyc");

        // Symlink cycle to root directory + valid symlink to regular file + broken symlink.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root, root.join("src/loop_to_root")).unwrap();
            std::os::unix::fs::symlink(root.join("Cargo.toml"), root.join("linked_cargo.toml"))
                .unwrap();
            std::os::unix::fs::symlink(root.join("does_not_exist"), root.join("broken_link"))
                .unwrap();
        }

        let idx = PathIndex::build(root);
        let mut paths = idx.to_vec();
        paths.sort();

        assert!(paths.contains(&"Cargo.toml".to_string()));
        assert!(paths.contains(&"src/main.rs".to_string()));
        assert!(paths.contains(&"src/git_service.rs".to_string()));
        assert!(paths.contains(&"crates/core/src/files.rs".to_string()));
        assert!(paths.contains(&"docs/guide/readme.md".to_string()));

        #[cfg(unix)]
        {
            assert!(paths.contains(&"linked_cargo.toml".to_string()));
            let link_pos = (0..idx.len())
                .find(|&i| idx.get(i) == Some("linked_cargo.toml"))
                .expect("symlinked file indexed");
            assert!(idx.is_symlink(link_pos));
            assert!(!paths.iter().any(|p| p.contains("loop_to_root")));
            assert!(!paths.iter().any(|p| p.contains("broken_link")));
        }

        for forbidden in [
            ".git",
            "node_modules",
            "target",
            ".DS_Store",
            ".venv",
            "__pycache__",
        ] {
            assert!(
                !paths.iter().any(|p| p.contains(forbidden)),
                "PathIndex should have skipped {forbidden}, got: {paths:?}"
            );
        }

        assert_eq!(idx.len(), paths.len());
        assert_eq!(idx.get(idx.len()), None);
        #[cfg(target_os = "macos")]
        assert_eq!(WALK_THREADS, 4);
    }

    #[test]
    fn incremental_path_filter_narrows_prefixes_orders_scores_and_reexpands_on_backspace() {
        let index = PathIndex::from_paths([
            "crates/term_core/src/git.rs",
            "crates/term_core/src/git_service.rs",
            "crates/term_core/src/my_git_helper.rs",
            "crates/term_core/src/myGitHelper.rs",
            "crates/git/src/other.rs",
            "crates/term_core/src/digit.rs",
            "crates/term_core/src/agxixt.rs",
            "crates/term_core/src/files.rs",
            "crates/term_core/src/terminal.rs",
            "README.md",
        ]);

        let mut filter = IncrementalPathFilter::new();

        // 1. Score ordering for "git":
        // exact filename prefix (`git.rs`, `git_service.rs`)
        // > separator boundary (`my_git_helper.rs`)
        // > camelCase boundary (`myGitHelper.rs`)
        // > slash boundary (`crates/git/src/other.rs`)
        // > mid-word contiguous (`digit.rs`)
        // > scattered subsequence (`agxixt.rs`)
        let ranked = filter.filter_paths(&index, "git", 20);
        assert_eq!(
            ranked,
            vec![
                "crates/term_core/src/git.rs",
                "crates/term_core/src/git_service.rs",
                "crates/term_core/src/my_git_helper.rs",
                "crates/term_core/src/myGitHelper.rs",
                "crates/git/src/other.rs",
                "crates/term_core/src/digit.rs",
                "crates/term_core/src/agxixt.rs",
            ]
        );
        assert_eq!(filter.last_candidates_scanned(), index.len());
        let git_hit_count = filter.last_hits().len();
        assert_eq!(git_hit_count, 7);

        // 2. Prefix extension ("git" -> "git_s"): MUST narrow ONLY over the 7 prior hits!
        // Both `git_service.rs` (exact filename prefix) and `my_git_helper.rs` (`git_...s`) match,
        // with `git_service.rs` ranked strictly #1.
        let narrowed = filter.filter_paths(&index, "git_s", 20);
        assert_eq!(
            narrowed,
            vec![
                "crates/term_core/src/git_service.rs",
                "crates/term_core/src/my_git_helper.rs",
            ]
        );
        assert_eq!(filter.last_candidates_scanned(), git_hit_count);
        assert_eq!(filter.last_hits().len(), 2);

        // 3. Further prefix extension ("git_s" -> "git_se"): narrows ONLY over the 2 prior hits!
        let narrowed2 = filter.filter_paths(&index, "git_se", 20);
        assert_eq!(narrowed2, vec!["crates/term_core/src/git_service.rs"]);
        assert_eq!(filter.last_candidates_scanned(), 2);
        assert_eq!(filter.last_hits().len(), 1);

        // 4. Further prefix extension ("git_se" -> "git_ser"): scans ONLY 1 candidate!
        let narrowed3 = filter.filter_paths(&index, "git_ser", 20);
        assert_eq!(narrowed3, vec!["crates/term_core/src/git_service.rs"]);
        assert_eq!(filter.last_candidates_scanned(), 1);

        // 5. Identical repeat query scans 0 candidates!
        let repeat = filter.filter_paths(&index, "git_ser", 20);
        assert_eq!(repeat, vec!["crates/term_core/src/git_service.rs"]);
        assert_eq!(filter.last_candidates_scanned(), 0);

        // 6. Backspace re-expansion ("git_ser" -> "git"): rescans full PathIndex and restores all 7 hits!
        let reexpanded = filter.filter_paths(&index, "git", 20);
        assert_eq!(reexpanded.len(), 7);
        assert_eq!(reexpanded, ranked);
        assert_eq!(filter.last_candidates_scanned(), index.len());

        // 7. Verify incremental narrowing matches fresh full scan identically on mixed-case queries.
        let mut fresh = IncrementalPathFilter::new();
        let inc_mixed = filter.filter_paths(&index, "GitH", 20);
        let full_mixed = fresh.filter_paths(&index, "GitH", 20);
        assert_eq!(inc_mixed, full_mixed);
        assert_eq!(filter.last_candidates_scanned(), 7);
        assert_eq!(fresh.last_candidates_scanned(), index.len());

        // 8. Empty query returns all indexed paths, and a subsequent query scans cleanly.
        let all_hits = filter.filter(&index, "");
        assert_eq!(all_hits.len(), index.len());
        let slash_hits = filter.filter_paths(&index, "src/git", 10);
        assert_eq!(slash_hits[0], "crates/term_core/src/git.rs");
    }

    #[test]
    fn path_index_parallel_walk_handles_wide_tree_losslessly() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut expected = Vec::new();
        for d in 0..12 {
            let sub = format!("pkg_{d:02}/nested");
            fs::create_dir_all(root.join(&sub)).unwrap();
            for f in 0..25 {
                let rel = format!("{sub}/mod_{f:02}.rs");
                fs::write(root.join(&rel), "// test\n").unwrap();
                expected.push(rel);
            }
        }
        expected.sort();

        let index = PathIndex::build(root);
        let mut actual = index.to_vec();
        actual.sort();
        assert_eq!(actual, expected);
    }

    #[test]
    fn collect_git_modified_paths_handles_spaces_subdirs_and_non_git_dirs() {
        // Non-git directory returns empty cleanly without spawning git.
        let non_git = tempfile::tempdir().unwrap();
        assert!(collect_git_modified_paths(non_git.path()).is_empty());

        // Real temp git repository with nested modified & untracked files (including spaces).
        let repo = tempfile::tempdir().unwrap();
        let run_git_cmd = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(repo.path())
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {:?} failed", args);
        };
        run_git_cmd(&["init"]);
        run_git_cmd(&["config", "user.name", "Test"]);
        run_git_cmd(&["config", "user.email", "test@local"]);

        fs::create_dir_all(repo.path().join("src/nested")).unwrap();
        fs::write(repo.path().join("src/nested/tracked file.rs"), "v1\n").unwrap();
        run_git_cmd(&["add", "-A"]);
        run_git_cmd(&["commit", "-m", "init"]);

        assert!(collect_git_modified_paths(repo.path()).is_empty());

        fs::write(repo.path().join("src/nested/tracked file.rs"), "v2\n").unwrap();
        fs::write(repo.path().join("src/new file.rs"), "new\n").unwrap();

        let modified = collect_git_modified_paths(repo.path());
        assert!(modified.contains(&repo.path().join("src/nested/tracked file.rs")));
        assert!(modified.contains(&repo.path().join("src/nested")));
        assert!(modified.contains(&repo.path().join("src")));
        assert!(modified.contains(&repo.path().join("src/new file.rs")));

        // Subdirectory caller preserves caller prefix and scopes to subtree.
        let sub = repo.path().join("src/nested");
        let sub_modified = collect_git_modified_paths(&sub);
        assert!(sub_modified.contains(&sub.join("tracked file.rs")));
        assert!(!sub_modified.contains(&repo.path().join("src/new file.rs")));
    }
}

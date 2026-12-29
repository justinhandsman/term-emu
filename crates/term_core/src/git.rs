use crate::files::GitFileStatus;
use crate::workspace::detect_git_context;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

const MAX_UNTRACKED_PATCH_FILES: usize = 40;
const MAX_UNTRACKED_PATCH_BYTES: usize = 256 * 1024;
const MAX_AI_COMMIT_PROMPT_CHARS: usize = 11_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitChangeGroup {
    Conflicted,
    Staged,
    Unstaged,
    Untracked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitChangeEntry {
    pub path: String,
    pub orig_path: Option<String>,
    pub group: GitChangeGroup,
    pub status: GitFileStatus,
    pub additions: usize,
    pub deletions: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitBranchInfo {
    pub name: String,
    pub is_current: bool,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub last_commit_subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitWorktreeInfo {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub head_sha: String,
    pub is_main: bool,
    pub is_locked: bool,
    pub is_prunable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommitSummary {
    pub sha: String,
    pub short_sha: String,
    pub subject: String,
    pub author: String,
    pub relative_time: String,
    pub refs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitStashEntry {
    pub index: usize,
    pub message: String,
    pub branch: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitRepoSnapshot {
    pub repo_root: PathBuf,
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub changes: Vec<GitChangeEntry>,
    pub is_merging: bool,
    pub is_rebasing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitDiffScope {
    WorkingTree,
    Staged,
    Unstaged,
    File { path: String, staged: bool },
    Commit(String),
    Stash(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedPatchHunk {
    pub file_path: String,
    pub header: String,
    pub old_start: usize,
    pub old_lines: usize,
    pub new_start: usize,
    pub new_lines: usize,
    pub lines: Vec<String>,
}

fn git_cmd(repo_root: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo_root)
        .arg("--no-optional-locks")
        .arg("-c")
        .arg("core.quotepath=false")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C");
    cmd
}

fn run_git_bytes(repo_root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = git_cmd(repo_root)
        .args(args)
        .output()
        .map_err(|e| format!("Failed to spawn git: {e}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !stderr.is_empty() {
            Err(stderr)
        } else if !stdout.is_empty() {
            Err(stdout)
        } else {
            Err(format!("git {:?} exited with {}", args, output.status))
        }
    }
}

fn run_git(repo_root: &Path, args: &[&str]) -> Result<String, String> {
    run_git_bytes(repo_root, args).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

fn run_git_with_stdin(repo_root: &Path, args: &[&str], stdin_data: &str) -> Result<String, String> {
    let mut child = git_cmd(repo_root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to spawn git: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(stdin_data.as_bytes())
            .map_err(|e| format!("Failed to write patch to git stdin: {e}"))?;
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("Failed to wait for git: {e}"))?;

    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !stderr.is_empty() {
            Err(stderr)
        } else if !stdout.is_empty() {
            Err(stdout)
        } else {
            Err(format!("git {:?} exited with {}", args, output.status))
        }
    }
}

pub fn git_repo_root(dir: &Path) -> Option<PathBuf> {
    if let Some(ctx) = detect_git_context(dir) {
        return Some(ctx.repo_root);
    }
    let target = if dir.is_file() { dir.parent()? } else { dir };
    let out = run_git(target, &["rev-parse", "--show-toplevel"]).ok()?;
    let trimmed = out.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

/// Resolves the `.git` directory for `repo_root` directly via filesystem metadata
/// (handling normal repos and linked worktrees) without spawning `git rev-parse --git-dir`
/// on the hot path. Falls back to `git rev-parse --git-dir` only if `.git` is absent.
pub(crate) fn resolve_git_dir_fast(repo_root: &Path) -> Option<PathBuf> {
    let dot_git = repo_root.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    if dot_git.is_file()
        && let Ok(contents) = fs::read_to_string(&dot_git)
        && let Some(raw_path) = contents.trim().strip_prefix("gitdir:")
    {
        let p = PathBuf::from(raw_path.trim());
        return Some(if p.is_absolute() { p } else { repo_root.join(p) });
    }
    let git_dir_raw = run_git(repo_root, &["rev-parse", "--git-dir"]).ok()?;
    let git_dir_trimmed = git_dir_raw.trim();
    if git_dir_trimmed.is_empty() {
        return None;
    }
    let p = PathBuf::from(git_dir_trimmed);
    Some(if p.is_absolute() { p } else { repo_root.join(p) })
}

/// Fast single-pass dirty file count using
/// `git --no-optional-locks status --porcelain=v1 -z --no-renames --untracked-files=normal`.
///
/// Skips expensive O(N^2) rename detection and scans raw NUL-delimited stdout bytes
/// with `memchr::memchr` (zero UTF-8/String allocations).
pub fn git_dirty_count_fast(repo_root: &Path) -> Result<usize, String> {
    let stdout = run_git_bytes(
        repo_root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=normal",
        ],
    )?;
    Ok(count_porcelain_v1_z_entries(&stdout))
}

fn count_porcelain_v1_z_entries(stdout: &[u8]) -> usize {
    let mut count = 0usize;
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
        count += 1;
        // Defensive guard in case a rename/copy entry ever slips through: skip its orig path token.
        if matches!(record[0], b'R' | b'C') || matches!(record[1], b'R' | b'C') {
            if pos < stdout.len() {
                let next_end = memchr::memchr(0, &stdout[pos..])
                    .map(|off| pos + off)
                    .unwrap_or(stdout.len());
                pos = next_end.saturating_add(1);
            }
        }
    }
    count
}

fn next_nul_slice<'a>(bytes: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    if *pos >= bytes.len() {
        return None;
    }
    let start = *pos;
    let end = memchr::memchr(0, &bytes[start..])
        .map(|off| start + off)
        .unwrap_or(bytes.len());
    *pos = (end + 1).min(bytes.len());
    Some(&bytes[start..end])
}

/// Parses `git diff --numstat -z` output (both `--no-renames` and rename-enabled formats).
fn parse_numstat_z(bytes: &[u8]) -> HashMap<String, (usize, usize)> {
    let mut map = HashMap::new();
    let mut pos = 0usize;
    while let Some(rec_bytes) = next_nul_slice(bytes, &mut pos) {
        if rec_bytes.is_empty() {
            continue;
        }
        let rec = String::from_utf8_lossy(rec_bytes);
        let mut parts = rec.splitn(3, '\t');
        let Some(add_s) = parts.next() else {
            continue;
        };
        let Some(del_s) = parts.next() else {
            continue;
        };
        let Some(path_part) = parts.next() else {
            continue;
        };
        let additions = add_s.parse::<usize>().unwrap_or(0);
        let deletions = del_s.parse::<usize>().unwrap_or(0);
        let path = if path_part.is_empty() {
            // Rename format under `-z`: "<add>\t<del>\t\0<old_path>\0<new_path>\0"
            let _old = next_nul_slice(bytes, &mut pos);
            let Some(new_bytes) = next_nul_slice(bytes, &mut pos) else {
                continue;
            };
            String::from_utf8_lossy(new_bytes).into_owned()
        } else {
            path_part.to_string()
        };
        map.insert(path, (additions, deletions));
    }
    map
}

fn status_from_porcelain_char(ch: char) -> GitFileStatus {
    match ch {
        'A' => GitFileStatus::Added,
        'D' => GitFileStatus::Deleted,
        'R' | 'C' => GitFileStatus::Renamed,
        '?' => GitFileStatus::Untracked,
        _ => GitFileStatus::Modified,
    }
}

fn split_n_spaces<'a>(line: &'a str, n: usize) -> Option<(Vec<&'a str>, &'a str)> {
    let mut fields = Vec::with_capacity(n);
    let mut rest = line;
    for _ in 0..n {
        let idx = rest.find(' ')?;
        fields.push(&rest[..idx]);
        rest = &rest[idx + 1..];
    }
    Some((fields, rest))
}

/// Fast single-pass git status snapshot with `--no-optional-locks`, `-z` NUL-safe parsing,
/// `--no-renames` (skipping O(N^2) rename detection), lazy `--numstat` (skipped completely when
/// clean or when staged/unstaged side is empty), and direct `.git` dir resolution.
pub fn git_status_snapshot(repo_root: &Path) -> Result<GitRepoSnapshot, String> {
    git_status_snapshot_with_options(repo_root, false)
}

/// Like [`git_status_snapshot`], allowing callers to explicitly opt into git rename detection.
pub fn git_status_snapshot_with_options(
    repo_root: &Path,
    detect_renames: bool,
) -> Result<GitRepoSnapshot, String> {
    let porcelain_bytes = if detect_renames {
        run_git_bytes(
            repo_root,
            &["status", "--porcelain=v2", "--branch", "-z", "-uall"],
        )?
    } else {
        run_git_bytes(
            repo_root,
            &[
                "status",
                "--porcelain=v2",
                "--branch",
                "-z",
                "--no-renames",
                "-uall",
            ],
        )?
    };

    let mut snapshot = GitRepoSnapshot {
        repo_root: repo_root.to_path_buf(),
        ..Default::default()
    };
    let mut has_staged_tracked = false;
    let mut has_unstaged_tracked = false;

    let mut pos = 0usize;
    while let Some(rec_bytes) = next_nul_slice(&porcelain_bytes, &mut pos) {
        if rec_bytes.is_empty() {
            continue;
        }
        let line = String::from_utf8_lossy(rec_bytes);
        if let Some(head) = line.strip_prefix("# branch.head ") {
            let trimmed = head.trim();
            if trimmed != "(detached)" && !trimmed.is_empty() {
                snapshot.branch = Some(trimmed.to_string());
            }
        } else if let Some(upstream) = line.strip_prefix("# branch.upstream ") {
            let trimmed = upstream.trim();
            if !trimmed.is_empty() {
                snapshot.upstream = Some(trimmed.to_string());
            }
        } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
            for token in ab.split_whitespace() {
                if let Some(a) = token.strip_prefix('+') {
                    snapshot.ahead = a.parse::<usize>().unwrap_or(0);
                } else if let Some(b) = token.strip_prefix('-') {
                    snapshot.behind = b.parse::<usize>().unwrap_or(0);
                }
            }
        } else if line.starts_with("1 ") {
            if let Some((fields, path)) = split_n_spaces(&line, 8) {
                let xy = fields[1];
                let mut chars = xy.chars();
                let x = chars.next().unwrap_or('.');
                let y = chars.next().unwrap_or('.');
                let path_str = path.to_string();

                if x != '.' {
                    has_staged_tracked = true;
                    snapshot.changes.push(GitChangeEntry {
                        path: path_str.clone(),
                        orig_path: None,
                        group: GitChangeGroup::Staged,
                        status: status_from_porcelain_char(x),
                        additions: 0,
                        deletions: 0,
                    });
                }
                if y != '.' {
                    has_unstaged_tracked = true;
                    snapshot.changes.push(GitChangeEntry {
                        path: path_str,
                        orig_path: None,
                        group: GitChangeGroup::Unstaged,
                        status: status_from_porcelain_char(y),
                        additions: 0,
                        deletions: 0,
                    });
                }
            }
        } else if line.starts_with("2 ") {
            // Under `-z`, porcelain v2 emits `<path>\0<origPath>\0`. Always consume `<origPath>`.
            let orig_path = next_nul_slice(&porcelain_bytes, &mut pos)
                .map(|b| String::from_utf8_lossy(b).into_owned());
            if let Some((fields, path)) = split_n_spaces(&line, 9) {
                let xy = fields[1];
                let mut chars = xy.chars();
                let x = chars.next().unwrap_or('.');
                let y = chars.next().unwrap_or('.');
                let path_str = path.to_string();

                if x != '.' {
                    has_staged_tracked = true;
                    snapshot.changes.push(GitChangeEntry {
                        path: path_str.clone(),
                        orig_path,
                        group: GitChangeGroup::Staged,
                        status: status_from_porcelain_char(x),
                        additions: 0,
                        deletions: 0,
                    });
                }
                if y != '.' {
                    has_unstaged_tracked = true;
                    snapshot.changes.push(GitChangeEntry {
                        path: path_str,
                        orig_path: None,
                        group: GitChangeGroup::Unstaged,
                        status: status_from_porcelain_char(y),
                        additions: 0,
                        deletions: 0,
                    });
                }
            }
        } else if line.starts_with("u ") {
            if let Some((_fields, path)) = split_n_spaces(&line, 10) {
                snapshot.changes.push(GitChangeEntry {
                    path: path.to_string(),
                    orig_path: None,
                    group: GitChangeGroup::Conflicted,
                    status: GitFileStatus::Modified,
                    additions: 0,
                    deletions: 0,
                });
            }
        } else if let Some(path) = line.strip_prefix("? ") {
            snapshot.changes.push(GitChangeEntry {
                path: path.to_string(),
                orig_path: None,
                group: GitChangeGroup::Untracked,
                status: GitFileStatus::Untracked,
                additions: 0,
                deletions: 0,
            });
        }
    }

    // Only spawn `git diff --numstat` for the side(s) that actually have tracked changes.
    let staged_stats = if has_staged_tracked {
        let args: &[&str] = if detect_renames {
            &["diff", "--cached", "--numstat", "-z"]
        } else {
            &["diff", "--cached", "--numstat", "-z", "--no-renames"]
        };
        run_git_bytes(repo_root, args)
            .map(|b| parse_numstat_z(&b))
            .unwrap_or_default()
    } else {
        HashMap::new()
    };

    let unstaged_stats = if has_unstaged_tracked {
        let args: &[&str] = if detect_renames {
            &["diff", "--numstat", "-z"]
        } else {
            &["diff", "--numstat", "-z", "--no-renames"]
        };
        run_git_bytes(repo_root, args)
            .map(|b| parse_numstat_z(&b))
            .unwrap_or_default()
    } else {
        HashMap::new()
    };

    if !staged_stats.is_empty() || !unstaged_stats.is_empty() {
        for entry in &mut snapshot.changes {
            match entry.group {
                GitChangeGroup::Staged => {
                    if let Some(&(additions, deletions)) = staged_stats.get(&entry.path) {
                        entry.additions = additions;
                        entry.deletions = deletions;
                    }
                }
                GitChangeGroup::Unstaged => {
                    if let Some(&(additions, deletions)) = unstaged_stats.get(&entry.path) {
                        entry.additions = additions;
                        entry.deletions = deletions;
                    }
                }
                GitChangeGroup::Conflicted | GitChangeGroup::Untracked => {}
            }
        }
    }

    if let Some(git_dir) = resolve_git_dir_fast(repo_root) {
        snapshot.is_merging = git_dir.join("MERGE_HEAD").exists();
        snapshot.is_rebasing =
            git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists();
    }

    Ok(snapshot)
}

fn synthesize_untracked_file_patch(repo_root: &Path, rel_path: &str) -> Option<String> {
    let full_path = repo_root.join(rel_path);
    let meta = fs::metadata(&full_path).ok()?;
    if !meta.is_file() {
        return None;
    }

    let mut out = String::new();
    out.push_str(&format!("diff --git a/{rel_path} b/{rel_path}\n"));
    out.push_str("new file mode 100644\n");

    if meta.len() as usize > MAX_UNTRACKED_PATCH_BYTES {
        out.push_str(&format!(
            "Binary files /dev/null and b/{rel_path} differ (file exceeds 256 KiB)\n"
        ));
        return Some(out);
    }

    let bytes = fs::read(&full_path).ok()?;
    if bytes.contains(&0) {
        out.push_str(&format!("Binary files /dev/null and b/{rel_path} differ\n"));
        return Some(out);
    }

    let Ok(text) = std::str::from_utf8(&bytes) else {
        out.push_str(&format!("Binary files /dev/null and b/{rel_path} differ\n"));
        return Some(out);
    };

    out.push_str("--- /dev/null\n");
    out.push_str(&format!("+++ b/{rel_path}\n"));
    if text.is_empty() {
        return Some(out);
    }

    let lines: Vec<&str> = text.lines().collect();
    out.push_str(&format!("@@ -0,0 +1,{} @@\n", lines.len()));
    for line in &lines {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    if !text.ends_with('\n') {
        out.push_str("\\ No newline at end of file\n");
    }
    Some(out)
}

fn append_untracked_patches(repo_root: &Path, patch: &mut String) {
    let Ok(untracked_raw) = run_git(repo_root, &["ls-files", "--others", "--exclude-standard"])
    else {
        return;
    };
    for rel_path in untracked_raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(MAX_UNTRACKED_PATCH_FILES)
    {
        if let Some(synth) = synthesize_untracked_file_patch(repo_root, rel_path) {
            if !patch.is_empty() && !patch.ends_with('\n') {
                patch.push('\n');
            }
            patch.push_str(&synth);
        }
    }
}

pub fn git_unified_patch(repo_root: &Path, scope: &GitDiffScope) -> Result<String, String> {
    match scope {
        GitDiffScope::WorkingTree => {
            let mut patch = match run_git(repo_root, &["diff", "HEAD", "--no-color", "--unified=3"])
            {
                Ok(p) => p,
                Err(_) => {
                    // Unborn HEAD (no commits yet): combine cached + unstaged diff.
                    let mut combined =
                        run_git(repo_root, &["diff", "--cached", "--no-color", "--unified=3"])
                            .unwrap_or_default();
                    let unstaged = run_git(repo_root, &["diff", "--no-color", "--unified=3"])
                        .unwrap_or_default();
                    if !combined.is_empty() && !combined.ends_with('\n') {
                        combined.push('\n');
                    }
                    combined.push_str(&unstaged);
                    combined
                }
            };
            append_untracked_patches(repo_root, &mut patch);
            Ok(patch)
        }
        GitDiffScope::Staged => {
            run_git(repo_root, &["diff", "--cached", "--no-color", "--unified=3"])
        }
        GitDiffScope::Unstaged => {
            let mut patch = run_git(repo_root, &["diff", "--no-color", "--unified=3"])?;
            append_untracked_patches(repo_root, &mut patch);
            Ok(patch)
        }
        GitDiffScope::File { path, staged } => {
            if *staged {
                run_git(
                    repo_root,
                    &["diff", "--cached", "--no-color", "--unified=3", "--", path],
                )
            } else {
                let diff = run_git(repo_root, &["diff", "--no-color", "--unified=3", "--", path])?;
                if !diff.is_empty() {
                    return Ok(diff);
                }
                let is_untracked = run_git(
                    repo_root,
                    &["ls-files", "--others", "--exclude-standard", "--", path],
                )
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
                if is_untracked {
                    Ok(synthesize_untracked_file_patch(repo_root, path).unwrap_or_default())
                } else {
                    Ok(String::new())
                }
            }
        }
        GitDiffScope::Commit(sha) => run_git(
            repo_root,
            &["show", "--format=", "--patch", "--no-color", "--unified=3", sha],
        ),
        GitDiffScope::Stash(idx) => {
            let stash_ref = format!("stash@{{{idx}}}");
            run_git(
                repo_root,
                &["stash", "show", "-p", "--no-color", "--unified=3", &stash_ref],
            )
        }
    }
}

fn parse_hunk_range(token: &str) -> Option<(usize, usize)> {
    let trimmed = token.trim_start_matches(['-', '+']);
    if let Some((start_s, count_s)) = trimmed.split_once(',') {
        Some((start_s.parse().ok()?, count_s.parse().ok()?))
    } else {
        Some((trimmed.parse().ok()?, 1))
    }
}

fn parse_hunk_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    let rest = line.strip_prefix("@@ ")?;
    let end_idx = rest.find(" @@")?;
    let range_spec = &rest[..end_idx];
    let mut parts = range_spec.split_whitespace();
    let old_tok = parts.next()?;
    let new_tok = parts.next()?;
    let (old_start, old_lines) = parse_hunk_range(old_tok)?;
    let (new_start, new_lines) = parse_hunk_range(new_tok)?;
    Some((old_start, old_lines, new_start, new_lines))
}

pub fn extract_patch_hunks(raw_patch: &str) -> Vec<UnifiedPatchHunk> {
    let mut hunks = Vec::new();
    let mut current_file: Option<String> = None;
    let mut fallback_old_file: Option<String> = None;
    let mut active_hunk: Option<UnifiedPatchHunk> = None;

    for line in raw_patch.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(h) = active_hunk.take() {
                hunks.push(h);
            }
            current_file = None;
            fallback_old_file = None;
            if let Some((_a, b)) = rest.split_once(" b/") {
                current_file = Some(b.to_string());
            }
            continue;
        }

        if let Some(old_path) = line.strip_prefix("--- ") {
            if let Some(h) = active_hunk.take() {
                hunks.push(h);
            }
            if old_path != "/dev/null" {
                fallback_old_file = Some(
                    old_path
                        .strip_prefix("a/")
                        .unwrap_or(old_path)
                        .to_string(),
                );
            }
            continue;
        }

        if let Some(new_path) = line.strip_prefix("+++ ") {
            if let Some(h) = active_hunk.take() {
                hunks.push(h);
            }
            if new_path != "/dev/null" {
                current_file = Some(
                    new_path
                        .strip_prefix("b/")
                        .unwrap_or(new_path)
                        .to_string(),
                );
            } else if current_file.is_none() {
                current_file = fallback_old_file.clone();
            }
            continue;
        }

        if line.starts_with("@@ ") {
            if let Some(h) = active_hunk.take() {
                hunks.push(h);
            }
            if let Some((old_start, old_lines, new_start, new_lines)) = parse_hunk_header(line)
                && let Some(file_path) = current_file.clone().or_else(|| fallback_old_file.clone())
            {
                active_hunk = Some(UnifiedPatchHunk {
                    file_path,
                    header: line.to_string(),
                    old_start,
                    old_lines,
                    new_start,
                    new_lines,
                    lines: Vec::new(),
                });
            }
            continue;
        }

        if let Some(hunk) = active_hunk.as_mut() {
            if line.starts_with('+')
                || line.starts_with('-')
                || line.starts_with(' ')
                || line.starts_with("\\ No newline at end of file")
            {
                hunk.lines.push(line.to_string());
            } else if let Some(h) = active_hunk.take() {
                hunks.push(h);
            }
        }
    }

    if let Some(h) = active_hunk.take() {
        hunks.push(h);
    }

    hunks
}

pub fn build_single_hunk_patch(hunk: &UnifiedPatchHunk) -> String {
    let mut patch = String::new();
    patch.push_str(&format!(
        "diff --git a/{p} b/{p}\n--- a/{p}\n+++ b/{p}\n{hdr}\n",
        p = hunk.file_path,
        hdr = hunk.header
    ));
    for line in &hunk.lines {
        patch.push_str(line);
        patch.push('\n');
    }
    patch
}

pub fn git_stage_paths(repo_root: &Path, paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut args = vec!["add", "--"];
    args.extend(paths.iter().map(String::as_str));
    run_git(repo_root, &args)?;
    Ok(())
}

pub fn git_unstage_paths(repo_root: &Path, paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut args = vec!["reset", "HEAD", "--"];
    args.extend(paths.iter().map(String::as_str));
    if run_git(repo_root, &args).is_ok() {
        return Ok(());
    }
    // Fallback for unborn HEAD where `git reset HEAD` fails.
    let mut rm_args = vec!["rm", "--cached", "--"];
    rm_args.extend(paths.iter().map(String::as_str));
    run_git(repo_root, &rm_args)?;
    Ok(())
}

pub fn git_stage_all(repo_root: &Path) -> Result<(), String> {
    run_git(repo_root, &["add", "-A"])?;
    Ok(())
}

pub fn git_unstage_all(repo_root: &Path) -> Result<(), String> {
    if run_git(repo_root, &["reset", "HEAD"]).is_ok() {
        return Ok(());
    }
    run_git(repo_root, &["rm", "--cached", "-r", "."])?;
    Ok(())
}

fn ensure_path_within_repo(repo_root: &Path, rel_path: &str) -> Result<PathBuf, String> {
    let rel = Path::new(rel_path);
    if rel.is_absolute()
        || rel
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
        return Err(format!("Refusing to access path outside repository: {rel_path}"));
    }
    let canonical_root = fs::canonicalize(repo_root)
        .map_err(|e| format!("Failed to canonicalize repo root: {e}"))?;
    let joined = canonical_root.join(rel);
    if joined.exists() {
        let canonical_target = fs::canonicalize(&joined)
            .map_err(|e| format!("Failed to canonicalize target path: {e}"))?;
        if !canonical_target.starts_with(&canonical_root) {
            return Err(format!("Path escapes repository root: {rel_path}"));
        }
        Ok(canonical_target)
    } else {
        Ok(joined)
    }
}

pub fn git_discard_path(repo_root: &Path, path: &str, is_untracked: bool) -> Result<(), String> {
    let safe_path = ensure_path_within_repo(repo_root, path)?;
    if is_untracked {
        if safe_path.is_dir() {
            fs::remove_dir_all(&safe_path)
                .map_err(|e| format!("Failed to remove untracked directory {path}: {e}"))?;
        } else if safe_path.exists() {
            fs::remove_file(&safe_path)
                .map_err(|e| format!("Failed to remove untracked file {path}: {e}"))?;
        }
        Ok(())
    } else {
        run_git(repo_root, &["checkout", "--", path])?;
        Ok(())
    }
}

pub fn git_stage_hunk(repo_root: &Path, hunk: &UnifiedPatchHunk) -> Result<(), String> {
    let patch = build_single_hunk_patch(hunk);
    run_git_with_stdin(repo_root, &["apply", "--cached", "-"], &patch)?;
    Ok(())
}

pub fn git_unstage_hunk(repo_root: &Path, hunk: &UnifiedPatchHunk) -> Result<(), String> {
    let patch = build_single_hunk_patch(hunk);
    run_git_with_stdin(repo_root, &["apply", "--reverse", "--cached", "-"], &patch)?;
    Ok(())
}

pub fn git_discard_hunk(repo_root: &Path, hunk: &UnifiedPatchHunk) -> Result<(), String> {
    let patch = build_single_hunk_patch(hunk);
    run_git_with_stdin(repo_root, &["apply", "--reverse", "-"], &patch)?;
    Ok(())
}

pub fn git_commit(repo_root: &Path, message: &str, amend: bool) -> Result<String, String> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Err("Commit message cannot be empty.".to_string());
    }
    let mut args = vec!["commit"];
    if amend {
        args.push("--amend");
    }
    args.push("-m");
    args.push(trimmed);
    run_git(repo_root, &args)?;
    let sha = run_git(repo_root, &["rev-parse", "--short", "HEAD"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    Ok(sha)
}

pub fn git_fetch(repo_root: &Path) -> Result<String, String> {
    run_git(repo_root, &["fetch", "--all", "--prune"])
}

pub fn git_pull(repo_root: &Path) -> Result<String, String> {
    run_git(repo_root, &["pull"])
}

pub fn git_push(repo_root: &Path) -> Result<String, String> {
    match run_git(repo_root, &["push"]) {
        Ok(out) => Ok(out),
        Err(err) => {
            if err.contains("has no upstream branch") || err.contains("no upstream configured") {
                let branch = run_git(repo_root, &["rev-parse", "--abbrev-ref", "HEAD"])?
                    .trim()
                    .to_string();
                if branch.is_empty() || branch == "HEAD" {
                    return Err(err);
                }
                run_git(repo_root, &["push", "-u", "origin", &branch])
            } else {
                Err(err)
            }
        }
    }
}

pub fn git_list_commits(
    repo_root: &Path,
    limit: usize,
    query: Option<&str>,
) -> Result<Vec<GitCommitSummary>, String> {
    let limit_str = limit.max(1).to_string();
    let format_arg = "--format=%H%x1f%h%x1f%s%x1f%an%x1f%cr%x1f%D";
    let mut args = vec!["log", "-n", &limit_str, format_arg];
    let grep_arg;
    if let Some(q) = query.map(str::trim).filter(|q| !q.is_empty()) {
        grep_arg = format!("--grep={q}");
        args.push("-i");
        args.push(&grep_arg);
    }

    let output = match run_git(repo_root, &args) {
        Ok(out) => out,
        Err(err) => {
            if err.contains("does not have any commits yet")
                || err.contains("bad default revision 'HEAD'")
            {
                return Ok(Vec::new());
            }
            return Err(err);
        }
    };

    let mut commits = Vec::new();
    for line in output.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let mut parts = line.split('\x1f');
        let sha = parts.next().unwrap_or_default().to_string();
        let short_sha = parts.next().unwrap_or_default().to_string();
        let subject = parts.next().unwrap_or_default().to_string();
        let author = parts.next().unwrap_or_default().to_string();
        let relative_time = parts.next().unwrap_or_default().to_string();
        let refs_raw = parts.next().unwrap_or_default();
        let refs = refs_raw
            .split(',')
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(ToString::to_string)
            .collect();
        if !sha.is_empty() {
            commits.push(GitCommitSummary {
                sha,
                short_sha,
                subject,
                author,
                relative_time,
                refs,
            });
        }
    }
    Ok(commits)
}

fn parse_track_ahead_behind(track: &str) -> (usize, usize) {
    let mut ahead = 0;
    let mut behind = 0;
    let inner = track.trim().trim_start_matches('[').trim_end_matches(']');
    for part in inner.split(',') {
        let p = part.trim();
        if let Some(rest) = p.strip_prefix("ahead ") {
            ahead = rest.trim().parse().unwrap_or(0);
        } else if let Some(rest) = p.strip_prefix("behind ") {
            behind = rest.trim().parse().unwrap_or(0);
        }
    }
    (ahead, behind)
}

pub fn git_list_branches(repo_root: &Path) -> Result<Vec<GitBranchInfo>, String> {
    let fmt = "%(HEAD)%00%(refname:short)%00%(upstream:short)%00%(upstream:track)%00%(subject)";
    let out = run_git(
        repo_root,
        &["for-each-ref", &format!("--format={fmt}"), "refs/heads"],
    )?;

    let mut branches = Vec::new();
    for line in out.lines() {
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split('\0');
        let head = parts.next().unwrap_or_default().trim();
        let name = parts.next().unwrap_or_default().to_string();
        let upstream_raw = parts.next().unwrap_or_default().trim();
        let track = parts.next().unwrap_or_default();
        let last_commit_subject = parts.next().unwrap_or_default().to_string();
        let (ahead, behind) = parse_track_ahead_behind(track);
        if !name.is_empty() {
            branches.push(GitBranchInfo {
                name,
                is_current: head == "*",
                upstream: (!upstream_raw.is_empty()).then(|| upstream_raw.to_string()),
                ahead,
                behind,
                last_commit_subject,
            });
        }
    }
    Ok(branches)
}

pub fn git_checkout_branch(repo_root: &Path, branch: &str) -> Result<(), String> {
    run_git(repo_root, &["checkout", branch])?;
    Ok(())
}

pub fn git_create_branch(
    repo_root: &Path,
    branch: &str,
    start_point: Option<&str>,
) -> Result<(), String> {
    let mut args = vec!["checkout", "-b", branch];
    if let Some(sp) = start_point.map(str::trim).filter(|s| !s.is_empty()) {
        args.push(sp);
    }
    run_git(repo_root, &args)?;
    Ok(())
}

pub fn git_delete_branch(repo_root: &Path, branch: &str, force: bool) -> Result<(), String> {
    let flag = if force { "-D" } else { "-d" };
    run_git(repo_root, &["branch", flag, branch])?;
    Ok(())
}

pub fn git_list_worktrees(repo_root: &Path) -> Result<Vec<GitWorktreeInfo>, String> {
    let out = run_git(repo_root, &["worktree", "list", "--porcelain"])?;
    let mut worktrees = Vec::new();
    let mut current: Option<GitWorktreeInfo> = None;

    for line in out.lines() {
        if line.trim().is_empty() {
            if let Some(wt) = current.take() {
                worktrees.push(wt);
            }
            continue;
        }
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(wt) = current.take() {
                worktrees.push(wt);
            }
            let is_main = worktrees.is_empty();
            current = Some(GitWorktreeInfo {
                path: PathBuf::from(path.trim()),
                branch: None,
                head_sha: String::new(),
                is_main,
                is_locked: false,
                is_prunable: false,
            });
        } else if let Some(wt) = current.as_mut() {
            if let Some(head) = line.strip_prefix("HEAD ") {
                wt.head_sha = head.trim().to_string();
            } else if let Some(branch_ref) = line.strip_prefix("branch ") {
                let b = branch_ref
                    .trim()
                    .strip_prefix("refs/heads/")
                    .unwrap_or(branch_ref.trim());
                wt.branch = Some(b.to_string());
            } else if line == "locked" || line.starts_with("locked ") {
                wt.is_locked = true;
            } else if line == "prunable" || line.starts_with("prunable ") {
                wt.is_prunable = true;
            }
        }
    }

    if let Some(wt) = current.take() {
        worktrees.push(wt);
    }

    Ok(worktrees)
}

pub fn git_add_worktree(
    repo_root: &Path,
    target_dir: &Path,
    new_branch: Option<&str>,
    base_ref: Option<&str>,
) -> Result<PathBuf, String> {
    let target_str = target_dir
        .to_str()
        .ok_or_else(|| "Target worktree path is not valid UTF-8.".to_string())?;
    let mut args = vec!["worktree", "add"];
    if let Some(branch) = new_branch.map(str::trim).filter(|b| !b.is_empty()) {
        args.push("-b");
        args.push(branch);
    }
    args.push(target_str);
    if let Some(base) = base_ref.map(str::trim).filter(|b| !b.is_empty()) {
        args.push(base);
    }
    run_git(repo_root, &args)?;
    Ok(fs::canonicalize(target_dir).unwrap_or_else(|_| target_dir.to_path_buf()))
}

pub fn git_remove_worktree(
    repo_root: &Path,
    worktree_path: &Path,
    force: bool,
) -> Result<(), String> {
    let wt_str = worktree_path
        .to_str()
        .ok_or_else(|| "Worktree path is not valid UTF-8.".to_string())?;
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(wt_str);
    run_git(repo_root, &args)?;
    Ok(())
}

pub fn git_prune_worktrees(repo_root: &Path) -> Result<(), String> {
    run_git(repo_root, &["worktree", "prune"])?;
    Ok(())
}

pub fn git_list_stashes(repo_root: &Path) -> Result<Vec<GitStashEntry>, String> {
    let out = run_git(repo_root, &["stash", "list", "--format=%gd%x1f%gs"])?;
    let mut stashes = Vec::new();
    for (fallback_idx, line) in out.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let (gd, gs) = line.split_once('\x1f').unwrap_or((line, ""));
        let index = gd
            .strip_prefix("stash@{")
            .and_then(|s| s.strip_suffix('}'))
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or(fallback_idx);

        let (branch, message) = if let Some(rest) = gs.strip_prefix("WIP on ") {
            match rest.split_once(": ") {
                Some((b, m)) => (b.to_string(), m.to_string()),
                None => (rest.to_string(), gs.to_string()),
            }
        } else if let Some(rest) = gs.strip_prefix("On ") {
            match rest.split_once(": ") {
                Some((b, m)) => (b.to_string(), m.to_string()),
                None => (rest.to_string(), gs.to_string()),
            }
        } else {
            (String::new(), gs.to_string())
        };

        stashes.push(GitStashEntry {
            index,
            message,
            branch,
        });
    }
    Ok(stashes)
}

pub fn git_stash_push(repo_root: &Path, message: Option<&str>) -> Result<String, String> {
    let mut args = vec!["stash", "push"];
    if let Some(msg) = message.map(str::trim).filter(|m| !m.is_empty()) {
        args.push("-m");
        args.push(msg);
    }
    run_git(repo_root, &args)
}

pub fn git_stash_pop(repo_root: &Path, index: usize) -> Result<String, String> {
    let stash_ref = format!("stash@{{{index}}}");
    run_git(repo_root, &["stash", "pop", &stash_ref])
}

pub fn build_ai_commit_prompt(repo_root: &Path) -> Result<String, String> {
    let staged_files = run_git(repo_root, &["diff", "--cached", "--name-status"])?;
    if staged_files.trim().is_empty() {
        return Err("No staged changes to generate a commit message for.".to_string());
    }
    let staged_diff = run_git(repo_root, &["diff", "--cached", "--no-color", "--unified=3"])?;
    let recent_commits = git_list_commits(repo_root, 15, None).unwrap_or_default();

    let mut prompt = String::new();
    prompt.push_str(
        "Write a single concise Git commit subject line (<=72 chars, no quotes, no markdown) \
         matching the repository's commit style.\n\n",
    );

    if !recent_commits.is_empty() {
        prompt.push_str("Recent commit subjects:\n");
        for c in &recent_commits {
            prompt.push_str("- ");
            prompt.push_str(&c.subject);
            prompt.push('\n');
        }
        prompt.push('\n');
    }

    prompt.push_str("Staged files:\n");
    prompt.push_str(staged_files.trim());
    prompt.push_str("\n\nStaged diff:\n");

    let remaining = MAX_AI_COMMIT_PROMPT_CHARS.saturating_sub(prompt.chars().count());
    if staged_diff.chars().count() <= remaining {
        prompt.push_str(&staged_diff);
    } else {
        let suffix = "\n... (diff truncated)";
        let keep = remaining.saturating_sub(suffix.chars().count());
        let truncated: String = staged_diff.chars().take(keep).collect();
        prompt.push_str(&truncated);
        prompt.push_str(suffix);
    }

    Ok(prompt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    struct TempGitRepo {
        path: PathBuf,
    }

    impl TempGitRepo {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("termemu-git-test-{}", Uuid::new_v4()));
            fs::create_dir_all(&path).expect("create temp git repo dir");
            run_git(&path, &["init"]).expect("git init");
            run_git(&path, &["config", "user.name", "TermEmu Test"]).expect("git config user.name");
            run_git(&path, &["config", "user.email", "test@termemu.local"])
                .expect("git config user.email");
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
    fn status_splits_staged_and_unstaged_with_numstats_and_untracked() {
        let repo = TempGitRepo::new();
        repo.write_file("a.txt", "line1\nline2\nline3\n");
        git_stage_all(&repo.path).expect("stage initial");
        git_commit(&repo.path, "initial commit", false).expect("initial commit");

        // Stage one modification, then make a second unstaged modification on the same file.
        repo.write_file("a.txt", "line1\nline2-staged\nline3\n");
        git_stage_paths(&repo.path, &["a.txt".to_string()]).expect("stage a.txt");
        repo.write_file("a.txt", "line1\nline2-staged\nline3\nline4-unstaged\n");
        repo.write_file("new_untracked.txt", "hello\nworld\n");

        let snap = git_status_snapshot(&repo.path).expect("status snapshot");
        let staged = snap
            .changes
            .iter()
            .find(|c| c.path == "a.txt" && c.group == GitChangeGroup::Staged)
            .expect("staged entry for a.txt");
        assert_eq!(staged.additions, 1);
        assert_eq!(staged.deletions, 1);
        assert_eq!(staged.status, GitFileStatus::Modified);

        let unstaged = snap
            .changes
            .iter()
            .find(|c| c.path == "a.txt" && c.group == GitChangeGroup::Unstaged)
            .expect("unstaged entry for a.txt");
        assert_eq!(unstaged.additions, 1);
        assert_eq!(unstaged.deletions, 0);

        let untracked = snap
            .changes
            .iter()
            .find(|c| c.path == "new_untracked.txt" && c.group == GitChangeGroup::Untracked)
            .expect("untracked entry");
        assert_eq!(untracked.status, GitFileStatus::Untracked);
    }

    #[test]
    fn hunk_stage_unstage_and_discard() {
        let repo = TempGitRepo::new();
        let initial = (1..=20)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        repo.write_file("multi.txt", &initial);
        git_stage_all(&repo.path).expect("stage initial");
        git_commit(&repo.path, "seed multi.txt", false).expect("commit initial");

        // Modify line 2 and line 19 so git produces 2 distinct hunks.
        let modified = initial
            .replace("line 2\n", "line 2 edited\n")
            .replace("line 19\n", "line 19 edited\n");
        repo.write_file("multi.txt", &modified);

        let patch = git_unified_patch(&repo.path, &GitDiffScope::Unstaged).expect("unstaged patch");
        let hunks = extract_patch_hunks(&patch);
        assert_eq!(hunks.len(), 2, "expected 2 hunks");

        // Stage hunk 1 only.
        git_stage_hunk(&repo.path, &hunks[0]).expect("stage hunk 0");
        let staged_patch =
            git_unified_patch(&repo.path, &GitDiffScope::Staged).expect("staged patch");
        let unstaged_patch =
            git_unified_patch(&repo.path, &GitDiffScope::Unstaged).expect("unstaged patch");
        assert_eq!(extract_patch_hunks(&staged_patch).len(), 1);
        assert_eq!(extract_patch_hunks(&unstaged_patch).len(), 1);

        // Unstage hunk 1.
        let staged_hunks = extract_patch_hunks(&staged_patch);
        git_unstage_hunk(&repo.path, &staged_hunks[0]).expect("unstage hunk 0");
        let staged_after =
            git_unified_patch(&repo.path, &GitDiffScope::Staged).expect("staged after unstage");
        assert!(staged_after.trim().is_empty());

        // Discard hunk 2 in worktree.
        let all_hunks = extract_patch_hunks(
            &git_unified_patch(&repo.path, &GitDiffScope::Unstaged).expect("unstaged again"),
        );
        assert_eq!(all_hunks.len(), 2);
        git_discard_hunk(&repo.path, &all_hunks[1]).expect("discard hunk 1");

        let final_content = fs::read_to_string(repo.path.join("multi.txt")).expect("read file");
        assert!(final_content.contains("line 2 edited\n"));
        assert!(final_content.contains("line 19\n"));
        assert!(!final_content.contains("line 19 edited\n"));
    }

    #[test]
    fn commit_list_patch_and_ai_commit_prompt() {
        let repo = TempGitRepo::new();
        repo.write_file("README.md", "# Demo\n");
        git_stage_all(&repo.path).expect("stage");
        let prompt = build_ai_commit_prompt(&repo.path).expect("ai commit prompt");
        assert!(prompt.contains("README.md"));
        assert!(prompt.len() <= MAX_AI_COMMIT_PROMPT_CHARS + 64);

        let sha = git_commit(&repo.path, "feat: add readme", false).expect("commit");
        assert!(!sha.is_empty());

        let commits = git_list_commits(&repo.path, 10, None).expect("list commits");
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].subject, "feat: add readme");

        let commit_patch =
            git_unified_patch(&repo.path, &GitDiffScope::Commit(commits[0].sha.clone()))
                .expect("commit patch");
        assert!(commit_patch.contains("+# Demo"));
    }

    #[test]
    fn worktree_add_list_and_remove() {
        let repo = TempGitRepo::new();
        repo.write_file("main.txt", "hello\n");
        git_stage_all(&repo.path).expect("stage");
        git_commit(&repo.path, "init", false).expect("commit");

        let wt_dir =
            std::env::temp_dir().join(format!("termemu-git-wt-test-{}", Uuid::new_v4()));
        let created =
            git_add_worktree(&repo.path, &wt_dir, Some("feature/wt-test"), None).expect("add wt");
        assert!(created.exists());

        let list = git_list_worktrees(&repo.path).expect("list worktrees");
        assert!(list.len() >= 2);
        assert!(
            list.iter()
                .any(|w| w.branch.as_deref() == Some("feature/wt-test"))
        );

        git_remove_worktree(&repo.path, &created, true).expect("remove wt");
        let list_after = git_list_worktrees(&repo.path).expect("list worktrees after remove");
        assert!(
            !list_after
                .iter()
                .any(|w| w.branch.as_deref() == Some("feature/wt-test"))
        );
        let _ = fs::remove_dir_all(&wt_dir);
    }

    #[test]
    fn dirty_count_fast_and_nul_safe_status_snapshot() {
        let repo = TempGitRepo::new();
        repo.write_file("hello world.txt", "line1\nline2\n");
        git_stage_all(&repo.path).expect("stage initial");
        git_commit(&repo.path, "init", false).expect("commit initial");

        assert_eq!(git_dirty_count_fast(&repo.path).expect("clean count"), 0);

        // Modify file with spaces (staged + unstaged) and add an untracked file with spaces.
        repo.write_file("hello world.txt", "line1\nline2-staged\n");
        git_stage_paths(&repo.path, &["hello world.txt".to_string()]).expect("stage");
        repo.write_file("hello world.txt", "line1\nline2-staged\nline3-unstaged\n");
        repo.write_file("sub dir/new file.txt", "brand new\n");

        // `hello world.txt` (MM) + `sub dir/` (untracked normal collapses untracked dir to 1 entry) = 2.
        assert_eq!(git_dirty_count_fast(&repo.path).expect("dirty count"), 2);

        let snap = git_status_snapshot(&repo.path).expect("snapshot");
        assert!(
            snap.changes
                .iter()
                .any(|c| c.path == "hello world.txt"
                    && c.group == GitChangeGroup::Staged
                    && c.additions == 1
                    && c.deletions == 1)
        );
        assert!(
            snap.changes
                .iter()
                .any(|c| c.path == "hello world.txt"
                    && c.group == GitChangeGroup::Unstaged
                    && c.additions == 1
                    && c.deletions == 0)
        );
        assert!(
            snap.changes
                .iter()
                .any(|c| c.path == "sub dir/new file.txt" && c.group == GitChangeGroup::Untracked)
        );
    }

    #[test]
    fn status_snapshot_optional_rename_detection_and_numstat_z() {
        let repo = TempGitRepo::new();
        repo.write_file("old_name.txt", "alpha\nbeta\ngamma\ndelta\n");
        git_stage_all(&repo.path).expect("stage");
        git_commit(&repo.path, "init", false).expect("commit");

        run_git(&repo.path, &["mv", "old_name.txt", "new_name.txt"]).expect("git mv");

        // Default fast path (`--no-renames`) reports delete + add without O(N^2) rename scan.
        let fast = git_status_snapshot(&repo.path).expect("fast snapshot");
        assert!(
            fast.changes
                .iter()
                .any(|c| c.path == "new_name.txt" && c.status == GitFileStatus::Added)
        );
        assert!(
            fast.changes
                .iter()
                .any(|c| c.path == "old_name.txt" && c.status == GitFileStatus::Deleted)
        );

        // Explicit rename detection reports `Renamed` with `orig_path`.
        let with_renames =
            git_status_snapshot_with_options(&repo.path, true).expect("rename snapshot");
        let renamed = with_renames
            .changes
            .iter()
            .find(|c| c.path == "new_name.txt" && c.group == GitChangeGroup::Staged)
            .expect("renamed entry");
        assert_eq!(renamed.status, GitFileStatus::Renamed);
        assert_eq!(renamed.orig_path.as_deref(), Some("old_name.txt"));

        // Verify NUL-delimited numstat parser handles both normal and rename forms.
        let raw = b"3\t1\tsrc/a b.rs\02\t0\t\0old/file.rs\0new/file.rs\0";
        let stats = parse_numstat_z(raw);
        assert_eq!(stats.get("src/a b.rs"), Some(&(3, 1)));
        assert_eq!(stats.get("new/file.rs"), Some(&(2, 0)));
    }
}

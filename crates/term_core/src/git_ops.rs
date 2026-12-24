use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

const MAX_UNTRACKED_DIFF_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffFileStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
}

impl DiffFileStatus {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Untracked => "?",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    HunkHeader,
    Context,
    Added,
    Removed,
    Meta,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiffScope {
    #[default]
    All,
    Staged,
    Unstaged,
}

impl DiffScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Staged => "Staged",
            Self::Unstaged => "Unstaged",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFile {
    pub path: String,
    pub status: DiffFileStatus,
    pub additions: usize,
    pub deletions: usize,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitDiffSnapshot {
    pub repo_root: PathBuf,
    pub branch: Option<String>,
    pub files: Vec<DiffFile>,
    pub total_additions: usize,
    pub total_deletions: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitWorktreeInfo {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub head: String,
    pub is_main: bool,
    pub dirty_files: usize,
}

/// Collects live working-tree git status + unified diffs (including untracked files)
/// without blocking the UI thread (invoke from a background executor).
pub fn collect_git_diff(dir: &Path) -> GitDiffSnapshot {
    collect_git_diff_scoped(dir, DiffScope::All)
}

/// Collects git status + unified diffs filtered by [`DiffScope`] (`All`, `Staged`, or `Unstaged`).
/// Invoke from a background executor to avoid blocking the UI thread.
pub fn collect_git_diff_scoped(dir: &Path, scope: DiffScope) -> GitDiffSnapshot {
    let repo_root = match git_repo_root(dir) {
        Some(root) => root,
        None => {
            return GitDiffSnapshot {
                repo_root: dir.to_path_buf(),
                branch: None,
                files: Vec::new(),
                total_additions: 0,
                total_deletions: 0,
                error: Some("Not inside a Git repository".to_string()),
            };
        }
    };

    let branch = git_current_branch(&repo_root);
    let status_entries = git_status_entries(&repo_root);
    let status_map = build_status_map_for_scope(&status_entries, scope);

    let raw_diff = match scope {
        DiffScope::All => {
            let head_diff = Command::new("git")
                .current_dir(&repo_root)
                .args(["diff", "HEAD", "--no-color", "--unified=3"])
                .output()
                .ok()
                .filter(|out| out.status.success());

            if let Some(out) = head_diff {
                String::from_utf8_lossy(&out.stdout).into_owned()
            } else {
                // Unborn repository (no HEAD commit yet): combine staged + unstaged diffs.
                let mut combined = String::new();
                for args in [
                    &["diff", "--cached", "--no-color", "--unified=3"][..],
                    &["diff", "--no-color", "--unified=3"][..],
                ] {
                    if let Ok(out) = Command::new("git")
                        .current_dir(&repo_root)
                        .args(args)
                        .output()
                        && out.status.success()
                    {
                        let part = String::from_utf8_lossy(&out.stdout);
                        if !part.is_empty() {
                            if !combined.is_empty() && !combined.ends_with('\n') {
                                combined.push('\n');
                            }
                            combined.push_str(&part);
                        }
                    }
                }
                combined
            }
        }
        DiffScope::Staged => Command::new("git")
            .current_dir(&repo_root)
            .args(["diff", "--cached", "--no-color", "--unified=3"])
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
            .unwrap_or_default(),
        DiffScope::Unstaged => Command::new("git")
            .current_dir(&repo_root)
            .args(["diff", "--no-color", "--unified=3"])
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
            .unwrap_or_default(),
    };

    let mut files = parse_unified_diff(&raw_diff, &status_map);

    // Append untracked files as synthetic `+` diffs for All and Unstaged scopes
    // (capped at 400 lines per file for responsiveness).
    if matches!(scope, DiffScope::All | DiffScope::Unstaged) {
        let mut untracked_paths: Vec<String> = status_entries
            .iter()
            .filter(|(x, y, _)| *x == '?' && *y == '?')
            .map(|(_, _, p)| p.clone())
            .collect();
        untracked_paths.sort();

        for rel_path in untracked_paths {
            if files.iter().any(|f| f.path == rel_path) {
                continue;
            }
            let abs = repo_root.join(&rel_path);
            let mut lines = Vec::new();
            let mut additions = 0;
            if let Some(content) = read_bounded_utf8(&abs, MAX_UNTRACKED_DIFF_BYTES) {
                lines.push(DiffLine {
                    kind: DiffLineKind::HunkHeader,
                    old_line: None,
                    new_line: None,
                    text: format!("@@ -0,0 +1,{} @@ (new file)", content.lines().count()),
                });
                for (idx, line) in content.lines().take(400).enumerate() {
                    additions += 1;
                    lines.push(DiffLine {
                        kind: DiffLineKind::Added,
                        old_line: None,
                        new_line: Some((idx + 1) as u32),
                        text: line.to_string(),
                    });
                }
            } else {
                lines.push(DiffLine {
                    kind: DiffLineKind::Meta,
                    old_line: None,
                    new_line: None,
                    text: "Binary or unreadable untracked file".to_string(),
                });
            }
            files.push(DiffFile {
                path: rel_path,
                status: DiffFileStatus::Untracked,
                additions,
                deletions: 0,
                lines,
            });
        }
    }

    let total_additions = files.iter().map(|f| f.additions).sum();
    let total_deletions = files.iter().map(|f| f.deletions).sum();

    GitDiffSnapshot {
        repo_root,
        branch,
        files,
        total_additions,
        total_deletions,
        error: None,
    }
}

fn read_bounded_utf8(path: &Path, max_bytes: usize) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(max_bytes as u64).read_to_end(&mut buf).ok()?;
    let probe_len = buf.len().min(4096);
    if buf[..probe_len].contains(&0) {
        return None;
    }
    let valid = match std::str::from_utf8(&buf) {
        Ok(s) => s,
        Err(err) if err.error_len().is_none() => {
            std::str::from_utf8(&buf[..err.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    Some(valid.to_string())
}

/// Parses standard `git diff --unified=3` output into structured per-file hunks & line numbers.
pub fn parse_unified_diff(
    raw: &str,
    status_map: &HashMap<String, DiffFileStatus>,
) -> Vec<DiffFile> {
    let mut files: Vec<DiffFile> = Vec::new();
    let mut current: Option<DiffFile> = None;
    let mut old_ln: u32 = 0;
    let mut new_ln: u32 = 0;

    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(file) = current.take() {
                files.push(file);
            }
            let path = rest
                .split_once(" b/")
                .map(|(_, b)| b.to_string())
                .unwrap_or_else(|| rest.to_string());
            let status = status_map
                .get(&path)
                .copied()
                .unwrap_or(DiffFileStatus::Modified);
            current = Some(DiffFile {
                path,
                status,
                additions: 0,
                deletions: 0,
                lines: Vec::new(),
            });
            continue;
        }

        let Some(file) = current.as_mut() else {
            continue;
        };

        if line.starts_with("new file mode") {
            file.status = DiffFileStatus::Added;
            continue;
        }
        if line.starts_with("deleted file mode") {
            file.status = DiffFileStatus::Deleted;
            continue;
        }
        if line.starts_with("rename to ") {
            file.status = DiffFileStatus::Renamed;
            continue;
        }
        if line.starts_with("index ")
            || line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with("old mode")
            || line.starts_with("new mode")
            || line.starts_with("similarity index")
            || line.starts_with("rename from ")
        {
            continue;
        }

        if line.starts_with("@@ ") {
            if let Some((o, n)) = parse_hunk_starts(line) {
                old_ln = o;
                new_ln = n;
            }
            file.lines.push(DiffLine {
                kind: DiffLineKind::HunkHeader,
                old_line: None,
                new_line: None,
                text: line.to_string(),
            });
        } else if let Some(added) = line.strip_prefix('+') {
            file.additions += 1;
            file.lines.push(DiffLine {
                kind: DiffLineKind::Added,
                old_line: None,
                new_line: Some(new_ln),
                text: added.to_string(),
            });
            new_ln = new_ln.saturating_add(1);
        } else if let Some(removed) = line.strip_prefix('-') {
            file.deletions += 1;
            file.lines.push(DiffLine {
                kind: DiffLineKind::Removed,
                old_line: Some(old_ln),
                new_line: None,
                text: removed.to_string(),
            });
            old_ln = old_ln.saturating_add(1);
        } else if let Some(ctx) = line.strip_prefix(' ') {
            file.lines.push(DiffLine {
                kind: DiffLineKind::Context,
                old_line: Some(old_ln),
                new_line: Some(new_ln),
                text: ctx.to_string(),
            });
            old_ln = old_ln.saturating_add(1);
            new_ln = new_ln.saturating_add(1);
        } else if line.starts_with("Binary files") || line.starts_with("\\ No newline") {
            file.lines.push(DiffLine {
                kind: DiffLineKind::Meta,
                old_line: None,
                new_line: None,
                text: line.to_string(),
            });
        }
    }

    if let Some(file) = current {
        files.push(file);
    }
    files
}

fn parse_hunk_starts(header: &str) -> Option<(u32, u32)> {
    // Format: @@ -old_start[,old_count] +new_start[,new_count] @@ ...
    let rest = header.strip_prefix("@@ -")?;
    let (old_part, after_old) = rest.split_once(" +")?;
    let (new_part, _) = after_old.split_once(" @@")?;
    let old_start = old_part.split(',').next()?.parse::<u32>().ok()?;
    let new_start = new_part.split(',').next()?.parse::<u32>().ok()?;
    Some((old_start, new_start))
}

fn git_repo_root(dir: &Path) -> Option<PathBuf> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let trimmed = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

fn git_current_branch(repo_root: &Path) -> Option<String> {
    let out = Command::new("git")
        .current_dir(repo_root)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let trimmed = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn git_status_entries(repo_root: &Path) -> Vec<(char, char, String)> {
    let mut entries = Vec::new();
    let Ok(out) = Command::new("git")
        .current_dir(repo_root)
        .args(["status", "--porcelain=v1", "-uall"])
        .output()
    else {
        return entries;
    };
    if !out.status.success() {
        return entries;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let mut chars = line.chars();
        let (Some(x), Some(y), Some(_sep)) = (chars.next(), chars.next(), chars.next()) else {
            continue;
        };
        let raw_path = chars.as_str().trim();
        if raw_path.is_empty() {
            continue;
        }
        let path = raw_path
            .rsplit_once(" -> ")
            .map(|(_, dest)| dest)
            .unwrap_or(raw_path)
            .trim_matches('"')
            .to_string();
        entries.push((x, y, path));
    }
    entries
}

fn build_status_map_for_scope(
    entries: &[(char, char, String)],
    scope: DiffScope,
) -> HashMap<String, DiffFileStatus> {
    let mut map = HashMap::new();
    for (x, y, path) in entries {
        let status = match scope {
            DiffScope::All => {
                if *x == '?' && *y == '?' {
                    Some(DiffFileStatus::Untracked)
                } else if *x == 'A' || *y == 'A' {
                    Some(DiffFileStatus::Added)
                } else if *x == 'D' || *y == 'D' {
                    Some(DiffFileStatus::Deleted)
                } else if *x == 'R' || *y == 'R' {
                    Some(DiffFileStatus::Renamed)
                } else {
                    Some(DiffFileStatus::Modified)
                }
            }
            DiffScope::Staged => match *x {
                ' ' | '?' => None,
                'A' => Some(DiffFileStatus::Added),
                'D' => Some(DiffFileStatus::Deleted),
                'R' => Some(DiffFileStatus::Renamed),
                _ => Some(DiffFileStatus::Modified),
            },
            DiffScope::Unstaged => match (*x, *y) {
                ('?', '?') => Some(DiffFileStatus::Untracked),
                (_, ' ') => None,
                (_, 'A') => Some(DiffFileStatus::Added),
                (_, 'D') => Some(DiffFileStatus::Deleted),
                (_, 'R') => Some(DiffFileStatus::Renamed),
                _ => Some(DiffFileStatus::Modified),
            },
        };
        if let Some(st) = status {
            map.insert(path.clone(), st);
        }
    }
    map
}

fn git_status_map(repo_root: &Path) -> HashMap<String, DiffFileStatus> {
    let entries = git_status_entries(repo_root);
    build_status_map_for_scope(&entries, DiffScope::All)
}

/// Lists active git worktrees for the repository containing `dir`.
pub fn list_worktrees(dir: &Path) -> Result<Vec<GitWorktreeInfo>> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["worktree", "list", "--porcelain"])
        .output()
        .context("failed to run git worktree list")?;
    if !out.status.success() {
        bail!(
            "git worktree list failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }

    let text = String::from_utf8_lossy(&out.stdout);
    let mut list = Vec::new();
    let mut path: Option<PathBuf> = None;
    let mut head = String::new();
    let mut branch: Option<String> = None;

    for line in text.lines() {
        if line.is_empty() {
            if let Some(p) = path.take() {
                let is_main = list.is_empty();
                let dirty_files = git_status_map(&p).len();
                list.push(GitWorktreeInfo {
                    path: p,
                    branch: branch.take(),
                    head: std::mem::take(&mut head),
                    is_main,
                    dirty_files,
                });
            }
            continue;
        }
        if let Some(p) = line.strip_prefix("worktree ") {
            path = Some(PathBuf::from(p));
        } else if let Some(h) = line.strip_prefix("HEAD ") {
            head = h.chars().take(7).collect();
        } else if let Some(b) = line.strip_prefix("branch refs/heads/") {
            branch = Some(b.to_string());
        }
    }
    if let Some(p) = path {
        let is_main = list.is_empty();
        let dirty_files = git_status_map(&p).len();
        list.push(GitWorktreeInfo {
            path: p,
            branch,
            head,
            is_main,
            dirty_files,
        });
    }
    Ok(list)
}

/// Removes an isolated Git worktree directory and unregisters it from the repository.
pub fn remove_git_worktree(repo_dir: &Path, worktree_path: &Path, force: bool) -> Result<()> {
    let repo_root = git_repo_root(repo_dir)
        .ok_or_else(|| anyhow::anyhow!("{} is not inside a Git repository", repo_dir.display()))?;
    let mut cmd = Command::new("git");
    cmd.current_dir(&repo_root).arg("worktree").arg("remove");
    if force {
        cmd.arg("--force");
    }
    cmd.arg("--").arg(worktree_path);
    let out = cmd.output().context("failed to run git worktree remove")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// Creates a new isolated Git worktree for `branch_name` at `worktree_path` (creating the branch
/// if it doesn't exist yet, or checking out the existing branch).
pub fn create_git_worktree(
    repo_dir: &Path,
    branch_name: &str,
    worktree_path: &Path,
) -> Result<PathBuf> {
    let branch = branch_name.trim();
    if branch.is_empty() {
        bail!("Branch name cannot be empty");
    }
    if branch.starts_with('-') {
        bail!("Branch name cannot start with '-'");
    }
    let repo_root = git_repo_root(repo_dir)
        .ok_or_else(|| anyhow::anyhow!("{} is not inside a Git repository", repo_dir.display()))?;

    if let Some(parent) = worktree_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create parent dir {}", parent.display()))?;
    }

    // Check if branch already exists locally
    let branch_exists = Command::new("git")
        .current_dir(&repo_root)
        .args(["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    let out = if branch_exists {
        Command::new("git")
            .current_dir(&repo_root)
            .arg("worktree")
            .arg("add")
            .arg(worktree_path)
            .arg(branch)
            .output()
            .context("failed to run git worktree add")?
    } else {
        Command::new("git")
            .current_dir(&repo_root)
            .arg("worktree")
            .arg("add")
            .arg("-b")
            .arg(branch)
            .arg(worktree_path)
            .output()
            .context("failed to run git worktree add -b")?
    };

    if !out.status.success() {
        bail!(
            "{}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }

    Ok(worktree_path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempGitRepo {
        dir: PathBuf,
    }

    impl TempGitRepo {
        fn new(prefix: &str) -> Self {
            let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "term-emu-{prefix}-{}-{n}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp repo dir");
            run_git(&dir, &["init", "-b", "main"]);
            run_git(&dir, &["config", "user.email", "test@example.com"]);
            run_git(&dir, &["config", "user.name", "Test User"]);
            Self { dir }
        }
    }

    impl Drop for TempGitRepo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn run_git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn diff_scope_separates_staged_unstaged_and_untracked() {
        let repo = TempGitRepo::new("diff-scope");
        fs::write(repo.dir.join("tracked.txt"), "line1\nline2\n").expect("write tracked");
        run_git(&repo.dir, &["add", "--", "tracked.txt"]);
        run_git(&repo.dir, &["commit", "-m", "initial"]);

        // Stage a modification to tracked.txt
        fs::write(repo.dir.join("tracked.txt"), "line1\nstaged_line\nline2\n")
            .expect("write staged");
        run_git(&repo.dir, &["add", "--", "tracked.txt"]);

        // Add an unstaged modification on top + an untracked file
        fs::write(
            repo.dir.join("tracked.txt"),
            "line1\nstaged_line\nline2\nunstaged_line\n",
        )
        .expect("write unstaged");
        fs::write(repo.dir.join("new_untracked.txt"), "hello untracked\n")
            .expect("write untracked");

        let staged = collect_git_diff_scoped(&repo.dir, DiffScope::Staged);
        assert!(staged.error.is_none());
        assert_eq!(staged.files.len(), 1);
        assert_eq!(staged.files[0].path, "tracked.txt");
        assert!(staged.files[0].lines.iter().any(|l| l.text == "staged_line"));
        assert!(!staged.files[0].lines.iter().any(|l| l.text == "unstaged_line"));

        let unstaged = collect_git_diff_scoped(&repo.dir, DiffScope::Unstaged);
        assert!(unstaged.error.is_none());
        assert_eq!(unstaged.files.len(), 2);
        let tracked_unstaged = unstaged
            .files
            .iter()
            .find(|f| f.path == "tracked.txt")
            .expect("tracked in unstaged");
        assert!(tracked_unstaged.lines.iter().any(|l| l.text == "unstaged_line"));
        let untracked_file = unstaged
            .files
            .iter()
            .find(|f| f.path == "new_untracked.txt")
            .expect("untracked in unstaged");
        assert_eq!(untracked_file.status, DiffFileStatus::Untracked);

        let all = collect_git_diff_scoped(&repo.dir, DiffScope::All);
        assert_eq!(all, collect_git_diff(&repo.dir));
        assert_eq!(all.files.len(), 2);
        let tracked_all = all
            .files
            .iter()
            .find(|f| f.path == "tracked.txt")
            .expect("tracked in all");
        assert!(tracked_all.lines.iter().any(|l| l.text == "staged_line"));
        assert!(tracked_all.lines.iter().any(|l| l.text == "unstaged_line"));
    }

    #[test]
    fn git_diff_snapshot_partial_eq_detects_no_op_vs_changes() {
        let repo = TempGitRepo::new("diff-eq");
        fs::write(repo.dir.join("a.rs"), "fn a() {}\n").expect("write a");
        run_git(&repo.dir, &["add", "--", "a.rs"]);
        run_git(&repo.dir, &["commit", "-m", "init"]);

        fs::write(repo.dir.join("a.rs"), "fn a() { let x = 1; }\n").expect("modify a");
        let snap1 = collect_git_diff_scoped(&repo.dir, DiffScope::All);
        let snap2 = collect_git_diff_scoped(&repo.dir, DiffScope::All);
        assert_eq!(snap1, snap2);

        fs::write(repo.dir.join("a.rs"), "fn a() { let x = 2; }\n").expect("modify a again");
        let snap3 = collect_git_diff_scoped(&repo.dir, DiffScope::All);
        assert_ne!(snap1, snap3);
    }

    #[test]
    fn diff_scope_labels_are_stable() {
        assert_eq!(DiffScope::All.label(), "All");
        assert_eq!(DiffScope::Staged.label(), "Staged");
        assert_eq!(DiffScope::Unstaged.label(), "Unstaged");
    }

    #[test]
    fn create_worktree_rejects_dash_prefixed_branch_and_remove_uses_double_dash() {
        let repo = TempGitRepo::new("wt-guard");
        fs::write(repo.dir.join("README.md"), "hello\n").expect("write readme");
        run_git(&repo.dir, &["add", "--", "README.md"]);
        run_git(&repo.dir, &["commit", "-m", "init"]);

        let wt_dir = repo.dir.join(".worktrees").join("dash-branch");
        assert!(create_git_worktree(&repo.dir, "-flag", &wt_dir).is_err());
        assert!(create_git_worktree(&repo.dir, "--orphan", &wt_dir).is_err());

        let ok_dir = repo.dir.join(".worktrees").join("feat-safe");
        let created = create_git_worktree(&repo.dir, "feat/safe", &ok_dir).expect("create wt");
        assert!(created.is_dir());

        remove_git_worktree(&repo.dir, &created, false).expect("remove wt");
        assert!(!created.exists());
    }

    #[test]
    fn collect_git_diff_bounds_large_untracked_file_reads() {
        let repo = TempGitRepo::new("large-untracked");
        fs::write(repo.dir.join("base.txt"), "base\n").expect("write base");
        run_git(&repo.dir, &["add", "--", "base.txt"]);
        run_git(&repo.dir, &["commit", "-m", "init"]);

        // Write >300 KiB of multibyte UTF-8 text into an untracked file.
        let chunk = "café line content 0123456789\n";
        let mut payload = String::with_capacity(320 * 1024);
        while payload.len() < 320 * 1024 {
            payload.push_str(chunk);
        }
        fs::write(repo.dir.join("huge.txt"), &payload).expect("write huge");

        let snap = collect_git_diff_scoped(&repo.dir, DiffScope::Unstaged);
        let huge = snap
            .files
            .iter()
            .find(|f| f.path == "huge.txt")
            .expect("huge.txt in diff");
        assert_eq!(huge.status, DiffFileStatus::Untracked);
        assert_eq!(huge.additions, 400);
    }
}

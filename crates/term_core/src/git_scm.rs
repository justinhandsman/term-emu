use anyhow::{Context, Result, anyhow};
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScmFileEntry {
    pub path: String,
    pub status_code: String,
    pub staged: bool,
    pub untracked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitScmStatus {
    pub branch: String,
    pub ahead: usize,
    pub behind: usize,
    pub total_additions: usize,
    pub total_deletions: usize,
    pub staged: Vec<ScmFileEntry>,
    pub unstaged: Vec<ScmFileEntry>,
    pub untracked: Vec<ScmFileEntry>,
}

impl GitScmStatus {
    pub fn total_changed_files(&self) -> usize {
        self.staged.len() + self.unstaged.len() + self.untracked.len()
    }
}

/// Fast working-tree status + ahead/behind + `+add -del` summary for the Source Control Rail
/// and Titlebar diff stat pill.
pub fn collect_scm_status(repo_root: &Path) -> GitScmStatus {
    let mut status = GitScmStatus::default();

    // Branch + ahead/behind + porcelain v1 entries
    let Ok(out) = Command::new("git")
        .args(["status", "--porcelain=v1", "-b", "-uall"])
        .current_dir(repo_root)
        .output()
    else {
        return status;
    };
    if !out.status.success() {
        return status;
    }

    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(branch_line) = line.strip_prefix("## ") {
            let (branch_part, rest) = branch_line
                .split_once("...")
                .map(|(b, r)| (b, Some(r)))
                .unwrap_or((branch_line, None));
            let trimmed_branch = branch_part.trim();
            status.branch = trimmed_branch
                .strip_prefix("No commits yet on ")
                .or_else(|| trimmed_branch.strip_prefix("Initial commit on "))
                .unwrap_or(trimmed_branch)
                .to_string();
            if let Some(tracking) = rest
                && let Some(bracket_start) = tracking.find('[')
                && let Some(after_open) = tracking.get(bracket_start + 1..)
                && let Some(bracket_end) = after_open.find(']')
                && let Some(inner) = after_open.get(..bracket_end)
            {
                for part in inner.split(',') {
                    let p = part.trim();
                    if let Some(n) = p.strip_prefix("ahead ") {
                        status.ahead = n.trim().parse().unwrap_or(0);
                    } else if let Some(n) = p.strip_prefix("behind ") {
                        status.behind = n.trim().parse().unwrap_or(0);
                    }
                }
            }
            continue;
        }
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
        if x == '?' && y == '?' {
            status.untracked.push(ScmFileEntry {
                path,
                status_code: "U".to_string(),
                staged: false,
                untracked: true,
            });
            continue;
        }
        if x != ' ' {
            status.staged.push(ScmFileEntry {
                path: path.clone(),
                status_code: x.to_string(),
                staged: true,
                untracked: false,
            });
        }
        if y != ' ' {
            status.unstaged.push(ScmFileEntry {
                path,
                status_code: y.to_string(),
                staged: false,
                untracked: false,
            });
        }
    }

    // Aggregate additions/deletions across staged + unstaged via `--numstat`
    for args in [&["diff", "--numstat"][..], &["diff", "--cached", "--numstat"][..]] {
        if let Ok(diff_out) = Command::new("git")
            .args(args)
            .current_dir(repo_root)
            .output()
            && diff_out.status.success()
        {
            for line in String::from_utf8_lossy(&diff_out.stdout).lines() {
                let mut cols = line.split('\t');
                if let (Some(add_s), Some(del_s)) = (cols.next(), cols.next()) {
                    status.total_additions += add_s.trim().parse::<usize>().unwrap_or(0);
                    status.total_deletions += del_s.trim().parse::<usize>().unwrap_or(0);
                }
            }
        }
    }

    status
}

fn run_git_checked(repo_root: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(repo_root)
        .output()
        .with_context(|| format!("failed to run git {}", args.join(" ")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(anyhow!(if stderr.is_empty() {
            format!("git {} failed", args.join(" "))
        } else {
            stderr
        }));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Builds the safe `git add` argument vector with `--` separating flags from file paths.
pub fn git_stage_file_args(path: &str) -> [&str; 3] {
    ["add", "--", path]
}

/// Builds the safe `git reset HEAD` argument vector with `--` separating flags from file paths.
pub fn git_unstage_file_args(path: &str) -> [&str; 4] {
    ["reset", "HEAD", "--", path]
}

/// Builds the safe unborn-HEAD unstage argument vector with `--` separating flags from file paths.
pub fn git_unstage_unborn_file_args(path: &str) -> [&str; 4] {
    ["rm", "--cached", "--", path]
}

/// Builds the safe `git checkout` discard argument vector with `--` separating flags from file paths.
pub fn git_discard_file_args(path: &str) -> [&str; 3] {
    ["checkout", "--", path]
}

fn has_valid_head(repo_root: &Path) -> bool {
    Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", "HEAD"])
        .current_dir(repo_root)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn git_stage_file(repo_root: &Path, path: &str) -> Result<()> {
    let args = git_stage_file_args(path);
    run_git_checked(repo_root, &args)?;
    Ok(())
}

pub fn git_unstage_file(repo_root: &Path, path: &str) -> Result<()> {
    if has_valid_head(repo_root) {
        let args = git_unstage_file_args(path);
        run_git_checked(repo_root, &args)?;
    } else {
        let args = git_unstage_unborn_file_args(path);
        run_git_checked(repo_root, &args)?;
    }
    Ok(())
}

pub fn git_stage_all(repo_root: &Path) -> Result<()> {
    run_git_checked(repo_root, &["add", "-A"])?;
    Ok(())
}

pub fn git_unstage_all(repo_root: &Path) -> Result<()> {
    if has_valid_head(repo_root) {
        run_git_checked(repo_root, &["reset", "HEAD"])?;
    } else {
        run_git_checked(repo_root, &["rm", "--cached", "-r", "--", "."])?;
    }
    Ok(())
}

pub fn git_discard_file(repo_root: &Path, path: &str, untracked: bool) -> Result<()> {
    if path.trim().is_empty() {
        return Err(anyhow!("Cannot discard an empty path"));
    }
    if untracked {
        let rel = Path::new(path);
        if rel.is_absolute() {
            return Err(anyhow!("Refusing to discard path outside repository: {path}"));
        }
        let mut has_normal = false;
        for comp in rel.components() {
            match comp {
                std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_) => {
                    return Err(anyhow!("Refusing to discard path outside repository: {path}"));
                }
                std::path::Component::Normal(_) => {
                    has_normal = true;
                }
                std::path::Component::CurDir => {}
            }
        }
        if !has_normal {
            return Err(anyhow!("Refusing to discard repository root path: {path}"));
        }
        crate::files::delete_entry_in(repo_root, &repo_root.join(rel))?;
    } else {
        let args = git_discard_file_args(path);
        run_git_checked(repo_root, &args)?;
    }
    Ok(())
}

pub fn git_commit(repo_root: &Path, message: &str, amend: bool) -> Result<String> {
    let clean = message.trim();
    if clean.is_empty() {
        return Err(anyhow!("Commit message cannot be empty"));
    }
    if amend {
        run_git_checked(repo_root, &["commit", "--amend", "-m", clean])
    } else {
        run_git_checked(repo_root, &["commit", "-m", clean])
    }
}

pub fn git_push(repo_root: &Path) -> Result<String> {
    run_git_checked(repo_root, &["push"])
}

pub fn git_pull(repo_root: &Path) -> Result<String> {
    run_git_checked(repo_root, &["pull", "--ff-only"])
}

/// Generates a clean conventional-commit suggestion from staged (or unstaged) file paths.
pub fn suggest_commit_message(status: &GitScmStatus) -> String {
    let files: Vec<&ScmFileEntry> = if !status.staged.is_empty() {
        status.staged.iter().collect()
    } else {
        status
            .unstaged
            .iter()
            .chain(status.untracked.iter())
            .collect()
    };
    if files.is_empty() {
        return "chore: update workspace".to_string();
    }

    let all_tests = files
        .iter()
        .all(|f| f.path.contains("test") || f.path.ends_with("_test.rs"));
    let all_docs = files
        .iter()
        .all(|f| f.path.ends_with(".md") || f.path.contains("docs/"));
    let all_new = files.iter().all(|f| f.status_code == "A" || f.untracked);

    let prefix = if all_tests {
        "test"
    } else if all_docs {
        "docs"
    } else if all_new {
        "feat"
    } else {
        "chore"
    };

    let scope = files
        .first()
        .and_then(|f| {
            let parts: Vec<&str> = f.path.split('/').collect();
            if parts.len() >= 2 && parts[0] == "crates" {
                Some(parts[1])
            } else if parts.len() >= 2 {
                Some(parts[0])
            } else {
                None
            }
        })
        .unwrap_or("workspace");

    if files.len() == 1 {
        let name = Path::new(&files[0].path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&files[0].path);
        format!("{prefix}({scope}): update {name}")
    } else {
        format!(
            "{prefix}({scope}): update {} files (+{} -{})",
            files.len(),
            status.total_additions,
            status.total_deletions
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempGitRepo {
        dir: PathBuf,
    }

    impl TempGitRepo {
        fn new(prefix: &str) -> Self {
            let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "term-emu-scm-{prefix}-{}-{n}",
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
    fn file_git_args_always_include_double_dash_separator() {
        let tricky = "--force";
        let stage = git_stage_file_args(tricky);
        assert_eq!(stage, ["add", "--", "--force"]);

        let unstage = git_unstage_file_args(tricky);
        assert_eq!(unstage, ["reset", "HEAD", "--", "--force"]);

        let unstage_unborn = git_unstage_unborn_file_args(tricky);
        assert_eq!(unstage_unborn, ["rm", "--cached", "--", "--force"]);

        let discard = git_discard_file_args(tricky);
        assert_eq!(discard, ["checkout", "--", "--force"]);
    }

    #[test]
    fn dash_prefixed_filename_stages_unstages_and_discards_safely() {
        let repo = TempGitRepo::new("dash-file");
        let name = "-flag-like.txt";
        fs::write(repo.dir.join(name), "v1\n").expect("write v1");

        // Stage and unstage before first commit (unborn HEAD)
        git_stage_file(&repo.dir, name).expect("stage unborn");
        let st = collect_scm_status(&repo.dir);
        assert_eq!(st.branch, "main");
        assert_eq!(st.staged.len(), 1);
        assert_eq!(st.staged[0].path, name);

        git_unstage_file(&repo.dir, name).expect("unstage unborn");
        let st = collect_scm_status(&repo.dir);
        assert!(st.staged.is_empty());
        assert_eq!(st.untracked.len(), 1);

        // Commit, modify, stage, unstage, discard
        git_stage_file(&repo.dir, name).expect("stage");
        git_commit(&repo.dir, "feat: add dash file", false).expect("commit");

        fs::write(repo.dir.join(name), "v2\n").expect("write v2");
        git_stage_file(&repo.dir, name).expect("stage v2");
        git_unstage_file(&repo.dir, name).expect("unstage v2");
        let st = collect_scm_status(&repo.dir);
        assert!(st.staged.is_empty());
        assert_eq!(st.unstaged.len(), 1);

        git_discard_file(&repo.dir, name, false).expect("discard v2");
        assert_eq!(fs::read_to_string(repo.dir.join(name)).expect("read"), "v1\n");
    }

    #[test]
    fn discard_rejects_parent_dir_traversal_for_untracked() {
        let repo = TempGitRepo::new("traversal");
        let res = git_discard_file(&repo.dir, "../escape.txt", true);
        assert!(res.is_err());
    }

    #[test]
    fn discard_rejects_current_dir_for_untracked() {
        let repo = TempGitRepo::new("dot-reject");
        fs::write(repo.dir.join("keep.txt"), "keep\n").expect("write keep");

        assert!(git_discard_file(&repo.dir, ".", true).is_err());
        assert!(git_discard_file(&repo.dir, "./.", true).is_err());
        assert!(repo.dir.exists());
        assert!(repo.dir.join("keep.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn discard_untracked_symlink_to_dir_removes_only_symlink() {
        let repo = TempGitRepo::new("symlink-dir");
        let outside = TempGitRepo::new("symlink-target");
        let sentinel = outside.dir.join("important.txt");
        fs::write(&sentinel, "do not delete\n").expect("write sentinel");

        let link_path = repo.dir.join("linked_dir");
        std::os::unix::fs::symlink(&outside.dir, &link_path).expect("create dir symlink");

        git_discard_file(&repo.dir, "linked_dir", true).expect("discard symlink");
        assert!(fs::symlink_metadata(&link_path).is_err());
        assert!(outside.dir.is_dir());
        assert!(sentinel.is_file());
    }

    #[cfg(unix)]
    #[test]
    fn discard_broken_untracked_symlink_succeeds() {
        let repo = TempGitRepo::new("broken-symlink");
        let link_path = repo.dir.join("dangling_link");
        std::os::unix::fs::symlink(repo.dir.join("does-not-exist"), &link_path)
            .expect("create broken symlink");
        assert!(fs::symlink_metadata(&link_path).is_ok());

        git_discard_file(&repo.dir, "dangling_link", true).expect("discard broken symlink");
        assert!(fs::symlink_metadata(&link_path).is_err());
    }

    #[test]
    fn scm_status_partial_eq_detects_idle_vs_changed() {
        let repo = TempGitRepo::new("eq");
        fs::write(repo.dir.join("hello.rs"), "fn main() {}\n").expect("write");
        let s1 = collect_scm_status(&repo.dir);
        let s2 = collect_scm_status(&repo.dir);
        assert_eq!(s1, s2);

        git_stage_file(&repo.dir, "hello.rs").expect("stage");
        let s3 = collect_scm_status(&repo.dir);
        assert_ne!(s1, s3);
    }

    #[test]
    fn commit_rejects_empty_message() {
        let repo = TempGitRepo::new("empty-commit");
        assert!(git_commit(&repo.dir, "   \n\t ", false).is_err());
    }
}

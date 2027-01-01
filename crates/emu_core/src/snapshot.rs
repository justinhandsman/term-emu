//! `opencode`-inspired Git shadow-repo snapshot engine (`/undo`, `/redo`).
//!
//! Stores snapshots inside an isolated bare Git directory (`~/.emu/snapshots/<repo-hash>.git`)
//! using a private `GIT_INDEX_FILE`, so it **never** mutates the user's `.git/index`, branches,
//! stashes, or commit history — even on dirty working trees.

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotChange {
    pub status: char,
    pub path: String,
}

#[derive(Debug, Clone)]
pub struct GitShadowSnapshotter {
    work_tree: PathBuf,
    shadow_git_dir: PathBuf,
}

impl GitShadowSnapshotter {
    /// Initializes a shadow snapshot repo for `work_tree`. Returns `Ok(None)` if `git` is unavailable.
    pub fn for_workspace(work_tree: &Path) -> Result<Self> {
        let canonical = std::fs::canonicalize(work_tree).unwrap_or_else(|_| work_tree.to_path_buf());
        let mut hasher = Sha256::new();
        hasher.update(canonical.to_string_lossy().as_bytes());
        let digest = hex::encode(&hasher.finalize()[..12]);
        let base = dirs::home_dir()
            .map(|h| h.join(".emu").join("snapshots"))
            .unwrap_or_else(|| PathBuf::from("/tmp/emu-snapshots"));
        Self::with_shadow_dir(canonical, base.join(format!("{digest}.git")))
    }

    pub fn with_shadow_dir(work_tree: PathBuf, shadow_git_dir: PathBuf) -> Result<Self> {
        if !shadow_git_dir.join("HEAD").exists() {
            std::fs::create_dir_all(&shadow_git_dir)?;
            let out = Command::new("git")
                .args(["init", "--bare"])
                .arg(&shadow_git_dir)
                .output()
                .context("initializing shadow git snapshot repo")?;
            if !out.status.success() {
                bail!(
                    "git init --bare failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
            // Prevent nested `.git` directory from ever being staged into shadow tree
            let exclude_dir = shadow_git_dir.join("info");
            let _ = std::fs::create_dir_all(&exclude_dir);
            let _ = std::fs::write(
                exclude_dir.join("exclude"),
                ".git/\ntarget/\nnode_modules/\n.worktrees/\n",
            );
        }
        Ok(Self {
            work_tree,
            shadow_git_dir,
        })
    }

    fn git_cmd(&self) -> Command {
        let mut cmd = Command::new("git");
        cmd.env("GIT_DIR", &self.shadow_git_dir)
            .env("GIT_WORK_TREE", &self.work_tree)
            .env("GIT_INDEX_FILE", self.shadow_git_dir.join("shadow.index"))
            .current_dir(&self.work_tree);
        cmd
    }

    /// Captures the current workspace state as an immutable Git tree OID without touching user `.git`.
    pub fn capture_tree(&self) -> Result<String> {
        let add = self
            .git_cmd()
            .args(["add", "-A", "--", "."])
            .output()
            .context("shadow git add")?;
        if !add.status.success() {
            bail!(
                "shadow git add failed: {}",
                String::from_utf8_lossy(&add.stderr).trim()
            );
        }
        let write = self
            .git_cmd()
            .arg("write-tree")
            .output()
            .context("shadow git write-tree")?;
        if !write.status.success() {
            bail!(
                "shadow git write-tree failed: {}",
                String::from_utf8_lossy(&write.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&write.stdout).trim().to_string())
    }

    /// Lists changed paths between two snapshot tree OIDs.
    pub fn diff_changes(&self, from_oid: &str, to_oid: &str) -> Result<Vec<SnapshotChange>> {
        let out = self
            .git_cmd()
            .args(["diff-tree", "-r", "--name-status", from_oid, to_oid])
            .output()
            .context("shadow git diff-tree")?;
        if !out.status.success() {
            bail!(
                "shadow git diff-tree failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        let mut changes = Vec::new();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let mut parts = line.splitn(2, '\t');
            if let (Some(st), Some(path)) = (parts.next(), parts.next())
                && let Some(ch) = st.chars().next()
            {
                changes.push(SnapshotChange {
                    status: ch,
                    path: path.to_string(),
                });
            }
        }
        Ok(changes)
    }

    /// Restores all files that differ between `current_oid` and `target_oid` back to `target_oid`.
    /// Files created after `target_oid` are deleted; files modified/deleted are checked out cleanly.
    pub fn restore_tree(&self, target_oid: &str) -> Result<Vec<String>> {
        let current_oid = self.capture_tree()?;
        let changes = self.diff_changes(target_oid, &current_oid)?;
        if changes.is_empty() {
            return Ok(Vec::new());
        }

        let mut restored = Vec::new();
        let mut to_checkout = Vec::new();

        for ch in &changes {
            restored.push(ch.path.clone());
            if ch.status == 'A' {
                // File was added after target_oid -> remove it
                let full = self.work_tree.join(&ch.path);
                let _ = std::fs::remove_file(&full);
            } else {
                // Modified or deleted after target_oid -> restore from target_oid
                to_checkout.push(ch.path.clone());
            }
        }

        if !to_checkout.is_empty() {
            // Populate shadow index from target_oid, then checkout only affected paths
            let read_tree = self
                .git_cmd()
                .args(["read-tree", target_oid])
                .output()
                .context("shadow git read-tree")?;
            if !read_tree.status.success() {
                bail!(
                    "shadow git read-tree failed: {}",
                    String::from_utf8_lossy(&read_tree.stderr).trim()
                );
            }
            let mut cmd = self.git_cmd();
            cmd.args(["checkout-index", "-f", "--"]);
            for p in &to_checkout {
                cmd.arg(p);
            }
            let out = cmd.output().context("shadow git checkout-index")?;
            if !out.status.success() {
                bail!(
                    "shadow git checkout-index failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
        }

        Ok(restored)
    }
}

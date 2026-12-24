use crate::activity::now_unix_ms;
use anyhow::{Result, anyhow};
use std::path::Path;
use std::process::Command;

/// Lightweight non-destructive git snapshot captured right before an agent turn starts
/// so the user can Review, Keep, or Undo the agent's workspace edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnCheckpoint {
    pub id: String,
    pub created_ms: u64,
    pub head_sha: String,
    pub stash_ref: Option<String>,
}

/// Summary of workspace changes introduced since a `TurnCheckpoint`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CheckpointDiffSummary {
    pub changed_files: usize,
    pub additions: usize,
    pub deletions: usize,
}

/// Captures the current git HEAD + uncommitted tree via `git stash create` (does not modify working tree).
pub fn capture_turn_checkpoint(repo_root: &Path) -> Option<TurnCheckpoint> {
    let head_out = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(repo_root)
        .output()
        .ok()?;
    if !head_out.status.success() {
        return None;
    }
    let head_sha = String::from_utf8_lossy(&head_out.stdout).trim().to_string();
    if head_sha.is_empty() {
        return None;
    }

    let stash_out = Command::new("git")
        .args(["stash", "create"])
        .current_dir(repo_root)
        .output()
        .ok();
    let stash_ref = stash_out
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());

    Some(TurnCheckpoint {
        id: uuid::Uuid::new_v4().to_string(),
        created_ms: now_unix_ms(),
        head_sha,
        stash_ref,
    })
}

/// Measures changed files and line deltas relative to a captured `TurnCheckpoint`.
pub fn summarize_since_checkpoint(
    repo_root: &Path,
    checkpoint: &TurnCheckpoint,
) -> CheckpointDiffSummary {
    let base_ref = checkpoint
        .stash_ref
        .as_deref()
        .unwrap_or(&checkpoint.head_sha);
    let Ok(out) = Command::new("git")
        .args(["diff", "--numstat", base_ref])
        .current_dir(repo_root)
        .output()
    else {
        return CheckpointDiffSummary::default();
    };
    if !out.status.success() {
        return CheckpointDiffSummary::default();
    }

    let mut summary = CheckpointDiffSummary::default();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut cols = line.split('\t');
        if let (Some(a), Some(d)) = (cols.next(), cols.next()) {
            summary.changed_files += 1;
            summary.additions += a.trim().parse::<usize>().unwrap_or(0);
            summary.deletions += d.trim().parse::<usize>().unwrap_or(0);
        }
    }
    summary
}

/// Restores tracked files back to the captured checkpoint state.
pub fn restore_turn_checkpoint(repo_root: &Path, checkpoint: &TurnCheckpoint) -> Result<()> {
    let target_ref = checkpoint
        .stash_ref
        .as_deref()
        .unwrap_or(&checkpoint.head_sha);
    let out = Command::new("git")
        .args(["checkout", target_ref, "--", "."])
        .current_dir(repo_root)
        .output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(anyhow!("Failed to restore checkpoint: {err}"));
    }
    Ok(())
}

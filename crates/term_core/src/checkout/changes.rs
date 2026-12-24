use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::thread;

use anyhow::{Context, Result, ensure};

use crate::git_ops::parse_unified_diff;
use crate::{DiffFile, DiffFileStatus, GitDiffSnapshot};

use super::{Checkout, git, validate_checkout, validate_repository};

// Only run on the private copy: the index is temporary, but Git writes objects in this repo.
pub(super) fn snapshot(path: &Path) -> Result<String> {
    working_tree(path, None)
}

fn working_tree(path: &Path, baseline: Option<&str>) -> Result<String> {
    ensure!(
        baseline.is_none_or(|oid| is_oid(oid.as_bytes())),
        "Invalid checkout baseline tree"
    );
    let temporary = tempfile::tempdir_in(path.join(".git"))?;
    let index = temporary.path().join("index");
    let index_git = || {
        let mut cmd = worktree_git(path);
        cmd.env("GIT_INDEX_FILE", &index);
        cmd
    };

    // Keep baseline files tracked even if an agent later adds them to .gitignore.
    // Otherwise Git would report a deletion and Apply would remove the source file.
    run(
        index_git().args(["read-tree", baseline.unwrap_or("--empty")]),
        "Initializing checkout snapshot",
    )?;
    let tracked = run(
        git(path).args(["ls-files", "--stage", "-z"]),
        "Reading tracked checkout files",
    )?;
    if !tracked.stdout.is_empty() {
        feed_git(
            index_git().args(["update-index", "-z", "--index-info"]),
            &tracked.stdout,
            "Including tracked checkout files",
        )?;
    }
    reject_gitlinks(index_git())?;

    run(
        index_git().args(["add", "-A", "--"]),
        "Capturing checkout working files",
    )?;
    reject_gitlinks(index_git())?;
    oid_output(run(
        index_git().arg("write-tree"),
        "Writing checkout snapshot",
    )?)
}

/// Returns the changes from the checkout's initial working files and the tree reviewed.
pub fn checkout_diff(checkout: &Checkout) -> Result<(GitDiffSnapshot, String)> {
    let checkout = validate_checkout(checkout)?;
    let reviewed = working_tree(&checkout.path, Some(&checkout.baseline))?;
    let files = if reviewed == checkout.baseline {
        Vec::new()
    } else {
        display_files(&tree_diff(&checkout, &reviewed, false)?)?
    };
    let branch = git(&checkout.path)
        .args(["symbolic-ref", "--quiet", "--short", "HEAD"])
        .output()
        .context("Reading checkout branch")?;
    let branch = if branch.status.code() == Some(1) {
        None // Detached HEAD.
    } else {
        let branch = success(branch, "Reading checkout branch")?;
        Some(String::from_utf8_lossy(branch.stdout.trim_ascii_end()).into_owned())
    };
    Ok((
        GitDiffSnapshot {
            repo_root: checkout.path,
            branch,
            total_additions: files.iter().map(|file| file.additions).sum(),
            total_deletions: files.iter().map(|file| file.deletions).sum(),
            files,
            error: None,
        },
        reviewed,
    ))
}

/// Applies the reviewed changes to the source working files without staging them.
/// Returns an error if the checkout changed after review or the patch does not apply.
pub fn apply_checkout(checkout: &Checkout, reviewed: &str) -> Result<()> {
    let checkout = validate_checkout(checkout)?;
    let source = validate_repository(&checkout.source)?;
    ensure!(
        working_tree(&checkout.path, Some(&checkout.baseline))? == reviewed,
        "Checkout changed since it was reviewed; review it again before applying"
    );
    if reviewed == checkout.baseline {
        return Ok(());
    }
    let patch = tree_diff(&checkout, reviewed, true)?;
    if !patch.is_empty() {
        apply_patch(&source, &patch, true)?;
        apply_patch(&source, &patch, false)?;
    }
    Ok(())
}

fn tree_diff(checkout: &Checkout, tree: &str, binary: bool) -> Result<Vec<u8>> {
    let mut cmd = git(&checkout.path);
    cmd.args([
        "diff",
        "--patch",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-relative",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--unified=3",
        "--inter-hunk-context=0",
        "--find-renames",
    ]);
    if binary {
        cmd.args(["--binary", "--full-index"]);
    } else {
        cmd.args(["--raw", "-z", "--no-abbrev"]);
    }
    Ok(run(
        cmd.args([checkout.baseline.as_str(), tree, "--"]),
        "Diffing checkout trees",
    )?
    .stdout)
}

fn display_files(diff: &[u8]) -> Result<Vec<DiffFile>> {
    if diff.is_empty() {
        return Ok(Vec::new());
    }
    // Git emits NUL-terminated raw records, a NUL separator, then the patch. The
    // raw paths are unambiguous even when the patch headers are C-quoted or contain spaces.
    let separator = diff
        .windows(2)
        .position(|bytes| bytes == b"\0\0")
        .context("Missing checkout diff separator")?;
    let mut records = diff[..separator].split(|&byte| byte == 0);
    let patch = String::from_utf8_lossy(&diff[separator + 2..]);
    let mut files = parse_unified_diff(&patch, &HashMap::new());
    let mut remaining = files.iter_mut();
    while let Some(header) = records.next() {
        let kind = header
            .split(|&byte| byte == b' ')
            .nth(4)
            .and_then(|status| status.first().copied())
            .context("Missing checkout diff status")?;
        let mut path = records.next().context("Missing checkout diff path")?;
        if matches!(kind, b'R' | b'C') {
            path = records
                .next()
                .context("Missing checkout diff destination")?;
        }
        let file = remaining.next().context("Missing checkout diff hunk")?;
        file.path.clear();
        file.path.push_str(&String::from_utf8_lossy(path));
        if kind == b'T' {
            // Git renders a type change as a deletion followed by an addition.
            let added = remaining
                .next()
                .context("Missing checkout type-change hunk")?;
            file.status = DiffFileStatus::Modified;
            file.additions += added.additions;
            file.deletions += added.deletions;
            file.lines.append(&mut added.lines);
            added.path.clear();
        }
    }
    ensure!(remaining.next().is_none(), "Unexpected checkout diff hunks");
    files.retain(|file| !file.path.is_empty());
    Ok(files)
}

fn worktree_git(path: &Path) -> Command {
    let mut cmd = git(path);
    cmd.args([
        "-c",
        "core.filemode=true",
        "-c",
        "core.symlinks=true",
        "-c",
        "core.protectHFS=true",
        "-c",
        "core.protectNTFS=true",
    ]);
    cmd
}

fn apply_patch(source: &Path, patch: &[u8], check: bool) -> Result<()> {
    let operation = if check {
        "Checkout patch does not apply cleanly"
    } else {
        "Applying checkout patch"
    };
    let mut cmd = worktree_git(source);
    cmd.args([
        "-c",
        "apply.ignoreWhitespace=no",
        "apply",
        "--no-unsafe-paths",
        "--whitespace=nowarn",
        "-p1",
    ]);
    if check {
        cmd.arg("--check");
    }
    feed_git(cmd.arg("-"), patch, operation)
}

fn feed_git(cmd: &mut Command, bytes: &[u8], operation: &'static str) -> Result<()> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| operation)?;
    let mut stdin = child.stdin.take().expect("piped Git stdin");
    // Drain stderr while streaming stdin so large conflict reports cannot deadlock.
    thread::scope(|scope| {
        let input = scope.spawn(move || stdin.write_all(bytes));
        let output = child.wait_with_output().with_context(|| operation);
        let written = input.join().expect("Git stdin writer");
        success(output?, operation)?;
        written.context("Writing Git input")
    })
}

fn reject_gitlinks(mut cmd: Command) -> Result<()> {
    let indexed = run(
        cmd.args(["ls-files", "--stage", "-z"]),
        "Inspecting checkout snapshot entries",
    )?;
    ensure!(
        !indexed
            .stdout
            .split(|&b| b == 0)
            .any(|entry| entry.starts_with(b"160000 ")),
        "Checkout snapshots do not support Git submodules"
    );
    Ok(())
}

fn oid_output(output: Output) -> Result<String> {
    let oid = output.stdout.trim_ascii_end();
    ensure!(is_oid(oid), "Git did not return a valid object ID");
    Ok(std::str::from_utf8(oid)?.to_owned())
}

fn is_oid(oid: &[u8]) -> bool {
    matches!(oid.len(), 40 | 64) && oid.iter().all(u8::is_ascii_hexdigit)
}

fn run(cmd: &mut Command, operation: &str) -> Result<Output> {
    success(
        cmd.output().with_context(|| operation.to_owned())?,
        operation,
    )
}

fn success(output: Output, operation: &str) -> Result<Output> {
    ensure!(
        output.status.success(),
        "{operation}: {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim_end()
    );
    Ok(output)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    use super::super::{create_checkout, with_test_storage};
    use super::*;

    fn repo() -> Result<(tempfile::TempDir, PathBuf)> {
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("source");
        fs::create_dir(&source)?;
        run(
            git(&source).args(["init", "--quiet", "--template="]),
            "Initializing test repository",
        )?;
        Ok((temp, source))
    }

    fn commit(path: &Path, paths: &[&str]) -> Result<()> {
        run(
            git(path)
                .args([
                    "-c",
                    "user.name=Checkout Test",
                    "-c",
                    "user.email=test@example.invalid",
                ])
                .args(["commit", "--quiet", "-m", "Test fixture"])
                .args(paths),
            "Committing test files",
        )?;
        Ok(())
    }

    #[test]
    fn diff_and_apply_capture_changes_to_initial_working_files() -> Result<()> {
        let (temp, source) = repo()?;
        fs::write(source.join(".gitignore"), "cache/\n")?;
        fs::write(source.join("text"), "committed\n")?;
        fs::write(source.join("deleted"), "remove before creating checkout\n")?;
        fs::write(source.join("binary"), b"\0before\xff")?;
        run(git(&source).args(["add", "-A"]), "Staging test files")?;
        commit(&source, &[])?;
        run(git(&source).args(["rm", "deleted"]), "Staging deletion")?;
        fs::write(source.join("text"), "staged\n")?;
        run(git(&source).args(["add", "text"]), "Staging test edit")?;
        fs::write(source.join("text"), "working copy\n")?;
        fs::write(source.join("draft"), "initially untracked\n")?;
        fs::create_dir(source.join("cache"))?;
        fs::write(source.join("cache/ignored"), "source cache\n")?;
        let source_index = fs::read(source.join(".git/index"))?;

        with_test_storage(&temp.path().join("store"), || -> Result<()> {
            let checkout = create_checkout(&source, "working-files")?;
            let (initial, baseline) = checkout_diff(&checkout)?;
            assert!(initial.files.is_empty());
            apply_checkout(&checkout, &baseline)?;
            assert!(!checkout.path.join("deleted").exists());

            fs::write(checkout.path.join("text"), "committed in checkout\n")?;
            commit(&checkout.path, &["--only", "--", "text"])?;
            fs::write(checkout.path.join("draft"), "updated draft\n")?;
            fs::write(checkout.path.join("binary"), b"\0after\xfe")?;
            let untracked = "new b/\tfile.txt";
            fs::create_dir(checkout.path.join("new b"))?;
            fs::write(checkout.path.join(untracked), "new file\n")?;
            fs::write(checkout.path.join("cache/ignored"), "private cache\n")?;
            let private_index = fs::read(checkout.path.join(".git/index"))?;

            let (diff, reviewed) = checkout_diff(&checkout)?;
            assert_eq!(diff.total_additions, 3);
            assert_eq!(diff.total_deletions, 2);
            assert_eq!(
                diff.files
                    .iter()
                    .map(|file| (file.path.as_str(), file.status))
                    .collect::<Vec<_>>(),
                [
                    ("binary", DiffFileStatus::Modified),
                    ("draft", DiffFileStatus::Modified),
                    (untracked, DiffFileStatus::Added),
                    ("text", DiffFileStatus::Modified),
                ]
            );
            apply_checkout(&checkout, &reviewed)?;
            assert_eq!(fs::read(source.join(".git/index"))?, source_index);
            assert_eq!(fs::read(checkout.path.join(".git/index"))?, private_index);
            assert_eq!(fs::read(source.join("binary"))?.as_slice(), b"\0after\xfe");
            assert_eq!(
                fs::read_to_string(source.join("text"))?,
                "committed in checkout\n"
            );
            assert_eq!(fs::read_to_string(source.join("draft"))?, "updated draft\n");
            assert_eq!(fs::read_to_string(source.join(untracked))?, "new file\n");
            assert_eq!(
                fs::read_to_string(source.join("cache/ignored"))?,
                "source cache\n"
            );
            assert!(!source.join("deleted").exists());
            Ok(())
        })
    }

    #[test]
    fn new_ignore_rules_do_not_delete_existing_untracked_files() -> Result<()> {
        let (temp, source) = repo()?;
        fs::write(source.join("draft"), "keep me\n")?;
        with_test_storage(&temp.path().join("store"), || -> Result<()> {
            let checkout = create_checkout(&source, "ignore")?;
            fs::write(checkout.path.join(".gitignore"), "draft\n")?;
            let (diff, reviewed) = checkout_diff(&checkout)?;
            assert_eq!(diff.files.len(), 1);
            assert_eq!(diff.files[0].path, ".gitignore");
            apply_checkout(&checkout, &reviewed)?;
            assert_eq!(fs::read_to_string(source.join("draft"))?, "keep me\n");
            Ok(())
        })
    }

    #[test]
    fn apply_rejects_unreviewed_changes_and_conflicts_without_partial_writes() -> Result<()> {
        let (temp, source) = repo()?;
        // Exercise an unborn repository as well as conflicts with untracked source files.
        for name in ["a", "z"] {
            fs::write(source.join(name), "source\n")?;
        }
        with_test_storage(&temp.path().join("store"), || -> Result<()> {
            let checkout = create_checkout(&source, "conflicts")?;
            for name in ["a", "z"] {
                fs::write(checkout.path.join(name), "reviewed\n")?;
            }
            let (_, reviewed) = checkout_diff(&checkout)?;
            fs::write(checkout.path.join("z"), "unreviewed\n")?;
            let stale = apply_checkout(&checkout, &reviewed).unwrap_err();
            assert!(stale.to_string().contains("changed since it was reviewed"));
            assert_eq!(fs::read_to_string(source.join("a"))?, "source\n");
            assert_eq!(fs::read_to_string(source.join("z"))?, "source\n");

            fs::write(checkout.path.join("z"), "reviewed\n")?;
            fs::write(source.join("z"), "conflict\n")?;
            let conflict = apply_checkout(&checkout, &reviewed).unwrap_err();
            assert!(conflict.to_string().contains("does not apply cleanly"));
            assert_eq!(fs::read_to_string(source.join("a"))?, "source\n");
            assert_eq!(fs::read_to_string(source.join("z"))?, "conflict\n");
            assert!(!source.join(".git/index").exists());
            Ok(())
        })
    }

    #[test]
    fn apply_does_not_follow_a_source_symlink_outside_the_repository() -> Result<()> {
        let (temp, source) = repo()?;
        let outside = temp.path().join("outside");
        fs::create_dir(&outside)?;
        fs::write(outside.join("file"), "original\n")?;
        fs::create_dir(source.join("subdir"))?;
        fs::write(source.join("subdir/file"), "original\n")?;

        with_test_storage(&temp.path().join("store"), || -> Result<()> {
            let checkout = create_checkout(&source, "symlink")?;
            fs::write(checkout.path.join("subdir/file"), "reviewed\n")?;
            let (_, reviewed) = checkout_diff(&checkout)?;
            fs::remove_file(source.join("subdir/file"))?;
            fs::remove_dir(source.join("subdir"))?;
            symlink(&outside, source.join("subdir"))?;
            assert!(apply_checkout(&checkout, &reviewed).is_err());
            assert_eq!(fs::read_to_string(outside.join("file"))?, "original\n");
            Ok(())
        })
    }
}

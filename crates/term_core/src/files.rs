use anyhow::{Context, Result};
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

const MAX_VIEWER_BYTES: usize = 512 * 1024;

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
pub fn collect_git_modified_paths(root: &Path) -> HashSet<PathBuf> {
    let mut modified = HashSet::new();
    let Ok(output) = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["--no-optional-locks", "status", "--porcelain", "-uall"])
        .output()
    else {
        return modified;
    };
    if !output.status.success() {
        return modified;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines() {
        if line.len() < 4 {
            continue;
        }
        let raw_rel = line[3..].trim();
        let rel = raw_rel
            .split(" -> ")
            .last()
            .unwrap_or(raw_rel)
            .trim_matches('"');
        if rel.is_empty() {
            continue;
        }
        let full = root.join(rel);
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
        .args(["diff", "HEAD", "--no-color", "--unified=3"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .or_else(|| {
            Command::new("git")
                .arg("-C")
                .arg(root)
                .args(["diff", "--no-color", "--unified=3"])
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
        .args(["ls-files", "--others", "--exclude-standard"])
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
}

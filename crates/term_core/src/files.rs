use anyhow::{Context, Result};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const MAX_VIEWER_BYTES: usize = 512 * 1024;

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
        .args(["status", "--porcelain", "-uall"])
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
    let size_bytes = meta.len();
    let raw = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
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
}

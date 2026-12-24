use anyhow::{Context, Result, bail};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// A single directory entry displayed in the File Explorer tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub extension: Option<String>,
}

/// Safe preview payload returned for a selected file in the File Explorer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilePreview {
    Text {
        content: String,
        language: String,
        line_count: usize,
        truncated: bool,
        size_bytes: u64,
    },
    Binary {
        size_bytes: u64,
    },
}

/// Lists direct children of `dir`, sorting directories before files alphabetically.
pub fn list_directory(dir: &Path, show_hidden: bool) -> Result<Vec<FileEntry>> {
    let read = fs::read_dir(dir)
        .with_context(|| format!("failed to read directory {}", dir.display()))?;
    let mut entries = Vec::new();

    for item in read.flatten() {
        let name = item.file_name().to_string_lossy().to_string();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let path = item.path();
        let meta = item.metadata().ok();
        let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
        let size_bytes = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let extension = if is_dir {
            None
        } else {
            path.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
        };

        entries.push(FileEntry {
            path,
            name,
            is_dir,
            size_bytes,
            extension,
        });
    }

    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    Ok(entries)
}

/// Reads at most `max_bytes` from `path` using bounded I/O (`Read::take`),
/// detecting binary files cleanly without loading huge files into memory.
pub fn read_file_preview(path: &Path, max_bytes: usize) -> Result<FilePreview> {
    let meta = fs::metadata(path)
        .with_context(|| format!("failed to stat {}", path.display()))?;
    let size_bytes = meta.len();

    let file = File::open(path)
        .with_context(|| format!("failed to open {}", path.display()))?;
    let read_cap = max_bytes.saturating_add(1);
    let initial_cap = size_bytes.min(read_cap as u64) as usize;
    let mut raw = Vec::with_capacity(initial_cap);
    file.take(read_cap as u64)
        .read_to_end(&mut raw)
        .with_context(|| format!("failed to read {}", path.display()))?;

    let truncated = raw.len() > max_bytes || size_bytes > max_bytes as u64;
    let slice = if raw.len() > max_bytes {
        &raw[..max_bytes]
    } else {
        &raw[..]
    };

    // Heuristic: NUL byte in prefix indicates binary file.
    let probe_len = slice.len().min(4096);
    if slice[..probe_len].contains(&0) {
        return Ok(FilePreview::Binary { size_bytes });
    }

    // If truncated mid-UTF-8 character, drop the trailing incomplete sequence cleanly.
    let safe_slice = if truncated {
        match std::str::from_utf8(slice) {
            Ok(_) => slice,
            Err(err) if err.error_len().is_none() => &slice[..err.valid_up_to()],
            Err(_) => slice,
        }
    } else {
        slice
    };

    let content = String::from_utf8_lossy(safe_slice).into_owned();
    let line_count = content.lines().count().max(1);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    let language = language_for_extension(ext.as_deref()).to_string();

    Ok(FilePreview::Text {
        content,
        language,
        line_count,
        truncated,
        size_bytes,
    })
}

fn has_parent_dir_component(path: &Path) -> bool {
    path.components()
        .any(|component| matches!(component, Component::ParentDir))
}

fn validate_entry_name(name: &str) -> Result<&str> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        bail!("Entry name cannot be empty");
    }
    if trimmed == "." || trimmed == ".." {
        bail!("Invalid entry name '{trimmed}'");
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\0') {
        bail!("Entry name cannot contain path separators");
    }
    let mut comps = Path::new(trimmed).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => Ok(trimmed),
        _ => bail!("Invalid entry name '{trimmed}'"),
    }
}

fn canonicalize_root(root_dir: &Path) -> Result<PathBuf> {
    let canon = fs::canonicalize(root_dir)
        .with_context(|| format!("failed to resolve root directory {}", root_dir.display()))?;
    if !canon.is_dir() {
        bail!("Root path {} is not a directory", root_dir.display());
    }
    Ok(canon)
}

fn resolve_contained_dir(root_canon: &Path, dir: &Path) -> Result<PathBuf> {
    if has_parent_dir_component(dir) {
        bail!("Path traversal ('..') is not allowed");
    }
    let dir_canon = fs::canonicalize(dir)
        .with_context(|| format!("failed to resolve directory {}", dir.display()))?;
    if !dir_canon.starts_with(root_canon) {
        bail!(
            "Target directory {} is outside workspace root",
            dir.display()
        );
    }
    if !dir_canon.is_dir() {
        bail!("Target {} is not a directory", dir.display());
    }
    Ok(dir_canon)
}

/// Safely creates a new empty file named `name` inside `parent_dir`, enforcing
/// strict containment within `root_dir` and rejecting traversal or existing files.
pub fn create_file_in(root_dir: &Path, parent_dir: &Path, name: &str) -> Result<PathBuf> {
    let clean_name = validate_entry_name(name)?;
    let root_canon = canonicalize_root(root_dir)?;
    let parent_canon = resolve_contained_dir(&root_canon, parent_dir)?;
    let rel_parent = parent_canon
        .strip_prefix(&root_canon)
        .context("target directory escaped workspace root")?;

    let canon_target = parent_canon.join(clean_name);
    if !canon_target.starts_with(&root_canon) {
        bail!("Target file escapes workspace root");
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&canon_target)
        .with_context(|| format!("failed to create file '{clean_name}'"))?;

    Ok(root_dir.join(rel_parent).join(clean_name))
}

/// Safely creates a new directory named `name` inside `parent_dir`, enforcing
/// strict containment within `root_dir` and rejecting traversal or existing entries.
pub fn create_dir_in(root_dir: &Path, parent_dir: &Path, name: &str) -> Result<PathBuf> {
    let clean_name = validate_entry_name(name)?;
    let root_canon = canonicalize_root(root_dir)?;
    let parent_canon = resolve_contained_dir(&root_canon, parent_dir)?;
    let rel_parent = parent_canon
        .strip_prefix(&root_canon)
        .context("target directory escaped workspace root")?;

    let canon_target = parent_canon.join(clean_name);
    if !canon_target.starts_with(&root_canon) {
        bail!("Target directory escapes workspace root");
    }
    fs::create_dir(&canon_target)
        .with_context(|| format!("failed to create folder '{clean_name}'"))?;

    Ok(root_dir.join(rel_parent).join(clean_name))
}

/// Safely renames an existing file or directory inside `root_dir` to `new_name`
/// within the same parent directory, refusing traversal, root renames, or overwrites.
pub fn rename_entry_in(root_dir: &Path, from: &Path, new_name: &str) -> Result<PathBuf> {
    let clean_name = validate_entry_name(new_name)?;
    if has_parent_dir_component(from) {
        bail!("Path traversal ('..') is not allowed");
    }
    let root_canon = canonicalize_root(root_dir)?;
    let meta = fs::symlink_metadata(from)
        .with_context(|| format!("entry {} does not exist", from.display()))?;

    if fs::canonicalize(from).ok().as_deref() == Some(root_canon.as_path()) {
        bail!("Cannot rename workspace root directory");
    }

    let parent = from
        .parent()
        .context("entry has no parent directory")?;
    let parent_canon = resolve_contained_dir(&root_canon, parent)?;
    let from_file_name = from
        .file_name()
        .context("entry has no file name")?;
    let canon_from = parent_canon.join(from_file_name);
    if canon_from == root_canon || !canon_from.starts_with(&root_canon) {
        bail!("Source entry escapes workspace root");
    }
    if !meta.file_type().is_symlink() {
        let resolved_from = fs::canonicalize(&canon_from)
            .with_context(|| format!("failed to resolve {}", from.display()))?;
        if resolved_from == root_canon || !resolved_from.starts_with(&root_canon) {
            bail!("Source entry is outside workspace root");
        }
    }

    let rel_parent = parent_canon
        .strip_prefix(&root_canon)
        .context("entry parent escaped workspace root")?;
    let canon_to = parent_canon.join(clean_name);
    if !canon_to.starts_with(&root_canon) {
        bail!("Destination escapes workspace root");
    }
    if canon_to == canon_from {
        return Ok(root_dir.join(rel_parent).join(clean_name));
    }
    if fs::symlink_metadata(&canon_to).is_ok() {
        bail!("An entry named '{clean_name}' already exists");
    }

    fs::rename(&canon_from, &canon_to)
        .with_context(|| format!("failed to rename to '{clean_name}'"))?;

    Ok(root_dir.join(rel_parent).join(clean_name))
}

/// Safely deletes a file, symlink, or directory strictly inside `root_dir`,
/// refusing to delete `root_dir` itself or any path outside `root_dir`.
pub fn delete_entry_in(root_dir: &Path, target: &Path) -> Result<()> {
    if has_parent_dir_component(target) {
        bail!("Path traversal ('..') is not allowed");
    }
    let root_canon = canonicalize_root(root_dir)?;
    let meta = fs::symlink_metadata(target)
        .with_context(|| format!("entry {} does not exist", target.display()))?;

    if fs::canonicalize(target).ok().as_deref() == Some(root_canon.as_path()) {
        bail!("Refusing to delete workspace root directory");
    }

    let parent = target
        .parent()
        .context("target entry has no parent directory")?;
    let parent_canon = resolve_contained_dir(&root_canon, parent)?;
    let target_name = target
        .file_name()
        .context("target entry has no file name")?;
    let canon_target = parent_canon.join(target_name);
    if canon_target == root_canon || !canon_target.starts_with(&root_canon) {
        bail!("Target entry escapes workspace root");
    }

    if meta.file_type().is_symlink() || meta.is_file() {
        fs::remove_file(&canon_target)
            .with_context(|| format!("failed to delete file {}", target.display()))?;
    } else if meta.is_dir() {
        let resolved_target = fs::canonicalize(&canon_target)
            .with_context(|| format!("failed to resolve {}", target.display()))?;
        if resolved_target == root_canon || !resolved_target.starts_with(&root_canon) {
            bail!("Target directory is outside workspace root");
        }
        fs::remove_dir_all(&canon_target)
            .with_context(|| format!("failed to delete folder {}", target.display()))?;
    } else {
        fs::remove_file(&canon_target)
            .with_context(|| format!("failed to delete entry {}", target.display()))?;
    }

    Ok(())
}

pub fn language_for_extension(ext: Option<&str>) -> &'static str {
    match ext {
        Some("rs") => "rust",
        Some("ts") => "typescript",
        Some("tsx") => "tsx",
        Some("js" | "mjs" | "cjs") => "javascript",
        Some("jsx") => "jsx",
        Some("py") => "python",
        Some("go") => "go",
        Some("toml") => "toml",
        Some("json") => "json",
        Some("yaml" | "yml") => "yaml",
        Some("md" | "markdown") => "markdown",
        Some("sh" | "zsh" | "bash") => "shell",
        Some("css" | "scss") => "css",
        Some("html" | "htm") => "html",
        Some("sql") => "sql",
        Some("c" | "h") => "c",
        Some("cc" | "cpp" | "hpp") => "cpp",
        Some("swift") => "swift",
        _ => "text",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn read_file_preview_bounds_read_to_max_bytes_and_preserves_utf8() {
        let dir = tempfile::tempdir().expect("tempdir");
        let large_text = dir.path().join("huge.rs");
        let chunk = "let café = \"hello world\";\n";
        let mut f = File::create(&large_text).expect("create text");
        let mut total_written = 0usize;
        while total_written < 320 * 1024 {
            f.write_all(chunk.as_bytes()).expect("write");
            total_written += chunk.len();
        }
        drop(f);

        let max_bytes = 256 * 1024;
        let preview = read_file_preview(&large_text, max_bytes).expect("preview");
        match preview {
            FilePreview::Text {
                content,
                language,
                truncated,
                size_bytes,
                ..
            } => {
                assert_eq!(language, "rust");
                assert!(truncated);
                assert_eq!(size_bytes as usize, total_written);
                assert!(content.len() <= max_bytes);
                assert!(content.len() >= max_bytes - 4);
                assert!(!content.ends_with('\u{FFFD}'));
            }
            FilePreview::Binary { .. } => panic!("expected text preview"),
        }

        // Large binary file also stays bounded and detects binary cleanly
        let large_bin = dir.path().join("huge.bin");
        let mut bf = File::create(&large_bin).expect("create bin");
        let bin_buf = vec![0u8; 300 * 1024];
        bf.write_all(&bin_buf).expect("write bin");
        drop(bf);

        let bin_preview = read_file_preview(&large_bin, max_bytes).expect("bin preview");
        assert_eq!(
            bin_preview,
            FilePreview::Binary {
                size_bytes: 300 * 1024
            }
        );
    }

    #[test]
    fn crud_helpers_enforce_containment_and_reject_traversal() {
        let outer = tempfile::tempdir().expect("outer");
        let root = outer.path().join("workspace");
        let outside = outer.path().join("outside");
        fs::create_dir_all(&root).expect("root");
        fs::create_dir_all(&outside).expect("outside");
        let outside_file = outside.join("secret.txt");
        fs::write(&outside_file, "do not touch").expect("outside file");

        // Create folder & file inside root
        let src_dir = create_dir_in(&root, &root, "src").expect("create src");
        assert!(src_dir.is_dir());
        let main_rs = create_file_in(&root, &src_dir, "main.rs").expect("create main.rs");
        assert!(main_rs.is_file());

        // Reject duplicate creation
        assert!(create_file_in(&root, &src_dir, "main.rs").is_err());
        assert!(create_dir_in(&root, &root, "src").is_err());

        // Reject empty, dot, separator, and traversal names
        assert!(create_file_in(&root, &root, "").is_err());
        assert!(create_file_in(&root, &root, "   ").is_err());
        assert!(create_file_in(&root, &root, ".").is_err());
        assert!(create_file_in(&root, &root, "..").is_err());
        assert!(create_file_in(&root, &root, "../escape.txt").is_err());
        assert!(create_file_in(&root, &root, "a/b.txt").is_err());
        assert!(create_dir_in(&root, &root, "..\\escape").is_err());

        // Reject parent_dir outside root or containing '..'
        assert!(create_file_in(&root, &outside, "x.txt").is_err());
        assert!(create_dir_in(&root, &outside, "sub").is_err());
        assert!(create_file_in(&root, &root.join("..").join("outside"), "x.txt").is_err());

        // Rename inside root works; traversal & collisions & root rename rejected
        let lib_rs = rename_entry_in(&root, &main_rs, "lib.rs").expect("rename");
        assert!(lib_rs.is_file());
        assert!(!main_rs.exists());
        assert!(rename_entry_in(&root, &lib_rs, "../escape.rs").is_err());
        assert!(rename_entry_in(&root, &lib_rs, "").is_err());
        assert!(rename_entry_in(&root, &root, "renamed_root").is_err());
        assert!(rename_entry_in(&root, &outside_file, "hacked.txt").is_err());

        // Delete refuses root_dir, outside files, and traversal paths
        assert!(delete_entry_in(&root, &root).is_err());
        assert!(delete_entry_in(&root, &outside_file).is_err());
        assert!(delete_entry_in(&root, &root.join("..").join("outside").join("secret.txt")).is_err());
        assert!(outside_file.exists());

        // Delete valid file & directory inside root succeeds
        delete_entry_in(&root, &lib_rs).expect("delete file");
        assert!(!lib_rs.exists());
        delete_entry_in(&root, &src_dir).expect("delete dir");
        assert!(!src_dir.exists());
        assert!(root.exists());
    }
}

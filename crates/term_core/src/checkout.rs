mod changes;

pub use changes::{apply_checkout, checkout_diff};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output};
use uuid::Uuid;

const MANIFEST: &str = "checkout.json";

#[derive(Clone, Debug)]
pub struct Checkout {
    pub name: String,
    pub path: PathBuf,
    pub source: PathBuf,
    pub baseline: String,
}

#[derive(Deserialize, Serialize)]
struct Manifest {
    name: String,
    id: Uuid,
    source: Vec<u8>,
    baseline: String,
}

pub fn create_checkout(source: &Path, name: &str) -> Result<Checkout> {
    validate_name(name)?;
    ensure!(
        cfg!(target_os = "macos"),
        "private checkouts require macOS copy-on-write cloning"
    );
    let source = source
        .canonicalize()
        .context("locating the source repository")?;
    let root = storage_root(&source, false)?;
    standalone_git_directory(&source)?;
    let root = match root {
        Some(root) => root,
        None => storage_root(&source, true)?.context("creating checkout storage")?,
    };
    let bucket = root.join(source_key(&source));
    private_directory(&bucket, true)?;
    let published = bucket.join(name);
    ensure!(
        !path_exists(&published)?,
        "checkout {name:?} already exists"
    );

    let id = Uuid::new_v4();
    let mut staging = StagingDirectory::new(bucket.join(format!(".create-{id}")))?;
    let repo = staging.path.join(id.to_string());
    clone_directory(&source, &repo)?;
    let worktrees = standalone_git_directory(&repo)?.join("worktrees");
    if path_exists(&worktrees)? {
        ensure!(
            fs::symlink_metadata(&worktrees)?.is_dir(),
            ".git/worktrees must be a real directory"
        );
        validate_tree(&worktrees, true, 0)?;
        // These records contain paths back into the source worktree family.
        remove_directory(&worktrees).context("detaching linked worktrees from the private copy")?;
    }
    validate_repository(&repo)?;
    let baseline = changes::snapshot(&repo)?;
    let anchor = format!("refs/term-emu/checkouts/{id}");
    git_output(
        git(&repo).args(["update-ref", "--no-deref", &anchor, &baseline, ""]),
        "protecting the checkout baseline",
    )?;
    let manifest = Manifest {
        name: name.to_owned(),
        id,
        source: source_bytes(&source).to_vec(),
        baseline,
    };
    fs::write(staging.path.join(MANIFEST), serde_json::to_vec(&manifest)?)
        .context("writing checkout ownership metadata")?;
    rename_exclusive(&staging.path, &published)
        .with_context(|| format!("publishing checkout {name:?}"))?;
    staging.published = true;
    Ok(Checkout {
        name: manifest.name,
        path: published.join(id.to_string()),
        source,
        baseline: manifest.baseline,
    })
}

pub fn list_checkouts(source: &Path) -> Result<Vec<Checkout>> {
    let source = source
        .canonicalize()
        .context("locating the source repository")?;
    let Some(root) = storage_root(&source, false)? else {
        return Ok(Vec::new());
    };
    let bucket = root.join(source_key(&source));
    if !private_directory(&bucket, false)? {
        return Ok(Vec::new());
    }
    let mut checkouts = Vec::new();
    for entry in fs::read_dir(&bucket).context("listing private checkouts")? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|name| valid_name(name)) else {
            continue;
        };
        checkouts.push(read_checkout(&bucket, &source, name)?);
    }
    checkouts.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    Ok(checkouts)
}

pub fn remove_checkout(checkout: &Checkout) -> Result<()> {
    let bucket = checkout_bucket(checkout)?;
    // Another removal must not retire a replacement published under the same name.
    let lock = fs::File::open(&bucket).context("opening checkout storage for removal")?;
    lock.lock()
        .context("locking checkout storage for removal")?;
    let owned = owned_checkout(&bucket, checkout)?;
    let retired = bucket.join(format!(".remove-{}", Uuid::new_v4()));
    rename_exclusive(&bucket.join(&owned.name), &retired)
        .with_context(|| format!("retiring checkout {:?}", checkout.name))?;
    drop(lock);
    remove_directory(&retired)
        .with_context(|| format!("removing checkout files at {}", retired.display()))
}

fn validate_checkout(checkout: &Checkout) -> Result<Checkout> {
    let owned = owned_checkout(&checkout_bucket(checkout)?, checkout)?;
    ensure!(
        !path_exists(&owned.path.join(".git/worktrees"))?,
        "the private checkout has linked worktrees"
    );
    validate_repository(&owned.path)?;
    Ok(owned)
}

fn checkout_bucket(checkout: &Checkout) -> Result<PathBuf> {
    validate_name(&checkout.name)?;
    ensure!(
        checkout.source.is_absolute(),
        "checkout source path must be absolute"
    );
    let root = storage_root(&checkout.source, false)?.context("checkout storage does not exist")?;
    let bucket = root.join(source_key(&checkout.source));
    ensure!(
        private_directory(&bucket, false)?,
        "checkout storage does not exist for this source"
    );
    Ok(bucket)
}

fn owned_checkout(bucket: &Path, checkout: &Checkout) -> Result<Checkout> {
    let owned = read_checkout(bucket, &checkout.source, &checkout.name)?;
    ensure!(
        owned.path == checkout.path && owned.baseline == checkout.baseline,
        "checkout path or baseline does not match its ownership metadata"
    );
    Ok(owned)
}

fn read_checkout(bucket: &Path, source: &Path, name: &str) -> Result<Checkout> {
    let container = bucket.join(name);
    ensure!(
        private_directory(&container, false)?,
        "checkout {name:?} does not exist"
    );
    let metadata_path = container.join(MANIFEST);
    ensure!(
        fs::symlink_metadata(&metadata_path)?.is_file(),
        "invalid checkout ownership metadata"
    );
    let manifest: Manifest = serde_json::from_reader(fs::File::open(&metadata_path)?)
        .context("reading checkout ownership metadata")?;
    ensure!(
        manifest.name == name && manifest.source == source_bytes(source),
        "checkout {name:?} belongs to a different source or has a different name"
    );
    let path = container.join(manifest.id.to_string());
    ensure!(
        fs::symlink_metadata(&path)?.is_dir(),
        "checkout repository must be a real directory"
    );
    Ok(Checkout {
        name: manifest.name,
        path: path
            .canonicalize()
            .context("locating the private checkout")?,
        source: source.to_path_buf(),
        baseline: manifest.baseline,
    })
}

fn valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= 64
        && bytes.next().is_some_and(|b| b.is_ascii_alphanumeric())
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn validate_name(name: &str) -> Result<()> {
    ensure!(
        valid_name(name),
        "checkout names must be 1–64 ASCII characters, start with a letter or digit, and contain only letters, digits, '-', '_', or '.'"
    );
    Ok(())
}
#[cfg(unix)]
fn source_bytes(source: &Path) -> &[u8] {
    use std::os::unix::ffi::OsStrExt;
    source.as_os_str().as_bytes()
}

#[cfg(not(unix))]
fn source_bytes(source: &Path) -> &[u8] {
    source.as_os_str().as_encoded_bytes()
}

fn source_key(source: &Path) -> String {
    // FNV-1a is only a stable bucket name. Ownership uses the full path in the manifest.
    let hash = source_bytes(source)
        .iter()
        .fold(0x6c62272e07bb014262b821756295c58du128, |hash, &byte| {
            (hash ^ u128::from(byte)).wrapping_mul(0x0000000001000000000000000000013b)
        });
    format!("{hash:032x}")
}

fn storage_root(source: &Path, create: bool) -> Result<Option<PathBuf>> {
    let storage = storage_path()?;
    let parent = resolve_missing(
        storage
            .parent()
            .context("checkout storage needs a parent")?,
    )?;
    let root = parent.join(
        storage
            .file_name()
            .context("checkout storage needs a name")?,
    );
    ensure!(
        !contains_path(&root, source) && !contains_path(source, &root),
        "checkout storage and the source repository must be separate directories"
    );
    if create {
        fs::create_dir_all(&parent).context("creating the application data directory")?;
    }
    if private_directory(&root, create)? {
        Ok(Some(
            root.canonicalize().context("locating checkout storage")?,
        ))
    } else {
        Ok(None)
    }
}

fn resolve_missing(path: &Path) -> Result<PathBuf> {
    match path.canonicalize() {
        Ok(path) => Ok(path),
        Err(error) if error.kind() == ErrorKind::NotFound && !path_exists(path)? => {
            let parent = path
                .parent()
                .context("checkout storage has no existing ancestor")?;
            let name = path.file_name().context("invalid checkout storage path")?;
            Ok(resolve_missing(parent)?.join(name))
        }
        Err(error) => Err(error).with_context(|| format!("locating {}", path.display())),
    }
}

fn contains_path(ancestor: &Path, path: &Path) -> bool {
    if path.starts_with(ancestor) {
        return true;
    }
    // On case-insensitive volumes, different spellings can name the same directory.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(directory) = fs::metadata(ancestor) {
            return path.ancestors().any(|candidate| {
                fs::metadata(candidate).is_ok_and(|info| {
                    (info.dev(), info.ino()) == (directory.dev(), directory.ino())
                })
            });
        }
    }
    false
}

fn storage_path() -> Result<PathBuf> {
    #[cfg(test)]
    if let Some(path) = TEST_STORAGE.with(|storage| storage.borrow().clone()) {
        return Ok(path);
    }
    Ok(dirs::data_dir()
        .context("could not locate the user's data directory")?
        .join("term-emu")
        .join("checkouts"))
}

fn private_directory(path: &Path, create: bool) -> Result<bool> {
    if create {
        match make_private_directory(path) {
            Ok(()) => return Ok(true),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(error).with_context(|| format!("creating {}", path.display()));
            }
        }
    }
    let info = match fs::symlink_metadata(path) {
        Ok(info) => info,
        Err(error) if error.kind() == ErrorKind::NotFound && !create => return Ok(false),
        Err(error) => return Err(error).with_context(|| format!("checking {}", path.display())),
    };
    ensure!(info.is_dir(), "{} must be a real directory", path.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        unsafe extern "C" {
            fn geteuid() -> u32;
        }
        // SAFETY: geteuid takes no arguments and returns this process's effective user ID.
        ensure!(
            info.uid() == unsafe { geteuid() } && info.mode() & 0o077 == 0,
            "{} must be owned by the current user and inaccessible to others",
            path.display()
        );
    }
    Ok(true)
}

fn make_private_directory(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

struct StagingDirectory {
    path: PathBuf,
    published: bool,
}

impl StagingDirectory {
    fn new(path: PathBuf) -> Result<Self> {
        make_private_directory(&path).context("creating checkout staging directory")?;
        Ok(Self {
            path,
            published: false,
        })
    }
}

impl Drop for StagingDirectory {
    fn drop(&mut self) {
        if !self.published
            && let Err(error) = remove_directory(&self.path)
        {
            tracing::warn!(path = %self.path.display(), %error, "could not clean up checkout staging directory");
        }
    }
}

fn path_exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn standalone_git_directory(source: &Path) -> Result<PathBuf> {
    let git_dir = source.join(".git");
    ensure!(
        fs::symlink_metadata(&git_dir).is_ok_and(|info| info.is_dir()),
        "{} must be a Git working tree root with its own real .git directory; linked worktrees and separate Git directories are unsupported",
        source.display()
    );
    Ok(git_dir)
}

fn validate_repository(source: &Path) -> Result<PathBuf> {
    let source = source
        .canonicalize()
        .context("locating the Git working tree")?;
    let git_dir = standalone_git_directory(&source)?;
    for marker in [
        "commondir",
        "gitdir",
        "modules",
        "config.worktree",
        "info/sparse-checkout",
        "objects/info/alternates",
        "objects/info/http-alternates",
    ] {
        ensure!(
            !path_exists(&git_dir.join(marker))?,
            "unsupported shared or sparse Git metadata: .git/{marker}"
        );
    }
    validate_tree(&git_dir, true, 0)?;
    validate_tree(&source, false, 0)?;
    validate_config(&source)?;
    let probe = git_output(
        git(&source).args(["rev-parse", "--is-inside-work-tree"]),
        "checking the Git working tree",
    )?;
    ensure!(
        probe.stdout.trim_ascii_end() == b"true",
        "{} is not a Git working tree",
        source.display()
    );
    Ok(source)
}

fn validate_tree(directory: &Path, git_dir: bool, depth: usize) -> Result<()> {
    for entry in
        fs::read_dir(directory).with_context(|| format!("reading {}", directory.display()))?
    {
        let entry = entry?;
        let name = entry.file_name();
        let kind = entry.file_type()?;
        if !git_dir && name.eq_ignore_ascii_case(OsStr::new(".git")) {
            if depth == 0 && kind.is_dir() && name == ".git" {
                continue;
            }
            bail!(
                "nested repositories and submodules are unsupported: {}",
                entry.path().display()
            );
        }
        let path = entry.path();
        if git_dir {
            let name = name.as_encoded_bytes();
            ensure!(
                !name.ends_with(b".promisor"),
                "partial Git clones are unsupported: {}",
                path.display()
            );
            ensure!(
                !name.ends_with(b".lock"),
                "Git operation in progress or stale lock: {}",
                path.display()
            );
        }
        if kind.is_dir() {
            validate_tree(&path, git_dir, depth + 1)?;
        } else if !git_dir && kind.is_symlink() {
            let target = fs::read_link(&path)?;
            ensure!(
                local_symlink(&target, depth),
                "symlink may leave its checkout: {} -> {}",
                path.display(),
                target.display()
            );
        } else {
            ensure!(
                kind.is_file(),
                "unsupported file or Git metadata link: {}",
                path.display()
            );
        }
    }
    Ok(())
}

fn local_symlink(target: &Path, mut depth: usize) -> bool {
    let mut saw_name = false;
    for component in target.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(_) => saw_name = true,
            // After a named component, '..' might traverse above a symlink target.
            Component::ParentDir if !saw_name && depth > 0 => depth -= 1,
            _ => return false,
        }
    }
    true
}

fn validate_config(source: &Path) -> Result<()> {
    let output = git_output(
        git(source).args([
            "config",
            "--file",
            ".git/config",
            "--no-includes",
            "--null",
            "--list",
        ]),
        "reading the local Git configuration",
    )?;
    for record in output
        .stdout
        .split(|&b| b == 0)
        .filter(|entry| !entry.is_empty())
    {
        let record = String::from_utf8_lossy(record);
        let (name, value) = record.split_once('\n').unwrap_or((&record, "true"));
        let name = name.to_ascii_lowercase();
        let unsupported = name.starts_with("include.")
            || name.starts_with("includeif.")
            || name.starts_with("filter.")
            || name.starts_with("alias.")
            || matches!(
                name.as_str(),
                "core.worktree"
                    | "core.hookspath"
                    | "core.attributesfile"
                    | "core.excludesfile"
                    | "extensions.worktreeconfig"
                    | "extensions.partialclone"
                    | "diff.external"
                    | "diff.orderfile"
            )
            || (name.starts_with("remote.")
                && (name.ends_with(".promisor") || name.ends_with(".partialclonefilter")))
            || (name.starts_with("diff.")
                && (name.ends_with(".command") || name.ends_with(".textconv")))
            || (matches!(
                name.as_str(),
                "core.fsmonitor"
                    | "core.sparsecheckout"
                    | "core.sparsecheckoutcone"
                    | "index.sparse"
            ) && !matches!(
                value.to_ascii_lowercase().as_str(),
                "false" | "off" | "no" | "0" | ""
            ));
        ensure!(
            !unsupported,
            "unsupported local Git setting for a private checkout: {name}"
        );
    }
    Ok(())
}

fn git(path: &Path) -> Command {
    let mut command = Command::new("git");
    command.current_dir(path);
    for (key, _) in std::env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(key);
        }
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "-c",
            "core.attributesFile=/dev/null",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.splitIndex=false",
            "-c",
            "core.untrackedCache=false",
        ]);
    command
}

fn git_output(command: &mut Command, action: &str) -> Result<Output> {
    let output = command
        .output()
        .with_context(|| format!("{action}: running Git"))?;
    ensure!(
        output.status.success(),
        "{action}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output)
}

#[cfg(target_os = "macos")]
fn native_path(path: &Path) -> io::Result<std::ffi::CString> {
    std::ffi::CString::new(source_bytes(path))
        .map_err(|error| io::Error::new(ErrorKind::InvalidInput, error))
}

#[cfg(target_os = "macos")]
fn clone_directory(source: &Path, destination: &Path) -> Result<()> {
    const CLONE_NOFOLLOW: std::ffi::c_int = 0x0001;
    const CLONE_NOOWNERCOPY: std::ffi::c_int = 0x0002;
    const CLONE_NOFOLLOW_ANY: std::ffi::c_int = 0x0008;
    unsafe extern "C" {
        fn clonefile(
            source: *const std::ffi::c_char,
            destination: *const std::ffi::c_char,
            flags: std::ffi::c_int,
        ) -> std::ffi::c_int;
    }
    let from = native_path(source)?;
    let to = native_path(destination)?;
    // SAFETY: both C strings are valid for the call, and the flags forbid pathname symlink traversal.
    if unsafe {
        clonefile(
            from.as_ptr(),
            to.as_ptr(),
            CLONE_NOFOLLOW | CLONE_NOOWNERCOPY | CLONE_NOFOLLOW_ANY,
        )
    } != 0
    {
        return Err(io::Error::last_os_error()).with_context(|| format!(
            "copy-on-write clone failed; the repository and checkout storage need the same clone-capable volume ({} → {})",
            source.display(), destination.display(),
        ));
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn clone_directory(_: &Path, _: &Path) -> Result<()> {
    bail!("private checkouts require macOS copy-on-write cloning")
}

#[cfg(target_os = "macos")]
fn rename_exclusive(source: &Path, destination: &Path) -> io::Result<()> {
    const RENAME_EXCL: std::ffi::c_uint = 0x0000_0004;
    unsafe extern "C" {
        fn renamex_np(
            source: *const std::ffi::c_char,
            destination: *const std::ffi::c_char,
            flags: std::ffi::c_uint,
        ) -> std::ffi::c_int;
    }
    let source = native_path(source)?;
    let destination = native_path(destination)?;
    // SAFETY: both C strings are valid for the call, and RENAME_EXCL forbids replacement.
    if unsafe { renamex_np(source.as_ptr(), destination.as_ptr(), RENAME_EXCL) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "macos"))]
fn rename_exclusive(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::new(
        ErrorKind::Unsupported,
        "private checkouts require macOS",
    ))
}

#[cfg(target_os = "macos")]
fn remove_directory(path: &Path) -> io::Result<()> {
    const REMOVEFILE_RECURSIVE: u32 = 1;
    unsafe extern "C" {
        fn removefile(
            path: *const std::ffi::c_char,
            state: *mut std::ffi::c_void,
            flags: u32,
        ) -> std::ffi::c_int;
    }
    let path = native_path(path)?;
    // SAFETY: the pathname is a valid C string. Null selects the default state,
    // which removes links themselves and does not descend into other mounts.
    if unsafe { removefile(path.as_ptr(), std::ptr::null_mut(), REMOVEFILE_RECURSIVE) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "macos"))]
fn remove_directory(path: &Path) -> io::Result<()> {
    fs::remove_dir_all(path)
}

#[cfg(test)]
thread_local! {
    static TEST_STORAGE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn with_test_storage<T>(path: &Path, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<PathBuf>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_STORAGE.with(|storage| storage.replace(self.0.take()));
        }
    }
    let _restore = Restore(TEST_STORAGE.with(|storage| storage.replace(Some(path.to_path_buf()))));
    f()
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn init(source: &Path) {
        fs::create_dir(source).unwrap();
        git_output(git(source).args(["init", "-q"]), "initializing fixture").unwrap();
        fs::write(source.join("tracked"), "original\n").unwrap();
        fs::write(source.join(".gitignore"), "ignored\n").unwrap();
        git_output(git(source).args(["add", "."]), "staging fixture").unwrap();
        git_output(
            git(source).args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.test",
                "commit",
                "-qm",
                "base",
            ]),
            "committing fixture",
        )
        .unwrap();
    }

    #[test]
    fn native_clone_preserves_dirty_files_and_isolates_git_and_working_state() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        init(&source);
        let sibling = temp.path().join("sibling");
        git_output(
            git(&source)
                .args(["worktree", "add", "-q", "-b", "sibling"])
                .arg(&sibling),
            "creating a linked worktree",
        )
        .unwrap();
        let sibling_link = source.join(".git/worktrees/sibling/gitdir");
        let original_link = fs::read(&sibling_link).unwrap();
        fs::write(source.join("tracked"), "staged\n").unwrap();
        git_output(git(&source).args(["add", "tracked"]), "staging fixture").unwrap();
        fs::write(source.join("tracked"), "dirty\n").unwrap();
        fs::write(source.join("untracked"), "new\n").unwrap();
        fs::write(source.join("ignored"), "cache\n").unwrap();
        let source_index = fs::read(source.join(".git/index")).unwrap();
        with_test_storage(&temp.path().join("checkouts"), || {
            let checkout = create_checkout(&source, "feature").unwrap();
            assert!(!checkout.path.join(".git/worktrees").exists());
            assert_eq!(fs::read(&sibling_link).unwrap(), original_link);
            assert_eq!(fs::read(sibling.join("tracked")).unwrap(), b"original\n");
            let files = git_output(
                git(&checkout.path).args(["ls-tree", "--name-only", &checkout.baseline]),
                "reading checkout snapshot",
            )
            .unwrap();
            assert_eq!(files.stdout, b".gitignore\ntracked\nuntracked\n");
            let baseline_path = format!("{}:tracked", checkout.baseline);
            let baseline = git_output(
                git(&checkout.path).args(["show", &baseline_path]),
                "reading baseline file",
            )
            .unwrap();
            assert_eq!(baseline.stdout, b"dirty\n");
            assert_eq!(
                fs::read(checkout.path.join(".git/index")).unwrap(),
                source_index
            );
            assert_eq!(fs::read(checkout.path.join("ignored")).unwrap(), b"cache\n");
            fs::write(checkout.path.join("tracked"), "private\n").unwrap();
            git_output(
                git(&checkout.path).args(["add", "tracked"]),
                "staging private change",
            )
            .unwrap();
            assert_eq!(fs::read(source.join("tracked")).unwrap(), b"dirty\n");
            assert_eq!(fs::read(source.join(".git/index")).unwrap(), source_index);
            assert!(
                !git(&source)
                    .args(["cat-file", "-e", &checkout.baseline])
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(create_checkout(&source, "feature").is_err());
            assert_eq!(list_checkouts(&source).unwrap()[0].path, checkout.path);
        });
    }

    #[test]
    fn removal_rejects_forged_handles_and_does_not_follow_links() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        init(&source);
        with_test_storage(&temp.path().join("checkouts"), || {
            let checkout = create_checkout(&source, "feature").unwrap();
            let forged = Checkout {
                path: source.canonicalize().unwrap(),
                ..checkout.clone()
            };
            assert!(remove_checkout(&forged).is_err());
            let traversing = Checkout {
                name: "../source".into(),
                ..checkout.clone()
            };
            assert!(remove_checkout(&traversing).is_err());
            symlink(&source, checkout.path.join("outside")).unwrap();
            remove_checkout(&checkout).unwrap();
            assert!(!checkout.path.exists());
            assert!(list_checkouts(&source).unwrap().is_empty());
            assert_eq!(fs::read(source.join("tracked")).unwrap(), b"original\n");
            let replacement = create_checkout(&source, "feature").unwrap();
            assert_ne!(checkout.path, replacement.path);
            assert!(remove_checkout(&checkout).is_err());
            assert!(replacement.path.is_dir());
        });
    }

    #[test]
    fn creation_refuses_recursive_storage_and_linked_git_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        init(&source);
        let nested_storage = source.join("nested/checkouts");
        with_test_storage(&nested_storage, || {
            assert!(
                create_checkout(&source, "feature")
                    .unwrap_err()
                    .to_string()
                    .contains("separate directories")
            );
            assert!(!source.join("nested").exists());
        });
        let linked = temp.path().join("linked");
        fs::create_dir(&linked).unwrap();
        symlink(source.join(".git"), linked.join(".git")).unwrap();
        let unrelated = temp.path().join("unrelated");
        fs::create_dir(&unrelated).unwrap();
        fs::write(unrelated.join("keep"), "unrelated content").unwrap();
        symlink(&unrelated, source.join(".git/worktrees")).unwrap();
        with_test_storage(&temp.path().join("checkouts"), || {
            assert!(
                create_checkout(&linked, "feature")
                    .unwrap_err()
                    .to_string()
                    .contains("real .git directory")
            );
            assert!(create_checkout(&source, "feature").is_err());
            assert_eq!(
                fs::read(unrelated.join("keep")).unwrap(),
                b"unrelated content"
            );
            let bucket = storage_root(&source.canonicalize().unwrap(), false)
                .unwrap()
                .unwrap()
                .join(source_key(&source.canonicalize().unwrap()));
            assert!(fs::read_dir(bucket).unwrap().next().is_none());
        });
    }
}

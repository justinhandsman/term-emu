//! macOS only. Releases are ad-hoc signed: the caller must authenticate the DMG
//! and verify its digest before staging. Quit normally only after `stage` succeeds.
use std::os::unix::{ffi::OsStrExt, fs::MetadataExt, process::CommandExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::{env, fs};

fn run(cmd: &mut Command) -> Result<Vec<u8>, String> {
    let tool = cmd.get_program().to_string_lossy().into_owned();
    let out = cmd.output().map_err(|e| format!("{tool}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{tool} ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out.stdout)
}

fn validate(app: &Path, version: &str) -> Result<(), String> {
    let exe = app.join("Contents/MacOS/term-emu");
    if !app.is_dir() || app.is_symlink() || !exe.is_file() || exe.is_symlink() {
        return Err("Invalid TermEmu bundle".into());
    }
    let plist = app.join("Contents/Info.plist");
    for (key, expected) in [
        ("CFBundleIdentifier", "dev.termemu.TermEmu"),
        ("CFBundleShortVersionString", version),
        ("CFBundleExecutable", "term-emu"),
    ] {
        let value = run(Command::new("/usr/bin/plutil")
            .args(["-extract", key, "raw", "-n", "-o", "-"])
            .arg(&plist))?;
        if value != expected.as_bytes() {
            return Err(format!("Unexpected update {key}"));
        }
    }
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(app))?;
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--architecture", "arm64"])
        .arg(exe))?;
    Ok(())
}

fn copy_image(dmg: &Path, dir: &Path, version: &str) -> Result<(), String> {
    let mount = dir.join("volume");
    fs::create_dir(&mount).map_err(|e| e.to_string())?;
    run(Command::new("/usr/bin/hdiutil")
        .args([
            "attach",
            "-readonly",
            "-nobrowse",
            "-noautoopen",
            "-mountpoint",
        ])
        .arg(&mount)
        .arg(dmg))?;
    let src = mount.join("TermEmu.app");
    let dst = dir.join("TermEmu.app");
    let copied = validate(&src, version)
        .and_then(|()| run(Command::new("/usr/bin/ditto").arg(&src).arg(&dst)));
    run(Command::new("/usr/bin/hdiutil").arg("detach").arg(&mount))?;
    copied?;
    validate(&dst, version)
}

// All variable data travels as positional arguments. Signal 0 only probes liveness.
// If recovery itself fails, leave the backup in the private staging directory.
const SWAP: &str = r#"
trap '' HUP
while kill -0 "$1" 2>/dev/null; do /bin/sleep 1; done
app=$2 dir=$3
new="$dir/TermEmu.app" old="$dir/previous.app"
[ "$(/usr/bin/stat -f '%d:%i' "$app")" = "$4" ] || exit 1
/bin/mv "$app" "$old" || { /usr/bin/open "$app"; exit 1; }
if /bin/mv "$new" "$app"; then
    if /usr/bin/open "$app"; then
        /bin/rm -rf "$old"
        /bin/rmdir "$dir"
        exit 0
    fi
    /bin/mv "$app" "$new" || exit 1
fi
[ ! -e "$app" ] && [ ! -L "$app" ] && /bin/mv "$old" "$app" || exit 1
/usr/bin/open "$app"
exit 1
"#;

pub fn stage(dmg: &Path, app: &Path, version: &str) -> Result<(), String> {
    if !app.is_absolute()
        || app.extension().is_none_or(|ext| ext != "app")
        || app.is_symlink()
        || !dmg.is_absolute()
        || !dmg.is_file()
        || dmg.is_symlink()
        || version.is_empty()
    {
        return Err("Expected absolute paths to the current app and verified DMG".into());
    }
    let meta = app.metadata().map_err(|e| e.to_string())?;
    let running = env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|e| e.to_string())?;
    let bundle = app.canonicalize().map_err(|e| e.to_string())?;
    if bundle.join("Contents/MacOS/term-emu") != running {
        return Err("Not the running TermEmu bundle".into());
    }
    let tmp = run(Command::new("/usr/bin/mktemp")
        .arg("-d")
        .arg(app.with_file_name(".termemu-update.XXXXXXXX")))?;
    let dir = Path::new(std::ffi::OsStr::from_bytes(
        tmp.strip_suffix(b"\n").unwrap_or(&tmp),
    ));
    let result = copy_image(dmg, dir, version).and_then(|()| {
        Command::new("/bin/sh")
            .args(["-c", SWAP, "termemu-update"])
            .arg(std::process::id().to_string())
            .arg(app)
            .arg(dir)
            .arg(format!("{}:{}", meta.dev(), meta.ino()))
            .current_dir("/")
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Queue update: {e}"))
    });
    // Never recurse through a mount point, even if detach failed.
    let _ = fs::remove_dir(dir.join("volume"));
    if result.is_err() {
        let _ = fs::remove_dir_all(dir.join("TermEmu.app"));
        let _ = fs::remove_dir(dir);
    }
    result
}

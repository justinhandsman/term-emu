use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Exact TermEmu release version from repo-root `VERSION` (e.g. `"0.1.7"`, `"0.1.71"`, `"0.2.01"`).
/// Kept separate from `CARGO_PKG_VERSION` so 2-digit hundredths patches like `0.2.01` preserve
/// their leading zero while `Cargo.toml` stays valid SemVer (`0.2.1`).
pub const CURRENT_VERSION: &str = include_str!("../../../VERSION").trim_ascii();
pub const GITHUB_REPO: &str = "justinhandsman/term-emu";
pub const RELEASES_LATEST_API: &str =
    "https://api.github.com/repos/justinhandsman/term-emu/releases/latest";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub html_url: String,
    pub asset_name: String,
    pub download_url: String,
    pub digest: Option<String>,
    pub published_at: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    published_at: Option<String>,
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

/// Parses a TermEmu release version into `(major, minor, patch_hundredths)`.
///
/// Supports both legacy 1-digit patch versions (`"0.1.7"` -> `(0, 1, 70)`) and 2-digit
/// `0.0.01`-increment versions (`"0.1.71"` -> `(0, 1, 71)`, `"0.2.01"` -> `(0, 2, 1)`).
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch_str = parts.next().unwrap_or("0");
    if parts.next().is_some() || patch_str.is_empty() {
        return None;
    }
    let patch_raw = patch_str.parse::<u64>().ok()?;
    let patch_hundredths = if patch_str.len() == 1 {
        patch_raw.checked_mul(10)?
    } else {
        patch_raw
    };
    Some((major, minor, patch_hundredths))
}

/// Increments a version string by `+0.0.01` (`0.1.7` -> `0.1.71`, `0.1.99` -> `0.2.00`,
/// `0.2.00` -> `0.2.01`).
pub fn increment_version(current: &str) -> Option<String> {
    let (major, mut minor, mut hundredths) = parse_semver(current)?;
    hundredths = hundredths.checked_add(1)?;
    if hundredths >= 100 {
        minor = minor.checked_add(hundredths / 100)?;
        hundredths %= 100;
    }
    Some(format!("{major}.{minor}.{hundredths:02}"))
}

/// Converts a TermEmu release version (e.g. `"0.2.01"`) to a valid Cargo SemVer string (`"0.2.1"`).
pub fn cargo_semver_string(version: &str) -> Option<String> {
    let (major, minor, hundredths) = parse_semver(version)?;
    Some(format!("{major}.{minor}.{hundredths}"))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

/// Extracts the best matching macOS DMG release asset from GitHub's JSON payload.
pub fn parse_release_json(json: &str) -> Result<Option<ReleaseInfo>> {
    let rel: GhRelease = serde_json::from_str(json).context("failed to parse release JSON")?;
    if rel.draft || rel.prerelease {
        return Ok(None);
    }
    let arch = std::env::consts::ARCH;
    let preferred_tokens: &[&str] = if arch == "aarch64" {
        &["arm64.dmg", "aarch64.dmg", ".dmg"]
    } else {
        &["x86_64.dmg", "x64.dmg", ".dmg"]
    };
    let asset = preferred_tokens.iter().find_map(|needle| {
        rel.assets
            .iter()
            .find(|a| a.name.to_ascii_lowercase().ends_with(needle))
    });
    let Some(asset) = asset else {
        return Ok(None);
    };
    let version = rel.tag_name.trim().trim_start_matches(['v', 'V']).to_string();
    Ok(Some(ReleaseInfo {
        version,
        tag_name: rel.tag_name,
        html_url: rel.html_url,
        asset_name: asset.name.clone(),
        download_url: asset.browser_download_url.clone(),
        digest: asset.digest.clone(),
        published_at: rel.published_at,
        notes: rel.body,
    }))
}

/// Queries GitHub Releases for a newer published DMG release than `current_version`.
pub fn check_for_update(current_version: &str) -> Result<Option<ReleaseInfo>> {
    let out = Command::new("/usr/bin/curl")
        .args([
            "-fsSL",
            "-m",
            "10",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: TermEmu",
            RELEASES_LATEST_API,
        ])
        .output()
        .context("failed to run curl for update check")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("Update check failed: {}", stderr.trim());
    }
    let body = String::from_utf8(out.stdout).context("invalid UTF-8 in release response")?;
    let Some(info) = parse_release_json(&body)? else {
        return Ok(None);
    };
    if is_newer_version(current_version, &info.tag_name) {
        Ok(Some(info))
    } else {
        Ok(None)
    }
}

struct MountGuard {
    mount_point: PathBuf,
}

impl Drop for MountGuard {
    fn drop(&mut self) {
        let _ = Command::new("/usr/bin/hdiutil")
            .args(["detach", "-quiet"])
            .arg(&self.mount_point)
            .status();
    }
}

struct TempUpdateDir {
    path: PathBuf,
}

impl TempUpdateDir {
    fn create() -> Result<Self> {
        let path = std::env::temp_dir().join(format!("termemu-update-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path)
            .with_context(|| format!("failed to create temp dir {}", path.display()))?;
        Ok(Self { path })
    }
}

impl Drop for TempUpdateDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Downloads `release`, checks its SHA-256 digest when supplied by GitHub, mounts the DMG,
/// and replaces `/Applications/TermEmu.app` atomically with rollback on failure.
pub fn download_and_install_update(release: &ReleaseInfo) -> Result<PathBuf> {
    let expected_prefix = format!("https://github.com/{GITHUB_REPO}/releases/download/");
    if !release.download_url.starts_with(&expected_prefix) {
        bail!("Refusing unexpected download URL: {}", release.download_url);
    }

    let tmp = TempUpdateDir::create()?;
    let dmg_path = tmp.path.join(&release.asset_name);
    let dl = Command::new("/usr/bin/curl")
        .args(["-fsSL", "-L", "-m", "180", "-o"])
        .arg(&dmg_path)
        .arg(&release.download_url)
        .output()
        .context("failed to start update download")?;
    if !dl.status.success() {
        bail!(
            "Download failed: {}",
            String::from_utf8_lossy(&dl.stderr).trim()
        );
    }

    if let Some(expected) = release
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let sum_out = Command::new("/usr/bin/shasum")
            .args(["-a", "256"])
            .arg(&dmg_path)
            .output()
            .context("failed to run shasum")?;
        if !sum_out.status.success() {
            bail!("Checksum verification failed");
        }
        let stdout = String::from_utf8_lossy(&sum_out.stdout);
        let actual = stdout.split_whitespace().next().unwrap_or("");
        if !actual.eq_ignore_ascii_case(expected) {
            bail!("SHA-256 mismatch (expected {expected}, got {actual})");
        }
    }

    let mount_point = tmp.path.join("mnt");
    std::fs::create_dir_all(&mount_point).context("failed to create DMG mount point")?;
    let attach = Command::new("/usr/bin/hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-quiet", "-mountpoint"])
        .arg(&mount_point)
        .arg(&dmg_path)
        .output()
        .context("failed to mount DMG")?;
    if !attach.status.success() {
        bail!(
            "Failed to mount DMG: {}",
            String::from_utf8_lossy(&attach.stderr).trim()
        );
    }
    let _guard = MountGuard {
        mount_point: mount_point.clone(),
    };

    let src_app = mount_point.join("TermEmu.app");
    if !src_app.is_dir() {
        bail!("TermEmu.app not found inside {}", release.asset_name);
    }

    let apps_dir = Path::new("/Applications");
    let target_app = apps_dir.join("TermEmu.app");
    let nonce = uuid::Uuid::new_v4().simple();
    let staged_app = apps_dir.join(format!(".TermEmu-update-{nonce}.app"));
    let backup_app = apps_dir.join(format!(".TermEmu-prev-{nonce}.app"));

    let copy = Command::new("/usr/bin/ditto")
        .arg(&src_app)
        .arg(&staged_app)
        .output()
        .context("failed to copy updated app bundle")?;
    if !copy.status.success() {
        let _ = std::fs::remove_dir_all(&staged_app);
        bail!(
            "Failed to copy update into /Applications: {}",
            String::from_utf8_lossy(&copy.stderr).trim()
        );
    }

    // Clear quarantine attribute if present so ad-hoc updates launch cleanly.
    let _ = Command::new("/usr/bin/xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(&staged_app)
        .status();

    let had_existing = target_app.exists();
    if had_existing {
        if let Err(err) = std::fs::rename(&target_app, &backup_app) {
            let _ = std::fs::remove_dir_all(&staged_app);
            bail!("Could not replace existing TermEmu.app: {err}");
        }
    }
    if let Err(err) = std::fs::rename(&staged_app, &target_app) {
        if had_existing && backup_app.exists() {
            let _ = std::fs::rename(&backup_app, &target_app);
        }
        let _ = std::fs::remove_dir_all(&staged_app);
        bail!("Could not finalize TermEmu.app update: {err}");
    }
    if backup_app.exists() {
        let _ = std::fs::remove_dir_all(&backup_app);
    }

    Ok(target_app)
}

/// Schedules a clean macOS relaunch of `app_path` shortly after the current process exits.
pub fn schedule_relaunch(app_path: &Path) -> Result<()> {
    let escaped = app_path.display().to_string().replace('\'', "'\\''");
    Command::new("/bin/sh")
        .args(["-c", &format!("sleep 0.45 && /usr/bin/open -n '{escaped}'")])
        .spawn()
        .context("failed to schedule app relaunch")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_tags_and_prefixes() {
        assert_eq!(parse_semver("v0.1.2"), Some((0, 1, 20)));
        assert_eq!(parse_semver("0.1.7"), Some((0, 1, 70)));
        assert_eq!(parse_semver("v0.1.71"), Some((0, 1, 71)));
        assert_eq!(parse_semver("0.2"), Some((0, 2, 0)));
        assert_eq!(parse_semver("0.2.01"), Some((0, 2, 1)));
        assert_eq!(parse_semver("0.2.10"), Some((0, 2, 10)));
        assert!(is_newer_version("0.1.0", "v0.1.1"));
        assert!(is_newer_version("0.1.7", "v0.1.71"));
        assert!(is_newer_version("0.1.71", "v0.1.72"));
        assert!(is_newer_version("0.1.79", "v0.1.80"));
        assert!(is_newer_version("0.1.99", "v0.2.00"));
        assert!(is_newer_version("0.2.00", "v0.2.01"));
        assert!(is_newer_version("0.2.09", "v0.2.10"));
        assert!(is_newer_version("0.1.9", "v0.2.0"));
        assert!(!is_newer_version("0.1.1", "v0.1.1"));
        assert!(!is_newer_version("0.1.80", "v0.1.8"));
        assert!(!is_newer_version("0.2.01", "v0.2.01"));
        assert!(!is_newer_version("0.2.0", "v0.1.99"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
    }

    #[test]
    fn increments_versions_by_hundredths_and_maps_to_cargo_semver() {
        assert_eq!(increment_version("0.1.7").as_deref(), Some("0.1.71"));
        assert_eq!(increment_version("0.1.71").as_deref(), Some("0.1.72"));
        assert_eq!(increment_version("0.1.79").as_deref(), Some("0.1.80"));
        assert_eq!(increment_version("0.1.99").as_deref(), Some("0.2.00"));
        assert_eq!(increment_version("0.2.00").as_deref(), Some("0.2.01"));
        assert_eq!(increment_version("0.2.09").as_deref(), Some("0.2.10"));
        assert_eq!(increment_version("0.9.99").as_deref(), Some("0.10.00"));

        assert_eq!(cargo_semver_string("0.1.71").as_deref(), Some("0.1.71"));
        assert_eq!(cargo_semver_string("0.2.00").as_deref(), Some("0.2.0"));
        assert_eq!(cargo_semver_string("0.2.01").as_deref(), Some("0.2.1"));
        assert_eq!(cargo_semver_string("0.2.10").as_deref(), Some("0.2.10"));
        assert!(!CURRENT_VERSION.is_empty());
        assert!(parse_semver(CURRENT_VERSION).is_some());
    }

    #[test]
    fn release_json_picks_dmg_asset_and_skips_prereleases() {
        let sample = r#"{
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/justinhandsman/term-emu/releases/tag/v0.2.0",
            "published_at": "2026-12-25T20:00:00Z",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "TermEmu-0.2.0-arm64.dmg",
                    "browser_download_url": "https://github.com/justinhandsman/term-emu/releases/download/v0.2.0/TermEmu-0.2.0-arm64.dmg",
                    "digest": "sha256:abcdef"
                }
            ]
        }"#;
        let parsed = parse_release_json(sample).unwrap().unwrap();
        assert_eq!(parsed.version, "0.2.0");
        assert_eq!(parsed.asset_name, "TermEmu-0.2.0-arm64.dmg");
        assert_eq!(parsed.digest.as_deref(), Some("sha256:abcdef"));

        let pre = sample.replace("\"prerelease\": false", "\"prerelease\": true");
        assert!(parse_release_json(&pre).unwrap().is_none());
    }
}

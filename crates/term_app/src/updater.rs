//! Consent-based updates for bundled macOS builds from GitHub Releases.
use gpui::{App, AsyncApp, PromptButton, PromptLevel};
use semver::Version;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const REPO: &str = "repos/justinhandsman/term-emu/releases";
const AUTH_ERROR: &str = "Can't access TermEmu releases on GitHub. Install GitHub CLI and check your network or run gh auth login.";
static BUSY: AtomicBool = AtomicBool::new(false);

#[derive(Debug)]
struct Release {
    version: Version,
    id: u64,
    digest: String,
}

fn select(data: &Value, current: &str) -> Result<Option<Release>, String> {
    let version = data["tag_name"]
        .as_str()
        .and_then(|s| s.strip_prefix('v'))
        .and_then(|s| Version::parse(s).ok())
        .ok_or("Invalid release version")?;
    if data["draft"] == true
        || data["prerelease"] == true
        || !version.pre.is_empty()
        || !version.build.is_empty()
        || version <= Version::parse(current).map_err(|e| e.to_string())?
    {
        return Ok(None);
    }
    let name = format!("TermEmu-{version}-arm64.dmg");
    let asset = data["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|v| v["name"] == name))
        .ok_or("The Apple Silicon disk image is not available yet.")?;
    let digest = asset["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("GitHub did not supply a valid SHA-256 checksum.")?;
    Ok(Some(Release {
        version,
        id: asset["id"].as_u64().ok_or("Missing release asset ID")?,
        digest: digest.to_ascii_lowercase(),
    }))
}

fn github(endpoint: &str) -> Result<Command, String> {
    // Finder's PATH often excludes Homebrew. Never resolve an executable from a project.
    let gh = [
        "/opt/homebrew/bin/gh",
        "/usr/local/bin/gh",
        "/opt/local/bin/gh",
    ]
    .into_iter()
    .find(|p| Path::new(p).is_file())
    .ok_or(AUTH_ERROR)?;
    let mut cmd = Command::new(gh);
    cmd.current_dir("/")
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null())
        .args([
            "api",
            "--hostname",
            "github.com",
            &format!("{REPO}/{endpoint}"),
        ]);
    Ok(cmd)
}

fn latest() -> Result<Option<Release>, String> {
    let output = github("latest")?.output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(AUTH_ERROR.into());
    }
    select(
        &serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?,
        CURRENT,
    )
}

fn download(release: &Release, dmg: &Path) -> Result<(), String> {
    let status = github(&format!("assets/{}", release.id))?
        .args(["-H", "Accept: application/octet-stream"])
        .stdout(std::fs::File::create_new(dmg).map_err(|e| e.to_string())?)
        .output()
        .map_err(|e| e.to_string())?
        .status;
    if !status.success() {
        return Err("Download failed. Check your connection and GitHub access.".into());
    }
    let mut sha = Sha256::new();
    let mut file = std::fs::File::open(dmg).map_err(|e| e.to_string())?;
    std::io::copy(&mut file, &mut sha).map_err(|e| e.to_string())?;
    if format!("{:x}", sha.finalize()) != release.digest {
        return Err("Checksum mismatch. The update was discarded.".into());
    }
    Ok(())
}

fn bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let app = exe.ancestors().nth(3)?;
    (app.extension()? == "app" && exe.ends_with("Contents/MacOS/term-emu")).then(|| app.to_owned())
}

async fn prompt(cx: &mut AsyncApp, title: &str, detail: &str, install: bool) -> bool {
    let answer = cx.update(|cx| {
        let handle = cx
            .active_window()
            .or_else(|| cx.windows().into_iter().next())?;
        handle
            .update(cx, |_, window, cx| {
                let buttons = if install {
                    vec![
                        PromptButton::cancel("Later"),
                        PromptButton::new("Update and Restart"),
                    ]
                } else {
                    vec![PromptButton::new("OK")]
                };
                window.prompt(PromptLevel::Info, title, Some(detail), &buttons, cx)
            })
            .ok()
    });
    if let Some(answer) = answer {
        return matches!(answer.await, Ok(1));
    }
    false
}

async fn check(cx: &mut AsyncApp, manual: bool) {
    let result = smol::unblock(latest).await;
    let release = match result {
        Ok(Some(release)) => release,
        Ok(None) => {
            if manual {
                prompt(cx, "TermEmu is up to date", CURRENT, false).await;
            }
            return;
        }
        Err(err) => {
            tracing::warn!("Update check: {err}");
            if manual {
                prompt(cx, "Couldn't check for updates", &err, false).await;
            }
            return;
        }
    };
    let Some(app) = bundle() else {
        prompt(
            cx,
            "Update available",
            "Install the TermEmu app from GitHub Releases to use automatic updates.",
            false,
        )
        .await;
        return;
    };
    let title = format!("TermEmu {} is available", release.version);
    let detail = format!(
        "You have {CURRENT}. Download from GitHub and restart TermEmu? Save your work first. Running terminals and agents will stop."
    );
    if !prompt(cx, &title, &detail, true).await {
        return;
    }
    let result = smol::unblock(move || {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let dmg = dir.path().join("update.dmg");
        download(&release, &dmg)?;
        crate::update_install::stage(&dmg, &app, &release.version.to_string())
    })
    .await;
    match result {
        Ok(()) => cx.update(|cx| cx.quit()),
        Err(err) => {
            prompt(cx, "Couldn't install the update", &err, false).await;
        }
    }
}

fn start(cx: &mut App, manual: bool) {
    if BUSY.swap(true, Ordering::Relaxed) {
        return;
    }
    cx.spawn(async move |cx| {
        check(cx, manual).await;
        BUSY.store(false, Ordering::Relaxed);
    })
    .detach();
}

pub fn init(cx: &mut App) {
    cx.on_action::<crate::actions::CheckForUpdates>(|_, cx| start(cx, true));
    if bundle().is_some() {
        cx.spawn(async move |cx| {
            loop {
                cx.update(|cx| start(cx, false));
                smol::Timer::after(Duration::from_secs(24 * 3600)).await;
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stable_newer_release_requires_exact_asset_and_digest() {
        let mut data = json!({"tag_name":"v0.3.10", "assets":[{"name":"TermEmu-0.3.10-arm64.dmg", "id":123, "digest":format!("sha256:{}", "a".repeat(64))}]});
        assert_eq!(select(&data, "0.3.9").unwrap().unwrap().id, 123);
        for current in ["0.3.10", "0.4.0"] {
            assert!(select(&data, current).unwrap().is_none());
        }
        data["prerelease"] = json!(true);
        assert!(select(&data, "0.3.9").unwrap().is_none());
        data["prerelease"] = json!(false);
        data["assets"][0]["digest"] = json!("sha256:bad");
        assert!(select(&data, "0.3.9").is_err());
        data["assets"] = json!([]);
        assert!(select(&data, "0.3.9").is_err());
    }

    #[test]
    #[ignore = "requires GitHub access and downloads the latest DMG"]
    fn verify_github_download_without_installing() {
        let output = github("latest").unwrap().output().unwrap();
        let data = serde_json::from_slice(&output.stdout).unwrap();
        let mut release = select(&data, "0.0.0").unwrap().unwrap();
        let dir = tempfile::tempdir().unwrap();
        download(&release, &dir.path().join("verified.dmg")).unwrap();
        release.digest.clear();
        assert!(
            download(&release, &dir.path().join("bad.dmg"))
                .unwrap_err()
                .contains("Checksum")
        );
    }
}

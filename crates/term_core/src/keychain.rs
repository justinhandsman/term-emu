use anyhow::{Result, anyhow};
use std::process::Command;

const SERVICE_NAME: &str = "term-emu-workbench";

/// Stores a secret string in macOS Keychain via `/usr/bin/security` (zero native FFI deps).
#[cfg(target_os = "macos")]
pub fn keychain_set_secret(account: &str, secret: &str) -> Result<()> {
    let out = Command::new("/usr/bin/security")
        .args([
            "add-generic-password",
            "-U",
            "-s",
            SERVICE_NAME,
            "-a",
            account,
            "-w",
            secret,
        ])
        .output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(anyhow!("Keychain write failed: {err}"));
    }
    Ok(())
}

/// Reads a secret string from macOS Keychain if present.
#[cfg(target_os = "macos")]
pub fn keychain_get_secret(account: &str) -> Option<String> {
    let out = Command::new("/usr/bin/security")
        .args([
            "find-generic-password",
            "-s",
            SERVICE_NAME,
            "-a",
            account,
            "-w",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!val.is_empty()).then_some(val)
}

/// Deletes a secret string from macOS Keychain if present.
#[cfg(target_os = "macos")]
pub fn keychain_delete_secret(account: &str) -> Result<()> {
    let out = Command::new("/usr/bin/security")
        .args(["delete-generic-password", "-s", SERVICE_NAME, "-a", account])
        .output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        // Treat "not found" as idempotent success
        if err.to_ascii_lowercase().contains("could not be found") {
            return Ok(());
        }
        return Err(anyhow!("Keychain delete failed: {err}"));
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn keychain_set_secret(_account: &str, _secret: &str) -> Result<()> {
    Err(anyhow!("OS keychain is only enabled on macOS"))
}

#[cfg(not(target_os = "macos"))]
pub fn keychain_get_secret(_account: &str) -> Option<String> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn keychain_delete_secret(_account: &str) -> Result<()> {
    Ok(())
}

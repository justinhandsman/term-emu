use crate::browser::{host_from_url, registrable_domain};
use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::env;
use std::fmt;
use std::fs;
use std::io::Read;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const OP_STATUS_TIMEOUT_SECS: u64 = 15;
const OP_LIST_TIMEOUT_SECS: u64 = 15;
const OP_GET_TIMEOUT_SECS: u64 = 30;
const OP_POLL_INTERVAL_MS: u64 = 25;
const MAX_OP_STDOUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_OP_STDERR_BYTES: usize = 64 * 1024;
const MAX_OP_ITEM_ID_LEN: usize = 128;

/// Availability and authentication status of the local 1Password CLI (`op`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OnePasswordStatus {
    NotInstalled,
    SignedOut(String),
    Ready {
        account_email: String,
        account_url: String,
    },
}

/// Non-secret metadata for a 1Password Login item returned by `op item list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnePasswordLoginSummary {
    pub id: String,
    pub title: String,
    pub vault_name: String,
    #[serde(default)]
    pub username_hint: String,
    #[serde(default)]
    pub urls: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub updated_at: String,
}

/// Ephemeral in-memory credentials fetched on demand via `op item get --reveal`.
/// Never persisted to disk; `Debug` redacts `password` and `totp`.
#[derive(Clone, PartialEq, Eq)]
pub struct OnePasswordCredentials {
    pub item_id: String,
    pub title: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub totp: Option<String>,
}

impl fmt::Debug for OnePasswordCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OnePasswordCredentials")
            .field("item_id", &self.item_id)
            .field("title", &self.title)
            .field("username", &self.username)
            .field(
                "password",
                &self.password.as_ref().map(|_| "[REDACTED]"),
            )
            .field("totp", &self.totp.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// Resolves the `op` (1Password CLI) executable across `PATH` plus standard macOS/Unix bin dirs.
pub fn resolve_op_binary() -> Option<PathBuf> {
    let mut candidate_dirs: Vec<PathBuf> = Vec::new();
    if let Some(path_os) = env::var_os("PATH") {
        candidate_dirs.extend(env::split_paths(&path_os));
    }
    for standard in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        let p = PathBuf::from(standard);
        if !candidate_dirs.contains(&p) {
            candidate_dirs.push(p);
        }
    }
    for dir in candidate_dirs {
        let full = dir.join("op");
        if is_executable_file(&full) {
            return Some(full);
        }
    }
    None
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .map(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.is_file()).unwrap_or(false)
}

fn augmented_op_path() -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(existing) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&existing));
    }
    for extra in ["/opt/homebrew/bin", "/usr/local/bin"] {
        let p = PathBuf::from(extra);
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }
    env::join_paths(dirs).unwrap_or_else(|_| std::ffi::OsString::from("/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"))
}

fn clean_op_error(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            let _ = chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    let cleaned = out
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        "1Password CLI command failed".to_string()
    } else {
        cleaned
    }
}

/// Runs `op` with non-blocking timeout polling so UI callers never hang indefinitely.
fn run_op_command(args: &[&str], timeout_secs: u64) -> Result<String> {
    let op_bin = resolve_op_binary().ok_or_else(|| {
        anyhow!(
            "1Password CLI (`op`) was not found in PATH, /opt/homebrew/bin, /usr/local/bin, or /usr/bin."
        )
    })?;
    run_op_command_with_binary(&op_bin, args, timeout_secs)
}

fn run_op_command_with_binary(op_bin: &Path, args: &[&str], timeout_secs: u64) -> Result<String> {
    let mut child = Command::new(op_bin)
        .args(args)
        .env("PATH", augmented_op_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("failed to spawn '{}'", op_bin.display()))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_handle = thread::spawn(move || -> Vec<u8> {
        let Some(mut reader) = stdout_pipe else {
            return Vec::new();
        };
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let remaining = MAX_OP_STDOUT_BYTES.saturating_sub(buf.len());
                    if remaining > 0 {
                        buf.extend_from_slice(&chunk[..n.min(remaining)]);
                    }
                }
                Err(_) => break,
            }
        }
        buf
    });

    let stderr_handle = thread::spawn(move || -> Vec<u8> {
        let Some(mut reader) = stderr_pipe else {
            return Vec::new();
        };
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let remaining = MAX_OP_STDERR_BYTES.saturating_sub(buf.len());
                    if remaining > 0 {
                        buf.extend_from_slice(&chunk[..n.min(remaining)]);
                    }
                }
                Err(_) => break,
            }
        }
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(1));
    let status = loop {
        match child.try_wait() {
            Ok(Some(exit_status)) => break exit_status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(anyhow!(
                        "1Password CLI timed out after {timeout_secs}s (check if 1Password Touch ID or unlock prompt is waiting)"
                    ));
                }
                thread::sleep(Duration::from_millis(OP_POLL_INTERVAL_MS));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(err).with_context(|| {
                    format!("failed while waiting for '{}'", op_bin.display())
                });
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();

    if !status.success() {
        // Never include stdout in error diagnostics in case partial secret output was written.
        let stderr_text = String::from_utf8_lossy(&stderr_bytes);
        let detail = if !stderr_text.trim().is_empty() {
            clean_op_error(&stderr_text)
        } else {
            match status.code() {
                Some(code) => format!("1Password CLI exited with status {code}"),
                None => "1Password CLI terminated unexpectedly".to_string(),
            }
        };
        return Err(anyhow!("{detail}"));
    }

    Ok(String::from_utf8_lossy(&stdout_bytes).into_owned())
}

/// Parses `op whoami --format json` output into `(account_email, account_url)`.
pub fn parse_op_whoami_json(raw: &str) -> Result<(String, String)> {
    let val: Value =
        serde_json::from_str(raw).context("failed to parse `op whoami --format json` output")?;
    let email = val
        .get("email")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let url = val
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if email.is_empty() && url.is_empty() {
        return Err(anyhow!(
            "unexpected `op whoami` response: missing email and url"
        ));
    }
    Ok((email, url))
}

/// Checks whether the 1Password CLI (`op`) is installed and signed in.
pub fn check_op_status() -> OnePasswordStatus {
    if resolve_op_binary().is_none() {
        return OnePasswordStatus::NotInstalled;
    }
    match run_op_command(&["whoami", "--format", "json"], OP_STATUS_TIMEOUT_SECS) {
        Ok(raw) => match parse_op_whoami_json(&raw) {
            Ok((account_email, account_url)) => OnePasswordStatus::Ready {
                account_email,
                account_url,
            },
            Err(err) => OnePasswordStatus::SignedOut(clean_op_error(&err.to_string())),
        },
        Err(err) => OnePasswordStatus::SignedOut(clean_op_error(&err.to_string())),
    }
}

/// Parses `op item list --categories Login --format json` output into login summaries.
pub fn parse_op_item_list_json(raw: &str) -> Result<Vec<OnePasswordLoginSummary>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let val: Value = serde_json::from_str(trimmed)
        .context("failed to parse `op item list --format json` output")?;
    let items = val
        .as_array()
        .ok_or_else(|| anyhow!("expected JSON array from `op item list`"))?;

    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if id.is_empty() {
            continue;
        }
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let vault_name = item
            .get("vault")
            .and_then(|v| v.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let username_hint = item
            .get("additional_information")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let urls = item
            .get("urls")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|entry| {
                        entry
                            .get("href")
                            .and_then(Value::as_str)
                            .or_else(|| entry.as_str())
                    })
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let tags = item
            .get("tags")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let updated_at = item
            .get("updated_at")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();

        out.push(OnePasswordLoginSummary {
            id: id.to_string(),
            title,
            vault_name,
            username_hint,
            urls,
            tags,
            updated_at,
        });
    }
    Ok(out)
}

/// Lists all Login items visible to the currently authenticated 1Password CLI session.
pub fn list_op_logins() -> Result<Vec<OnePasswordLoginSummary>> {
    let raw = run_op_command(
        &["item", "list", "--categories", "Login", "--format", "json"],
        OP_LIST_TIMEOUT_SECS,
    )?;
    parse_op_item_list_json(&raw)
}

/// Validates a 1Password item ID to prevent CLI option injection or malformed arguments.
pub fn validate_op_item_id(id: &str) -> Result<&str> {
    if id.is_empty() {
        return Err(anyhow!("1Password item ID cannot be empty"));
    }
    if id.len() > MAX_OP_ITEM_ID_LEN {
        return Err(anyhow!("1Password item ID is too long"));
    }
    if id.starts_with('-') {
        return Err(anyhow!("1Password item ID cannot start with '-'"));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(anyhow!(
            "1Password item ID contains invalid characters (allowed: ASCII alphanumeric, '-', '_')"
        ));
    }
    Ok(id)
}

fn parse_op_item_credentials_with_meta(raw: &str) -> Result<(OnePasswordCredentials, bool)> {
    let val: Value = serde_json::from_str(raw)
        .context("failed to parse `op item get --format json` output")?;
    let item_id = val
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let title = val
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();

    let mut username_primary: Option<String> = None;
    let mut username_fallback: Option<String> = None;
    let mut password_primary: Option<String> = None;
    let mut password_named_concealed: Option<String> = None;
    let mut password_any_concealed: Option<String> = None;
    let mut totp: Option<String> = None;
    let mut has_otp_field = false;

    if let Some(fields) = val.get("fields").and_then(Value::as_array) {
        for field in fields {
            let field_type = field
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let purpose = field
                .get("purpose")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let label = field
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let field_id = field
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let value = field
                .get("value")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());

            if field_type.eq_ignore_ascii_case("OTP") {
                has_otp_field = true;
                if totp.is_none()
                    && let Some(code) = field
                        .get("totp")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                {
                    totp = Some(code.to_string());
                }
                continue;
            }

            if purpose.eq_ignore_ascii_case("USERNAME") {
                if username_primary.is_none()
                    && let Some(v) = value
                {
                    username_primary = Some(v.to_string());
                }
                continue;
            }

            if purpose.eq_ignore_ascii_case("PASSWORD") {
                if password_primary.is_none()
                    && let Some(v) = value
                {
                    password_primary = Some(v.to_string());
                }
                continue;
            }

            if field_type.eq_ignore_ascii_case("CONCEALED") {
                if let Some(v) = value {
                    if password_named_concealed.is_none()
                        && (label.contains("pass") || field_id.contains("pass"))
                    {
                        password_named_concealed = Some(v.to_string());
                    }
                    if password_any_concealed.is_none() {
                        password_any_concealed = Some(v.to_string());
                    }
                }
                continue;
            }

            if username_fallback.is_none()
                && let Some(v) = value
            {
                let looks_like_username = matches!(
                    label.as_str(),
                    "username" | "email" | "e-mail" | "email address" | "user" | "login"
                ) || matches!(
                    field_id.as_str(),
                    "username" | "email" | "user" | "login"
                ) || label.contains("username")
                    || label.contains("email");
                if looks_like_username {
                    username_fallback = Some(v.to_string());
                }
            }
        }
    }

    let creds = OnePasswordCredentials {
        item_id,
        title,
        username: username_primary.or(username_fallback),
        password: password_primary
            .or(password_named_concealed)
            .or(password_any_concealed),
        totp,
    };

    Ok((creds, has_otp_field))
}

/// Parses `op item get <id> --format json --reveal` output into ephemeral credentials.
pub fn parse_op_item_credentials_json(raw: &str) -> Result<OnePasswordCredentials> {
    Ok(parse_op_item_credentials_with_meta(raw)?.0)
}

/// Fetches live credentials for a 1Password Login item on demand (never persisted or logged).
pub fn fetch_op_login_credentials(item_id: &str) -> Result<OnePasswordCredentials> {
    let valid_id = validate_op_item_id(item_id)?;
    let raw = run_op_command(
        &["item", "get", valid_id, "--format", "json", "--reveal"],
        OP_GET_TIMEOUT_SECS,
    )?;
    let (mut creds, has_otp_field) = parse_op_item_credentials_with_meta(&raw)?;
    if creds.item_id.is_empty() {
        creds.item_id = valid_id.to_string();
    }
    if has_otp_field
        && creds.totp.is_none()
        && let Ok(code) = fetch_op_totp_code(valid_id)
    {
        creds.totp = Some(code);
    }
    Ok(creds)
}

/// Fetches the current one-time password (TOTP) code for a 1Password Login item.
pub fn fetch_op_totp_code(item_id: &str) -> Result<String> {
    let valid_id = validate_op_item_id(item_id)?;
    let raw = run_op_command(
        &["item", "get", valid_id, "--otp"],
        OP_GET_TIMEOUT_SECS,
    )?;
    let code = raw.trim().to_string();
    if code.is_empty() {
        return Err(anyhow!("1Password did not return a TOTP code for this item"));
    }
    Ok(code)
}

fn is_ip_host(host: &str) -> bool {
    if host.parse::<Ipv4Addr>().is_ok() {
        return true;
    }
    let unbracketed = host.trim_start_matches('[').trim_end_matches(']');
    unbracketed.parse::<Ipv6Addr>().is_ok()
}

/// Scores how well a 1Password login matches `current_url`:
/// - `3`: exact host match (`admin.example.com == admin.example.com`)
/// - `2`: registrable domain match (`example.com == example.com`)
/// - `1`: title contains the primary domain label (length >= 3, e.g. `"github"` in `"GitHub Work"`)
/// - `0`: no match
pub fn score_login_for_url(login: &OnePasswordLoginSummary, current_url: &str) -> u8 {
    let Some(current_host) = host_from_url(current_url) else {
        return 0;
    };
    let current_reg = registrable_domain(&current_host);

    let mut best_score = 0u8;
    for url in &login.urls {
        let Some(login_host) = host_from_url(url) else {
            continue;
        };
        if login_host == current_host {
            return 3;
        }
        if !current_reg.is_empty() && registrable_domain(&login_host) == current_reg {
            best_score = best_score.max(2);
        }
    }

    if best_score >= 2 {
        return best_score;
    }

    if !is_ip_host(&current_reg)
        && let Some(primary_label) = current_reg.split('.').next()
        && primary_label.len() >= 3
        && login.title.to_ascii_lowercase().contains(primary_label)
    {
        return 1;
    }

    0
}

fn login_matches_query(login: &OnePasswordLoginSummary, tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let title_lower = login.title.to_ascii_lowercase();
    let user_lower = login.username_hint.to_ascii_lowercase();
    let vault_lower = login.vault_name.to_ascii_lowercase();
    let urls_lower: Vec<String> = login.urls.iter().map(|u| u.to_ascii_lowercase()).collect();
    let tags_lower: Vec<String> = login.tags.iter().map(|t| t.to_ascii_lowercase()).collect();

    tokens.iter().all(|tok| {
        title_lower.contains(tok)
            || user_lower.contains(tok)
            || vault_lower.contains(tok)
            || urls_lower.iter().any(|u| u.contains(tok))
            || tags_lower.iter().any(|t| t.contains(tok))
    })
}

/// Partitions logins into `(matching_this_site, other_logins)`, filtering both by
/// case-insensitive multi-token `query` and sorting by match score desc, title asc.
pub fn partition_and_filter_logins<'a>(
    logins: &'a [OnePasswordLoginSummary],
    current_url: &str,
    query: &str,
) -> (
    Vec<&'a OnePasswordLoginSummary>,
    Vec<&'a OnePasswordLoginSummary>,
) {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|t| t.to_ascii_lowercase())
        .filter(|t| !t.is_empty())
        .collect();

    let mut matched: Vec<(u8, &'a OnePasswordLoginSummary)> = Vec::new();
    let mut others: Vec<&'a OnePasswordLoginSummary> = Vec::new();

    for login in logins {
        if !login_matches_query(login, &tokens) {
            continue;
        }
        let score = score_login_for_url(login, current_url);
        if score > 0 {
            matched.push((score, login));
        } else {
            others.push(login);
        }
    }

    matched.sort_by(|(score_a, a), (score_b, b)| {
        score_b
            .cmp(score_a)
            .then_with(|| a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase()))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| {
                a.username_hint
                    .to_ascii_lowercase()
                    .cmp(&b.username_hint.to_ascii_lowercase())
            })
    });

    others.sort_by(|a, b| {
        a.title
            .to_ascii_lowercase()
            .cmp(&b.title.to_ascii_lowercase())
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| {
                a.username_hint
                    .to_ascii_lowercase()
                    .cmp(&b.username_hint.to_ascii_lowercase())
            })
    });

    (
        matched.into_iter().map(|(_, login)| login).collect(),
        others,
    )
}

fn js_json_literal<T: Serialize>(value: &T) -> String {
    let json = serde_json::to_string(value).unwrap_or_else(|_| "null".to_string());
    json.replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
        .replace("</", "<\\/")
}

/// Generates a framework-safe (React/Next.js/Vue/Angular/HTML) JavaScript snippet that fills
/// visible username and/or password inputs and returns `JSON.stringify({ filledUsername, filledPassword })`.
pub fn build_autofill_javascript(username: Option<&str>, password: Option<&str>) -> String {
    let username_js = js_json_literal(&username);
    let password_js = js_json_literal(&password);

    format!(
        r#"(() => {{
  const username = {username_js};
  const password = {password_js};
  const setNativeValue = (el, val) => {{
    if (!el || val === null || val === undefined) return false;
    const proto = el instanceof HTMLTextAreaElement
      ? HTMLTextAreaElement.prototype
      : HTMLInputElement.prototype;
    const desc = Object.getOwnPropertyDescriptor(proto, 'value');
    el.focus();
    if (desc && typeof desc.set === 'function') {{
      desc.set.call(el, val);
    }} else {{
      el.value = val;
    }}
    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
    el.dispatchEvent(new Event('blur', {{ bubbles: true }}));
    return true;
  }};
  const isVisible = (el) => {{
    if (!el || el.disabled || el.readOnly) return false;
    const t = (el.type || 'text').toLowerCase();
    if (
      t === 'hidden' || t === 'submit' || t === 'button' ||
      t === 'checkbox' || t === 'radio' || t === 'file' ||
      t === 'image' || t === 'reset'
    ) return false;
    const style = window.getComputedStyle(el);
    if (!style || style.display === 'none' || style.visibility === 'hidden' || style.opacity === '0') {{
      return false;
    }}
    if (el.offsetParent === null && style.position !== 'fixed') return false;
    const rect = el.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  }};
  const collectInputs = (root, out) => {{
    if (!root) return;
    for (const el of root.querySelectorAll('input')) {{
      out.push(el);
    }}
    for (const el of root.querySelectorAll('*')) {{
      if (el.shadowRoot) collectInputs(el.shadowRoot, out);
    }}
  }};
  const allInputs = [];
  collectInputs(document, allInputs);
  const visible = allInputs.filter(isVisible);
  const isPasswordField = (el) => {{
    const t = (el.type || '').toLowerCase();
    const ac = (el.getAttribute('autocomplete') || '').toLowerCase();
    return t === 'password' || ac.includes('password');
  }};
  const isTextLike = (el) => {{
    const t = (el.type || 'text').toLowerCase();
    return t === 'text' || t === 'email' || t === 'tel' || t === 'url' || t === 'search' || t === '';
  }};
  const hintText = (el) => [
    el.name || '',
    el.id || '',
    el.placeholder || '',
    el.getAttribute('aria-label') || '',
    el.getAttribute('autocomplete') || ''
  ].join(' ').toLowerCase();
  const userPattern = /email|e-mail|user|login|account|identifier/;
  const passEl = visible.find(isPasswordField) || null;
  let userEl = visible.find((el) => el !== passEl && (el.type || '').toLowerCase() === 'email')
    || visible.find((el) => el !== passEl && (el.getAttribute('autocomplete') || '').toLowerCase().includes('username'))
    || visible.find((el) => el !== passEl && isTextLike(el) && userPattern.test(hintText(el)))
    || null;
  if (!userEl && passEl) {{
    const passIdx = visible.indexOf(passEl);
    for (let i = passIdx - 1; i >= 0; i--) {{
      if (isTextLike(visible[i])) {{
        userEl = visible[i];
        break;
      }}
    }}
  }}
  let filledUsername = false;
  let filledPassword = false;
  if (username !== null && username !== '' && userEl) {{
    filledUsername = setNativeValue(userEl, username);
  }}
  if (password !== null && password !== '' && passEl) {{
    filledPassword = setNativeValue(passEl, password);
  }}
  return JSON.stringify({{ filledUsername, filledPassword }});
}})()"#
    )
}

/// Generates a framework-safe JavaScript snippet that fills either a single OTP field
/// or split multi-box OTP inputs (e.g. 6 consecutive `maxlength=1` fields) and returns
/// `JSON.stringify({ filledTotp })`.
pub fn build_totp_autofill_javascript(otp: &str) -> String {
    let otp_js = js_json_literal(&otp);

    format!(
        r#"(() => {{
  const rawOtp = {otp_js};
  const otp = typeof rawOtp === 'string' ? rawOtp.trim() : '';
  const chars = otp.replace(/\s+/g, '');
  if (!chars) return JSON.stringify({{ filledTotp: false }});
  const setNativeValue = (el, val) => {{
    if (!el || val === null || val === undefined) return false;
    const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value');
    el.focus();
    if (desc && typeof desc.set === 'function') {{
      desc.set.call(el, val);
    }} else {{
      el.value = val;
    }}
    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
    el.dispatchEvent(new Event('blur', {{ bubbles: true }}));
    return true;
  }};
  const isVisible = (el) => {{
    if (!el || el.disabled || el.readOnly) return false;
    const t = (el.type || 'text').toLowerCase();
    if (
      t === 'hidden' || t === 'submit' || t === 'button' ||
      t === 'checkbox' || t === 'radio' || t === 'file' ||
      t === 'image' || t === 'reset'
    ) return false;
    const style = window.getComputedStyle(el);
    if (!style || style.display === 'none' || style.visibility === 'hidden' || style.opacity === '0') {{
      return false;
    }}
    if (el.offsetParent === null && style.position !== 'fixed') return false;
    const rect = el.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  }};
  const collectInputs = (root, out) => {{
    if (!root) return;
    for (const el of root.querySelectorAll('input')) {{
      out.push(el);
    }}
    for (const el of root.querySelectorAll('*')) {{
      if (el.shadowRoot) collectInputs(el.shadowRoot, out);
    }}
  }};
  const allInputs = [];
  collectInputs(document, allInputs);
  const visible = allInputs.filter(isVisible);
  const isOtpCandidateType = (el) => {{
    const t = (el.type || 'text').toLowerCase();
    return t === 'text' || t === 'tel' || t === 'number' || t === 'password' || t === '';
  }};
  const isSingleCharBox = (el) => {{
    if (!isOtpCandidateType(el)) return false;
    const ml = el.getAttribute('maxlength');
    return ml === '1' || el.maxLength === 1;
  }};
  const findSplitBoxes = (inputs, expectedLen) => {{
    let run = [];
    for (const el of inputs) {{
      if (isSingleCharBox(el)) {{
        run.push(el);
        if (run.length === expectedLen) return run;
      }} else {{
        run = [];
      }}
    }}
    return null;
  }};
  let filledTotp = false;
  if (chars.length >= 4 && chars.length <= 8) {{
    const boxes = findSplitBoxes(visible, chars.length);
    if (boxes) {{
      let allFilled = true;
      for (let i = 0; i < boxes.length; i++) {{
        if (!setNativeValue(boxes[i], chars[i])) allFilled = false;
      }}
      filledTotp = allFilled;
    }}
  }}
  if (!filledTotp) {{
    const hintText = (el) => [
      el.name || '',
      el.id || '',
      el.placeholder || '',
      el.getAttribute('aria-label') || '',
      el.getAttribute('autocomplete') || ''
    ].join(' ').toLowerCase();
    const otpPattern = /one-time-code|otp|totp|2fa|mfa|code|token|pin|passcode|verification/;
    const singleEl = visible.find((el) => (el.getAttribute('autocomplete') || '').toLowerCase().includes('one-time-code'))
      || visible.find((el) => isOtpCandidateType(el) && !isSingleCharBox(el) && otpPattern.test(hintText(el)))
      || (document.activeElement instanceof HTMLInputElement && isVisible(document.activeElement) && isOtpCandidateType(document.activeElement) ? document.activeElement : null);
    if (singleEl) {{
      filledTotp = setNativeValue(singleEl, otp);
    }}
  }}
  return JSON.stringify({{ filledTotp }});
}})()"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_op_whoami_json_valid_and_invalid() {
        let raw = r#"{
            "url": "https://my.1password.com",
            "email": "alice@example.com",
            "user_uuid": "USER123",
            "account_uuid": "ACCT456"
        }"#;
        let (email, url) = parse_op_whoami_json(raw).expect("valid whoami json");
        assert_eq!(email, "alice@example.com");
        assert_eq!(url, "https://my.1password.com");

        assert!(parse_op_whoami_json("{}").is_err());
        assert!(parse_op_whoami_json("not json").is_err());
    }

    #[test]
    fn parse_op_item_list_json_extracts_all_fields() {
        let raw = r#"[
            {
                "id": "abc123def456",
                "title": "GitHub Work",
                "vault": { "id": "v1", "name": "Engineering" },
                "additional_information": "alice@company.com",
                "urls": [
                    { "label": "website", "primary": true, "href": "https://github.com/login" },
                    { "label": "alt", "href": "https://gist.github.com" }
                ],
                "tags": ["dev", "sso"],
                "updated_at": "2025-11-01T10:00:00Z"
            },
            {
                "id": "xyz987",
                "title": "Minimal Login",
                "vault": { "id": "v2", "name": "Personal" }
            }
        ]"#;

        let items = parse_op_item_list_json(raw).expect("parse list");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "abc123def456");
        assert_eq!(items[0].title, "GitHub Work");
        assert_eq!(items[0].vault_name, "Engineering");
        assert_eq!(items[0].username_hint, "alice@company.com");
        assert_eq!(
            items[0].urls,
            vec![
                "https://github.com/login".to_string(),
                "https://gist.github.com".to_string()
            ]
        );
        assert_eq!(items[0].tags, vec!["dev".to_string(), "sso".to_string()]);
        assert_eq!(items[0].updated_at, "2025-11-01T10:00:00Z");

        assert_eq!(items[1].id, "xyz987");
        assert_eq!(items[1].vault_name, "Personal");
        assert!(items[1].username_hint.is_empty());
        assert!(items[1].urls.is_empty());
        assert!(items[1].tags.is_empty());

        assert!(parse_op_item_list_json("").expect("empty string").is_empty());
        assert!(parse_op_item_list_json("[]").expect("empty array").is_empty());
        assert!(parse_op_item_list_json("{}").is_err());
    }

    #[test]
    fn parse_op_item_credentials_json_primary_fallbacks_and_redacted_debug() {
        let primary_json = r#"{
            "id": "item_01",
            "title": "GitHub",
            "fields": [
                { "id": "username", "type": "STRING", "purpose": "USERNAME", "label": "username", "value": "octocat" },
                { "id": "password", "type": "CONCEALED", "purpose": "PASSWORD", "label": "password", "value": "s3cr3t-pass!" },
                { "id": "TOTP_1", "type": "OTP", "label": "one-time password", "value": "otpauth://totp/...", "totp": "654321" }
            ]
        }"#;

        let creds = parse_op_item_credentials_json(primary_json).expect("primary creds");
        assert_eq!(creds.item_id, "item_01");
        assert_eq!(creds.title, "GitHub");
        assert_eq!(creds.username.as_deref(), Some("octocat"));
        assert_eq!(creds.password.as_deref(), Some("s3cr3t-pass!"));
        assert_eq!(creds.totp.as_deref(), Some("654321"));

        // Verify Debug never leaks password or totp
        let debug_str = format!("{creds:?}");
        assert!(!debug_str.contains("s3cr3t-pass!"));
        assert!(!debug_str.contains("654321"));
        assert!(debug_str.contains("[REDACTED]"));

        // Fallback matching when purpose is absent and OTP lacks live totp field
        let fallback_json = r#"{
            "id": "item_02",
            "title": "Legacy Portal",
            "fields": [
                { "id": "email_field", "type": "STRING", "label": "Email Address", "value": "legacy@example.com" },
                { "id": "secret_key", "type": "CONCEALED", "label": "Portal Password", "value": "fallback-pw" },
                { "id": "otp_field", "type": "OTP", "label": "2FA", "value": "otpauth://totp/legacy" }
            ]
        }"#;
        let (fallback, has_otp) =
            parse_op_item_credentials_with_meta(fallback_json).expect("fallback creds");
        assert_eq!(fallback.username.as_deref(), Some("legacy@example.com"));
        assert_eq!(fallback.password.as_deref(), Some("fallback-pw"));
        assert_eq!(fallback.totp, None);
        assert!(has_otp);

        // Missing fields array succeeds with None values
        let bare = parse_op_item_credentials_json(r#"{"id":"item_03","title":"Empty"}"#)
            .expect("bare item");
        assert_eq!(bare.username, None);
        assert_eq!(bare.password, None);
        assert_eq!(bare.totp, None);
    }

    #[test]
    fn validate_op_item_id_blocks_injection_and_accepts_valid_ids() {
        assert!(validate_op_item_id("abc123xyz7890").is_ok());
        assert!(validate_op_item_id("550e8400-e29b-41d4-a716-446655440000").is_ok());
        assert!(validate_op_item_id("item_123-ABC").is_ok());

        assert!(validate_op_item_id("").is_err());
        assert!(validate_op_item_id("   ").is_err());
        assert!(validate_op_item_id("--vault").is_err());
        assert!(validate_op_item_id("-v").is_err());
        assert!(validate_op_item_id("id with spaces").is_err());
        assert!(validate_op_item_id("abc;rm -rf /").is_err());
        assert!(validate_op_item_id("abc/def").is_err());
        assert!(validate_op_item_id("abc\ndef").is_err());
    }

    #[test]
    fn score_login_and_partition_filter_order_correctly() {
        let exact_host = OnePasswordLoginSummary {
            id: "1".to_string(),
            title: "Acme Admin".to_string(),
            vault_name: "Work".to_string(),
            username_hint: "admin@acme-corp.com".to_string(),
            urls: vec!["https://admin.acme-corp.com/login".to_string()],
            tags: vec!["prod".to_string()],
            updated_at: String::new(),
        };
        let same_root = OnePasswordLoginSummary {
            id: "2".to_string(),
            title: "Acme App".to_string(),
            vault_name: "Work".to_string(),
            username_hint: "user@acme-corp.com".to_string(),
            urls: vec!["https://app.acme-corp.com".to_string()],
            tags: vec!["prod".to_string()],
            updated_at: String::new(),
        };
        let title_match = OnePasswordLoginSummary {
            id: "3".to_string(),
            title: "Acme-Corp Legacy SSO".to_string(),
            vault_name: "Archive".to_string(),
            username_hint: "legacy@corp.io".to_string(),
            urls: vec!["https://sso.okta.com".to_string()],
            tags: vec!["sso".to_string()],
            updated_at: String::new(),
        };
        let unrelated_b = OnePasswordLoginSummary {
            id: "4".to_string(),
            title: "Zebra Cloud".to_string(),
            vault_name: "Personal".to_string(),
            username_hint: "me@zebra.io".to_string(),
            urls: vec!["https://zebra.io".to_string()],
            tags: vec![],
            updated_at: String::new(),
        };
        let unrelated_a = OnePasswordLoginSummary {
            id: "5".to_string(),
            title: "Alpha Mail".to_string(),
            vault_name: "Personal".to_string(),
            username_hint: "me@alpha.io".to_string(),
            urls: vec!["https://mail.alpha.io".to_string()],
            tags: vec!["email".to_string()],
            updated_at: String::new(),
        };

        let current = "https://admin.acme-corp.com/settings";
        assert_eq!(score_login_for_url(&exact_host, current), 3);
        assert_eq!(score_login_for_url(&same_root, current), 2);
        assert_eq!(score_login_for_url(&title_match, current), 1);
        assert_eq!(score_login_for_url(&unrelated_a, current), 0);
        assert_eq!(score_login_for_url(&exact_host, "about:meridian"), 0);

        let logins = vec![
            unrelated_b,
            title_match,
            same_root,
            unrelated_a,
            exact_host,
        ];

        let (matched, others) = partition_and_filter_logins(&logins, current, "");
        assert_eq!(
            matched.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(),
            vec!["1", "2", "3"]
        );
        assert_eq!(
            others.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(),
            vec!["5", "4"]
        );

        // Multi-token search filters both partitions across title, vault, tags, username, URLs
        let (matched_q, others_q) = partition_and_filter_logins(&logins, current, "work prod");
        assert_eq!(
            matched_q.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(),
            vec!["1", "2"]
        );
        assert!(others_q.is_empty());

        let (matched_email, others_email) =
            partition_and_filter_logins(&logins, current, "personal email");
        assert!(matched_email.is_empty());
        assert_eq!(
            others_email.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(),
            vec!["5"]
        );
    }

    #[test]
    fn autofill_js_generators_escape_special_chars_and_embed_cleanly() {
        let tricky_user = "alice\"+';\n\\</script>";
        let tricky_pass = "p@ss'\"\\\r\n\u{2028}end";
        let js = build_autofill_javascript(Some(tricky_user), Some(tricky_pass));

        assert!(js.starts_with("(() => {"));
        assert!(js.ends_with("})()"));
        assert!(js.contains("Object.getOwnPropertyDescriptor(proto, 'value')"));
        assert!(js.contains("new Event('input', { bubbles: true })"));
        assert!(js.contains("new Event('change', { bubbles: true })"));
        assert!(js.contains("new Event('blur', { bubbles: true })"));
        assert!(js.contains("JSON.stringify({ filledUsername, filledPassword })"));
        // Verify raw unescaped closing script tag or raw newline injection is absent
        assert!(!js.contains("</script>"));
        assert!(js.contains("<\\/script>"));
        assert!(js.contains("\\u2028"));

        let pass_only = build_autofill_javascript(None, Some("only-pass"));
        assert!(pass_only.contains("const username = null;"));
        assert!(pass_only.contains("const password = \"only-pass\";"));

        let totp_js = build_totp_autofill_javascript("123456\"\\</script>");
        assert!(totp_js.starts_with("(() => {"));
        assert!(totp_js.ends_with("})()"));
        assert!(totp_js.contains("one-time-code"));
        assert!(totp_js.contains("maxlength"));
        assert!(totp_js.contains("JSON.stringify({ filledTotp })"));
        assert!(!totp_js.contains("</script>"));
    }
}

use crate::agent::{McpConfigScope, McpServerEntry, McpTransport};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::net::{SocketAddr, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const LAYERFS_CALLER: &str = "term-emu";

pub const LAYERFS_INSTALL_CMD: &str = "(dir=\"$HOME/.cache/term-emu/layerfs\"; if git -C \"$dir\" rev-parse --is-inside-work-tree >/dev/null 2>&1 && [ -f \"$dir/Cargo.toml\" ]; then git -C \"$dir\" pull --ff-only; else rm -rf \"$dir\" && mkdir -p \"$HOME/.cache/term-emu\" && git clone https://github.com/Ephemeral-AI-Lab/layerfs \"$dir\"; fi && cd \"$dir\" && cargo build --release --locked -p layerfs-cli -p layerfs-daemon && mkdir -p ~/.local/bin && cp target/release/layerfs target/release/layerfs-daemon ~/.local/bin/ && ~/.local/bin/layerfs home init --caller term-emu)";

pub const EPHEMERAL_SANDBOX_INSTALL_CMD: &str = "mkdir -p ~/.local/ephemeral-sandbox && cd ~/.local/ephemeral-sandbox && curl -fsSLO https://github.com/Ephemeral-AI-Lab/ephemeral-sandbox/releases/latest/download/ephemeral-sandbox-macos-arm64.tar.gz && tar -xzf ephemeral-sandbox-macos-arm64.tar.gz && echo 'Installed to ~/.local/ephemeral-sandbox/ephemeral-sandbox-macos-arm64'";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerFsWorkspaceInfo {
    pub handle: String,
    pub project: String,
    pub branch: String,
    pub mount_path: PathBuf,
    pub source_dir: PathBuf,
    pub changed_files: Vec<LayerFsFileChange>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerFsFileChange {
    pub path: String,
    pub change: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IsolationInfraStatus {
    pub layerfs_binary: Option<PathBuf>,
    pub layerfs_daemon_binary: Option<PathBuf>,
    pub layerfs_home_ready: bool,
    pub layerfs_mcp_available: bool,
    pub sandbox_manager_binary: Option<PathBuf>,
    pub sandbox_mcp_binary: Option<PathBuf>,
    pub sandbox_gateway_script: Option<PathBuf>,
    pub sandbox_gateway_running: bool,
    pub sandbox_gateway_token_exists: bool,
    pub docker_running: bool,
}

impl IsolationInfraStatus {
    pub fn layerfs_fully_ready(&self) -> bool {
        self.layerfs_binary.is_some()
            && self.layerfs_daemon_binary.is_some()
            && self.layerfs_home_ready
    }

    pub fn sandbox_installed(&self) -> bool {
        self.sandbox_mcp_binary.is_some()
            || self.sandbox_manager_binary.is_some()
            || self.sandbox_gateway_script.is_some()
    }

    pub fn sandbox_bin_dir(&self) -> Option<PathBuf> {
        self.sandbox_manager_binary
            .as_ref()
            .or(self.sandbox_mcp_binary.as_ref())
            .or(self.sandbox_gateway_script.as_ref())
            .and_then(|p| p.parent().map(Path::to_path_buf))
    }
}

fn layerfs_cmd(bin: &Path) -> Command {
    let mut cmd = Command::new(bin);
    cmd.env("LAYERFS_CALLER", LAYERFS_CALLER);
    cmd
}

fn extract_layerfs_error(out: &std::process::Output) -> String {
    for raw in [&out.stdout, &out.stderr] {
        if let Ok(v) = serde_json::from_slice::<Value>(raw) {
            if let Some(msg) = v.get("message").and_then(Value::as_str) {
                return msg.trim().to_string();
            }
            if let Some(err) = v.get("error").and_then(Value::as_str) {
                return err.trim().to_string();
            }
        }
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !stderr.is_empty() {
        return stderr;
    }
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn find_binary(names: &[&str], extra_dirs: &[PathBuf]) -> Option<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    for dir in extra_dirs {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn common_extra_dirs() -> Vec<PathBuf> {
    let mut dirs_vec = Vec::new();
    if let Some(home) = dirs::home_dir() {
        dirs_vec.push(home.join(".local").join("bin"));
        dirs_vec.push(home.join(".cargo").join("bin"));
        dirs_vec.push(home.join(".local").join("ephemeral-sandbox").join("bin"));
        dirs_vec.push(
            home.join(".local")
                .join("ephemeral-sandbox")
                .join("ephemeral-sandbox-macos-arm64")
                .join("bin"),
        );
        dirs_vec.push(home.join("ephemeral-sandbox-macos-arm64").join("bin"));
    }
    dirs_vec.push(PathBuf::from("/opt/homebrew/bin"));
    dirs_vec.push(PathBuf::from("/usr/local/bin"));
    dirs_vec
}

fn is_sandbox_gateway_listening() -> bool {
    let addr: SocketAddr = ([127, 0, 0, 1], 7878).into();
    TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_ok()
}

fn is_docker_running() -> bool {
    let extra = common_extra_dirs();
    let Some(docker) = find_binary(&["docker"], &extra) else {
        return false;
    };
    Command::new(docker)
        .arg("info")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

const ISOLATION_INFRA_CACHE_TTL: Duration = Duration::from_secs(30);

fn isolation_infra_cache() -> &'static Mutex<Option<(Instant, IsolationInfraStatus)>> {
    static CACHE: OnceLock<Mutex<Option<(Instant, IsolationInfraStatus)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

pub fn invalidate_isolation_infra_cache() {
    if let Ok(mut guard) = isolation_infra_cache().lock() {
        *guard = None;
    }
}

pub fn detect_isolation_infra() -> IsolationInfraStatus {
    if let Ok(guard) = isolation_infra_cache().lock()
        && let Some((ts, ref cached)) = *guard
        && ts.elapsed() < ISOLATION_INFRA_CACHE_TTL
    {
        return cached.clone();
    }
    let fresh = detect_isolation_infra_uncached();
    if let Ok(mut guard) = isolation_infra_cache().lock() {
        *guard = Some((Instant::now(), fresh.clone()));
    }
    fresh
}

fn detect_isolation_infra_uncached() -> IsolationInfraStatus {
    let extra = common_extra_dirs();
    let layerfs_binary = find_binary(&["layerfs"], &extra);
    let layerfs_daemon_binary = layerfs_binary
        .as_ref()
        .map(|b| b.with_file_name("layerfs-daemon"))
        .filter(|p| p.is_file())
        .or_else(|| find_binary(&["layerfs-daemon"], &extra));

    let layerfs_home_ready = layerfs_binary
        .as_ref()
        .and_then(|bin| {
            layerfs_cmd(bin)
                .args(["home", "get", "--caller", LAYERFS_CALLER, "--json"])
                .output()
                .ok()
        })
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
        .is_some_and(|v| v.get("state").and_then(Value::as_str) == Some("ready"));

    let layerfs_mcp_available = find_binary(&["layerfs-mcp", "npx"], &extra).is_some();
    let sandbox_manager_binary = find_binary(&["sandbox-manager-cli"], &extra);
    let sandbox_mcp_binary = find_binary(&["sandbox-mcp"], &extra);
    let sandbox_gateway_script = find_binary(
        &[
            "start-sandbox-macos-docker-gateway",
            "start-sandbox-docker-gateway",
        ],
        &extra,
    );
    let sandbox_gateway_running = is_sandbox_gateway_listening();
    let sandbox_gateway_token_exists = dirs::home_dir()
        .map(|h| h.join(".ephemeral-sandbox").join("gateway.token").is_file())
        .unwrap_or(false);
    let docker_running = sandbox_gateway_running || is_docker_running();

    IsolationInfraStatus {
        layerfs_binary,
        layerfs_daemon_binary,
        layerfs_home_ready,
        layerfs_mcp_available,
        sandbox_manager_binary,
        sandbox_mcp_binary,
        sandbox_gateway_script,
        sandbox_gateway_running,
        sandbox_gateway_token_exists,
        docker_running,
    }
}

/// Automatically initializes LayerFS home (`layerfs home init --caller term-emu --json`)
/// if `layerfs` is installed and not yet initialized.
pub fn ensure_layerfs_home_ready() -> Result<bool> {
    let infra = detect_isolation_infra();
    let Some(bin) = infra.layerfs_binary else {
        return Ok(false);
    };
    if infra.layerfs_home_ready {
        return Ok(true);
    }
    let out = layerfs_cmd(&bin)
        .args(["home", "init", "--caller", LAYERFS_CALLER, "--json"])
        .output()
        .context("failed to run layerfs home init")?;
    if !out.status.success() {
        bail!("layerfs home init failed: {}", extract_layerfs_error(&out));
    }
    invalidate_isolation_infra_cache();
    Ok(true)
}

/// Automatically launches the Ephemeral Sandbox Docker gateway in the background when installed,
/// Docker Desktop is running, and `127.0.0.1:7878` is not yet listening.
pub fn ensure_ephemeral_sandbox_gateway() -> Result<bool> {
    if is_sandbox_gateway_listening() {
        if let Ok(guard) = isolation_infra_cache().lock()
            && guard
                .as_ref()
                .is_some_and(|(_, st)| !st.sandbox_gateway_running)
        {
            drop(guard);
            invalidate_isolation_infra_cache();
        }
        return Ok(true);
    }
    let infra = detect_isolation_infra();
    let Some(script) = infra.sandbox_gateway_script else {
        return Ok(false);
    };
    if !infra.docker_running {
        return Ok(false);
    }
    let mut cmd = Command::new(&script);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(bin_dir) = script.parent() {
        let cur_path = std::env::var("PATH").unwrap_or_default();
        cmd.env("PATH", format!("{}:{cur_path}", bin_dir.display()));
    }
    cmd.spawn()
        .with_context(|| format!("failed to start {}", script.display()))?;

    // Give the gateway up to 2.5s to bind 127.0.0.1:7878.
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(250));
        if is_sandbox_gateway_listening() {
            invalidate_isolation_infra_cache();
            return Ok(true);
        }
    }
    let ok = is_sandbox_gateway_listening();
    if ok {
        invalidate_isolation_infra_cache();
    }
    Ok(ok)
}

/// Returns environment variables so OMP ACP sessions automatically inherit LayerFS caller
/// identity and Ephemeral Sandbox CLI / gateway socket / auth token.
pub fn isolation_env_vars() -> Vec<(String, String)> {
    let mut vars = vec![("LAYERFS_CALLER".to_string(), LAYERFS_CALLER.to_string())];
    let infra = detect_isolation_infra();
    if let Some(bin_dir) = infra.sandbox_bin_dir() {
        let cur_path = std::env::var("PATH").unwrap_or_default();
        if !cur_path.contains(&bin_dir.to_string_lossy().as_ref()) {
            vars.push((
                "PATH".to_string(),
                format!("{}:{cur_path}", bin_dir.display()),
            ));
        }
    }
    if infra.sandbox_gateway_running || infra.sandbox_gateway_token_exists {
        vars.push((
            "SANDBOX_GATEWAY_SOCKET".to_string(),
            "127.0.0.1:7878".to_string(),
        ));
        if let Some(token) = dirs::home_dir()
            .map(|h| h.join(".ephemeral-sandbox").join("gateway.token"))
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            vars.push(("SANDBOX_GATEWAY_AUTH_TOKEN".to_string(), token));
        }
    }
    vars
}

/// Builds auto-attached MCP server entries for **LayerFS** (`@layerfs/mcp`) and
/// **Ephemeral Sandbox** (`sandbox-mcp --set management|runtime|observability`) when enabled.
pub fn build_isolation_mcp_servers(
    attach_layerfs: bool,
    layerfs_admin_profile: bool,
    attach_sandbox_mgmt: bool,
    attach_sandbox_runtime: bool,
    attach_sandbox_obs: bool,
) -> Vec<McpServerEntry> {
    let infra = detect_isolation_infra();
    let mut out = Vec::new();

    if attach_layerfs {
        let extra = common_extra_dirs();
        let (cmd, args) = if let Some(bin) = find_binary(&["layerfs-mcp"], &extra) {
            let mut a = Vec::new();
            if layerfs_admin_profile {
                a.push("--profile".to_string());
                a.push("admin".to_string());
            }
            (bin.to_string_lossy().into_owned(), a)
        } else {
            let mut a = vec!["-y".to_string(), "@layerfs/mcp".to_string()];
            if layerfs_admin_profile {
                a.push("--profile".to_string());
                a.push("admin".to_string());
            }
            ("npx".to_string(), a)
        };
        out.push(McpServerEntry {
            name: "layerfs".to_string(),
            source: "Ephemeral-AI-Lab/layerfs".to_string(),
            scope: McpConfigScope::Custom,
            transport: McpTransport::Stdio { command: cmd, args },
            enabled: true,
        });
    }

    if let Some(mcp_bin) = infra.sandbox_mcp_binary {
        let bin_str = mcp_bin.to_string_lossy().into_owned();
        for (enabled, set_name) in [
            (attach_sandbox_mgmt, "management"),
            (attach_sandbox_runtime, "runtime"),
            (attach_sandbox_obs, "observability"),
        ] {
            if enabled {
                out.push(McpServerEntry {
                    name: format!("ephemeral-sandbox-{set_name}"),
                    source: "Ephemeral-AI-Lab/ephemeral-sandbox".to_string(),
                    scope: McpConfigScope::Custom,
                    transport: McpTransport::Stdio {
                        command: bin_str.clone(),
                        args: vec!["--set".to_string(), set_name.to_string()],
                    },
                    enabled: true,
                });
            }
        }
    }

    out
}

pub fn sanitize_layerfs_ident(raw: &str, fallback: &str) -> String {
    let mut s: String = raw
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    while s.starts_with(['-', '.', '_']) {
        s.remove(0);
    }
    while s.ends_with(['-', '.', '_']) {
        s.pop();
    }
    if s.is_empty() {
        fallback.to_string()
    } else {
        s.chars().take(48).collect()
    }
}

/// Ensures LayerFS home, store, and project are initialized for `source_dir`,
/// forks `branch_name` off `main`, and mounts a zero-copy host workspace (`--host`).
pub fn layerfs_mount_isolated_workspace(
    source_dir: &Path,
    store_name: &str,
    branch_name: &str,
) -> Result<LayerFsWorkspaceInfo> {
    let infra = detect_isolation_infra();
    let Some(bin) = infra.layerfs_binary else {
        bail!("`layerfs` binary not found. Install it from Settings → Agent → Tools & Isolation.");
    };
    if infra.layerfs_daemon_binary.is_none() {
        bail!(
            "`layerfs-daemon` not found beside `{}`. Click Install LayerFS to build both `layerfs` and `layerfs-daemon`.",
            bin.display()
        );
    }

    if !infra.layerfs_home_ready {
        let init_home = layerfs_cmd(&bin)
            .args(["home", "init", "--caller", LAYERFS_CALLER, "--json"])
            .output()
            .context("failed to run layerfs home init")?;
        if !init_home.status.success() {
            bail!(
                "layerfs home init failed: {}",
                extract_layerfs_error(&init_home)
            );
        }
    }

    let store = sanitize_layerfs_ident(store_name, "termemu");
    let proj_raw = source_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("workspace");
    let proj_full = sanitize_layerfs_ident(proj_raw, "workspace");
    let proj_prefix: String = proj_full.chars().take(24).collect();
    let proj_name = sanitize_layerfs_ident(&proj_prefix, "workspace");
    let branch = sanitize_layerfs_ident(branch_name, "agent");
    let project_id = format!("{store}/{proj_name}-{branch}");

    // Ensure store exists.
    let get_store = layerfs_cmd(&bin)
        .args(["store", "get", &store, "--caller", LAYERFS_CALLER, "--json"])
        .output();
    if !get_store.as_ref().is_ok_and(|o| o.status.success()) {
        let create_store = layerfs_cmd(&bin)
            .args([
                "store",
                "create",
                &store,
                "--caller",
                LAYERFS_CALLER,
                "--json",
            ])
            .output()
            .context("failed to run layerfs store create")?;
        if !create_store.status.success() {
            let err = extract_layerfs_error(&create_store);
            if !err.to_ascii_lowercase().contains("already") {
                bail!("layerfs store create failed: {err}");
            }
        }
    }

    // Always initialize a fresh per-mount project so we snapshot the live host tree.
    let init = layerfs_cmd(&bin)
        .args(["project", "init", &project_id])
        .arg(source_dir)
        .args(["--caller", LAYERFS_CALLER, "--json"])
        .output()
        .context("failed to run layerfs project init")?;
    if !init.status.success() {
        bail!(
            "layerfs project init failed: {}",
            extract_layerfs_error(&init)
        );
    }

    // Fork branch from main (ignore if branch already exists).
    let fork = layerfs_cmd(&bin)
        .args([
            "branch",
            "fork",
            &project_id,
            &branch,
            "main",
            "--caller",
            LAYERFS_CALLER,
            "--json",
        ])
        .output()
        .context("failed to run layerfs branch fork")?;
    if !fork.status.success() {
        let err = extract_layerfs_error(&fork);
        if !err.to_ascii_lowercase().contains("already") {
            bail!("layerfs branch fork failed: {err}");
        }
    }

    // Mount host workspace (`layerfs workspace mount <project> <branch> --host --json`).
    let mount = layerfs_cmd(&bin)
        .args([
            "workspace",
            "mount",
            &project_id,
            &branch,
            "--host",
            "--caller",
            LAYERFS_CALLER,
            "--json",
        ])
        .output()
        .context("failed to run layerfs workspace mount")?;
    if !mount.status.success() {
        bail!(
            "layerfs workspace mount failed: {}",
            extract_layerfs_error(&mount)
        );
    }

    let parsed: Value = serde_json::from_slice(&mount.stdout)
        .context("invalid JSON from layerfs workspace mount")?;
    let handle = parsed
        .get("workspace")
        .and_then(Value::as_str)
        .unwrap_or(&format!("host:{branch}"))
        .to_string();
    let mount_path = parsed
        .get("path")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .context("layerfs workspace mount returned no path")?;

    Ok(LayerFsWorkspaceInfo {
        handle,
        project: project_id,
        branch,
        mount_path,
        source_dir: source_dir.to_path_buf(),
        changed_files: Vec::new(),
    })
}

pub fn layerfs_workspace_status(handle: &str) -> Result<Vec<LayerFsFileChange>> {
    let Some(bin) = detect_isolation_infra().layerfs_binary else {
        return Ok(Vec::new());
    };
    let out = layerfs_cmd(&bin)
        .args([
            "workspace",
            "status",
            handle,
            "--caller",
            LAYERFS_CALLER,
            "--json",
        ])
        .output()
        .context("failed to run layerfs workspace status")?;
    if !out.status.success() {
        return Ok(Vec::new());
    }
    let parsed: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    let changes = parsed
        .get("changes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let path = item.get("path").and_then(Value::as_str)?.to_string();
                    let change = item
                        .get("change")
                        .and_then(Value::as_str)
                        .unwrap_or("modified")
                        .to_string();
                    Some(LayerFsFileChange { path, change })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(changes)
}

pub fn layerfs_workspace_commit(handle: &str, message: &str) -> Result<String> {
    let Some(bin) = detect_isolation_infra().layerfs_binary else {
        bail!("layerfs binary not found");
    };
    let out = layerfs_cmd(&bin)
        .args([
            "workspace",
            "commit",
            handle,
            "-m",
            message,
            "--caller",
            LAYERFS_CALLER,
            "--json",
        ])
        .output()
        .context("failed to run layerfs workspace commit")?;
    if !out.status.success() {
        bail!("layerfs commit failed: {}", extract_layerfs_error(&out));
    }
    let parsed: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    Ok(parsed
        .get("commit")
        .and_then(Value::as_str)
        .unwrap_or("committed")
        .to_string())
}

pub fn layerfs_branch_publish(project: &str, branch: &str) -> Result<String> {
    let Some(bin) = detect_isolation_infra().layerfs_binary else {
        bail!("layerfs binary not found");
    };
    let out = layerfs_cmd(&bin)
        .args([
            "branch",
            "publish",
            project,
            branch,
            "--caller",
            LAYERFS_CALLER,
            "--json",
        ])
        .output()
        .context("failed to run layerfs branch publish")?;
    if !out.status.success() {
        bail!(
            "layerfs branch publish failed: {}",
            extract_layerfs_error(&out)
        );
    }
    let parsed: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    Ok(parsed
        .get("commit")
        .and_then(Value::as_str)
        .unwrap_or("published")
        .to_string())
}

fn apply_exported_changes(
    staging_dir: &Path,
    dest_dir: &Path,
    changes: &[LayerFsFileChange],
) -> Result<usize> {
    let mut applied = 0usize;
    for item in changes {
        let rel_str = item.path.trim_start_matches('/');
        if rel_str.is_empty() {
            continue;
        }
        let rel_path = Path::new(rel_str);
        if rel_path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        }) {
            bail!("refusing unsafe LayerFS export path: {}", item.path);
        }
        if rel_path
            .components()
            .any(|c| matches!(c, Component::Normal(s) if s == ".git"))
        {
            bail!("refusing LayerFS export path inside .git: {}", item.path);
        }

        let target = dest_dir.join(rel_path);
        let kind = item.change.to_ascii_lowercase();
        if kind.contains("del") || kind.contains("rem") {
            if target.is_dir() {
                std::fs::remove_dir_all(&target)
                    .with_context(|| format!("failed to remove {}", target.display()))?;
                applied += 1;
            } else if target.exists() || target.symlink_metadata().is_ok() {
                std::fs::remove_file(&target)
                    .with_context(|| format!("failed to remove {}", target.display()))?;
                applied += 1;
            }
        } else {
            let src = staging_dir.join(rel_path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("failed to create dir {}", parent.display()))?;
            }
            std::fs::copy(&src, &target).with_context(|| {
                format!("failed to copy {} -> {}", src.display(), target.display())
            })?;
            applied += 1;
        }
    }
    Ok(applied)
}

pub fn layerfs_publish_and_export(
    handle: &str,
    project: &str,
    branch: &str,
    dest_dir: &Path,
) -> Result<(String, usize)> {
    let changes = layerfs_workspace_status(handle)?;
    if !changes.is_empty() {
        layerfs_workspace_commit(handle, "TermEmu agent publish")?;
    }
    let commit_id = layerfs_branch_publish(project, branch)?;
    let mut applied_count = 0usize;
    if !changes.is_empty() {
        let Some(bin) = detect_isolation_infra().layerfs_binary else {
            bail!("layerfs binary not found");
        };
        let staging_dir = std::env::temp_dir()
            .join(format!("termemu-layerfs-export-{}", uuid::Uuid::new_v4()));
        let export = layerfs_cmd(&bin)
            .args([
                "project",
                "export",
                project,
            ])
            .arg(&staging_dir)
            .args(["--branch", "main", "--caller", LAYERFS_CALLER, "--json"])
            .output()
            .context("failed to run layerfs project export")?;
        if !export.status.success() {
            let _ = std::fs::remove_dir_all(&staging_dir);
            bail!(
                "layerfs project export failed: {}",
                extract_layerfs_error(&export)
            );
        }
        let apply_res = apply_exported_changes(&staging_dir, dest_dir, &changes);
        let _ = std::fs::remove_dir_all(&staging_dir);
        applied_count = apply_res?;
    }
    Ok((commit_id, applied_count))
}

pub fn layerfs_workspace_unmount(handle: &str) -> Result<()> {
    let Some(bin) = detect_isolation_infra().layerfs_binary else {
        return Ok(());
    };
    let out = layerfs_cmd(&bin)
        .args([
            "workspace",
            "unmount",
            handle,
            "--caller",
            LAYERFS_CALLER,
            "--json",
        ])
        .output()
        .context("failed to run layerfs workspace unmount")?;
    if !out.status.success() {
        bail!("layerfs unmount failed: {}", extract_layerfs_error(&out));
    }
    Ok(())
}

pub fn layerfs_workspace_cleanup(handle: &str, project: Option<&str>) -> Result<()> {
    let unmount_res = layerfs_workspace_unmount(handle);
    if let Some(proj) = project.map(str::trim).filter(|p| !p.is_empty())
        && let Some(bin) = detect_isolation_infra().layerfs_binary
    {
        let _ = layerfs_cmd(&bin)
            .args(["project", "delete", proj, "--caller", LAYERFS_CALLER, "--json"])
            .output();
    }
    unmount_res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_layerfs_identifiers_strictly() {
        assert_eq!(sanitize_layerfs_ident("Term-Emu App!", "fb"), "term-emu-app");
        assert_eq!(sanitize_layerfs_ident("___", "fb"), "fb");
        assert_eq!(
            sanitize_layerfs_ident("feature/auth_2", "fb"),
            "feature-auth_2"
        );
    }

    #[test]
    fn apply_exported_changes_handles_add_modify_delete() {
        let staging = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();

        std::fs::create_dir_all(staging.path().join("src")).unwrap();
        std::fs::write(staging.path().join("src/new.rs"), "fn new_fn() {}\n").unwrap();
        std::fs::write(staging.path().join("existing.txt"), "updated\n").unwrap();

        std::fs::write(dest.path().join("existing.txt"), "old\n").unwrap();
        std::fs::write(dest.path().join("gone.txt"), "bye\n").unwrap();

        let changes = vec![
            LayerFsFileChange {
                path: "/src/new.rs".into(),
                change: "added".into(),
            },
            LayerFsFileChange {
                path: "existing.txt".into(),
                change: "modified".into(),
            },
            LayerFsFileChange {
                path: "gone.txt".into(),
                change: "deleted".into(),
            },
        ];

        let count = apply_exported_changes(staging.path(), dest.path(), &changes).unwrap();
        assert_eq!(count, 3);
        assert_eq!(
            std::fs::read_to_string(dest.path().join("src/new.rs")).unwrap(),
            "fn new_fn() {}\n"
        );
        assert_eq!(
            std::fs::read_to_string(dest.path().join("existing.txt")).unwrap(),
            "updated\n"
        );
        assert!(!dest.path().join("gone.txt").exists());
    }

    #[test]
    fn apply_exported_changes_rejects_parent_dir_and_git_paths() {
        let staging = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();

        let traversal = vec![LayerFsFileChange {
            path: "../escape.txt".into(),
            change: "added".into(),
        }];
        assert!(apply_exported_changes(staging.path(), dest.path(), &traversal).is_err());

        let git_root = vec![LayerFsFileChange {
            path: ".git".into(),
            change: "modified".into(),
        }];
        assert!(apply_exported_changes(staging.path(), dest.path(), &git_root).is_err());

        let git_inner = vec![LayerFsFileChange {
            path: "/.git/HEAD".into(),
            change: "modified".into(),
        }];
        assert!(apply_exported_changes(staging.path(), dest.path(), &git_inner).is_err());

        // Non-.git dotfiles such as .gitignore remain allowed.
        std::fs::write(staging.path().join(".gitignore"), "target/\n").unwrap();
        let allowed = vec![LayerFsFileChange {
            path: ".gitignore".into(),
            change: "added".into(),
        }];
        assert_eq!(
            apply_exported_changes(staging.path(), dest.path(), &allowed).unwrap(),
            1
        );
        assert_eq!(
            std::fs::read_to_string(dest.path().join(".gitignore")).unwrap(),
            "target/\n"
        );
    }
}

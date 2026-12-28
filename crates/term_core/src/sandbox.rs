use crate::settings::{AgentPermissionMode, AgentSandboxMode, AppSettings};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const MACOS_SANDBOX_EXEC_PATH: &str = "/usr/bin/sandbox-exec";

/// Appended to `omp --mode acp` so the agent emits native TermEmu interactive inline
/// charts, diagrams, and titled reusable script blocks automatically when answering
/// data, metrics, or repository architecture questions.
pub const TERMEMU_VISUAL_CHAT_PROMPT: &str = "\
TermEmu Chat Rich Rendering:
- Interactive Charts: When answering questions about data, repo stats, git history, file sizes, benchmarks, or metrics, include a fenced ```chart JSON block (rendered inline in the user's theme colors with interactive hover tooltips, series toggles, and view switching). Supported types: bar, horizontal-bar, line, area, pie, donut, radar, sankey.
  Example:
  ```chart
  {\"type\":\"bar\",\"title\":\"Lines by Crate\",\"unit\":\"LOC\",\"data\":[{\"label\":\"term_app\",\"value\":18200},{\"label\":\"term_core\",\"value\":9400}]}
  ```
  Multi-series: {\"type\":\"area\",\"title\":\"...\",\"labels\":[...],\"series\":[{\"name\":\"...\",\"values\":[...]}]}
  Sankey: {\"type\":\"sankey\",\"title\":\"...\",\"nodes\":[\"A\",\"B\"],\"links\":[{\"source\":\"A\",\"target\":\"B\",\"value\":10}]}
- Interactive Diagrams: When explaining repo architecture, module dependencies, call flows, pipelines, or sequences, include a fenced ```mermaid block (`flowchart TD`/`LR` with subgraphs/labels, or `sequenceDiagram`). Nodes are clickable and highlighted in the active theme.
- Reusable Scripts: Wrap reusable Python, Bash, JS, or TS scripts in tagged fences with a concise filename or title (e.g. ```python title=\"analyze_repo.py\"). TermEmu renders them in collapsible syntax-highlighted cards with Run, Terminal, Save, and Copy tools and live output underneath.
- Built-in Browser Tool: When asked to open, inspect, preview, or automate web pages/localhost apps, use the built-in `termemu-browser` MCP tools (`browser_open`, `browser_navigate`, `browser_snapshot`, `browser_click`, `browser_type`, `browser_eval`, `browser_scroll`, `browser_history`, `browser_set_mode`). Pass `mode: \"pane\"` for a split pane or `mode: \"pip\"` for a floating bottom-right overlay window.
- Built-in Live Workspace Control: When asked to create, group, organize, rename, focus, close, or message TermEmu tabs/agent threads/tab groups, use the built-in `termemu-workspace` MCP tools (`workspace_list`, `workspace_create_tab`, `workspace_create_group`, `workspace_rename_tab`, `workspace_set_tab_group`, `workspace_rename_group`, `workspace_focus_tab`, `workspace_close_tab`, `workspace_send_prompt`) directly — NEVER edit `session.json` by hand.";

/// Effective runtime permissions & filesystem/network sandboxing policy for an Agent session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSandboxPolicy {
    pub permission_mode: AgentPermissionMode,
    pub sandbox_mode: AgentSandboxMode,
    pub network_access: bool,
    pub allowed_write_dirs: Vec<PathBuf>,
    pub allowed_hosts: Vec<String>,
}

impl Default for AgentSandboxPolicy {
    fn default() -> Self {
        Self {
            permission_mode: AgentPermissionMode::default(),
            sandbox_mode: AgentSandboxMode::default(),
            network_access: true,
            allowed_write_dirs: Vec::new(),
            allowed_hosts: Vec::new(),
        }
    }
}

impl AgentSandboxPolicy {
    pub fn from_settings(settings: &AppSettings) -> Self {
        let allowed_write_dirs = settings
            .agent_sandbox_allowed_dirs
            .iter()
            .filter_map(|raw| expand_user_path(raw))
            .collect();
        let allowed_hosts = settings
            .agent_sandbox_allowed_hosts
            .iter()
            .map(|h| h.trim().to_string())
            .filter(|h| !h.is_empty())
            .collect();
        Self {
            permission_mode: settings.agent_permission_mode,
            sandbox_mode: settings.agent_sandbox_mode,
            network_access: settings.agent_sandbox_network_access,
            allowed_write_dirs,
            allowed_hosts,
        }
    }

    pub fn is_sandboxed(&self) -> bool {
        self.sandbox_mode != AgentSandboxMode::Off
    }

    /// Short human-readable summary for tooltips and status labels.
    pub fn summary(&self) -> String {
        match self.sandbox_mode {
            AgentSandboxMode::Off => format!("{} · Sandbox off", self.permission_mode.label()),
            AgentSandboxMode::WorkspaceWrite => {
                let net = if self.network_access {
                    "Network on"
                } else {
                    "Offline"
                };
                format!("{} · Workspace write · {net}", self.permission_mode.label())
            }
            AgentSandboxMode::ReadOnly => {
                let net = if self.network_access {
                    "Network on"
                } else {
                    "Offline"
                };
                format!("{} · Read-only · {net}", self.permission_mode.label())
            }
        }
    }
}

/// Returns true when the host OS provides native kernel sandboxing (`sandbox-exec` on macOS).
pub fn is_os_sandbox_supported() -> bool {
    #[cfg(target_os = "macos")]
    {
        Path::new(MACOS_SANDBOX_EXEC_PATH).is_file()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

fn expand_user_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        return dirs::home_dir().map(|h| h.join(rest));
    }
    if trimmed == "~" {
        return dirs::home_dir();
    }
    Some(PathBuf::from(trimmed))
}

fn push_with_canonical(out: &mut BTreeSet<PathBuf>, path: &Path) {
    if path.as_os_str().is_empty() {
        return;
    }
    out.insert(path.to_path_buf());
    if let Ok(canon) = fs::canonicalize(path) {
        out.insert(canon);
    }
}

/// Resolves the git root and, for linked git worktrees, both the per-worktree gitdir and
/// shared `commondir` so `git` writes inside a worktree succeed under `WorkspaceWrite`.
pub fn resolve_git_worktree_dirs(cwd: &Path) -> Vec<PathBuf> {
    let mut dirs_set = BTreeSet::new();
    let mut current = cwd.to_path_buf();
    loop {
        let dot_git = current.join(".git");
        if dot_git.is_dir() {
            push_with_canonical(&mut dirs_set, &current);
            push_with_canonical(&mut dirs_set, &dot_git);
            break;
        }
        if dot_git.is_file() {
            push_with_canonical(&mut dirs_set, &current);
            if let Ok(raw) = fs::read_to_string(&dot_git)
                && let Some(gitdir_raw) = raw
                    .lines()
                    .find_map(|l| l.trim().strip_prefix("gitdir:"))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                let gitdir = if Path::new(gitdir_raw).is_absolute() {
                    PathBuf::from(gitdir_raw)
                } else {
                    current.join(gitdir_raw)
                };
                push_with_canonical(&mut dirs_set, &gitdir);
                let commondir_file = gitdir.join("commondir");
                if let Ok(common_raw) = fs::read_to_string(&commondir_file) {
                    let common_trimmed = common_raw.trim();
                    if !common_trimmed.is_empty() {
                        let common = if Path::new(common_trimmed).is_absolute() {
                            PathBuf::from(common_trimmed)
                        } else {
                            gitdir.join(common_trimmed)
                        };
                        push_with_canonical(&mut dirs_set, &common);
                    }
                }
            }
            break;
        }
        if !current.pop() {
            break;
        }
    }
    dirs_set.into_iter().collect()
}

fn escape_sbpl_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out
}

/// Builds a macOS Seatbelt (`sandbox-exec -p`) SBPL profile enforcing the selected
/// filesystem write boundary while keeping OMP's own runtime state and stdio/PTY functional.
pub fn build_macos_seatbelt_profile(cwd: &Path, policy: &AgentSandboxPolicy) -> Option<String> {
    if policy.sandbox_mode == AgentSandboxMode::Off {
        return None;
    }

    let mut writable_subpaths = BTreeSet::new();

    // Standard temp locations (raw + canonical macOS /private symlinks).
    for tmp in ["/tmp", "/private/tmp", "/var/folders", "/private/var/folders"] {
        writable_subpaths.insert(PathBuf::from(tmp));
    }
    push_with_canonical(&mut writable_subpaths, &std::env::temp_dir());

    // OMP's own runtime state directories (sessions JSONL, cache, lockfiles).
    if let Some(omp_dir) = std::env::var_os("PI_CODING_AGENT_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        push_with_canonical(&mut writable_subpaths, &omp_dir);
    }
    if let Some(home) = dirs::home_dir() {
        push_with_canonical(&mut writable_subpaths, &home.join(".omp"));
        push_with_canonical(&mut writable_subpaths, &home.join(".o2"));
        push_with_canonical(&mut writable_subpaths, &home.join(".gemini"));
        push_with_canonical(&mut writable_subpaths, &home.join(".layerfs"));
    }

    // Explicitly user-allowed writable folders.
    for extra in &policy.allowed_write_dirs {
        push_with_canonical(&mut writable_subpaths, extra);
    }

    // Workspace + git worktree directories are writable only in WorkspaceWrite mode.
    if policy.sandbox_mode == AgentSandboxMode::WorkspaceWrite {
        push_with_canonical(&mut writable_subpaths, cwd);
        for git_dir in resolve_git_worktree_dirs(cwd) {
            push_with_canonical(&mut writable_subpaths, &git_dir);
        }
    }

    let mut sbpl = String::from(
        "(version 1)\n\
         (allow default)\n\
         (deny file-write*)\n\
         (allow file-write*\n\
           (literal \"/dev/null\")\n\
           (literal \"/dev/zero\")\n\
           (literal \"/dev/tty\")\n\
           (literal \"/dev/dtracehelper\")\n\
           (regex #\"^/dev/fd/.*\")\n\
           (regex #\"^/dev/pty.*\")\n\
           (regex #\"^/dev/tty.*\")\n",
    );

    for dir in writable_subpaths {
        let escaped = escape_sbpl_string(&dir.to_string_lossy());
        sbpl.push_str(&format!("  (subpath \"{escaped}\")\n"));
    }
    sbpl.push_str(")\n");

    Some(sbpl)
}

/// Builds an ephemeral `--config=<overlay.yml>` payload for OMP when Read-only mode
/// or restricted network access is active.
pub fn build_omp_config_overlay_yaml(policy: &AgentSandboxPolicy) -> Option<String> {
    let restrict_net = policy.is_sandboxed() && !policy.network_access;
    let read_only = policy.sandbox_mode == AgentSandboxMode::ReadOnly;
    if !restrict_net && !read_only {
        return None;
    }

    let mut yaml = String::new();
    if restrict_net {
        yaml.push_str(
            "fetch:\n  enabled: false\n\
             web_search:\n  enabled: false\n\
             providers:\n  webKeyless: false\n\
             models:\n  offline: true\n",
        );
    }
    if read_only {
        yaml.push_str(
            "tools:\n  approval:\n    write: deny\n    edit: deny\n    ast_edit: deny\n",
        );
    }
    Some(yaml)
}

/// Constructs the `Command` used to spawn `omp --mode acp`, wrapping it in macOS
/// `sandbox-exec` when sandboxing is active and passing `--approval-mode`, `--offline`,
/// and `--config` overlays cleanly.
pub fn build_omp_launch_command(
    omp_bin: &Path,
    cwd: &Path,
    policy: &AgentSandboxPolicy,
    overlay_config_path: Option<&Path>,
    enabled_mcp_names: &[String],
) -> Command {
    // Restrict OMP's own MCP auto-discovery to the servers enabled in TermEmu so
    // disabled or external desktop-app MCP servers (e.g. figcraft in ~/.claude.json)
    // do not silently launch external apps when opening an OMP session.
    let only_mcp_arg = if enabled_mcp_names.is_empty() {
        "--only-mcp=__none__".to_string()
    } else {
        format!("--only-mcp={}", enabled_mcp_names.join(","))
    };
    let mut omp_args: Vec<String> = vec![
        "--mode".to_string(),
        "acp".to_string(),
        "--cwd".to_string(),
        cwd.to_string_lossy().into_owned(),
        format!("--approval-mode={}", policy.permission_mode.omp_approval_mode()),
        only_mcp_arg,
        "--append-system-prompt".to_string(),
        TERMEMU_VISUAL_CHAT_PROMPT.to_string(),
    ];
    if policy.is_sandboxed() && !policy.network_access {
        omp_args.push("--offline".to_string());
    }
    if let Some(overlay) = overlay_config_path {
        omp_args.push(format!("--config={}", overlay.to_string_lossy()));
    }

    #[cfg(target_os = "macos")]
    let mut cmd = if let Some(profile) = build_macos_seatbelt_profile(cwd, policy)
        && Path::new(MACOS_SANDBOX_EXEC_PATH).is_file()
    {
        let mut c = Command::new(MACOS_SANDBOX_EXEC_PATH);
        c.arg("-p").arg(profile).arg(omp_bin);
        c
    } else {
        Command::new(omp_bin)
    };

    #[cfg(not(target_os = "macos"))]
    let mut cmd = Command::new(omp_bin);

    cmd.args(&omp_args)
        .current_dir(cwd)
        .env("TERMEMU_PERMISSION_MODE", policy.permission_mode.wire_str())
        .env("TERMEMU_SANDBOX_MODE", policy.sandbox_mode.wire_str())
        .env(
            "TERMEMU_SANDBOX_NETWORK",
            if !policy.is_sandboxed() || policy.network_access {
                "allow"
            } else {
                "restricted"
            },
        );
    if !policy.allowed_hosts.is_empty() {
        cmd.env("TERMEMU_SANDBOX_ALLOWED_HOSTS", policy.allowed_hosts.join(","));
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seatbelt_profile_varies_by_sandbox_mode_and_escapes_paths() {
        let cwd = PathBuf::from("/tmp/term-emu \"quoted\"\\proj");
        let off = AgentSandboxPolicy {
            sandbox_mode: AgentSandboxMode::Off,
            ..Default::default()
        };
        assert!(build_macos_seatbelt_profile(&cwd, &off).is_none());

        let ws = AgentSandboxPolicy {
            sandbox_mode: AgentSandboxMode::WorkspaceWrite,
            ..Default::default()
        };
        let ws_prof = build_macos_seatbelt_profile(&cwd, &ws).unwrap();
        assert!(ws_prof.contains("(deny file-write*)"));
        assert!(ws_prof.contains(r#"(subpath "/tmp/term-emu \"quoted\"\\proj")"#));
        assert!(ws_prof.contains("(subpath \"/tmp\")"));

        let ro = AgentSandboxPolicy {
            sandbox_mode: AgentSandboxMode::ReadOnly,
            allowed_write_dirs: vec![PathBuf::from("/var/tmp/custom-out")],
            ..Default::default()
        };
        let ro_prof = build_macos_seatbelt_profile(&cwd, &ro).unwrap();
        assert!(!ro_prof.contains(r#"(subpath "/tmp/term-emu \"quoted\"\\proj")"#));
        assert!(ro_prof.contains("(subpath \"/var/tmp/custom-out\")"));

        if let Some(home) = dirs::home_dir() {
            let gemini = escape_sbpl_string(&home.join(".gemini").to_string_lossy());
            let layerfs = escape_sbpl_string(&home.join(".layerfs").to_string_lossy());
            assert!(ws_prof.contains(&format!("(subpath \"{gemini}\")")));
            assert!(ws_prof.contains(&format!("(subpath \"{layerfs}\")")));
            assert!(ro_prof.contains(&format!("(subpath \"{gemini}\")")));
            assert!(ro_prof.contains(&format!("(subpath \"{layerfs}\")")));
        }
    }

    #[test]
    fn overlay_yaml_covers_read_only_and_offline_modes() {
        let default_pol = AgentSandboxPolicy::default();
        assert!(build_omp_config_overlay_yaml(&default_pol).is_none());

        let offline = AgentSandboxPolicy {
            sandbox_mode: AgentSandboxMode::WorkspaceWrite,
            network_access: false,
            ..Default::default()
        };
        let offline_yaml = build_omp_config_overlay_yaml(&offline).unwrap();
        assert!(offline_yaml.contains("models:\n  offline: true"));
        assert!(offline_yaml.contains("web_search:\n  enabled: false"));
        assert!(!offline_yaml.contains("write: deny"));

        let ro_offline = AgentSandboxPolicy {
            sandbox_mode: AgentSandboxMode::ReadOnly,
            network_access: false,
            ..Default::default()
        };
        let ro_yaml = build_omp_config_overlay_yaml(&ro_offline).unwrap();
        assert!(ro_yaml.contains("write: deny"));
        assert!(ro_yaml.contains("edit: deny"));
        assert!(ro_yaml.contains("models:\n  offline: true"));
    }

    #[test]
    fn resolve_git_worktree_dirs_follows_linked_worktree_commondir() {
        let tmp = tempfile::tempdir().unwrap();
        let main_git = tmp.path().join("repo").join(".git");
        let wt_gitdir = main_git.join("worktrees").join("feat");
        let wt_dir = tmp.path().join("worktree-feat");
        fs::create_dir_all(&wt_gitdir).unwrap();
        fs::create_dir_all(&wt_dir).unwrap();
        fs::write(
            wt_dir.join(".git"),
            format!("gitdir: {}\n", wt_gitdir.display()),
        )
        .unwrap();
        fs::write(wt_gitdir.join("commondir"), "../..\n").unwrap();

        let resolved = resolve_git_worktree_dirs(&wt_dir);
        let canon_main = fs::canonicalize(&main_git).unwrap();
        let canon_wt = fs::canonicalize(&wt_dir).unwrap();
        assert!(resolved.contains(&canon_wt));
        assert!(resolved.contains(&canon_main));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_seatbelt_enforces_workspace_write_and_read_only_boundaries() {
        if !is_os_sandbox_supported() {
            return;
        }
        // Use a directory outside /tmp (under $HOME/Library/Caches or similar? Wait: tempdir
        // is under /var/folders which IS allowed as temp!). To test a denied path reliably
        // without touching real user files, attempt to create a file inside a non-temp dir
        // that Seatbelt denies: e.g. `/Users/<user>/.term-emu-sandbox-probe-<pid>`.
        let Some(home) = dirs::home_dir() else {
            return;
        };
        let denied_probe = home.join(format!(
            ".term-emu-sandbox-probe-{}",
            std::process::id()
        ));
        let ws_dir = tempfile::tempdir().unwrap();
        let ws_file = ws_dir.path().join("inside-workspace.txt");

        // 1. WorkspaceWrite: allows writes inside workspace, denies writes in $HOME.
        let ws_policy = AgentSandboxPolicy {
            sandbox_mode: AgentSandboxMode::WorkspaceWrite,
            ..Default::default()
        };
        let ws_profile = build_macos_seatbelt_profile(ws_dir.path(), &ws_policy).unwrap();
        let out = Command::new(MACOS_SANDBOX_EXEC_PATH)
            .arg("-p")
            .arg(&ws_profile)
            .args([
                "/bin/sh",
                "-c",
                "echo ok > \"$1\" && (echo bad > \"$2\" 2>/dev/null && exit 9 || exit 0)",
                "_",
            ])
            .arg(&ws_file)
            .arg(&denied_probe)
            .output()
            .unwrap();
        let _ = fs::remove_file(&denied_probe);
        assert!(
            out.status.success(),
            "WorkspaceWrite enforcement failed: status={:?} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(ws_file.is_file());
        assert!(!denied_probe.exists());

        // 2. ReadOnly: denies writes inside $HOME AND inside a non-temp workspace path.
        // We simulate a non-temp workspace path by creating a subdir under a temp path? No,
        // /var/folders is allowed as temp, so test that ReadOnly profile omits the workspace
        // subpath and denies writing to $HOME.
        let ro_policy = AgentSandboxPolicy {
            sandbox_mode: AgentSandboxMode::ReadOnly,
            ..Default::default()
        };
        let ro_profile = build_macos_seatbelt_profile(ws_dir.path(), &ro_policy).unwrap();
        let out_ro = Command::new(MACOS_SANDBOX_EXEC_PATH)
            .arg("-p")
            .arg(&ro_profile)
            .args(["/bin/sh", "-c", "echo bad > \"$1\" 2>/dev/null", "_"])
            .arg(&denied_probe)
            .output()
            .unwrap();
        let _ = fs::remove_file(&denied_probe);
        assert!(!out_ro.status.success(), "ReadOnly should deny write to $HOME");
        assert!(!denied_probe.exists());
    }
}

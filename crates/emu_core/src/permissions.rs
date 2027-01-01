//! Layered permission policy engine (`allow` / `ask` / `deny`) with glob patterns,
//! mode presets (`Supervised`, `AcceptEdits`, `Auto`, `FullAccess`, `Plan`),
//! restricted directory guards, and session-scoped approval memory.

use crate::config::EmuConfig;
use emu_protocol::config_schema::{PermissionMode, SandboxMode};
use globset::{Glob, GlobMatcher};
use parking_lot::RwLock;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolSideEffect {
    ReadOnly,
    WriteWorkspace,
    ExecuteCommand,
    Network,
    Destructive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDecision {
    Allow,
    Ask,
    Deny,
}

#[derive(Debug, Clone)]
pub struct PermissionCheckResult {
    pub decision: PermissionDecision,
    pub reason: String,
    pub pattern_key: String,
}

pub struct PermissionEngine {
    workspace_root: PathBuf,
    mode: RwLock<PermissionMode>,
    sandbox_mode: RwLock<SandboxMode>,
    network_access: RwLock<bool>,
    allow_matchers: RwLock<Vec<(String, GlobMatcher)>>,
    deny_matchers: RwLock<Vec<(String, GlobMatcher)>>,
    restricted_dirs: RwLock<Vec<PathBuf>>,
    session_grants: RwLock<HashSet<String>>,
}

impl PermissionEngine {
    pub fn from_config(workspace_root: PathBuf, cfg: &EmuConfig) -> Self {
        let engine = Self {
            workspace_root,
            mode: RwLock::new(cfg.permission_mode),
            sandbox_mode: RwLock::new(cfg.sandbox_mode),
            network_access: RwLock::new(cfg.network_access),
            allow_matchers: RwLock::new(Vec::new()),
            deny_matchers: RwLock::new(Vec::new()),
            restricted_dirs: RwLock::new(Vec::new()),
            session_grants: RwLock::new(HashSet::new()),
        };
        engine.apply_config(cfg);
        engine
    }

    /// Hot-reloads policy mid-session without restarting the agent (`_emu/policy/update`).
    pub fn apply_config(&self, cfg: &EmuConfig) {
        *self.mode.write() = cfg.permission_mode;
        *self.sandbox_mode.write() = cfg.sandbox_mode;
        *self.network_access.write() = cfg.network_access;
        *self.allow_matchers.write() = compile_globs(&cfg.allow_patterns);
        *self.deny_matchers.write() = compile_globs(&cfg.deny_patterns);
        *self.restricted_dirs.write() = cfg
            .restricted_dirs
            .iter()
            .map(|p| expand_tilde(p))
            .collect();
    }

    pub fn set_mode(&self, mode: PermissionMode) {
        *self.mode.write() = mode;
    }

    pub fn mode(&self) -> PermissionMode {
        *self.mode.read()
    }

    pub fn set_sandbox_mode(&self, mode: SandboxMode) {
        *self.sandbox_mode.write() = mode;
    }

    pub fn set_network_access(&self, allow: bool) {
        *self.network_access.write() = allow;
    }

    pub fn grant_session_pattern(&self, pattern_key: impl Into<String>) {
        self.session_grants.write().insert(pattern_key.into());
    }

    pub fn evaluate(
        &self,
        tool_name: &str,
        side_effect: ToolSideEffect,
        target: Option<&str>,
    ) -> PermissionCheckResult {
        let target_str = target.unwrap_or("");
        let pattern_key = format!("{tool_name}:{target_str}");

        // 1. Explicit deny patterns ALWAYS win (organization/project safety policy).
        for (pat, matcher) in self.deny_matchers.read().iter() {
            if matcher.is_match(&pattern_key) {
                return PermissionCheckResult {
                    decision: PermissionDecision::Deny,
                    reason: format!("Blocked by deny rule `{pat}`"),
                    pattern_key,
                };
            }
        }

        // 2. Restricted sensitive directories (e.g. ~/.ssh, ~/.aws)
        if !target_str.is_empty() && side_effect != ToolSideEffect::Network {
            let candidate = resolve_path(&self.workspace_root, target_str);
            for restricted in self.restricted_dirs.read().iter() {
                if candidate.starts_with(restricted) {
                    return PermissionCheckResult {
                        decision: PermissionDecision::Deny,
                        reason: format!(
                            "Access to restricted directory `{}` is blocked",
                            restricted.display()
                        ),
                        pattern_key,
                    };
                }
            }

            // Sandbox workspace boundary enforcement on writes
            let sandbox = *self.sandbox_mode.read();
            if side_effect == ToolSideEffect::WriteWorkspace
                || side_effect == ToolSideEffect::Destructive
            {
                if sandbox == SandboxMode::ReadOnly {
                    return PermissionCheckResult {
                        decision: PermissionDecision::Deny,
                        reason: "Sandbox mode is ReadOnly".into(),
                        pattern_key,
                    };
                }
                if sandbox == SandboxMode::WorkspaceWrite
                    && !candidate.starts_with(&self.workspace_root)
                {
                    return PermissionCheckResult {
                        decision: PermissionDecision::Ask,
                        reason: format!(
                            "Write outside workspace root `{}` requires approval",
                            self.workspace_root.display()
                        ),
                        pattern_key,
                    };
                }
            }
        }

        // 3. Network policy check
        if side_effect == ToolSideEffect::Network && !*self.network_access.read() {
            return PermissionCheckResult {
                decision: PermissionDecision::Deny,
                reason: "Network access is disabled by sandbox policy".into(),
                pattern_key,
            };
        }

        let mode = *self.mode.read();

        // 4. Plan mode strictly forbids mutations & command execution.
        if mode == PermissionMode::Plan && side_effect != ToolSideEffect::ReadOnly {
            return PermissionCheckResult {
                decision: PermissionDecision::Deny,
                reason: "Plan mode is read-only; switch to build/accept_edits to modify files or run commands".into(),
                pattern_key,
            };
        }

        // 5. Read-only operations are always allowed.
        if side_effect == ToolSideEffect::ReadOnly {
            return PermissionCheckResult {
                decision: PermissionDecision::Allow,
                reason: "Read-only tool".into(),
                pattern_key,
            };
        }

        // 6. Session-level approvals & explicit allow globs.
        if self.session_grants.read().contains(&pattern_key)
            || self.session_grants.read().contains(tool_name)
        {
            return PermissionCheckResult {
                decision: PermissionDecision::Allow,
                reason: "Approved for session".into(),
                pattern_key,
            };
        }
        for (pat, matcher) in self.allow_matchers.read().iter() {
            if matcher.is_match(&pattern_key) {
                return PermissionCheckResult {
                    decision: PermissionDecision::Allow,
                    reason: format!("Allowed by rule `{pat}`"),
                    pattern_key,
                };
            }
        }

        // 7. Mode defaults
        match mode {
            PermissionMode::FullAccess => PermissionCheckResult {
                decision: PermissionDecision::Allow,
                reason: "FullAccess mode".into(),
                pattern_key,
            },
            PermissionMode::Auto => {
                if side_effect == ToolSideEffect::Destructive
                    || is_high_risk_shell_cmd(tool_name, target_str)
                {
                    PermissionCheckResult {
                        decision: PermissionDecision::Ask,
                        reason: "High-risk command requires confirmation in Auto mode".into(),
                        pattern_key,
                    }
                } else {
                    PermissionCheckResult {
                        decision: PermissionDecision::Allow,
                        reason: "Auto mode safe action".into(),
                        pattern_key,
                    }
                }
            }
            PermissionMode::AcceptEdits => {
                if side_effect == ToolSideEffect::WriteWorkspace {
                    PermissionCheckResult {
                        decision: PermissionDecision::Allow,
                        reason: "AcceptEdits mode".into(),
                        pattern_key,
                    }
                } else {
                    PermissionCheckResult {
                        decision: PermissionDecision::Ask,
                        reason: "Command/network action requires confirmation".into(),
                        pattern_key,
                    }
                }
            }
            PermissionMode::Supervised => PermissionCheckResult {
                decision: PermissionDecision::Ask,
                reason: "Supervised mode requires approval".into(),
                pattern_key,
            },
            PermissionMode::Plan => PermissionCheckResult {
                decision: PermissionDecision::Deny,
                reason: "Plan mode is read-only".into(),
                pattern_key,
            },
        }
    }
}

fn compile_globs(patterns: &[String]) -> Vec<(String, GlobMatcher)> {
    patterns
        .iter()
        .filter_map(|p| Some((p.clone(), Glob::new(p).ok()?.compile_matcher())))
        .collect()
}

fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

fn resolve_path(workspace_root: &Path, raw: &str) -> PathBuf {
    let p = expand_tilde(raw);
    if p.is_absolute() {
        p
    } else {
        workspace_root.join(p)
    }
}

fn is_high_risk_shell_cmd(tool_name: &str, cmd: &str) -> bool {
    if tool_name != "bash" {
        return false;
    }
    let l = cmd.to_ascii_lowercase();
    l.contains("rm -rf")
        || l.contains("sudo ")
        || l.contains("git push")
        || l.contains("git reset --hard")
        || l.contains("curl ") && l.contains("| sh")
        || l.contains("chmod 777")
        || l.contains("dd if=")
}

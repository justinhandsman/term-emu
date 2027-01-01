use crate::agent::AgentKind;
use crate::settings::{AgentPermissionMode, AgentSandboxMode, AppSettings};

/// How faithfully a provider backend implements a normalized TermEmu agent setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderSupportLevel {
    /// Enforced directly through the provider's native CLI flag, RPC field, or OS sandbox.
    Native,
    /// Approximated via a fallback mode, overlay config, or narrower provider knob.
    Emulated,
    /// Not implemented or not forwarded by TermEmu for this provider.
    Unsupported,
}

impl ProviderSupportLevel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Native => "Native",
            Self::Emulated => "Emulated",
            Self::Unsupported => "Unsupported",
        }
    }
}

/// Effective mapping for a single normalized capability on one provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSettingMapping {
    pub capability: &'static str,
    pub normalized_value: String,
    pub provider_mechanism: String,
    pub support: ProviderSupportLevel,
    pub note: Option<&'static str>,
}

/// Complete effective settings matrix for one agent provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEffectiveSettings {
    pub kind: AgentKind,
    pub protocol: &'static str,
    pub permission: ProviderSettingMapping,
    pub sandbox: ProviderSettingMapping,
    pub network: ProviderSettingMapping,
    pub thinking: ProviderSettingMapping,
    pub model: ProviderSettingMapping,
    pub mcp: ProviderSettingMapping,
}

impl ProviderEffectiveSettings {
    pub fn rows(&self) -> [&ProviderSettingMapping; 6] {
        [
            &self.permission,
            &self.sandbox,
            &self.network,
            &self.thinking,
            &self.model,
            &self.mcp,
        ]
    }
}

/// Maps a normalized `AgentPermissionMode` to the provider's actual permission flag/policy.
pub fn normalize_permission_for_provider(
    kind: AgentKind,
    mode: AgentPermissionMode,
) -> (String, ProviderSupportLevel, Option<&'static str>) {
    match kind {
        AgentKind::Emu => (
            format!("--permission-mode {} (live hot-reload via _emu/policy/update)", mode.wire_str()),
            ProviderSupportLevel::Native,
            None,
        ),
        AgentKind::Omp => {
            let flag = format!("--approval-mode={}", mode.omp_approval_mode());
            match mode {
                AgentPermissionMode::Auto => (
                    flag,
                    ProviderSupportLevel::Emulated,
                    Some("OMP has no classifier auto mode; maps to --approval-mode=write."),
                ),
                AgentPermissionMode::Supervised
                | AgentPermissionMode::AutoAcceptEdits
                | AgentPermissionMode::FullAccess => (flag, ProviderSupportLevel::Native, None),
            }
        }
        AgentKind::ClaudeCode => {
            let perm_mode = match mode {
                AgentPermissionMode::Supervised => "default",
                AgentPermissionMode::AutoAcceptEdits => "acceptEdits",
                AgentPermissionMode::Auto => "auto",
                AgentPermissionMode::FullAccess => "bypassPermissions",
            };
            (
                format!("--permission-mode {perm_mode}"),
                ProviderSupportLevel::Native,
                None,
            )
        }
        AgentKind::Antigravity => match mode {
            AgentPermissionMode::Supervised => (
                "agy acp (interactive prompts)".to_string(),
                ProviderSupportLevel::Native,
                None,
            ),
            AgentPermissionMode::AutoAcceptEdits => (
                "agy acp (interactive prompts)".to_string(),
                ProviderSupportLevel::Unsupported,
                Some("Antigravity CLI has no auto-accept-edits flag; falls back to ACP prompts."),
            ),
            AgentPermissionMode::Auto => (
                "agy acp (interactive prompts)".to_string(),
                ProviderSupportLevel::Unsupported,
                Some("Antigravity CLI has no auto approval flag; falls back to ACP prompts."),
            ),
            AgentPermissionMode::FullAccess => (
                "--dangerously-skip-permissions".to_string(),
                ProviderSupportLevel::Native,
                None,
            ),
        },
        AgentKind::Codex => match mode {
            AgentPermissionMode::Supervised => (
                "approvalPolicy: on-request".to_string(),
                ProviderSupportLevel::Native,
                None,
            ),
            AgentPermissionMode::AutoAcceptEdits => (
                "approvalPolicy: on-request".to_string(),
                ProviderSupportLevel::Emulated,
                Some("Codex App Server has no edits-only approval policy; maps to on-request."),
            ),
            AgentPermissionMode::Auto => (
                "approvalPolicy: on-request".to_string(),
                ProviderSupportLevel::Emulated,
                Some("Codex App Server maps non-full-access modes to approvalPolicy: on-request."),
            ),
            AgentPermissionMode::FullAccess => (
                "approvalPolicy: never".to_string(),
                ProviderSupportLevel::Native,
                None,
            ),
        },
        AgentKind::Pi => match mode {
            AgentPermissionMode::Supervised => (
                "pi --mode rpc (extension UI prompts)".to_string(),
                ProviderSupportLevel::Native,
                None,
            ),
            AgentPermissionMode::AutoAcceptEdits => (
                "pi --mode rpc (extension UI prompts)".to_string(),
                ProviderSupportLevel::Unsupported,
                Some("Pi RPC has no edits-only approval flag; prompts via extension UI."),
            ),
            AgentPermissionMode::Auto => (
                "--approve".to_string(),
                ProviderSupportLevel::Native,
                None,
            ),
            AgentPermissionMode::FullAccess => (
                "--approve".to_string(),
                ProviderSupportLevel::Native,
                None,
            ),
        },
    }
}

/// Maps a normalized `AgentSandboxMode` and `network_access` toggle to the provider's
/// actual filesystem sandboxing mechanism.
pub fn normalize_sandbox_for_provider(
    kind: AgentKind,
    mode: AgentSandboxMode,
    network_access: bool,
) -> (String, ProviderSupportLevel, Option<&'static str>) {
    match kind {
        AgentKind::Emu => match mode {
            AgentSandboxMode::Off => (
                "--sandbox-mode off".to_string(),
                ProviderSupportLevel::Native,
                None,
            ),
            AgentSandboxMode::WorkspaceWrite => (
                if cfg!(target_os = "macos") {
                    "macOS Seatbelt + --sandbox-mode workspace_write (live _emu/policy/update)".to_string()
                } else {
                    "--sandbox-mode workspace_write (in-process path & policy guard)".to_string()
                },
                ProviderSupportLevel::Native,
                None,
            ),
            AgentSandboxMode::ReadOnly => (
                if cfg!(target_os = "macos") {
                    "macOS Seatbelt + --sandbox-mode read_only (live _emu/policy/update)".to_string()
                } else {
                    "--sandbox-mode read_only (in-process write/shell deny)".to_string()
                },
                ProviderSupportLevel::Native,
                None,
            ),
        },
        AgentKind::Omp => match mode {
            AgentSandboxMode::Off => (
                "No sandbox wrapper".to_string(),
                ProviderSupportLevel::Native,
                None,
            ),
            AgentSandboxMode::WorkspaceWrite => {
                let net_suffix = if network_access {
                    ""
                } else {
                    " + --offline + overlay"
                };
                if cfg!(target_os = "macos") {
                    (
                        format!("macOS Seatbelt (sandbox-exec){net_suffix}"),
                        ProviderSupportLevel::Native,
                        Some(
                            "Allows writes to cwd, git worktrees, temp, ~/.omp, ~/.o2, and allowed dirs.",
                        ),
                    )
                } else {
                    (
                        format!("No Seatbelt on this OS{net_suffix}"),
                        ProviderSupportLevel::Unsupported,
                        Some("Kernel Seatbelt sandboxing is only active on macOS."),
                    )
                }
            }
            AgentSandboxMode::ReadOnly => {
                let net_suffix = if network_access {
                    ""
                } else {
                    " + --offline"
                };
                if cfg!(target_os = "macos") {
                    (
                        format!(
                            "macOS Seatbelt (sandbox-exec) + --config overlay (write/edit/ast_edit deny){net_suffix}"
                        ),
                        ProviderSupportLevel::Native,
                        Some(
                            "Denies writes outside temp, ~/.omp, ~/.o2, and allowed dirs; overlay denies write, edit, and ast_edit tools.",
                        ),
                    )
                } else {
                    (
                        format!(
                            "--config overlay (write/edit/ast_edit deny){net_suffix}"
                        ),
                        ProviderSupportLevel::Emulated,
                        Some(
                            "Seatbelt is macOS-only; write, edit, and ast_edit are still denied via config overlay.",
                        ),
                    )
                }
            }
        },
        AgentKind::ClaudeCode => match mode {
            AgentSandboxMode::Off => (
                "No sandbox wrapper".to_string(),
                ProviderSupportLevel::Native,
                None,
            ),
            AgentSandboxMode::WorkspaceWrite => (
                "No OS sandbox wrapper (--permission-mode only)".to_string(),
                ProviderSupportLevel::Unsupported,
                Some(
                    "TermEmu does not wrap claude in Seatbelt; enforced only via --permission-mode.",
                ),
            ),
            AgentSandboxMode::ReadOnly => (
                "--permission-mode plan".to_string(),
                ProviderSupportLevel::Emulated,
                Some(
                    "Overrides permission mode to plan; no OS-level write boundary is applied.",
                ),
            ),
        },
        AgentKind::Antigravity => match mode {
            AgentSandboxMode::Off => (
                "No --sandbox flag".to_string(),
                ProviderSupportLevel::Native,
                None,
            ),
            AgentSandboxMode::WorkspaceWrite => (
                "--sandbox".to_string(),
                ProviderSupportLevel::Native,
                if network_access {
                    None
                } else {
                    Some(
                        "agy --sandbox manages its own network policy; no separate offline flag is passed.",
                    )
                },
            ),
            AgentSandboxMode::ReadOnly => (
                "--sandbox".to_string(),
                ProviderSupportLevel::Emulated,
                Some("agy exposes a boolean --sandbox flag without a distinct read-only mode."),
            ),
        },
        AgentKind::Codex => match mode {
            AgentSandboxMode::Off => (
                "sandboxPolicy: dangerFullAccess (with Full access)".to_string(),
                ProviderSupportLevel::Emulated,
                Some(
                    "codex_mode_from_policy only selects dangerFullAccess when combined with Full access; otherwise uses workspaceWrite.",
                ),
            ),
            AgentSandboxMode::WorkspaceWrite => (
                "sandboxPolicy: { type: workspaceWrite, writableRoots: [cwd] }".to_string(),
                ProviderSupportLevel::Native,
                Some(
                    "codex_mode_to_policies sets networkAccess=true in never mode and false in on-request mode.",
                ),
            ),
            AgentSandboxMode::ReadOnly => (
                "sandboxPolicy: { type: readOnly }".to_string(),
                ProviderSupportLevel::Native,
                Some("Also forces approvalPolicy: on-request."),
            ),
        },
        AgentKind::Pi => match mode {
            AgentSandboxMode::Off => (
                "No sandbox wrapper".to_string(),
                ProviderSupportLevel::Native,
                None,
            ),
            AgentSandboxMode::WorkspaceWrite => {
                if network_access {
                    (
                        "No OS sandbox wrapper".to_string(),
                        ProviderSupportLevel::Unsupported,
                        Some("TermEmu does not wrap pi in an OS filesystem sandbox."),
                    )
                } else {
                    (
                        "--offline (no OS filesystem sandbox)".to_string(),
                        ProviderSupportLevel::Emulated,
                        Some(
                            "Network tools are disabled with --offline, but filesystem writes are not sandboxed.",
                        ),
                    )
                }
            }
            AgentSandboxMode::ReadOnly => {
                if network_access {
                    (
                        "No OS sandbox wrapper or read-only flag".to_string(),
                        ProviderSupportLevel::Unsupported,
                        Some(
                            "TermEmu does not wrap pi in an OS filesystem sandbox or pass a read-only flag.",
                        ),
                    )
                } else {
                    (
                        "--offline (no OS filesystem sandbox)".to_string(),
                        ProviderSupportLevel::Unsupported,
                        Some(
                            "Only --offline is passed; pi has no read-only or OS write sandbox.",
                        ),
                    )
                }
            }
        },
    }
}

/// Normalizes a canonical thinking/effort label to the provider's wire value and mechanism.
/// Returns `(normalized_effort, provider_mechanism, support_level)`.
pub fn normalize_thinking_for_provider(
    kind: AgentKind,
    canonical_effort: &str,
) -> (&'static str, String, ProviderSupportLevel) {
    let raw = canonical_effort.trim().to_ascii_lowercase();
    let (level, support) = match kind {
        AgentKind::Emu => match raw.as_str() {
            "off" | "none" => ("off", ProviderSupportLevel::Native),
            "minimal" => ("minimal", ProviderSupportLevel::Native),
            "low" => ("low", ProviderSupportLevel::Native),
            "medium" => ("medium", ProviderSupportLevel::Native),
            "high" => ("high", ProviderSupportLevel::Native),
            "xhigh" => ("xhigh", ProviderSupportLevel::Native),
            "max" => ("max", ProviderSupportLevel::Native),
            _ => ("high", ProviderSupportLevel::Native),
        },
        AgentKind::Omp | AgentKind::Antigravity => match raw.as_str() {
            "off" => ("off", ProviderSupportLevel::Native),
            "none" => ("off", ProviderSupportLevel::Emulated),
            "minimal" => ("minimal", ProviderSupportLevel::Native),
            "low" => ("low", ProviderSupportLevel::Native),
            "medium" => ("medium", ProviderSupportLevel::Native),
            "high" => ("high", ProviderSupportLevel::Native),
            "xhigh" => ("xhigh", ProviderSupportLevel::Native),
            "max" => ("max", ProviderSupportLevel::Native),
            _ => ("high", ProviderSupportLevel::Emulated),
        },
        AgentKind::ClaudeCode => match raw.as_str() {
            "off" | "none" | "minimal" => ("low", ProviderSupportLevel::Emulated),
            "low" => ("low", ProviderSupportLevel::Native),
            "medium" => ("medium", ProviderSupportLevel::Native),
            "high" => ("high", ProviderSupportLevel::Native),
            "xhigh" => ("max", ProviderSupportLevel::Emulated),
            "max" => ("max", ProviderSupportLevel::Native),
            _ => ("high", ProviderSupportLevel::Emulated),
        },
        AgentKind::Codex => match raw.as_str() {
            "off" | "none" => ("minimal", ProviderSupportLevel::Emulated),
            "minimal" => ("minimal", ProviderSupportLevel::Native),
            "low" => ("low", ProviderSupportLevel::Native),
            "medium" => ("medium", ProviderSupportLevel::Native),
            "high" => ("high", ProviderSupportLevel::Native),
            "xhigh" => ("xhigh", ProviderSupportLevel::Native),
            "max" => ("xhigh", ProviderSupportLevel::Emulated),
            _ => ("high", ProviderSupportLevel::Emulated),
        },
        AgentKind::Pi => match raw.as_str() {
            "off" => ("off", ProviderSupportLevel::Native),
            "none" => ("off", ProviderSupportLevel::Emulated),
            "minimal" => ("minimal", ProviderSupportLevel::Native),
            "low" => ("low", ProviderSupportLevel::Native),
            "medium" => ("medium", ProviderSupportLevel::Native),
            "high" => ("high", ProviderSupportLevel::Native),
            "xhigh" => ("xhigh", ProviderSupportLevel::Native),
            "max" => ("xhigh", ProviderSupportLevel::Emulated),
            _ => ("high", ProviderSupportLevel::Emulated),
        },
    };

    let mechanism = match kind {
        AgentKind::Emu => {
            format!("ACP session/set_config_option (thought_level={level}, instant native)")
        }
        AgentKind::Omp | AgentKind::Antigravity => {
            format!("ACP session/set_config_option (thought_level={level})")
        }
        AgentKind::ClaudeCode => {
            format!("control_request apply_flag_settings (effortLevel={level})")
        }
        AgentKind::Codex => format!("turn/start params.effort={level}"),
        AgentKind::Pi => format!("RPC set_thinking_level (level={level})"),
    };

    (level, mechanism, support)
}

fn map_network_for_provider(
    kind: AgentKind,
    permission_mode: AgentPermissionMode,
    sandbox_mode: AgentSandboxMode,
    network_access: bool,
) -> ProviderSettingMapping {
    let is_sandboxed = sandbox_mode != AgentSandboxMode::Off;
    let restrict_net = is_sandboxed && !network_access;
    let normalized_value = if !is_sandboxed {
        "Allowed (sandbox off)".to_string()
    } else if network_access {
        "Allowed".to_string()
    } else {
        "Restricted".to_string()
    };

    let (provider_mechanism, support, note) = match kind {
        AgentKind::Emu => {
            if restrict_net {
                (
                    "In-process network policy + TERMEMU_SANDBOX_NETWORK=restricted (live hot-reload)".to_string(),
                    ProviderSupportLevel::Native,
                    None,
                )
            } else {
                (
                    "TERMEMU_SANDBOX_NETWORK=allow".to_string(),
                    ProviderSupportLevel::Native,
                    None,
                )
            }
        }
        AgentKind::Omp => {
            if restrict_net {
                (
                    "--offline + --config overlay (fetch/web_search/webKeyless off, models.offline: true)".to_string(),
                    ProviderSupportLevel::Emulated,
                    Some("Seatbelt SBPL does not emit (deny network*); restricts OMP tools and model registry offline mode."),
                )
            } else {
                (
                    "TERMEMU_SANDBOX_NETWORK=allow".to_string(),
                    ProviderSupportLevel::Native,
                    None,
                )
            }
        }
        AgentKind::ClaudeCode => {
            if restrict_net {
                (
                    "Not enforced by TermEmu".to_string(),
                    ProviderSupportLevel::Unsupported,
                    Some("TermEmu does not pass a network/offline flag or Seatbelt profile to claude."),
                )
            } else {
                (
                    "Default network access".to_string(),
                    ProviderSupportLevel::Native,
                    None,
                )
            }
        }
        AgentKind::Antigravity => {
            if restrict_net {
                (
                    "Managed internally by agy --sandbox".to_string(),
                    ProviderSupportLevel::Unsupported,
                    Some("TermEmu does not pass a dedicated offline/network flag to agy acp."),
                )
            } else {
                (
                    if is_sandboxed {
                        "Managed internally by agy --sandbox".to_string()
                    } else {
                        "Default network access".to_string()
                    },
                    ProviderSupportLevel::Native,
                    None,
                )
            }
        }
        AgentKind::Codex => {
            if sandbox_mode == AgentSandboxMode::ReadOnly {
                (
                    "sandboxPolicy: { type: readOnly } (no networkAccess field)".to_string(),
                    ProviderSupportLevel::Emulated,
                    Some("codex_mode_to_policies omits networkAccess in read-only mode."),
                )
            } else if sandbox_mode == AgentSandboxMode::Off
                && permission_mode == AgentPermissionMode::FullAccess
            {
                (
                    "sandboxPolicy: { type: dangerFullAccess } (no networkAccess field)".to_string(),
                    ProviderSupportLevel::Emulated,
                    Some("codex_mode_to_policies omits networkAccess in full-access mode."),
                )
            } else if permission_mode == AgentPermissionMode::FullAccess {
                (
                    "sandboxPolicy.networkAccess: true".to_string(),
                    if network_access {
                        ProviderSupportLevel::Native
                    } else {
                        ProviderSupportLevel::Emulated
                    },
                    Some("codex_mode_to_policies hardcodes networkAccess=true in never mode."),
                )
            } else {
                (
                    "sandboxPolicy.networkAccess: false".to_string(),
                    if restrict_net {
                        ProviderSupportLevel::Native
                    } else {
                        ProviderSupportLevel::Emulated
                    },
                    Some("codex_mode_to_policies hardcodes networkAccess=false in on-request mode."),
                )
            }
        }
        AgentKind::Pi => {
            if restrict_net {
                (
                    "--offline".to_string(),
                    ProviderSupportLevel::Emulated,
                    Some("Disables Pi network features via --offline without an OS network sandbox."),
                )
            } else {
                (
                    "Default network access".to_string(),
                    ProviderSupportLevel::Native,
                    None,
                )
            }
        }
    };

    ProviderSettingMapping {
        capability: "Network",
        normalized_value,
        provider_mechanism,
        support,
        note,
    }
}

fn map_model_for_provider(kind: AgentKind) -> ProviderSettingMapping {
    let (provider_mechanism, note) = match kind {
        AgentKind::Emu => (
            "ACP session/set_config_option (model) + _meta.contextWindow + role routing".to_string(),
            None,
        ),
        AgentKind::Omp => (
            "ACP session/set_config_option (model)".to_string(),
            Some("Context windows are queried from `omp models --json`."),
        ),
        AgentKind::ClaudeCode => (
            "control_request set_model".to_string(),
            None,
        ),
        AgentKind::Antigravity => (
            "ACP session/set_config_option (model)".to_string(),
            None,
        ),
        AgentKind::Codex => (
            "turn/start params.model".to_string(),
            Some("Catalog is queried via JSON-RPC `model/list`."),
        ),
        AgentKind::Pi => (
            "RPC set_model (provider, modelId)".to_string(),
            Some("Catalog is queried via `get_available_models`."),
        ),
    };

    ProviderSettingMapping {
        capability: "Model",
        normalized_value: "Per-session".to_string(),
        provider_mechanism,
        support: ProviderSupportLevel::Native,
        note,
    }
}

fn map_mcp_for_provider(kind: AgentKind) -> ProviderSettingMapping {
    let (provider_mechanism, support, note) = match kind {
        AgentKind::Emu => (
            "ACP session/new mcpServers + live _emu/mcp/reload (stdio, HTTP, SSE)".to_string(),
            ProviderSupportLevel::Native,
            None,
        ),
        AgentKind::Omp => (
            "ACP session/new mcpServers + --only-mcp".to_string(),
            ProviderSupportLevel::Native,
            Some("HTTP and SSE transports enabled; empty selection passes --only-mcp=__none__."),
        ),
        AgentKind::ClaudeCode => (
            "--mcp-config <temp.json>".to_string(),
            ProviderSupportLevel::Native,
            Some("Writes an ephemeral mcpServers JSON file per session."),
        ),
        AgentKind::Antigravity => (
            "ACP session/new mcpServers (HTTP only)".to_string(),
            ProviderSupportLevel::Native,
            Some("SSE transport is filtered out when advertising MCP servers to agy."),
        ),
        AgentKind::Codex => (
            "Not forwarded by TermEmu".to_string(),
            ProviderSupportLevel::Unsupported,
            Some("spawn_codex_process does not forward MCP servers; Codex uses its own CLI config."),
        ),
        AgentKind::Pi => (
            "Not forwarded by TermEmu".to_string(),
            ProviderSupportLevel::Unsupported,
            Some("spawn_pi_process does not forward MCP servers; Pi uses ~/.pi/agent/mcp.json."),
        ),
    };

    ProviderSettingMapping {
        capability: "MCP",
        normalized_value: "TermEmu enabled set".to_string(),
        provider_mechanism,
        support,
        note,
    }
}

/// Computes the complete effective settings mapping for one provider from `AppSettings`.
pub fn map_provider_settings(kind: AgentKind, settings: &AppSettings) -> ProviderEffectiveSettings {
    let perm_mode = settings.agent_permission_mode;
    let sandbox_mode = settings.agent_sandbox_mode;
    let network_access = settings.agent_sandbox_network_access;

    let (mut perm_mech, mut perm_support, mut perm_note) =
        normalize_permission_for_provider(kind, perm_mode);
    let (mut sandbox_mech, mut sandbox_support, mut sandbox_note) =
        normalize_sandbox_for_provider(kind, sandbox_mode, network_access);

    // Reflect exact cross-field overrides enforced by provider spawners.
    if kind == AgentKind::ClaudeCode && sandbox_mode == AgentSandboxMode::ReadOnly {
        perm_mech = "--permission-mode plan".to_string();
        perm_support = ProviderSupportLevel::Emulated;
        perm_note = Some("Read-only sandbox overrides Claude permission mode to plan.");
    } else if kind == AgentKind::Codex {
        if sandbox_mode == AgentSandboxMode::ReadOnly {
            perm_mech = "approvalPolicy: on-request".to_string();
            perm_support = ProviderSupportLevel::Emulated;
            perm_note = Some("Read-only sandbox forces Codex approvalPolicy to on-request.");
        } else if sandbox_mode == AgentSandboxMode::Off
            && perm_mode == AgentPermissionMode::FullAccess
        {
            sandbox_mech = "sandboxPolicy: { type: dangerFullAccess }".to_string();
            sandbox_support = ProviderSupportLevel::Native;
            sandbox_note = None;
        } else if sandbox_mode == AgentSandboxMode::Off {
            sandbox_mech =
                "sandboxPolicy: { type: workspaceWrite, writableRoots: [cwd] }".to_string();
            sandbox_support = ProviderSupportLevel::Emulated;
            sandbox_note = Some(
                "Codex only uses dangerFullAccess when Sandbox is Off and Permission is Full access.",
            );
        }
    }

    let (thinking_level, thinking_mech, thinking_support) =
        normalize_thinking_for_provider(kind, "high");

    ProviderEffectiveSettings {
        kind,
        protocol: kind.protocol_label(),
        permission: ProviderSettingMapping {
            capability: "Permission",
            normalized_value: perm_mode.label().to_string(),
            provider_mechanism: perm_mech,
            support: perm_support,
            note: perm_note,
        },
        sandbox: ProviderSettingMapping {
            capability: "Sandbox",
            normalized_value: sandbox_mode.label().to_string(),
            provider_mechanism: sandbox_mech,
            support: sandbox_support,
            note: sandbox_note,
        },
        network: map_network_for_provider(kind, perm_mode, sandbox_mode, network_access),
        thinking: ProviderSettingMapping {
            capability: "Thinking",
            normalized_value: format!("Per-session (default {thinking_level})"),
            provider_mechanism: thinking_mech,
            support: thinking_support,
            note: match kind {
                AgentKind::ClaudeCode => Some(
                    "Default efforts are low/medium/high/max unless the model advertises custom levels.",
                ),
                AgentKind::Codex => {
                    Some("Choices come from `model/list` supportedReasoningEfforts.")
                }
                AgentKind::Pi => Some("Choices come from `get_available_thinking_levels`."),
                AgentKind::Emu => {
                    Some("First-party Emu harness: supports full off..max effort spectrum & model role routing.")
                }
                AgentKind::Omp | AgentKind::Antigravity => {
                    Some("Choices are advertised by the ACP session config options.")
                }
            },
        },
        model: map_model_for_provider(kind),
        mcp: map_mcp_for_provider(kind),
    }
}

/// Returns effective settings mappings for every provider in `AgentKind::ALL` order.
pub fn all_provider_settings_mappings(settings: &AppSettings) -> Vec<ProviderEffectiveSettings> {
    AgentKind::ALL
        .iter()
        .map(|&kind| map_provider_settings(kind, settings))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_providers_produce_complete_non_empty_mappings() {
        let settings = AppSettings::default();
        let all = all_provider_settings_mappings(&settings);
        assert_eq!(all.len(), AgentKind::ALL.len());
        for (expected, entry) in AgentKind::ALL.iter().zip(all.iter()) {
            assert_eq!(entry.kind, *expected);
            assert_eq!(entry.protocol, expected.protocol_label());
            let rows = entry.rows();
            assert_eq!(rows.len(), 6);
            for row in rows {
                assert!(!row.capability.is_empty());
                assert!(!row.normalized_value.is_empty());
                assert!(!row.provider_mechanism.is_empty());
                assert!(!row.support.label().is_empty());
            }
        }

        for &kind in AgentKind::ALL {
            for &perm in AgentPermissionMode::ALL {
                let (mech, _support, _note) = normalize_permission_for_provider(kind, perm);
                assert!(
                    !mech.is_empty(),
                    "empty permission mechanism for {kind:?} / {perm:?}"
                );
            }
            for &sandbox in AgentSandboxMode::ALL {
                for net in [true, false] {
                    let (mech, _support, _note) =
                        normalize_sandbox_for_provider(kind, sandbox, net);
                    assert!(
                        !mech.is_empty(),
                        "empty sandbox mechanism for {kind:?} / {sandbox:?} / net={net}"
                    );
                }
            }
        }
    }

    #[test]
    fn exact_provider_flags_and_mechanisms_match_spawners() {
        // OMP
        let (omp_perm, omp_perm_sup, _) =
            normalize_permission_for_provider(AgentKind::Omp, AgentPermissionMode::FullAccess);
        assert_eq!(omp_perm, "--approval-mode=yolo");
        assert_eq!(omp_perm_sup, ProviderSupportLevel::Native);
        let (omp_sb, omp_sb_sup, _) =
            normalize_sandbox_for_provider(AgentKind::Omp, AgentSandboxMode::WorkspaceWrite, false);
        assert!(omp_sb.contains("--offline"));
        if cfg!(target_os = "macos") {
            assert!(omp_sb.contains("Seatbelt"));
            assert_eq!(omp_sb_sup, ProviderSupportLevel::Native);
        }

        // Claude Code
        let (claude_perm, claude_sup, _) = normalize_permission_for_provider(
            AgentKind::ClaudeCode,
            AgentPermissionMode::FullAccess,
        );
        assert_eq!(claude_perm, "--permission-mode bypassPermissions");
        assert_eq!(claude_sup, ProviderSupportLevel::Native);
        let mut ro_settings = AppSettings::default();
        ro_settings.agent_sandbox_mode = AgentSandboxMode::ReadOnly;
        ro_settings.agent_permission_mode = AgentPermissionMode::FullAccess;
        let claude_ro = map_provider_settings(AgentKind::ClaudeCode, &ro_settings);
        assert_eq!(claude_ro.permission.provider_mechanism, "--permission-mode plan");
        assert_eq!(claude_ro.permission.support, ProviderSupportLevel::Emulated);

        // Codex
        let (codex_perm, codex_sup, _) =
            normalize_permission_for_provider(AgentKind::Codex, AgentPermissionMode::FullAccess);
        assert_eq!(codex_perm, "approvalPolicy: never");
        assert_eq!(codex_sup, ProviderSupportLevel::Native);
        let (codex_sb, _, _) = normalize_sandbox_for_provider(
            AgentKind::Codex,
            AgentSandboxMode::WorkspaceWrite,
            true,
        );
        assert!(codex_sb.contains("sandboxPolicy"));
        assert!(codex_sb.contains("workspaceWrite"));

        let mut codex_full_settings = AppSettings::default();
        codex_full_settings.agent_sandbox_mode = AgentSandboxMode::Off;
        codex_full_settings.agent_permission_mode = AgentPermissionMode::FullAccess;
        let codex_full = map_provider_settings(AgentKind::Codex, &codex_full_settings);
        assert!(codex_full.sandbox.provider_mechanism.contains("dangerFullAccess"));
        assert_eq!(codex_full.sandbox.support, ProviderSupportLevel::Native);

        // Antigravity
        let (agy_perm, agy_sup, _) = normalize_permission_for_provider(
            AgentKind::Antigravity,
            AgentPermissionMode::FullAccess,
        );
        assert_eq!(agy_perm, "--dangerously-skip-permissions");
        assert_eq!(agy_sup, ProviderSupportLevel::Native);
        let (agy_sb, agy_sb_sup, _) = normalize_sandbox_for_provider(
            AgentKind::Antigravity,
            AgentSandboxMode::WorkspaceWrite,
            true,
        );
        assert_eq!(agy_sb, "--sandbox");
        assert_eq!(agy_sb_sup, ProviderSupportLevel::Native);

        // Pi
        let (pi_perm, pi_sup, _) =
            normalize_permission_for_provider(AgentKind::Pi, AgentPermissionMode::FullAccess);
        assert_eq!(pi_perm, "--approve");
        assert_eq!(pi_sup, ProviderSupportLevel::Native);
        let pi_settings = map_provider_settings(AgentKind::Pi, &AppSettings::default());
        assert_eq!(pi_settings.protocol, "RPC");
    }

    #[test]
    fn thinking_effort_normalizes_across_all_providers() {
        let (omp_lvl, omp_mech, omp_sup) =
            normalize_thinking_for_provider(AgentKind::Omp, "high");
        assert_eq!(omp_lvl, "high");
        assert!(omp_mech.contains("thought_level=high"));
        assert_eq!(omp_sup, ProviderSupportLevel::Native);

        let (claude_off, claude_mech, claude_sup) =
            normalize_thinking_for_provider(AgentKind::ClaudeCode, "off");
        assert_eq!(claude_off, "low");
        assert!(claude_mech.contains("effortLevel=low"));
        assert_eq!(claude_sup, ProviderSupportLevel::Emulated);

        let (claude_xhigh, _, claude_xhigh_sup) =
            normalize_thinking_for_provider(AgentKind::ClaudeCode, "xhigh");
        assert_eq!(claude_xhigh, "max");
        assert_eq!(claude_xhigh_sup, ProviderSupportLevel::Emulated);

        let (agy_none, agy_mech, agy_sup) =
            normalize_thinking_for_provider(AgentKind::Antigravity, "none");
        assert_eq!(agy_none, "off");
        assert!(agy_mech.contains("thought_level=off"));
        assert_eq!(agy_sup, ProviderSupportLevel::Emulated);

        let (codex_max, codex_mech, codex_sup) =
            normalize_thinking_for_provider(AgentKind::Codex, "max");
        assert_eq!(codex_max, "xhigh");
        assert!(codex_mech.contains("params.effort=xhigh"));
        assert_eq!(codex_sup, ProviderSupportLevel::Emulated);

        let (pi_med, pi_mech, pi_sup) =
            normalize_thinking_for_provider(AgentKind::Pi, "medium");
        assert_eq!(pi_med, "medium");
        assert!(pi_mech.contains("set_thinking_level"));
        assert_eq!(pi_sup, ProviderSupportLevel::Native);

        for &kind in AgentKind::ALL {
            for effort in ["off", "none", "minimal", "low", "medium", "high", "xhigh", "max"] {
                let (lvl, mech, _) = normalize_thinking_for_provider(kind, effort);
                assert!(!lvl.is_empty());
                assert!(!mech.is_empty());
            }
        }
    }
}

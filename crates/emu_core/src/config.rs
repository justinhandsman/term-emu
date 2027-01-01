//! Layered TOML configuration (`~/.emu/config.toml` -> `<repo>/.emu/config.toml` -> live overrides)
//! with an honest, self-describing `ConfigSchemaSnapshot` exported to TermEmu Settings Studio.

use anyhow::{Context, Result};
use emu_protocol::config_schema::{
    ConfigFieldMeta, ConfigSchemaSnapshot, ConfigValueKind, ModelRole, PermissionMode,
    RoleModelAssignment, SandboxMode, ThinkingEffort,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EmuConfig {
    pub default_provider: String,
    pub default_model: String,
    pub default_effort: ThinkingEffort,
    pub permission_mode: PermissionMode,
    pub sandbox_mode: SandboxMode,
    pub network_access: bool,
    pub max_output_tokens: u32,
    pub max_turns: u32,
    pub prompt_cache_enabled: bool,
    pub prompt_cache_ttl_1h: bool,
    pub auto_compact_enabled: bool,
    pub auto_compact_threshold_pct: u8,
    pub tool_output_spill_bytes: usize,
    pub stale_read_supersede: bool,
    pub loop_guard_max_repeats: u32,
    pub retry_max_attempts: u32,
    pub retry_base_delay_ms: u64,
    pub subagent_max_concurrency: usize,
    pub subagent_use_worktrees: bool,
    pub subagent_cleanup_worktrees: bool,
    pub advisor_enabled: bool,
    pub lsp_enabled: bool,
    pub lsp_post_edit_diagnostics: bool,
    pub dap_enabled: bool,
    pub repl_enabled: bool,
    pub git_snapshots_enabled: bool,
    pub redact_secrets: bool,
    pub allow_patterns: Vec<String>,
    pub deny_patterns: Vec<String>,
    pub restricted_dirs: Vec<String>,
    pub roles: BTreeMap<ModelRole, RoleModelAssignment>,
}

impl Default for EmuConfig {
    fn default() -> Self {
        Self {
            default_provider: "anthropic".to_string(),
            default_model: "claude-sonnet-4-5".to_string(),
            default_effort: ThinkingEffort::Medium,
            permission_mode: PermissionMode::Supervised,
            sandbox_mode: SandboxMode::WorkspaceWrite,
            network_access: true,
            max_output_tokens: 16_384,
            max_turns: 40,
            prompt_cache_enabled: true,
            prompt_cache_ttl_1h: false,
            auto_compact_enabled: true,
            auto_compact_threshold_pct: 80,
            tool_output_spill_bytes: 16_384,
            stale_read_supersede: true,
            loop_guard_max_repeats: 3,
            retry_max_attempts: 4,
            retry_base_delay_ms: 600,
            subagent_max_concurrency: 4,
            subagent_use_worktrees: true,
            subagent_cleanup_worktrees: true,
            advisor_enabled: false,
            lsp_enabled: true,
            lsp_post_edit_diagnostics: true,
            dap_enabled: true,
            repl_enabled: true,
            git_snapshots_enabled: true,
            redact_secrets: true,
            allow_patterns: Vec::new(),
            deny_patterns: vec![
                "bash:rm -rf /*".into(),
                "bash:git push --force*".into(),
                "bash:git reset --hard*".into(),
            ],
            restricted_dirs: vec!["~/.ssh".into(), "~/.aws".into(), "~/.gnupg".into()],
            roles: BTreeMap::new(),
        }
    }
}

impl EmuConfig {
    pub fn global_config_path() -> PathBuf {
        dirs::home_dir()
            .map(|h| h.join(".emu").join("config.toml"))
            .unwrap_or_else(|| PathBuf::from(".emu/config.toml"))
    }

    pub fn project_config_path(cwd: &Path) -> PathBuf {
        cwd.join(".emu").join("config.toml")
    }

    /// Loads layered config: Built-in Defaults < Ecosystem hints (`~/.omp/agent/config.yml`)
    /// < Global `~/.emu/config.toml` < Project `<cwd>/.emu/config.toml`.
    pub fn load_for_workspace(cwd: &Path) -> Self {
        let mut defaults = Self::default();
        let hints = emu_llm::load_ecosystem_config_hints();
        if let (Some(prov), Some(model)) = (hints.default_provider, hints.default_model) {
            defaults.default_provider = prov;
            defaults.default_model = model;
        }
        if let Some(eff_str) = hints.default_effort
            && let Some(eff) = ThinkingEffort::parse_loose(&eff_str)
        {
            defaults.default_effort = eff;
        }
        for (role_name, (prov, model, eff)) in hints.role_models {
            let role = match role_name.as_str() {
                // `default` is already stored in `default_provider`/`default_model`/`default_effort`
                // so live model/effort switches in the UI are never shadowed by `roles[Default]`.
                "default" => None,
                "plan" => Some(ModelRole::Plan),
                "task" | "subagent" => Some(ModelRole::Task),
                "smol" | "commit" | "tiny" => Some(ModelRole::Smol),
                "vision" => Some(ModelRole::Vision),
                "advisor" | "slow" => Some(ModelRole::Advisor),
                "designer" => Some(ModelRole::Designer),
                _ => None,
            };
            if let Some(r) = role {
                let default_eff = defaults.default_effort;
                defaults.roles.entry(r).or_insert_with(|| RoleModelAssignment {
                    provider: prov,
                    model,
                    effort: eff
                        .as_deref()
                        .and_then(ThinkingEffort::parse_loose)
                        .unwrap_or(default_eff),
                    max_output_tokens: None,
                });
            }
        }

        let mut base = serde_json::to_value(defaults).unwrap_or(Value::Object(Default::default()));
        if let Ok(raw) = std::fs::read_to_string(Self::global_config_path())
            && let Ok(parsed) = toml::from_str::<Value>(&raw)
        {
            merge_json_objects(&mut base, parsed);
        }
        let proj = Self::project_config_path(cwd);
        if let Ok(raw) = std::fs::read_to_string(&proj)
            && let Ok(parsed) = toml::from_str::<Value>(&raw)
        {
            merge_json_objects(&mut base, parsed);
        }
        serde_json::from_value(base).unwrap_or_default()
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let toml_str = toml::to_string_pretty(self).context("serializing EmuConfig to TOML")?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, toml_str)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Mutates a single key cleanly (used by `emu config set` and live `_emu/config/update`).
    pub fn set_key(&mut self, key: &str, value: Value) -> Result<()> {
        let mut obj = serde_json::to_value(&*self)?;
        let Some(map) = obj.as_object_mut() else {
            anyhow::bail!("config root not object");
        };
        if !map.contains_key(key) {
            anyhow::bail!("unknown config key `{key}`");
        }
        map.insert(key.to_string(), value);
        *self = serde_json::from_value(obj).with_context(|| format!("invalid value for `{key}`"))?;
        Ok(())
    }

    pub fn reset_key(&mut self, key: &str) -> Result<()> {
        let defaults = serde_json::to_value(Self::default())?;
        let def_val = defaults
            .get(key)
            .cloned()
            .with_context(|| format!("unknown config key `{key}`"))?;
        self.set_key(key, def_val)
    }

    /// Generates the live, 100% genuinely wired settings schema consumed by TermEmu Settings Studio.
    pub fn to_schema_snapshot(&self, cwd: Option<&Path>) -> ConfigSchemaSnapshot {
        let defaults = Self::default();
        let mut fields = Vec::new();
        macro_rules! field {
            ($key:literal, $title:literal, $cat:literal, $desc:literal, $kind:expr, $cur:expr, $def:expr, $hot:expr) => {{
                let cur_v = json!($cur);
                let def_v = json!($def);
                fields.push(ConfigFieldMeta {
                    key: $key.into(),
                    title: $title.into(),
                    category: $cat.into(),
                    description: $desc.into(),
                    value_kind: $kind,
                    modified: cur_v != def_v,
                    default_value: def_v,
                    current_value: cur_v,
                    hot_reloadable: $hot,
                });
            }};
        }

        field!("default_provider", "Default Provider", "Models", "Primary provider ID from models.dev catalog", ConfigValueKind::String { placeholder: Some("anthropic".into()), secret: false }, self.default_provider, defaults.default_provider, true);
        field!("default_model", "Default Model", "Models", "Primary model ID for default turns", ConfigValueKind::String { placeholder: Some("claude-sonnet-4-5".into()), secret: false }, self.default_model, defaults.default_model, true);
        field!("default_effort", "Default Thinking Effort", "Models", "Reasoning depth for reasoning-capable models", ConfigValueKind::Enum { options: vec!["off".into(), "minimal".into(), "low".into(), "medium".into(), "high".into(), "max".into()] }, self.default_effort, defaults.default_effort, true);
        field!("permission_mode", "Permission Mode", "Safety", "Approval policy for writes and commands", ConfigValueKind::Enum { options: vec!["supervised".into(), "accept_edits".into(), "auto".into(), "full_access".into(), "plan".into()] }, self.permission_mode, defaults.permission_mode, true);
        field!("sandbox_mode", "Sandbox Mode", "Safety", "Filesystem boundary enforcement", ConfigValueKind::Enum { options: vec!["off".into(), "workspace_write".into(), "read_only".into()] }, self.sandbox_mode, defaults.sandbox_mode, true);
        field!("network_access", "Allow Network Access", "Safety", "Allow outbound web tools & network commands", ConfigValueKind::Bool, self.network_access, defaults.network_access, true);
        field!("redact_secrets", "Redact Secrets in Tool Output", "Safety", "Scrub vault/env API keys before tool outputs reach the LLM", ConfigValueKind::Bool, self.redact_secrets, defaults.redact_secrets, true);
        field!("max_output_tokens", "Max Output Tokens", "Models", "Maximum completion tokens per model step", ConfigValueKind::Int { min: Some(512), max: Some(128_000), step: Some(512) }, self.max_output_tokens, defaults.max_output_tokens, true);
        field!("max_turns", "Max Agent Turns", "Runtime", "Maximum tool-calling loop iterations per prompt", ConfigValueKind::Int { min: Some(1), max: Some(200), step: Some(1) }, self.max_turns, defaults.max_turns, true);
        field!("prompt_cache_enabled", "Prompt Caching", "Context", "Attach native cache_control / prompt_cache_key breakpoints", ConfigValueKind::Bool, self.prompt_cache_enabled, defaults.prompt_cache_enabled, true);
        field!("prompt_cache_ttl_1h", "1-Hour Prompt Cache TTL", "Context", "Use 1h extended cache TTL on Anthropic (for slower sessions)", ConfigValueKind::Bool, self.prompt_cache_ttl_1h, defaults.prompt_cache_ttl_1h, true);
        field!("auto_compact_enabled", "Auto Compaction", "Context", "Automatically summarize older turns before context overflow", ConfigValueKind::Bool, self.auto_compact_enabled, defaults.auto_compact_enabled, true);
        field!("auto_compact_threshold_pct", "Compaction Threshold (%)", "Context", "Context utilization percentage that triggers auto-compaction", ConfigValueKind::Int { min: Some(50), max: Some(95), step: Some(5) }, self.auto_compact_threshold_pct, defaults.auto_compact_threshold_pct, true);
        field!("tool_output_spill_bytes", "Tool Output Spill Limit (bytes)", "Context", "Spill outputs exceeding this byte cap to disk artifacts", ConfigValueKind::Int { min: Some(4096), max: Some(262_144), step: Some(4096) }, self.tool_output_spill_bytes, defaults.tool_output_spill_bytes, true);
        field!("stale_read_supersede", "Supersede Stale File Reads", "Context", "Replace earlier reads of edited files with compact pointers", ConfigValueKind::Bool, self.stale_read_supersede, defaults.stale_read_supersede, true);
        field!("loop_guard_max_repeats", "Tool Loop Guard Repeats", "Runtime", "Inject corrective nudge after N identical failing tool calls", ConfigValueKind::Int { min: Some(2), max: Some(10), step: Some(1) }, self.loop_guard_max_repeats, defaults.loop_guard_max_repeats, true);
        field!("retry_max_attempts", "Retry Max Attempts", "Runtime", "Automatic retries on transient 429/5xx provider errors", ConfigValueKind::Int { min: Some(1), max: Some(10), step: Some(1) }, self.retry_max_attempts, defaults.retry_max_attempts, true);
        field!("retry_base_delay_ms", "Retry Base Delay (ms)", "Runtime", "Initial exponential backoff delay on retries", ConfigValueKind::Int { min: Some(100), max: Some(10_000), step: Some(100) }, self.retry_base_delay_ms, defaults.retry_base_delay_ms, true);
        field!("subagent_max_concurrency", "Subagent Max Concurrency", "Subagents", "Maximum concurrent worktree subagents", ConfigValueKind::Int { min: Some(1), max: Some(16), step: Some(1) }, self.subagent_max_concurrency, defaults.subagent_max_concurrency, true);
        field!("subagent_use_worktrees", "Isolate Subagents in Git Worktrees", "Subagents", "Run each subagent inside its own git worktree", ConfigValueKind::Bool, self.subagent_use_worktrees, defaults.subagent_use_worktrees, true);
        field!("subagent_cleanup_worktrees", "Auto-Clean Subagent Worktrees", "Subagents", "Remove temporary git worktrees when subagents finish", ConfigValueKind::Bool, self.subagent_cleanup_worktrees, defaults.subagent_cleanup_worktrees, true);
        field!("advisor_enabled", "Enable Advisor Interjection", "Subagents", "Run the Advisor role to critique high-impact edits before execution", ConfigValueKind::Bool, self.advisor_enabled, defaults.advisor_enabled, true);
        field!("lsp_enabled", "Enable Native LSP Client", "IDE Engine", "Expose 14 LSP semantic operations to Emu", ConfigValueKind::Bool, self.lsp_enabled, defaults.lsp_enabled, true);
        field!("lsp_post_edit_diagnostics", "Post-Edit LSP Diagnostics", "IDE Engine", "Automatically attach fresh LSP diagnostics after file edits", ConfigValueKind::Bool, self.lsp_post_edit_diagnostics, defaults.lsp_post_edit_diagnostics, true);
        field!("dap_enabled", "Enable Native DAP Debugger", "IDE Engine", "Expose 28 DAP debugging operations (lldb/dlv/debugpy)", ConfigValueKind::Bool, self.dap_enabled, defaults.dap_enabled, true);
        field!("repl_enabled", "Enable Persistent Python/JS REPL", "IDE Engine", "Allow stateful Python/JS eval kernels with tool callbacks", ConfigValueKind::Bool, self.repl_enabled, defaults.repl_enabled, true);
        field!("git_snapshots_enabled", "Git Shadow Snapshots (/undo)", "Safety", "Capture isolated shadow-repo tree snapshots before/after turns", ConfigValueKind::Bool, self.git_snapshots_enabled, defaults.git_snapshots_enabled, true);

        ConfigSchemaSnapshot {
            schema_version: 1,
            config_path: Self::global_config_path().to_string_lossy().into_owned(),
            project_config_path: cwd
                .map(Self::project_config_path)
                .filter(|p| p.exists())
                .map(|p| p.to_string_lossy().into_owned()),
            fields,
        }
    }
}

fn merge_json_objects(base: &mut Value, overlay: Value) {
    match (base, overlay) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                if let Some(existing) = b.get_mut(&k) {
                    merge_json_objects(existing, v);
                } else {
                    b.insert(k, v);
                }
            }
        }
        (b, o) => *b = o,
    }
}

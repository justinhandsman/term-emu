use crate::agent::resolve_omp_binary;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OmpValueType {
    Boolean,
    Number,
    Enum,
    String,
    Array,
    Record,
}

impl OmpValueType {
    pub fn from_type_str(s: &str) -> Self {
        match s {
            "boolean" => Self::Boolean,
            "number" => Self::Number,
            "enum" => Self::Enum,
            "array" => Self::Array,
            "record" => Self::Record,
            _ => Self::String,
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Boolean => "bool",
            Self::Number => "num",
            Self::Enum => "enum",
            Self::String => "str",
            Self::Array => "array",
            Self::Record => "record",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmpConfigEntry {
    pub key: String,
    pub namespace: String,
    pub value_type: OmpValueType,
    pub value: Value,
    pub description: String,
    pub is_overridden: bool,
}

impl OmpConfigEntry {
    pub fn display_value(&self) -> String {
        match &self.value {
            Value::Null => "unset".to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => n.to_string(),
            Value::String(s) => {
                if s.is_empty() {
                    "\"\"".to_string()
                } else {
                    s.clone()
                }
            }
            Value::Array(arr) => {
                if arr.is_empty() {
                    "[]".to_string()
                } else {
                    let s = serde_json::to_string(arr).unwrap_or_else(|_| "[]".to_string());
                    if s.chars().count() > 42 {
                        format!("{} items", arr.len())
                    } else {
                        s
                    }
                }
            }
            Value::Object(obj) => {
                if obj.is_empty() {
                    "{}".to_string()
                } else {
                    let s = serde_json::to_string(obj).unwrap_or_else(|_| "{}".to_string());
                    if s.chars().count() > 42 {
                        format!("{} keys", obj.len())
                    } else {
                        s
                    }
                }
            }
        }
    }

    pub fn edit_value(&self) -> String {
        match &self.value {
            Value::Null => String::new(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.clone(),
            Value::Array(_) | Value::Object(_) => {
                serde_json::to_string(&self.value).unwrap_or_default()
            }
        }
    }

    pub fn as_bool(&self) -> bool {
        self.value.as_bool().unwrap_or(false)
    }
}

/// Structured view of `~/.omp/agent/config.yml` read and mutated directly through
/// `omp config list --json` and `omp config set <key> <value>` so TermEmu manages
/// every OMP setting safely without corrupting unrelated keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmpLiveConfig {
    pub loaded: bool,
    pub omp_available: bool,
    pub config_path: Option<PathBuf>,
    pub total_keys: usize,

    // Models, Roles & Thinking
    pub default_thinking_level: String,
    pub hide_thinking_block: bool,
    pub expand_thinking_blocks: bool,
    pub external_thinking: bool,
    pub prewalk_enabled: bool,
    pub prewalk_auto: String,
    pub personality: String,
    pub text_verbosity: String,
    pub tier_openai: String,
    pub tier_anthropic: String,
    pub tier_google: String,
    pub providers_fireworks_tier: String,
    pub providers_cache_retention: String,
    pub providers_anthropic_cache_keepalive: bool,
    pub providers_auto_thinking_max_effort: String,
    pub providers_openai_websockets: String,
    pub providers_delta_tunnel: bool,
    pub disabled_providers: Vec<String>,
    pub model_roles: BTreeMap<String, String>,

    // Compaction & Context Window
    pub compaction_enabled: bool,
    pub compaction_threshold_percent: u32,
    pub compaction_reserve_tokens: u32,
    pub compaction_keep_recent_tokens: u32,
    pub compaction_mid_turn_enabled: bool,
    pub compaction_auto_continue: bool,
    pub compaction_supersede_reads: bool,
    pub compaction_drop_useless: bool,
    pub extended_context: bool,
    pub retry_enabled: bool,
    pub retry_max_retries: u32,
    pub retry_base_delay_ms: u32,

    // Interaction & Approvals
    pub approval_mode: String,
    pub steering_mode: String,
    pub follow_up_mode: String,
    pub interrupt_mode: String,
    pub double_escape_action: String,

    // Files, LSP, Tools, Memory & Subagents
    pub edit_mode: String,
    pub lsp_enabled: bool,
    pub lsp_format_on_write: bool,
    pub lsp_diagnostics_on_write: bool,
    pub browser_enabled: bool,
    pub computer_enabled: bool,
    pub plan_enabled: bool,
    pub todo_enabled: bool,
    pub todo_reminders: bool,
    pub checkpoint_enabled: bool,
    pub web_search_enabled: bool,
    pub github_enabled: bool,
    pub ast_edit_enabled: bool,
    pub ast_grep_enabled: bool,
    pub debug_enabled: bool,
    pub memory_backend: String,
    pub task_max_concurrency: u32,
    pub task_auto_parallel: String,
    pub task_isolation_enabled: bool,

    // Complete dynamic catalog from `omp config list --json`
    pub entries: Vec<OmpConfigEntry>,
}

impl Default for OmpLiveConfig {
    fn default() -> Self {
        Self {
            loaded: false,
            omp_available: false,
            config_path: dirs::home_dir().map(|h| h.join(".omp").join("agent").join("config.yml")),
            total_keys: 0,
            default_thinking_level: "high".to_string(),
            hide_thinking_block: false,
            expand_thinking_blocks: false,
            external_thinking: false,
            prewalk_enabled: false,
            prewalk_auto: "off".to_string(),
            personality: "default".to_string(),
            text_verbosity: "medium".to_string(),
            tier_openai: "auto".to_string(),
            tier_anthropic: "none".to_string(),
            tier_google: "none".to_string(),
            providers_fireworks_tier: "standard".to_string(),
            providers_cache_retention: "auto".to_string(),
            providers_anthropic_cache_keepalive: true,
            providers_auto_thinking_max_effort: "xhigh".to_string(),
            providers_openai_websockets: "auto".to_string(),
            providers_delta_tunnel: true,
            disabled_providers: Vec::new(),
            model_roles: BTreeMap::new(),
            compaction_enabled: true,
            compaction_threshold_percent: 40,
            compaction_reserve_tokens: 16_384,
            compaction_keep_recent_tokens: 20_000,
            compaction_mid_turn_enabled: false,
            compaction_auto_continue: true,
            compaction_supersede_reads: true,
            compaction_drop_useless: true,
            extended_context: false,
            retry_enabled: true,
            retry_max_retries: 3,
            retry_base_delay_ms: 2_000,
            approval_mode: "yolo".to_string(),
            steering_mode: "all".to_string(),
            follow_up_mode: "one-at-a-time".to_string(),
            interrupt_mode: "immediate".to_string(),
            double_escape_action: "tree".to_string(),
            edit_mode: "sloppy".to_string(),
            lsp_enabled: true,
            lsp_format_on_write: false,
            lsp_diagnostics_on_write: true,
            browser_enabled: true,
            computer_enabled: false,
            plan_enabled: true,
            todo_enabled: true,
            todo_reminders: true,
            checkpoint_enabled: false,
            web_search_enabled: true,
            github_enabled: false,
            ast_edit_enabled: true,
            ast_grep_enabled: false,
            debug_enabled: true,
            memory_backend: "off".to_string(),
            task_max_concurrency: 32,
            task_auto_parallel: "off".to_string(),
            task_isolation_enabled: false,
            entries: Vec::new(),
        }
    }
}

pub fn load_omp_live_config(omp_override: Option<&str>) -> OmpLiveConfig {
    let mut cfg = OmpLiveConfig::default();
    let Some(bin) = resolve_omp_binary(omp_override) else {
        return cfg;
    };
    cfg.omp_available = true;

    let Ok(out) = Command::new(&bin)
        .args(["config", "list", "--json"])
        .output()
    else {
        return cfg;
    };
    if !out.status.success() {
        return cfg;
    }
    let Ok(raw) = String::from_utf8(out.stdout) else {
        return cfg;
    };
    let global_raw = Command::new(&bin)
        .args(["config", "list", "--scope=global", "--json"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok());
    parse_omp_config_list_json_with_overrides(&raw, global_raw.as_deref(), &mut cfg);
    cfg
}

pub fn parse_omp_config_list_json(raw: &str, cfg: &mut OmpLiveConfig) {
    parse_omp_config_list_json_with_overrides(raw, None, cfg);
}

pub fn parse_omp_config_list_json_with_overrides(
    raw: &str,
    global_raw: Option<&str>,
    cfg: &mut OmpLiveConfig,
) {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    let overridden: HashSet<String> = global_raw
        .and_then(|g| serde_json::from_str::<Value>(g).ok())
        .and_then(|v| match v {
            Value::Object(m) => Some(m.keys().cloned().collect()),
            _ => None,
        })
        .unwrap_or_default();

    cfg.loaded = true;
    cfg.total_keys = map.len();
    cfg.entries.clear();
    cfg.entries.reserve(map.len());
    for (k, entry) in &map {
        let value_type = entry
            .get("type")
            .and_then(Value::as_str)
            .map(OmpValueType::from_type_str)
            .unwrap_or(OmpValueType::String);
        let value = entry.get("value").cloned().unwrap_or(Value::Null);
        let description = entry
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let namespace = k
            .split('.')
            .next()
            .filter(|ns| k.contains('.') && !ns.is_empty())
            .unwrap_or("general")
            .to_string();
        cfg.entries.push(OmpConfigEntry {
            key: k.clone(),
            namespace,
            value_type,
            value,
            description,
            is_overridden: overridden.contains(k),
        });
    }
    cfg.entries.sort_by(|a, b| a.key.cmp(&b.key));

    let get_val = |k: &str| -> Option<&Value> { map.get(k).and_then(|entry| entry.get("value")) };
    let get_str = |k: &str, default: &str| -> String {
        get_val(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(default)
            .to_string()
    };
    let get_bool = |k: &str, default: bool| -> bool {
        get_val(k).and_then(Value::as_bool).unwrap_or(default)
    };
    let get_u32 = |k: &str, default: u32| -> u32 {
        get_val(k)
            .and_then(Value::as_u64)
            .map(|n| n.min(u32::MAX as u64) as u32)
            .unwrap_or(default)
    };

    cfg.default_thinking_level = get_str("defaultThinkingLevel", &cfg.default_thinking_level);
    cfg.hide_thinking_block = get_bool("hideThinkingBlock", cfg.hide_thinking_block);
    cfg.expand_thinking_blocks = get_bool("expandThinkingBlocks", cfg.expand_thinking_blocks);
    cfg.external_thinking = get_bool("externalThinking", cfg.external_thinking);
    cfg.prewalk_enabled = get_bool("prewalk.enabled", cfg.prewalk_enabled);
    cfg.prewalk_auto = get_str("prewalk.auto", &cfg.prewalk_auto);
    cfg.personality = get_str("personality", &cfg.personality);
    cfg.text_verbosity = get_str("textVerbosity", &cfg.text_verbosity);
    cfg.tier_openai = get_str("tier.openai", &cfg.tier_openai);
    cfg.tier_anthropic = get_str("tier.anthropic", &cfg.tier_anthropic);
    cfg.tier_google = get_str("tier.google", &cfg.tier_google);
    cfg.providers_fireworks_tier = get_str("providers.fireworksTier", &cfg.providers_fireworks_tier);
    cfg.providers_cache_retention =
        get_str("providers.cacheRetention", &cfg.providers_cache_retention);
    cfg.providers_anthropic_cache_keepalive = get_bool(
        "providers.anthropic.cacheKeepalive",
        cfg.providers_anthropic_cache_keepalive,
    );
    cfg.providers_auto_thinking_max_effort = get_str(
        "providers.autoThinkingMaxEffort",
        &cfg.providers_auto_thinking_max_effort,
    );
    cfg.providers_openai_websockets =
        get_str("providers.openaiWebsockets", &cfg.providers_openai_websockets);
    cfg.providers_delta_tunnel = get_bool("providers.deltaTunnel", cfg.providers_delta_tunnel);
    if let Some(Value::Array(arr)) = get_val("disabledProviders") {
        cfg.disabled_providers = arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
    }

    if let Some(Value::Object(roles)) = get_val("modelRoles") {
        cfg.model_roles.clear();
        for (k, v) in roles {
            if let Some(s) = v.as_str() {
                cfg.model_roles.insert(k.clone(), s.to_string());
            }
        }
    }

    cfg.compaction_enabled = get_bool("compaction.enabled", cfg.compaction_enabled);
    cfg.compaction_threshold_percent = get_u32(
        "compaction.thresholdPercent",
        cfg.compaction_threshold_percent,
    )
    .clamp(15, 95);
    cfg.compaction_reserve_tokens =
        get_u32("compaction.reserveTokens", cfg.compaction_reserve_tokens).clamp(2_048, 131_072);
    cfg.compaction_keep_recent_tokens = get_u32(
        "compaction.keepRecentTokens",
        cfg.compaction_keep_recent_tokens,
    )
    .clamp(2_048, 131_072);
    cfg.compaction_mid_turn_enabled =
        get_bool("compaction.midTurnEnabled", cfg.compaction_mid_turn_enabled);
    cfg.compaction_auto_continue =
        get_bool("compaction.autoContinue", cfg.compaction_auto_continue);
    cfg.compaction_supersede_reads =
        get_bool("compaction.supersedeReads", cfg.compaction_supersede_reads);
    cfg.compaction_drop_useless = get_bool("compaction.dropUseless", cfg.compaction_drop_useless);
    cfg.extended_context = get_bool("extendedContext", cfg.extended_context);
    cfg.retry_enabled = get_bool("retry.enabled", cfg.retry_enabled);
    cfg.retry_max_retries = get_u32("retry.maxRetries", cfg.retry_max_retries).clamp(0, 12);
    cfg.retry_base_delay_ms =
        get_u32("retry.baseDelayMs", cfg.retry_base_delay_ms).clamp(250, 30_000);

    cfg.approval_mode = get_str("tools.approvalMode", &cfg.approval_mode);
    cfg.steering_mode = get_str("steeringMode", &cfg.steering_mode);
    cfg.follow_up_mode = get_str("followUpMode", &cfg.follow_up_mode);
    cfg.interrupt_mode = get_str("interruptMode", &cfg.interrupt_mode);
    cfg.double_escape_action = get_str("doubleEscapeAction", &cfg.double_escape_action);

    cfg.edit_mode = get_str("edit.mode", &cfg.edit_mode);
    cfg.lsp_enabled = get_bool("lsp.enabled", cfg.lsp_enabled);
    cfg.lsp_format_on_write = get_bool("lsp.formatOnWrite", cfg.lsp_format_on_write);
    cfg.lsp_diagnostics_on_write = get_bool("lsp.diagnosticsOnWrite", cfg.lsp_diagnostics_on_write);
    cfg.browser_enabled = get_bool("browser.enabled", cfg.browser_enabled);
    cfg.computer_enabled = get_bool("computer.enabled", cfg.computer_enabled);
    cfg.plan_enabled = get_bool("plan.enabled", cfg.plan_enabled);
    cfg.todo_enabled = get_bool("todo.enabled", cfg.todo_enabled);
    cfg.todo_reminders = get_bool("todo.reminders", cfg.todo_reminders);
    cfg.checkpoint_enabled = get_bool("checkpoint.enabled", cfg.checkpoint_enabled);
    cfg.web_search_enabled = get_bool("web_search.enabled", cfg.web_search_enabled);
    cfg.github_enabled = get_bool("github.enabled", cfg.github_enabled);
    cfg.ast_edit_enabled = get_bool("astEdit.enabled", cfg.ast_edit_enabled);
    cfg.ast_grep_enabled = get_bool("astGrep.enabled", cfg.ast_grep_enabled);
    cfg.debug_enabled = get_bool("debug.enabled", cfg.debug_enabled);
    cfg.memory_backend = get_str("memory.backend", &cfg.memory_backend);
    cfg.task_max_concurrency =
        get_u32("task.maxConcurrency", cfg.task_max_concurrency).clamp(1, 64);
    cfg.task_auto_parallel = get_str("task.autoParallel", &cfg.task_auto_parallel);
    cfg.task_isolation_enabled = get_bool("task.isolation.enabled", cfg.task_isolation_enabled);
}

/// Persists a single OMP configuration setting safely via `omp config set <key> <value>`.
pub fn set_omp_config_value(omp_override: Option<&str>, key: &str, value: &str) -> Result<()> {
    let Some(bin) = resolve_omp_binary(omp_override) else {
        bail!("omp binary not found");
    };
    let out = Command::new(&bin)
        .args(["config", "set", key, value])
        .output()
        .with_context(|| format!("failed to invoke omp config set {key}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("omp config set {key} failed: {}", stderr.trim());
    }
    Ok(())
}

/// Parses valid choices from `omp config set <enum-key> __probe__` stderr output.
pub fn parse_omp_enum_valid_values(stderr: &str) -> Vec<String> {
    let Some((_, rest)) = stderr.split_once("Valid values:") else {
        return Vec::new();
    };
    rest.lines()
        .next()
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Lazily probes OMP's exact valid values for an `enum` setting without mutating `config.yml`.
pub fn probe_omp_enum_options(omp_override: Option<&str>, key: &str) -> Vec<String> {
    let Some(bin) = resolve_omp_binary(omp_override) else {
        return Vec::new();
    };
    let Ok(out) = Command::new(&bin)
        .args(["config", "set", key, "__termemu_enum_probe__"])
        .output()
    else {
        return Vec::new();
    };
    if out.status.success() {
        // Unexpectedly accepted — immediately reset back to default so config.yml stays clean.
        let _ = Command::new(&bin).args(["config", "reset", key]).output();
        return Vec::new();
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    parse_omp_enum_valid_values(&stderr)
}

/// Resets an OMP configuration key back to OMP's built-in default via `omp config reset <key>`.
pub fn reset_omp_config_value(omp_override: Option<&str>, key: &str) -> Result<()> {
    let Some(bin) = resolve_omp_binary(omp_override) else {
        bail!("omp binary not found");
    };
    let out = Command::new(&bin)
        .args(["config", "reset", key])
        .output()
        .with_context(|| format!("failed to invoke omp config reset {key}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("omp config reset {key} failed: {}", stderr.trim());
    }
    Ok(())
}

// ── Read-Only OMP Theme Discovery & Selection ────────────────────────────────

/// Active OMP dark/light theme selection read from `~/.omp/agent/config.yml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OmpThemeSelection {
    pub dark: Option<String>,
    pub light: Option<String>,
}

/// Discovered custom OMP theme JSON file from `<omp_agent_dir>/themes/*.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmpThemeFile {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub raw_json: String,
}

fn resolve_omp_theme_agent_dir() -> Option<PathBuf> {
    for env_key in ["OMP_AGENT_DIR", "PI_CODING_AGENT_DIR"] {
        if let Ok(raw) = std::env::var(env_key) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed));
            }
        }
    }
    dirs::home_dir().map(|h| h.join(".omp").join("agent"))
}

fn parse_yaml_scalar(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() || s.starts_with('#') {
        return None;
    }
    if let Some(rest) = s.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = rest.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => {
                    if let Some(escaped) = chars.next() {
                        out.push(escaped);
                    }
                }
                '"' => break,
                _ => out.push(ch),
            }
        }
        let trimmed = out.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    if let Some(rest) = s.strip_prefix('\'') {
        let mut out = String::new();
        let mut chars = rest.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\'' {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                    out.push('\'');
                } else {
                    break;
                }
            } else {
                out.push(ch);
            }
        }
        let trimmed = out.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }

    // Unquoted scalar: strip trailing YAML inline comment (`#` preceded by whitespace).
    let mut end = s.len();
    let bytes = s.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'#' && (idx == 0 || bytes[idx - 1].is_ascii_whitespace()) {
            end = idx;
            break;
        }
    }
    let val = s[..end].trim();
    if val.is_empty() || val == "~" || val.eq_ignore_ascii_case("null") {
        None
    } else {
        Some(val.to_string())
    }
}

/// Parses the top-level `theme` entry from an OMP `config.yml` string.
///
/// Supports scalar form (`theme: dracula`), nested block form:
/// ```yaml
/// theme:
///   dark: catppuccin-mocha
///   light: catppuccin-latte
/// ```
/// and inline flow mapping form (`theme: { dark: ..., light: ... }`).
pub fn parse_omp_theme_selection_yaml(yaml: &str) -> OmpThemeSelection {
    let mut selection = OmpThemeSelection::default();
    let mut in_theme_block = false;

    for raw_line in yaml.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        let indent = line.bytes().take_while(|b| *b == b' ' || *b == b'\t').count();
        if indent == 0 {
            in_theme_block = false;
            if let Some(rest) = line.strip_prefix("theme:") {
                let after = rest.trim();
                if after.is_empty() || after.starts_with('#') {
                    in_theme_block = true;
                } else if let Some(inner) = after.strip_prefix('{') {
                    // Inline flow map: `theme: { dark: ..., light: ... }`
                    let body = inner.split('}').next().unwrap_or("");
                    for pair in body.split(',') {
                        if let Some((k, v)) = pair.split_once(':') {
                            let val = parse_yaml_scalar(v);
                            match k.trim() {
                                "dark" => selection.dark = val,
                                "light" => selection.light = val,
                                _ => {}
                            }
                        }
                    }
                } else if let Some(scalar) = parse_yaml_scalar(after) {
                    selection.dark = Some(scalar.clone());
                    selection.light = Some(scalar);
                }
            }
        } else if in_theme_block {
            if let Some((k, v)) = trimmed.split_once(':') {
                let val = parse_yaml_scalar(v);
                match k.trim() {
                    "dark" => selection.dark = val,
                    "light" => selection.light = val,
                    _ => {}
                }
            }
        }
    }

    selection
}

/// Reads the active OMP theme selection from `<omp_agent_dir>/config.yml`
/// (honoring `OMP_AGENT_DIR` / `PI_CODING_AGENT_DIR`, falling back to `~/.omp/agent`).
pub fn read_omp_theme_selection() -> OmpThemeSelection {
    let Some(dir) = resolve_omp_theme_agent_dir() else {
        return OmpThemeSelection::default();
    };
    let path = dir.join("config.yml");
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return OmpThemeSelection::default();
    };
    parse_omp_theme_selection_yaml(&raw)
}

/// Scans `dir` for valid OMP theme JSON files (`*.json`), returning them sorted by ID.
pub fn discover_omp_theme_files_in_dir(dir: &Path) -> Vec<OmpThemeFile> {
    const MAX_THEME_FILE_BYTES: u64 = 1024 * 1024;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut themes = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_json = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("json"));
        if !is_json {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.len() > MAX_THEME_FILE_BYTES {
            continue;
        }
        let Some(id) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            continue;
        };
        let Ok(raw_json) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&raw_json) else {
            continue;
        };
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| id.clone());
        themes.push(OmpThemeFile {
            id,
            name,
            path,
            raw_json,
        });
    }
    themes.sort_by(|a, b| {
        a.id.to_ascii_lowercase()
            .cmp(&b.id.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    themes
}

/// Scans `<omp_agent_dir>/themes/*.json` (honoring `OMP_AGENT_DIR` / `PI_CODING_AGENT_DIR`,
/// falling back to `~/.omp/agent`) for custom OMP theme JSON files.
pub fn discover_omp_theme_files() -> Vec<OmpThemeFile> {
    let Some(dir) = resolve_omp_theme_agent_dir() else {
        return Vec::new();
    };
    discover_omp_theme_files_in_dir(&dir.join("themes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_omp_config_json_including_compaction_and_roles() {
        let sample = r#"{
            "defaultThinkingLevel": { "value": "xhigh", "type": "enum" },
            "compaction.enabled": { "value": true, "type": "boolean" },
            "compaction.thresholdPercent": { "value": 55, "type": "number" },
            "compaction.reserveTokens": { "value": 24576, "type": "number" },
            "compaction.keepRecentTokens": { "value": 32768, "type": "number" },
            "prewalk.enabled": { "value": false, "type": "boolean" },
            "todo.reminders": { "value": false, "type": "boolean" },
            "retry.baseDelayMs": { "value": 1500, "type": "number" },
            "tools.approvalMode": { "value": "write", "type": "enum" },
            "modelRoles": { "value": { "default": "google-ai-ultra/gemini-4-neon", "plan": "google-ai-ultra/gemini-4-neon:xhigh" } },
            "task.maxConcurrency": { "value": 16, "type": "number" }
        }"#;
        let mut cfg = OmpLiveConfig::default();
        parse_omp_config_list_json(sample, &mut cfg);
        assert!(cfg.loaded);
        assert_eq!(cfg.default_thinking_level, "xhigh");
        assert_eq!(cfg.compaction_threshold_percent, 55);
        assert_eq!(cfg.compaction_reserve_tokens, 24_576);
        assert_eq!(cfg.compaction_keep_recent_tokens, 32_768);
        assert!(!cfg.prewalk_enabled);
        assert!(!cfg.todo_reminders);
        assert_eq!(cfg.retry_base_delay_ms, 1500);
        assert_eq!(cfg.approval_mode, "write");
        assert_eq!(cfg.task_max_concurrency, 16);
        assert_eq!(
            cfg.model_roles.get("plan").map(String::as_str),
            Some("google-ai-ultra/gemini-4-neon:xhigh")
        );
        assert_eq!(cfg.entries.len(), 11);
        assert!(cfg.entries.iter().any(|e| e.key == "todo.reminders" && e.namespace == "todo"));
    }

    #[test]
    fn marks_global_overrides_and_parses_enum_choices() {
        let all = r#"{
            "advisor.reviewMode": { "value": "turn", "type": "enum", "description": "Cadence" },
            "todo.reminders": { "value": false, "type": "boolean", "description": "Stop nudges" }
        }"#;
        let global = r#"{ "todo.reminders": { "value": false, "type": "boolean" } }"#;
        let mut cfg = OmpLiveConfig::default();
        parse_omp_config_list_json_with_overrides(all, Some(global), &mut cfg);
        let reminders = cfg.entries.iter().find(|e| e.key == "todo.reminders").unwrap();
        assert!(reminders.is_overridden);
        let review = cfg.entries.iter().find(|e| e.key == "advisor.reviewMode").unwrap();
        assert!(!review.is_overridden);
        assert_eq!(review.value_type, OmpValueType::Enum);

        assert_eq!(
            parse_omp_enum_valid_values("Error: Invalid value: __probe__. Valid values: turn, agent-end\n"),
            vec!["turn".to_string(), "agent-end".to_string()]
        );
    }

    #[test]
    fn parses_omp_theme_selection_yaml_variants() {
        // Scalar theme
        let scalar = "defaultThinkingLevel: high\ntheme: dracula\n";
        assert_eq!(
            parse_omp_theme_selection_yaml(scalar),
            OmpThemeSelection {
                dark: Some("dracula".to_string()),
                light: Some("dracula".to_string()),
            }
        );

        // Nested dark/light block with comments and quotes
        let nested = r#"
# User OMP config
theme: # dark & light
  # preferred dark
  dark: "catppuccin-mocha" # mocha
  light: 'catppuccin-latte'
tools:
  theme: should-not-override
"#;
        assert_eq!(
            parse_omp_theme_selection_yaml(nested),
            OmpThemeSelection {
                dark: Some("catppuccin-mocha".to_string()),
                light: Some("catppuccin-latte".to_string()),
            }
        );

        // Inline flow mapping
        let flow = "theme: { dark: tokyo-night, light: solarized-light } # inline\n";
        assert_eq!(
            parse_omp_theme_selection_yaml(flow),
            OmpThemeSelection {
                dark: Some("tokyo-night".to_string()),
                light: Some("solarized-light".to_string()),
            }
        );

        // Comments-only / empty / null
        assert_eq!(parse_omp_theme_selection_yaml(""), OmpThemeSelection::default());
        assert_eq!(
            parse_omp_theme_selection_yaml("# theme: nord\ntheme: null\n"),
            OmpThemeSelection::default()
        );
        assert_eq!(
            parse_omp_theme_selection_yaml("theme:\n  dark: ~\n  light: gruvbox-light\n"),
            OmpThemeSelection {
                dark: None,
                light: Some("gruvbox-light".to_string()),
            }
        );
    }

    #[test]
    fn discovers_omp_theme_json_files_sorted_with_name_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let themes_dir = dir.path().join("themes");
        std::fs::create_dir_all(&themes_dir).unwrap();

        std::fs::write(
            themes_dir.join("zebra-dark.json"),
            r##"{"name": "Zebra Dark", "colors": {"bg": "#111111"}}"##,
        )
        .unwrap();
        std::fs::write(
            themes_dir.join("alpha-custom.json"),
            r##"{"colors": {"bg": "#fafafa"}}"##,
        )
        .unwrap();
        std::fs::write(themes_dir.join("broken.json"), "{ not valid json").unwrap();
        std::fs::write(themes_dir.join("notes.txt"), "ignore me").unwrap();

        let discovered = discover_omp_theme_files_in_dir(&themes_dir);
        assert_eq!(discovered.len(), 2);
        assert_eq!(discovered[0].id, "alpha-custom");
        assert_eq!(discovered[0].name, "alpha-custom");
        assert_eq!(discovered[0].path, themes_dir.join("alpha-custom.json"));
        assert!(discovered[0].raw_json.contains("#fafafa"));

        assert_eq!(discovered[1].id, "zebra-dark");
        assert_eq!(discovered[1].name, "Zebra Dark");
        assert_eq!(discovered[1].path, themes_dir.join("zebra-dark.json"));
        assert!(discovered[1].raw_json.contains("Zebra Dark"));
    }
}

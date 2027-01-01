//! `models.dev` catalog loader, offline compiled snapshot, user `~/.emu/providers.toml`
//! overlay, and accurate cost calculation across 100+ LLM providers.

use crate::types::{TokenUsage, WireFamily};
use anyhow::{Context, Result};
use emu_protocol::acp::ModelChoiceMeta;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Compiled-in offline baseline snapshot covering major providers & local endpoints.
const OFFLINE_SNAPSHOT_JSON: &str = include_str!("../data/models_dev_snapshot.json");

pub const MODELS_DEV_API_URL: &str = "https://models.dev/api.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAuthKind {
    #[default]
    ApiKey,
    OAuthOrApiKey,
    AwsSigV4,
    GoogleAdc,
    AzureEntra,
    LocalNone,
}

/// Provider-specific wire quirks so `OpenAiChatCompletions` handles 85+ providers cleanly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderQuirks {
    pub supports_developer_role: bool,
    pub supports_stream_options_usage: bool,
    pub use_max_completion_tokens: bool,
    /// Optional reasoning delta field name (`reasoning_content` for DeepSeek/xAI/Qwen, `reasoning` for OpenRouter).
    pub reasoning_delta_field: Option<String>,
    pub extra_headers: BTreeMap<String, String>,
}

impl Default for ProviderQuirks {
    fn default() -> Self {
        Self {
            supports_developer_role: false,
            supports_stream_options_usage: true,
            use_max_completion_tokens: false,
            reasoning_delta_field: Some("reasoning_content".to_string()),
            extra_headers: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelCost {
    pub input_per_m: f64,
    pub output_per_m: f64,
    pub cache_read_per_m: f64,
    pub cache_write_per_m: f64,
}

impl ModelCost {
    pub fn estimate_usd(&self, usage: &TokenUsage) -> f64 {
        let input = (usage.input_tokens as f64 / 1_000_000.0) * self.input_per_m;
        let output = (usage.output_tokens as f64 / 1_000_000.0) * self.output_per_m;
        let cache_read = (usage.cache_read_tokens as f64 / 1_000_000.0) * self.cache_read_per_m;
        let cache_write = (usage.cache_write_tokens as f64 / 1_000_000.0) * self.cache_write_per_m;
        input + output + cache_read + cache_write
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modalities {
    pub text: bool,
    pub image: bool,
    pub pdf: bool,
    pub audio: bool,
}

impl Default for Modalities {
    fn default() -> Self {
        Self {
            text: true,
            image: false,
            pdf: false,
            audio: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelSpec {
    pub id: String,
    pub provider_id: String,
    pub name: String,
    pub family: String,
    pub context_window: u64,
    pub max_output_tokens: u64,
    pub cost: ModelCost,
    pub modalities: Modalities,
    pub supports_tools: bool,
    pub supports_reasoning: bool,
    pub supports_prompt_cache: bool,
    /// Optional per-model wire override (e.g. OpenAI GPT-5/o3 uses `OpenAiResponses` while legacy uses Chat).
    pub wire_override: Option<WireFamily>,
}

impl ModelSpec {
    pub fn qualified_id(&self) -> String {
        format!("{}/{}", self.provider_id, self.id)
    }

    pub fn to_acp_meta(&self) -> ModelChoiceMeta {
        let efforts = if self.supports_reasoning {
            vec![
                "off".into(),
                "minimal".into(),
                "low".into(),
                "medium".into(),
                "high".into(),
                "max".into(),
            ]
        } else {
            vec!["off".into()]
        };
        ModelChoiceMeta {
            provider: self.provider_id.clone(),
            context_window: self.context_window,
            max_output_tokens: self.max_output_tokens,
            supports_vision: self.modalities.image,
            supports_reasoning: self.supports_reasoning,
            supported_efforts: efforts,
            cost_input_per_m: self.cost.input_per_m,
            cost_output_per_m: self.cost.output_per_m,
            cost_cache_read_per_m: self.cost.cache_read_per_m,
            cost_cache_write_per_m: self.cost.cache_write_per_m,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderSpec {
    pub id: String,
    pub name: String,
    pub wire_family: WireFamily,
    pub base_url: String,
    pub env_vars: Vec<String>,
    pub auth_kind: ProviderAuthKind,
    pub quirks: ProviderQuirks,
    pub models: BTreeMap<String, ModelSpec>,
    pub is_local: bool,
}

/// Custom user provider override stored in `~/.emu/providers.toml`.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct CustomProvidersFile {
    #[serde(default)]
    pub providers: BTreeMap<String, CustomProviderEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CustomProviderEntry {
    pub name: Option<String>,
    pub wire_family: Option<WireFamily>,
    pub base_url: Option<String>,
    #[serde(default)]
    pub env_vars: Vec<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub models: BTreeMap<String, CustomModelEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CustomModelEntry {
    pub name: Option<String>,
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    #[serde(default)]
    pub reasoning: bool,
    #[serde(default = "default_true")]
    pub tool_call: bool,
    #[serde(default)]
    pub vision: bool,
    #[serde(default)]
    pub cost_input_per_m: f64,
    #[serde(default)]
    pub cost_output_per_m: f64,
}

fn default_true() -> bool {
    true
}

/// Multi-provider model catalog loaded from offline snapshot + disk cache + user overrides + local servers.
#[derive(Debug, Clone, Default)]
pub struct ModelCatalog {
    pub providers: BTreeMap<String, ProviderSpec>,
    /// Providers explicitly declared in user configs (`models.yml`, `models.json`, `providers.toml`).
    pub configured_providers: BTreeSet<String>,
    /// Providers explicitly disabled in user configs (`disabledProviders`).
    pub disabled_providers: BTreeSet<String>,
}

impl ModelCatalog {
    /// Instant offline boot from compiled-in snapshot (sub-millisecond).
    pub fn load_offline() -> Result<Self> {
        let mut catalog = Self::default();
        catalog.merge_models_dev_json(OFFLINE_SNAPSHOT_JSON)?;
        Ok(catalog)
    }

    /// Loads compiled snapshot, overlays cached `~/.emu/cache/models-dev.json` if present,
    /// overlays existing user provider configs (OMP/Pi `models.yml`/`models.json`/`models.db`/`config.yml`),
    /// and finally overlays `~/.emu/providers.toml`.
    pub fn load_default() -> Result<Self> {
        let mut catalog = Self::load_offline()?;
        if let Some(cache_path) = Self::default_cache_path()
            && let Ok(text) = std::fs::read_to_string(&cache_path)
        {
            let _ = catalog.merge_models_dev_json(&text);
        }
        crate::ecosystem::merge_ecosystem_catalog(&mut catalog);
        if let Some(custom_path) = Self::default_custom_providers_path()
            && let Ok(text) = std::fs::read_to_string(&custom_path)
        {
            let _ = catalog.merge_custom_toml(&text);
        }
        Ok(catalog)
    }

    pub fn default_cache_path() -> Option<PathBuf> {
        dirs::home_dir().map(|h| h.join(".emu").join("cache").join("models-dev.json"))
    }

    pub fn default_custom_providers_path() -> Option<PathBuf> {
        dirs::home_dir().map(|h| h.join(".emu").join("providers.toml"))
    }

    /// Refreshes the live `models.dev/api.json` catalog with ETag conditional caching.
    pub async fn refresh_from_models_dev(&mut self, cache_path: &Path) -> Result<bool> {
        let etag_path = cache_path.with_extension("etag");
        let existing_etag = std::fs::read_to_string(&etag_path).ok();

        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .user_agent(concat!("emu/", env!("CARGO_PKG_VERSION")))
            .build()?;

        let mut req = client.get(MODELS_DEV_API_URL);
        if let Some(ref etag) = existing_etag {
            req = req.header("If-None-Match", etag.trim());
        }
        let resp = req.send().await.context("fetching models.dev/api.json")?;
        if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(false);
        }
        if !resp.status().is_success() {
            anyhow::bail!("models.dev returned HTTP {}", resp.status());
        }
        let new_etag = resp
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(ToString::to_string);
        let body = resp.text().await?;
        self.merge_models_dev_json(&body)?;

        if let Some(parent) = cache_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = cache_path.with_extension("json.tmp");
        std::fs::write(&tmp, &body)?;
        std::fs::rename(&tmp, cache_path)?;
        if let Some(etag) = new_etag {
            let _ = std::fs::write(&etag_path, etag);
        }
        Ok(true)
    }

    /// Parses the official `models.dev/api.json` structure (top-level map of `provider_id -> provider_obj`).
    pub fn merge_models_dev_json(&mut self, raw_json: &str) -> Result<usize> {
        let root: Value = serde_json::from_str(raw_json).context("parsing models.dev JSON")?;
        let Some(map) = root.as_object() else {
            anyhow::bail!("models.dev root must be JSON object");
        };
        let mut count = 0usize;
        for (pid, pval) in map {
            let Some(pobj) = pval.as_object() else {
                continue;
            };
            let name = pobj
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(pid)
                .to_string();
            let npm = pobj.get("npm").and_then(|v| v.as_str()).unwrap_or("");
            let base_url = pobj
                .get("api")
                .or_else(|| pobj.get("base_url"))
                .or_else(|| pobj.get("api_base"))
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| default_base_url_for_provider(pid))
                .to_string();
            let env_vars: Vec<String> = pobj
                .get("env")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|e| e.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();

            let wire_family = infer_wire_family(pid, npm, &base_url);
            let auth_kind = infer_auth_kind(pid);
            let is_local = matches!(pid.as_str(), "ollama" | "lmstudio" | "llamacpp" | "vllm");
            let quirks = default_quirks_for_provider(pid);

            let entry = self
                .providers
                .entry(pid.clone())
                .or_insert_with(|| ProviderSpec {
                    id: pid.clone(),
                    name: name.clone(),
                    wire_family,
                    base_url: base_url.clone(),
                    env_vars: env_vars.clone(),
                    auth_kind,
                    quirks,
                    models: BTreeMap::new(),
                    is_local,
                });
            if !base_url.is_empty() {
                entry.base_url = base_url;
            }
            if !env_vars.is_empty() {
                entry.env_vars = env_vars;
            }

            if let Some(models_obj) = pobj.get("models").and_then(|v| v.as_object()) {
                for (mid, mval) in models_obj {
                    if let Some(spec) = parse_model_spec(pid, wire_family, mid, mval) {
                        entry.models.insert(spec.id.clone(), spec);
                        count += 1;
                    }
                }
            }
        }
        Ok(count)
    }

    pub fn merge_custom_toml(&mut self, raw_toml: &str) -> Result<()> {
        let parsed: CustomProvidersFile = toml::from_str(raw_toml)?;
        for (pid, cfg) in parsed.providers {
            self.configured_providers.insert(pid.clone());
            self.disabled_providers.remove(&pid);
            let entry = self
                .providers
                .entry(pid.clone())
                .or_insert_with(|| ProviderSpec {
                    id: pid.clone(),
                    name: cfg.name.clone().unwrap_or_else(|| pid.clone()),
                    wire_family: cfg.wire_family.unwrap_or(WireFamily::OpenAiChatCompletions),
                    base_url: cfg.base_url.clone().unwrap_or_default(),
                    env_vars: cfg.env_vars.clone(),
                    auth_kind: if cfg.env_vars.is_empty() {
                        ProviderAuthKind::LocalNone
                    } else {
                        ProviderAuthKind::ApiKey
                    },
                    quirks: ProviderQuirks::default(),
                    models: BTreeMap::new(),
                    is_local: cfg
                        .base_url
                        .as_deref()
                        .map(|u| u.contains("127.0.0.1") || u.contains("localhost"))
                        .unwrap_or(false),
                });
            if let Some(name) = cfg.name {
                entry.name = name;
            }
            if let Some(wf) = cfg.wire_family {
                entry.wire_family = wf;
            }
            if let Some(url) = cfg.base_url {
                entry.base_url = url;
            }
            if !cfg.env_vars.is_empty() {
                entry.env_vars = cfg.env_vars;
            }
            for (k, v) in cfg.headers {
                entry.quirks.extra_headers.insert(k, v);
            }
            for (mid, mcfg) in cfg.models {
                entry.models.insert(
                    mid.clone(),
                    ModelSpec {
                        id: mid.clone(),
                        provider_id: pid.clone(),
                        name: mcfg.name.unwrap_or_else(|| mid.clone()),
                        family: pid.clone(),
                        context_window: mcfg.context_window.unwrap_or(128_000),
                        max_output_tokens: mcfg.max_output_tokens.unwrap_or(16_384),
                        cost: ModelCost {
                            input_per_m: mcfg.cost_input_per_m,
                            output_per_m: mcfg.cost_output_per_m,
                            cache_read_per_m: 0.0,
                            cache_write_per_m: 0.0,
                        },
                        modalities: Modalities {
                            text: true,
                            image: mcfg.vision,
                            pdf: false,
                            audio: false,
                        },
                        supports_tools: mcfg.tool_call,
                        supports_reasoning: mcfg.reasoning,
                        supports_prompt_cache: false,
                        wire_override: None,
                    },
                );
            }
        }
        Ok(())
    }

    /// Resolves either `"provider/model"` or bare `"model"` into `(ProviderSpec, ModelSpec)`.
    /// Also gracefully synthesizes a `ModelSpec` when a known provider is given a brand-new model ID.
    pub fn resolve(&self, spec: &str) -> Option<(ProviderSpec, ModelSpec)> {
        if let Some((pid, mid)) = spec.split_once('/')
            && let Some(provider) = self.providers.get(pid)
        {
            if let Some(model) = provider.models.get(mid) {
                return Some((provider.clone(), model.clone()));
            }
            // Allow brand-new/unlisted model IDs on known providers without blocking the user.
            return Some((
                provider.clone(),
                ModelSpec {
                    id: mid.to_string(),
                    provider_id: provider.id.clone(),
                    name: mid.to_string(),
                    family: pid.to_string(),
                    context_window: 200_000,
                    max_output_tokens: 16_384,
                    cost: ModelCost::default(),
                    modalities: Modalities {
                        text: true,
                        image: true,
                        pdf: false,
                        audio: false,
                    },
                    supports_tools: true,
                    supports_reasoning: infer_model_reasoning(mid),
                    supports_prompt_cache: matches!(
                        provider.wire_family,
                        WireFamily::AnthropicMessages | WireFamily::OpenAiResponses
                    ),
                    wire_override: infer_model_wire_override(provider.wire_family, mid),
                },
            ));
        }

        // Bare model lookup across all providers (preferring first-party labs first).
        for preferred in ["anthropic", "openai", "google", "xai", "deepseek", "openrouter"] {
            if let Some(provider) = self.providers.get(preferred)
                && let Some(model) = provider.models.get(spec)
            {
                return Some((provider.clone(), model.clone()));
            }
        }
        for provider in self.providers.values() {
            if let Some(model) = provider.models.get(spec) {
                return Some((provider.clone(), model.clone()));
            }
        }
        None
    }

    pub fn effective_wire_family(provider: &ProviderSpec, model: &ModelSpec) -> WireFamily {
        model.wire_override.unwrap_or(provider.wire_family)
    }

    pub fn all_models(&self) -> Vec<(&ProviderSpec, &ModelSpec)> {
        let mut out = Vec::new();
        for p in self.providers.values() {
            for m in p.models.values() {
                out.push((p, m));
            }
        }
        out
    }

    pub fn register_local_models(&mut self, provider_id: &str, base_url: &str, model_ids: Vec<String>) {
        let provider = self
            .providers
            .entry(provider_id.to_string())
            .or_insert_with(|| ProviderSpec {
                id: provider_id.to_string(),
                name: format!("{provider_id} (Local)"),
                wire_family: WireFamily::OpenAiChatCompletions,
                base_url: base_url.to_string(),
                env_vars: Vec::new(),
                auth_kind: ProviderAuthKind::LocalNone,
                quirks: ProviderQuirks::default(),
                models: BTreeMap::new(),
                is_local: true,
            });
        provider.base_url = base_url.to_string();
        for mid in model_ids {
            provider.models.entry(mid.clone()).or_insert_with(|| ModelSpec {
                id: mid.clone(),
                provider_id: provider_id.to_string(),
                name: format!("{mid} (local)"),
                family: "local".to_string(),
                context_window: 131_072,
                max_output_tokens: 16_384,
                cost: ModelCost::default(),
                modalities: Modalities {
                    text: true,
                    image: mid.to_ascii_lowercase().contains("vl")
                        || mid.to_ascii_lowercase().contains("vision"),
                    pdf: false,
                    audio: false,
                },
                supports_tools: true,
                supports_reasoning: infer_model_reasoning(&mid),
                supports_prompt_cache: false,
                wire_override: None,
            });
        }
    }
}

fn parse_model_spec(
    provider_id: &str,
    provider_wire: WireFamily,
    mid: &str,
    val: &Value,
) -> Option<ModelSpec> {
    let obj = val.as_object()?;
    let id = obj
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or(mid)
        .to_string();
    let name = obj
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or(&id)
        .to_string();
    let family = obj
        .get("family")
        .and_then(|v| v.as_str())
        .unwrap_or(provider_id)
        .to_string();
    let limit = obj.get("limit").and_then(|v| v.as_object());
    let context_window = limit
        .and_then(|l| l.get("context"))
        .and_then(|v| v.as_u64())
        .unwrap_or(128_000);
    let max_output_tokens = limit
        .and_then(|l| l.get("output"))
        .and_then(|v| v.as_u64())
        .unwrap_or(16_384);

    let cost_obj = obj.get("cost").and_then(|v| v.as_object());
    let cost = ModelCost {
        input_per_m: cost_obj
            .and_then(|c| c.get("input"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0),
        output_per_m: cost_obj
            .and_then(|c| c.get("output"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0),
        cache_read_per_m: cost_obj
            .and_then(|c| c.get("cache_read"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0),
        cache_write_per_m: cost_obj
            .and_then(|c| c.get("cache_write"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0),
    };

    let input_mods: Vec<&str> = obj
        .get("modalities")
        .and_then(|m| m.get("input"))
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    let modalities = Modalities {
        text: input_mods.is_empty() || input_mods.contains(&"text"),
        image: input_mods.contains(&"image"),
        pdf: input_mods.contains(&"pdf"),
        audio: input_mods.contains(&"audio"),
    };

    let supports_tools = obj
        .get("tool_call")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let supports_reasoning = obj
        .get("reasoning")
        .and_then(|v| v.as_bool())
        .unwrap_or_else(|| infer_model_reasoning(&id));
    let supports_prompt_cache = cost.cache_read_per_m > 0.0
        || matches!(
            provider_wire,
            WireFamily::AnthropicMessages
                | WireFamily::OpenAiResponses
                | WireFamily::AwsBedrockConverse
                | WireFamily::GoogleGemini
        );
    let wire_override = infer_model_wire_override(provider_wire, &id);

    Some(ModelSpec {
        id,
        provider_id: provider_id.to_string(),
        name,
        family,
        context_window,
        max_output_tokens,
        cost,
        modalities,
        supports_tools,
        supports_reasoning,
        supports_prompt_cache,
        wire_override,
    })
}

fn infer_wire_family(provider_id: &str, npm: &str, base_url: &str) -> WireFamily {
    if provider_id == "anthropic"
        || npm.contains("anthropic")
        || base_url.contains("anthropic")
    {
        return WireFamily::AnthropicMessages;
    }
    if provider_id == "openai" || npm == "@ai-sdk/openai" {
        return WireFamily::OpenAiResponses;
    }
    if provider_id == "google"
        || provider_id == "google-vertex"
        || npm.contains("@ai-sdk/google")
    {
        return WireFamily::GoogleGemini;
    }
    if provider_id == "amazon-bedrock" || npm.contains("bedrock") {
        return WireFamily::AwsBedrockConverse;
    }
    if provider_id == "azure" || npm.contains("@ai-sdk/azure") {
        return WireFamily::AzureOpenAi;
    }
    WireFamily::OpenAiChatCompletions
}

fn infer_auth_kind(provider_id: &str) -> ProviderAuthKind {
    match provider_id {
        "anthropic" | "openai" | "google" | "github-copilot" | "vercel" | "openrouter" => {
            ProviderAuthKind::OAuthOrApiKey
        }
        "amazon-bedrock" => ProviderAuthKind::AwsSigV4,
        "google-vertex" => ProviderAuthKind::GoogleAdc,
        "azure" => ProviderAuthKind::AzureEntra,
        "ollama" | "lmstudio" | "llamacpp" | "vllm" => ProviderAuthKind::LocalNone,
        _ => ProviderAuthKind::ApiKey,
    }
}

fn default_base_url_for_provider(pid: &str) -> &'static str {
    match pid {
        "anthropic" => "https://api.anthropic.com/v1",
        "openai" => "https://api.openai.com/v1",
        "google" => "https://generativelanguage.googleapis.com/v1beta",
        "google-vertex" => "https://us-central1-aiplatform.googleapis.com/v1",
        "amazon-bedrock" => "https://bedrock-runtime.us-east-1.amazonaws.com",
        "openrouter" => "https://openrouter.ai/api/v1",
        "xai" => "https://api.x.ai/v1",
        "groq" => "https://api.groq.com/openai/v1",
        "deepseek" => "https://api.deepseek.com/v1",
        "mistral" => "https://api.mistral.ai/v1",
        "ollama" => "http://127.0.0.1:11434/v1",
        "lmstudio" => "http://127.0.0.1:1234/v1",
        "llamacpp" => "http://127.0.0.1:8080/v1",
        "vllm" => "http://127.0.0.1:8000/v1",
        _ => "",
    }
}

fn default_quirks_for_provider(pid: &str) -> ProviderQuirks {
    let mut q = ProviderQuirks::default();
    match pid {
        "openrouter" => {
            q.reasoning_delta_field = Some("reasoning".to_string());
            q.extra_headers
                .insert("HTTP-Referer".into(), "https://term-emu.local".into());
            q.extra_headers.insert("X-Title".into(), "Emu".into());
        }
        "openai" | "azure" => {
            q.supports_developer_role = true;
            q.use_max_completion_tokens = true;
        }
        "github-copilot" => {
            q.extra_headers
                .insert("Editor-Version".into(), "TermEmu/0.2.4".into());
            q.extra_headers
                .insert("Copilot-Integration-Id".into(), "vscode-chat".into());
        }
        "mistral" => {
            q.supports_stream_options_usage = false;
        }
        _ => {}
    }
    q
}

fn infer_model_reasoning(model_id: &str) -> bool {
    let l = model_id.to_ascii_lowercase();
    l.contains("reasoner")
        || l.contains("-r1")
        || l.contains("qwq")
        || l.contains("thinking")
        || l.starts_with("o1")
        || l.starts_with("o3")
        || l.starts_with("o4")
        || l.contains("gpt-5")
        || l.contains("claude-sonnet-4")
        || l.contains("claude-opus-4")
        || l.contains("claude-haiku-4")
        || l.contains("claude-3-7")
        || l.contains("gemini-2.5")
        || l.contains("grok-4")
}

fn infer_model_wire_override(provider_wire: WireFamily, model_id: &str) -> Option<WireFamily> {
    if provider_wire == WireFamily::OpenAiResponses {
        let l = model_id.to_ascii_lowercase();
        if l.starts_with("gpt-4o") || l.starts_with("gpt-3.5") {
            return Some(WireFamily::OpenAiChatCompletions);
        }
    }
    None
}

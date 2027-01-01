use crate::agent::resolve_omp_binary;
use serde_json::Value;
use std::collections::HashSet;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OmpProviderCategory {
    Core,
    GatewayApi,
    Cloud,
    Local,
    SearchTools,
}

impl OmpProviderCategory {
    pub const ALL: &[Self] = &[
        Self::Core,
        Self::GatewayApi,
        Self::Cloud,
        Self::Local,
        Self::SearchTools,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Core => "Core",
            Self::GatewayApi => "LLM APIs",
            Self::Cloud => "Cloud",
            Self::Local => "Local",
            Self::SearchTools => "Search & Tools",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OmpProviderAuthKind {
    OAuthOrApi,
    OAuth,
    ApiKey,
    CloudEnv,
    Local,
}

impl OmpProviderAuthKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::OAuthOrApi => "OAuth / Key",
            Self::OAuth => "OAuth",
            Self::ApiKey => "API Key",
            Self::CloudEnv => "Cloud Auth",
            Self::Local => "Local",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OmpProviderSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub icon_key: &'static str,
    pub category: OmpProviderCategory,
    pub auth_kind: OmpProviderAuthKind,
    pub env_vars: &'static [&'static str],
    pub login_id: Option<&'static str>,
    pub description: &'static str,
    pub accent_hex: u32,
}

/// Complete catalog of providers documented by `omp --help` (LLM, Cloud, Local, and Search/Tools).
pub const OMP_PROVIDERS: &[OmpProviderSpec] = &[
    // ── Core ─────────────────────────────────────────────────────────────────
    OmpProviderSpec {
        id: "anthropic",
        name: "Anthropic",
        icon_key: "anthropic",
        category: OmpProviderCategory::Core,
        auth_kind: OmpProviderAuthKind::OAuthOrApi,
        env_vars: &["ANTHROPIC_API_KEY", "ANTHROPIC_OAUTH_TOKEN", "CLAUDE_CODE_USE_FOUNDRY"],
        login_id: Some("anthropic"),
        description: "Claude models via OAuth subscription, API key, or Foundry mTLS.",
        accent_hex: 0xE89B6C,
    },
    OmpProviderSpec {
        id: "openai",
        name: "OpenAI",
        icon_key: "openai",
        category: OmpProviderCategory::Core,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["OPENAI_API_KEY"],
        login_id: None,
        description: "OpenAI GPT models via platform API key.",
        accent_hex: 0x34D399,
    },
    OmpProviderSpec {
        id: "openai-codex",
        name: "OpenAI Codex",
        icon_key: "codex",
        category: OmpProviderCategory::Core,
        auth_kind: OmpProviderAuthKind::OAuth,
        env_vars: &[],
        login_id: Some("openai-codex"),
        description: "ChatGPT / Codex subscription models via OAuth sign-in.",
        accent_hex: 0x10B981,
    },
    OmpProviderSpec {
        id: "google",
        name: "Google Gemini",
        icon_key: "google",
        category: OmpProviderCategory::Core,
        auth_kind: OmpProviderAuthKind::OAuthOrApi,
        env_vars: &["GEMINI_API_KEY"],
        login_id: Some("google-ai-ultra"),
        description: "Gemini models via AI Studio API key or Google AI Ultra OAuth.",
        accent_hex: 0x38BDF8,
    },
    OmpProviderSpec {
        id: "google-ai-ultra",
        name: "Google AI Ultra",
        icon_key: "google",
        category: OmpProviderCategory::Core,
        auth_kind: OmpProviderAuthKind::OAuth,
        env_vars: &[],
        login_id: Some("google-ai-ultra"),
        description: "Google AI Ultra subscription quota via OAuth sign-in.",
        accent_hex: 0x60A5FA,
    },
    OmpProviderSpec {
        id: "github-copilot",
        name: "GitHub Copilot",
        icon_key: "copilot",
        category: OmpProviderCategory::Core,
        auth_kind: OmpProviderAuthKind::OAuthOrApi,
        env_vars: &["COPILOT_GITHUB_TOKEN"],
        login_id: Some("github-copilot"),
        description: "GitHub Copilot models via OAuth or COPILOT_GITHUB_TOKEN.",
        accent_hex: 0x94A3B8,
    },
    // ── Additional LLM & Gateway APIs ────────────────────────────────────────
    OmpProviderSpec {
        id: "azure-openai",
        name: "Azure OpenAI",
        icon_key: "openai",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["AZURE_OPENAI_API_KEY"],
        login_id: None,
        description: "Azure-hosted OpenAI deployments.",
        accent_hex: 0x0EA5E9,
    },
    OmpProviderSpec {
        id: "groq",
        name: "Groq",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["GROQ_API_KEY"],
        login_id: None,
        description: "Ultra-fast LPU inference for open models.",
        accent_hex: 0xF97316,
    },
    OmpProviderSpec {
        id: "cerebras",
        name: "Cerebras",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["CEREBRAS_API_KEY"],
        login_id: None,
        description: "High-throughput wafer-scale inference.",
        accent_hex: 0xFB7185,
    },
    OmpProviderSpec {
        id: "xai",
        name: "xAI (Grok)",
        icon_key: "xai",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["XAI_API_KEY"],
        login_id: None,
        description: "xAI Grok models.",
        accent_hex: 0xE2E8F0,
    },
    OmpProviderSpec {
        id: "openrouter",
        name: "OpenRouter",
        icon_key: "openrouter",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["OPENROUTER_API_KEY"],
        login_id: None,
        description: "Aggregated multi-provider model router.",
        accent_hex: 0xA78BFA,
    },
    OmpProviderSpec {
        id: "kilo",
        name: "Kilo Gateway",
        icon_key: "openrouter",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["KILO_API_KEY"],
        login_id: None,
        description: "Kilo Gateway hosted models.",
        accent_hex: 0xFACC15,
    },
    OmpProviderSpec {
        id: "mistral",
        name: "Mistral",
        icon_key: "mistral",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["MISTRAL_API_KEY"],
        login_id: None,
        description: "Mistral AI models.",
        accent_hex: 0xF59E0B,
    },
    OmpProviderSpec {
        id: "zai",
        name: "z.ai (ZhipuAI / GLM)",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["ZAI_API_KEY"],
        login_id: None,
        description: "z.ai GLM coding and reasoning models.",
        accent_hex: 0x22D3EE,
    },
    OmpProviderSpec {
        id: "minimax",
        name: "MiniMax",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["MINIMAX_API_KEY"],
        login_id: None,
        description: "MiniMax models.",
        accent_hex: 0xF472B6,
    },
    OmpProviderSpec {
        id: "opencode",
        name: "OpenCode Console / Go",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["OPENCODE_API_KEY"],
        login_id: None,
        description: "OpenCode Console and OpenCode Go subscription models.",
        accent_hex: 0x818CF8,
    },
    OmpProviderSpec {
        id: "cursor",
        name: "Cursor AI",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["CURSOR_ACCESS_TOKEN"],
        login_id: None,
        description: "Cursor AI models via access token.",
        accent_hex: 0x94A3B8,
    },
    OmpProviderSpec {
        id: "cline",
        name: "ClinePass",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["CLINE_API_KEY"],
        login_id: None,
        description: "ClinePass subscription models.",
        accent_hex: 0xC084FC,
    },
    OmpProviderSpec {
        id: "umans",
        name: "Umans AI",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["UMANS_AI_CODING_PLAN_API_KEY"],
        login_id: None,
        description: "Umans AI coding plan models.",
        accent_hex: 0x2DD4BF,
    },
    OmpProviderSpec {
        id: "abliteration",
        name: "Abliteration",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["ABLITERATION_API_KEY"],
        login_id: None,
        description: "Abliteration uncensored GLM models.",
        accent_hex: 0xFB7185,
    },
    OmpProviderSpec {
        id: "kiro",
        name: "Kiro",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["KIRO_API_KEY"],
        login_id: None,
        description: "Kiro agentic IDE models.",
        accent_hex: 0x8B5CF6,
    },
    OmpProviderSpec {
        id: "command-code",
        name: "Command Code",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["COMMAND_CODE_API_KEY"],
        login_id: None,
        description: "Command Code Provider API models.",
        accent_hex: 0x38BDF8,
    },
    OmpProviderSpec {
        id: "charm-hyper",
        name: "Charm Hyper",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["CHARM_HYPER_API_KEY"],
        login_id: None,
        description: "Charm Hyper inference gateway models.",
        accent_hex: 0xE879F9,
    },
    OmpProviderSpec {
        id: "vercel-ai-gateway",
        name: "Vercel AI Gateway",
        icon_key: "openrouter",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["AI_GATEWAY_API_KEY"],
        login_id: None,
        description: "Vercel unified AI gateway.",
        accent_hex: 0xE2E8F0,
    },
    OmpProviderSpec {
        id: "stepfun",
        name: "StepFun",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["STEPFUN_API_KEY"],
        login_id: None,
        description: "StepFun Step models.",
        accent_hex: 0x60A5FA,
    },
    OmpProviderSpec {
        id: "helmcode",
        name: "Helmcode (EU)",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["HELMCODE_API_KEY"],
        login_id: None,
        description: "Helmcode private EU inference.",
        accent_hex: 0x34D399,
    },
    OmpProviderSpec {
        id: "wafer",
        name: "Wafer Serverless",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["WAFER_SERVERLESS_API_KEY"],
        login_id: None,
        description: "Wafer Serverless pay-as-you-go inference.",
        accent_hex: 0xFBBF24,
    },
    OmpProviderSpec {
        id: "yolo-auto",
        name: "Yolo-Auto",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["YOLO_AUTO_API_KEY"],
        login_id: None,
        description: "Flat-rate Qwen models.",
        accent_hex: 0xF97316,
    },
    OmpProviderSpec {
        id: "singularityapi-dev",
        name: "SingularityAPI Dev",
        icon_key: "openrouter",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["SINGULARITYAPI_DEV_API_KEY"],
        login_id: None,
        description: "Universal gateway (300+ models).",
        accent_hex: 0x818CF8,
    },
    OmpProviderSpec {
        id: "singularityapi-tech",
        name: "SingularityAPI Tech",
        icon_key: "deepseek",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["SINGULARITYAPI_TECH_API_KEY"],
        login_id: None,
        description: "Reserved DeepSeek inference lanes.",
        accent_hex: 0x60A5FA,
    },
    OmpProviderSpec {
        id: "arkanecloud",
        name: "ArkaneCloud",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["ARKANECLOUD_API_KEY"],
        login_id: None,
        description: "ArkaneCloud inference models.",
        accent_hex: 0xA855F7,
    },
    OmpProviderSpec {
        id: "scaleway",
        name: "Scaleway Generative APIs",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["SCW_SECRET_KEY"],
        login_id: None,
        description: "Scaleway EU-hosted generative APIs.",
        accent_hex: 0xA855F7,
    },
    OmpProviderSpec {
        id: "otari",
        name: "Otari AI Gateway",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["OTARI_API_KEY", "OTARI_BASE_URL"],
        login_id: None,
        description: "Workspace models via EU or self-hosted Otari gateway.",
        accent_hex: 0x14B8A6,
    },
    OmpProviderSpec {
        id: "verda",
        name: "Verda Inference",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["VERDA_INFERENCE_API_KEY"],
        login_id: None,
        description: "Verda Inference models.",
        accent_hex: 0x22C55E,
    },
    OmpProviderSpec {
        id: "sarvam",
        name: "Sarvam Token Factory",
        icon_key: "generic",
        category: OmpProviderCategory::GatewayApi,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["SARVAM_API_KEY"],
        login_id: None,
        description: "Sarvam Token Factory models.",
        accent_hex: 0xFB923C,
    },
    // ── Cloud Providers ──────────────────────────────────────────────────────
    OmpProviderSpec {
        id: "bedrock",
        name: "AWS Bedrock",
        icon_key: "bedrock",
        category: OmpProviderCategory::Cloud,
        auth_kind: OmpProviderAuthKind::CloudEnv,
        env_vars: &["AWS_PROFILE", "AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY"],
        login_id: None,
        description: "Amazon Bedrock models via AWS profile or IAM credentials.",
        accent_hex: 0xF59E0B,
    },
    OmpProviderSpec {
        id: "vertex",
        name: "Google Vertex AI",
        icon_key: "google",
        category: OmpProviderCategory::Cloud,
        auth_kind: OmpProviderAuthKind::CloudEnv,
        env_vars: &[
            "GOOGLE_CLOUD_PROJECT",
            "GOOGLE_CLOUD_LOCATION",
            "GOOGLE_APPLICATION_CREDENTIALS",
        ],
        login_id: None,
        description: "Vertex AI via GCP project, location, and service account.",
        accent_hex: 0x38BDF8,
    },
    OmpProviderSpec {
        id: "anthropic-foundry",
        name: "Anthropic Foundry",
        icon_key: "anthropic",
        category: OmpProviderCategory::Cloud,
        auth_kind: OmpProviderAuthKind::CloudEnv,
        env_vars: &[
            "CLAUDE_CODE_USE_FOUNDRY",
            "FOUNDRY_BASE_URL",
            "ANTHROPIC_FOUNDRY_API_KEY",
            "ANTHROPIC_CUSTOM_HEADERS",
        ],
        login_id: None,
        description: "Anthropic Foundry endpoint with Bearer auth and optional mTLS.",
        accent_hex: 0xE89B6C,
    },
    // ── Local & Self-Hosted ──────────────────────────────────────────────────
    OmpProviderSpec {
        id: "ollama",
        name: "Ollama",
        icon_key: "ollama",
        category: OmpProviderCategory::Local,
        auth_kind: OmpProviderAuthKind::Local,
        env_vars: &["OLLAMA_HOST"],
        login_id: None,
        description: "Local models served by Ollama.",
        accent_hex: 0xE2E8F0,
    },
    OmpProviderSpec {
        id: "splash",
        name: "Splash (Local)",
        icon_key: "generic",
        category: OmpProviderCategory::Local,
        auth_kind: OmpProviderAuthKind::Local,
        env_vars: &[],
        login_id: None,
        description: "Local Splash inference server detected automatically by OMP.",
        accent_hex: 0x8AC5BD,
    },
    OmpProviderSpec {
        id: "fermion",
        name: "Fermion (Local)",
        icon_key: "generic",
        category: OmpProviderCategory::Local,
        auth_kind: OmpProviderAuthKind::Local,
        env_vars: &[],
        login_id: None,
        description: "Local Fermion Research runtime (Neutrino-2) via OpenAI-compatible API.",
        accent_hex: 0x38BDF8,
    },
    // ── Search & Judgment Tools ──────────────────────────────────────────────
    OmpProviderSpec {
        id: "exa",
        name: "Exa Web Search",
        icon_key: "generic",
        category: OmpProviderCategory::SearchTools,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["EXA_API_KEY"],
        login_id: None,
        description: "Neural web search backend for OMP's web_search tool.",
        accent_hex: 0x3B82F6,
    },
    OmpProviderSpec {
        id: "brave",
        name: "Brave Web Search",
        icon_key: "generic",
        category: OmpProviderCategory::SearchTools,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["BRAVE_API_KEY"],
        login_id: None,
        description: "Brave Search API backend.",
        accent_hex: 0xF97316,
    },
    OmpProviderSpec {
        id: "perplexity",
        name: "Perplexity Search",
        icon_key: "generic",
        category: OmpProviderCategory::SearchTools,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["PERPLEXITY_API_KEY", "PERPLEXITY_COOKIES"],
        login_id: None,
        description: "Perplexity search backend (API key or cookies; anonymous fallback).",
        accent_hex: 0x22D3EE,
    },
    OmpProviderSpec {
        id: "tavily",
        name: "Tavily Search",
        icon_key: "generic",
        category: OmpProviderCategory::SearchTools,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["TAVILY_API_KEY"],
        login_id: None,
        description: "Tavily web search API.",
        accent_hex: 0x60A5FA,
    },
    OmpProviderSpec {
        id: "tinyfish",
        name: "TinyFish Search",
        icon_key: "generic",
        category: OmpProviderCategory::SearchTools,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["TINYFISH_API_KEY"],
        login_id: None,
        description: "TinyFish web search backend.",
        accent_hex: 0x2DD4BF,
    },
    OmpProviderSpec {
        id: "keenable",
        name: "Keenable Search",
        icon_key: "generic",
        category: OmpProviderCategory::SearchTools,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["KEENABLE_API_KEY"],
        login_id: None,
        description: "Keenable web search (optional key; keyless public fallback).",
        accent_hex: 0xA78BFA,
    },
    OmpProviderSpec {
        id: "sofya",
        name: "Sofya Search",
        icon_key: "generic",
        category: OmpProviderCategory::SearchTools,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["SOFYA_API_KEY"],
        login_id: None,
        description: "Sofya web search backend.",
        accent_hex: 0xF472B6,
    },
    OmpProviderSpec {
        id: "firecrawl",
        name: "Firecrawl",
        icon_key: "generic",
        category: OmpProviderCategory::SearchTools,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["FIRECRAWL_API_KEY"],
        login_id: None,
        description: "Firecrawl web search and fetch reader backend.",
        accent_hex: 0xFB923C,
    },
    OmpProviderSpec {
        id: "anthropic-search",
        name: "Anthropic Search",
        icon_key: "anthropic",
        category: OmpProviderCategory::SearchTools,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["ANTHROPIC_SEARCH_API_KEY"],
        login_id: None,
        description: "Dedicated Anthropic web search key isolated from main ANTHROPIC_API_KEY.",
        accent_hex: 0xE89B6C,
    },
    OmpProviderSpec {
        id: "typesafe",
        name: "TypeSafe Judgments",
        icon_key: "generic",
        category: OmpProviderCategory::SearchTools,
        auth_kind: OmpProviderAuthKind::ApiKey,
        env_vars: &["TYPESAFE_API_KEY"],
        login_id: None,
        description: "System One judgments (auto thinking, unexpected-stop, AI staging, judge).",
        accent_hex: 0x34D399,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OmpProviderConnectionState {
    Connected,
    EnvSet,
    NotConfigured,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmpProviderSnapshot {
    pub connected_ids: HashSet<String>,
    pub model_provider_ids: HashSet<String>,
    pub env_detected_ids: HashSet<String>,
}

impl Default for OmpProviderSnapshot {
    fn default() -> Self {
        Self {
            connected_ids: HashSet::new(),
            model_provider_ids: HashSet::new(),
            env_detected_ids: HashSet::new(),
        }
    }
}

impl OmpProviderSnapshot {
    pub fn state_for(&self, spec: &OmpProviderSpec) -> OmpProviderConnectionState {
        let aliases: &[&str] = match spec.id {
            "vertex" => &["vertex", "google-vertex"],
            "bedrock" => &["bedrock", "amazon-bedrock"],
            other => &[other],
        };
        if aliases
            .iter()
            .any(|id| self.connected_ids.contains(*id) || self.model_provider_ids.contains(*id))
        {
            OmpProviderConnectionState::Connected
        } else if aliases.iter().any(|id| self.env_detected_ids.contains(*id)) {
            OmpProviderConnectionState::EnvSet
        } else {
            OmpProviderConnectionState::NotConfigured
        }
    }

    pub fn connected_count(&self) -> usize {
        OMP_PROVIDERS
            .iter()
            .filter(|s| self.state_for(s) == OmpProviderConnectionState::Connected)
            .count()
    }
}

pub fn parse_usage_connected_providers(raw: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return out;
    };
    if let Some(reports) = v.get("reports").and_then(Value::as_array) {
        for r in reports {
            if let Some(p) = r.get("provider").and_then(Value::as_str) {
                out.insert(p.to_string());
            }
        }
    }
    if let Some(arr) = v.get("accountsWithoutUsage").and_then(Value::as_array) {
        for item in arr {
            if let Some(p) = item
                .get("provider")
                .and_then(Value::as_str)
                .or_else(|| item.as_str())
            {
                out.insert(p.to_string());
            }
        }
    }
    out
}

pub fn parse_models_providers(raw: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return out;
    };
    let models = v
        .get("models")
        .and_then(Value::as_array)
        .or_else(|| v.as_array());
    if let Some(arr) = models {
        for m in arr {
            if let Some(p) = m.get("provider").and_then(Value::as_str) {
                out.insert(p.to_string());
            }
        }
    }
    out
}

/// Detects connected/active providers strictly without reading or exposing secret values.
pub fn detect_provider_snapshot(omp_override: Option<&str>) -> OmpProviderSnapshot {
    let mut snap = OmpProviderSnapshot::default();
    for spec in OMP_PROVIDERS {
        if spec
            .env_vars
            .iter()
            .any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()))
        {
            snap.env_detected_ids.insert(spec.id.to_string());
        }
    }

    if let Some(bin) = resolve_omp_binary(omp_override) {
        if let Ok(out) = Command::new(&bin)
            .args(["usage", "--json", "--redact"])
            .output()
            && out.status.success()
            && let Ok(raw) = String::from_utf8(out.stdout)
        {
            snap.connected_ids = parse_usage_connected_providers(&raw);
        }

        if let Ok(out) = Command::new(&bin).args(["models", "--json"]).output()
            && out.status.success()
            && let Ok(raw) = String::from_utf8(out.stdout)
        {
            snap.model_provider_ids = parse_models_providers(&raw);
        }
    }

    // Also merge connected providers discovered by first-party `emu models --json`.
    if let Some(emu_bin) = crate::agent::resolve_agent_binary(crate::agent::AgentKind::Emu, None)
        && let Ok(out) = Command::new(&emu_bin).args(["models", "--json"]).output()
        && out.status.success()
        && let Ok(Value::Array(arr)) = serde_json::from_slice::<Value>(&out.stdout)
    {
        for m in arr {
            if m.get("connected").and_then(Value::as_bool) == Some(true)
                && let Some(p) = m.get("provider").and_then(Value::as_str)
            {
                snap.connected_ids.insert(p.to_string());
                snap.model_provider_ids.insert(p.to_string());
                match p {
                    "google-vertex" => {
                        snap.connected_ids.insert("vertex".to_string());
                        snap.model_provider_ids.insert("vertex".to_string());
                    }
                    "amazon-bedrock" => {
                        snap.connected_ids.insert("bedrock".to_string());
                        snap.model_provider_ids.insert("bedrock".to_string());
                    }
                    _ => {}
                }
            }
        }
    }

    snap
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_usage_and_models_provider_ids() {
        let usage = r#"{
            "reports": [{ "provider": "google-ai-ultra" }],
            "accountsWithoutUsage": [{ "provider": "anthropic" }]
        }"#;
        let ids = parse_usage_connected_providers(usage);
        assert!(ids.contains("google-ai-ultra"));
        assert!(ids.contains("anthropic"));

        let models = r#"{ "models": [{ "provider": "splash" }, { "provider": "google-ai-ultra" }] }"#;
        let m_ids = parse_models_providers(models);
        assert!(m_ids.contains("splash"));
        assert!(m_ids.contains("google-ai-ultra"));
    }
}

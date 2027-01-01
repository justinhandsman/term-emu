//! Unified multi-provider LLM intermediate representation (IR) and error types.

use emu_protocol::config_schema::ThinkingEffort;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use tokio_util::sync::CancellationToken;

/// Six canonical wire protocol families covering 100+ providers without lowest-common-denominator loss.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireFamily {
    AnthropicMessages,
    OpenAiResponses,
    OpenAiChatCompletions,
    GoogleGemini,
    AwsBedrockConverse,
    AzureOpenAi,
}

impl WireFamily {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AnthropicMessages => "anthropic_messages",
            Self::OpenAiResponses => "openai_responses",
            Self::OpenAiChatCompletions => "openai_chat_completions",
            Self::GoogleGemini => "google_gemini",
            Self::AwsBedrockConverse => "aws_bedrock_converse",
            Self::AzureOpenAi => "azure_openai",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    Text {
        text: String,
    },
    /// Provider-native thinking/reasoning block with verbatim cryptographic signature preservation
    /// (Anthropic `signature`, Gemini `thoughtSignature`, OpenAI `encrypted_content`).
    Thinking {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider_opaque: Option<Value>,
    },
    ToolCall {
        id: String,
        name: String,
        arguments: Value,
        /// Gemini 2.5+ attaches `thoughtSignature` to functionCall parts; preserve verbatim!
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thought_signature: Option<String>,
    },
    ToolResult {
        tool_call_id: String,
        tool_name: String,
        content: String,
        #[serde(default)]
        is_error: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<ImageAttachment>,
    },
    Image(ImageAttachment),
    Document {
        media_type: String,
        data_base64: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageAttachment {
    pub media_type: String,
    pub data_base64: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmMessage {
    pub role: MessageRole,
    pub parts: Vec<ContentPart>,
}

impl LlmMessage {
    pub fn user_text(text: impl Into<String>) -> Self {
        Self {
            role: MessageRole::User,
            parts: vec![ContentPart::Text { text: text.into() }],
        }
    }

    pub fn assistant_text(text: impl Into<String>) -> Self {
        Self {
            role: MessageRole::Assistant,
            parts: vec![ContentPart::Text { text: text.into() }],
        }
    }

    pub fn text_concat(&self) -> String {
        self.parts
            .iter()
            .filter_map(|p| match p {
                ContentPart::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SystemBlock {
    pub text: String,
    #[serde(default)]
    pub cache_breakpoint: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CacheTtl {
    #[default]
    Short5m,
    Extended1h,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CacheConfig {
    pub enabled: bool,
    pub ttl: CacheTtl,
    /// Session-scoped affinity key (`prompt_cache_key` for OpenAI, `x-session-affinity` header).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_cache_key: Option<String>,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            ttl: CacheTtl::Short5m,
            session_cache_key: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ReasoningConfig {
    pub effort: ThinkingEffort,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_tokens: Option<u32>,
    #[serde(default)]
    pub include_summary: bool,
}

impl ReasoningConfig {
    pub fn budget_for_effort(&self) -> Option<u32> {
        if let Some(b) = self.budget_tokens {
            return (b > 0).then_some(b);
        }
        match self.effort {
            ThinkingEffort::Off => None,
            ThinkingEffort::Minimal => Some(1024),
            ThinkingEffort::Low => Some(4096),
            ThinkingEffort::Medium => Some(10_240),
            ThinkingEffort::High => Some(24_576),
            ThinkingEffort::Max => Some(48_000),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SamplingConfig {
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
}

#[derive(Debug, Clone)]
pub struct LlmRequest {
    pub provider_id: String,
    pub model_id: String,
    pub system: Vec<SystemBlock>,
    pub messages: Vec<LlmMessage>,
    pub tools: Vec<ToolDefinition>,
    pub reasoning: ReasoningConfig,
    pub cache: CacheConfig,
    pub sampling: SamplingConfig,
    pub max_output_tokens: u32,
    pub cancel: CancellationToken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
}

impl TokenUsage {
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
    }

    pub fn context_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
    }

    pub fn merge(&mut self, other: &TokenUsage) {
        if other.input_tokens > 0 {
            self.input_tokens = other.input_tokens;
        }
        if other.output_tokens > 0 {
            self.output_tokens = other.output_tokens;
        }
        if other.cache_read_tokens > 0 {
            self.cache_read_tokens = other.cache_read_tokens;
        }
        if other.cache_write_tokens > 0 {
            self.cache_write_tokens = other.cache_write_tokens;
        }
        if other.reasoning_tokens > 0 {
            self.reasoning_tokens = other.reasoning_tokens;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    Refusal,
    Cancelled,
}

/// Normalized streaming event emitted by all 6 wire protocol adapters.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    ThinkingDelta(String),
    ThinkingSignature {
        signature: String,
        provider_opaque: Option<Value>,
    },
    TextDelta(String),
    ToolCallStart {
        index: usize,
        id: String,
        name: String,
        thought_signature: Option<String>,
    },
    ToolCallArgsDelta {
        index: usize,
        delta: String,
    },
    ToolCallEnd {
        index: usize,
    },
    Usage(TokenUsage),
    Done(StopReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmErrorKind {
    RateLimit,
    Overloaded,
    AuthExpired,
    AuthMissing,
    ContextLengthExceeded,
    NetworkTransient,
    InvalidRequest,
    Cancelled,
    WireProtocol,
}

#[derive(Debug, Error)]
#[error("{message}")]
pub struct LlmError {
    pub kind: LlmErrorKind,
    pub status: Option<u16>,
    pub retry_after_ms: Option<u64>,
    pub message: String,
}

impl LlmError {
    pub fn new(kind: LlmErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            status: None,
            retry_after_ms: None,
            message: message.into(),
        }
    }

    pub fn from_http(status: u16, body: &str, retry_after_ms: Option<u64>) -> Self {
        let lower = body.to_ascii_lowercase();
        let kind = match status {
            401 | 403 => LlmErrorKind::AuthExpired,
            429 => LlmErrorKind::RateLimit,
            500 | 502 | 503 | 504 | 529 => LlmErrorKind::Overloaded,
            400 | 413 | 422
                if lower.contains("context")
                    || lower.contains("token")
                    || lower.contains("too long")
                    || lower.contains("maximum context") =>
            {
                LlmErrorKind::ContextLengthExceeded
            }
            400..=499 => LlmErrorKind::InvalidRequest,
            _ => LlmErrorKind::NetworkTransient,
        };
        let snippet = if body.len() > 600 {
            format!("{}...", &body[..600])
        } else {
            body.to_string()
        };
        Self {
            kind,
            status: Some(status),
            retry_after_ms,
            message: format!("HTTP {status}: {snippet}"),
        }
    }

    pub fn is_retryable(&self) -> bool {
        matches!(
            self.kind,
            LlmErrorKind::RateLimit | LlmErrorKind::Overloaded | LlmErrorKind::NetworkTransient
        )
    }
}

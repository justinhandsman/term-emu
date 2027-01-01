//! Multi-provider LLM engine for `emu`:
//! - `models.dev` catalog + compiled-in offline snapshot + user `~/.emu/providers.toml`
//! - 6 authentication strategies (SecretsVault/API keys, OAuth PKCE/Device-Code, AWS SigV4, Google ADC, Azure Entra, Local discovery)
//! - 6 canonical streaming wire families (`AnthropicMessages`, `OpenAiResponses`, `OpenAiChatCompletions`, `GoogleGemini`, `AwsBedrockConverse`, `AzureOpenAi`)

pub mod auth;
pub mod catalog;
pub mod discovery;
pub mod ecosystem;
pub mod eventstream;
pub mod retry;
pub mod sse;
pub mod types;
pub mod wire;

pub use auth::{AuthManager, ProviderAuthStatus, ResolvedAuth};
pub use catalog::{ModelCatalog, ModelCost, ModelSpec, ProviderAuthKind, ProviderSpec};
pub use ecosystem::{EcosystemConfigHints, load_ecosystem_config_hints};
pub use retry::{LlmBackend, LlmClient, RetryCallback, RetryConfig, RetryStatusEvent};
pub use types::{
    CacheConfig, CacheTtl, ContentPart, ImageAttachment, LlmError, LlmErrorKind, LlmMessage,
    LlmRequest, MessageRole, ReasoningConfig, SamplingConfig, StopReason, StreamEvent, SystemBlock,
    TokenUsage, ToolDefinition, WireFamily,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::aws_sigv4::{AwsCredentials, sign_request};
    use crate::eventstream::{AwsEventStreamDecoder, encode_event_frame};
    use crate::sse::SseParser;
    use chrono::Utc;
    use emu_protocol::config_schema::ThinkingEffort;
    use std::collections::BTreeMap;
    use tokio_util::sync::CancellationToken;

    fn sample_request(provider_id: &str, model_id: &str) -> LlmRequest {
        LlmRequest {
            provider_id: provider_id.into(),
            model_id: model_id.into(),
            system: vec![SystemBlock {
                text: "You are Emu.".into(),
                cache_breakpoint: true,
            }],
            messages: vec![
                LlmMessage::user_text("Read Cargo.toml"),
                LlmMessage {
                    role: MessageRole::Assistant,
                    parts: vec![
                        ContentPart::Thinking {
                            text: "Need to inspect Cargo.toml".into(),
                            signature: Some("sig_roundtrip_1".into()),
                            provider_opaque: None,
                        },
                        ContentPart::ToolCall {
                            id: "call_1".into(),
                            name: "read".into(),
                            arguments: serde_json::json!({ "path": "Cargo.toml" }),
                            thought_signature: Some("gem_sig_1".into()),
                        },
                    ],
                },
                LlmMessage {
                    role: MessageRole::Tool,
                    parts: vec![ContentPart::ToolResult {
                        tool_call_id: "call_1".into(),
                        tool_name: "read".into(),
                        content: "[workspace]".into(),
                        is_error: false,
                        images: Vec::new(),
                    }],
                },
            ],
            tools: vec![ToolDefinition {
                name: "read".into(),
                description: "Read a file".into(),
                parameters: serde_json::json!({
                    "$schema": "https://json-schema.org/draft/2020-12/schema",
                    "type": "object",
                    "additionalProperties": false,
                    "properties": { "path": { "type": "string" } },
                    "required": ["path"]
                }),
            }],
            reasoning: ReasoningConfig {
                effort: ThinkingEffort::Medium,
                budget_tokens: None,
                include_summary: true,
            },
            cache: CacheConfig {
                enabled: true,
                ttl: CacheTtl::Extended1h,
                session_cache_key: Some("sess-42".into()),
            },
            sampling: SamplingConfig {
                temperature: Some(0.5),
                top_p: None,
            },
            max_output_tokens: 4096,
            cancel: CancellationToken::new(),
        }
    }

    #[test]
    fn offline_catalog_boots_with_all_six_wire_families() {
        let cat = ModelCatalog::load_offline().unwrap();
        assert!(cat.providers.len() >= 20);
        let (_, claude) = cat.resolve("anthropic/claude-sonnet-4-5").unwrap();
        assert_eq!(claude.context_window, 200_000);
        assert!(claude.supports_reasoning);
        let (p_oai, gpt5) = cat.resolve("openai/gpt-5.2").unwrap();
        assert_eq!(
            ModelCatalog::effective_wire_family(&p_oai, &gpt5),
            WireFamily::OpenAiResponses
        );
        let (p_bed, _) = cat
            .resolve("amazon-bedrock/us.anthropic.claude-sonnet-4-5-v1:0")
            .unwrap();
        assert_eq!(p_bed.wire_family, WireFamily::AwsBedrockConverse);
        let (p_gem, _) = cat.resolve("google/gemini-2.5-pro").unwrap();
        assert_eq!(p_gem.wire_family, WireFamily::GoogleGemini);
        let (p_az, _) = cat.resolve("azure/gpt-5.2").unwrap();
        assert_eq!(p_az.wire_family, WireFamily::AzureOpenAi);
        let (p_ds, _) = cat.resolve("deepseek/deepseek-reasoner").unwrap();
        assert_eq!(p_ds.wire_family, WireFamily::OpenAiChatCompletions);
    }

    #[test]
    fn wire_1_anthropic_payload_preserves_cache_ttl_thinking_sig_and_no_temperature() {
        let cat = ModelCatalog::load_offline().unwrap();
        let (_, model) = cat.resolve("anthropic/claude-sonnet-4-5").unwrap();
        let payload =
            wire::anthropic::build_anthropic_payload(&model, &sample_request("anthropic", "claude-sonnet-4-5"));
        assert_eq!(payload["system"][0]["cache_control"]["ttl"], "1h");
        assert_eq!(payload["thinking"]["type"], "enabled");
        assert!(payload.get("temperature").is_none());
        assert_eq!(payload["messages"][1]["content"][0]["signature"], "sig_roundtrip_1");
        assert_eq!(payload["tools"][0]["cache_control"]["ttl"], "1h");
    }

    #[test]
    fn wire_2_openai_responses_payload_preserves_cache_key_reasoning_and_tool_outputs() {
        let cat = ModelCatalog::load_offline().unwrap();
        let (_, model) = cat.resolve("openai/gpt-5.2").unwrap();
        let payload =
            wire::openai_responses::build_responses_payload(&model, &sample_request("openai", "gpt-5.2"));
        assert_eq!(payload["prompt_cache_key"], "sess-42");
        assert_eq!(payload["reasoning"]["effort"], "medium");
        assert_eq!(payload["reasoning"]["summary"], "auto");
        let items = payload["input"].as_array().unwrap();
        assert!(items.iter().any(|i| i["type"] == "function_call" && i["call_id"] == "call_1"));
        assert!(items.iter().any(|i| i["type"] == "function_call_output" && i["call_id"] == "call_1"));
    }

    #[test]
    fn wire_3_openai_chat_completions_payload_and_sse_parser() {
        let cat = ModelCatalog::load_offline().unwrap();
        let (provider, model) = cat.resolve("deepseek/deepseek-reasoner").unwrap();
        let payload = wire::openai_chat::build_chat_payload(
            &provider,
            &model,
            &sample_request("deepseek", "deepseek-reasoner"),
        );
        assert_eq!(payload["stream_options"]["include_usage"], true);
        assert_eq!(payload["messages"][0]["role"], "system");

        let mut sse = SseParser::new();
        let frames = sse.push(b"event: delta\r\ndata: line1\r\ndata: line2\r\n\r\n");
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].event.as_deref(), Some("delta"));
        assert_eq!(frames[0].data, "line1\nline2");
    }

    #[test]
    fn wire_4_google_gemini_payload_preserves_thought_signature_and_strips_schema_keys() {
        let cat = ModelCatalog::load_offline().unwrap();
        let (_, model) = cat.resolve("google/gemini-2.5-pro").unwrap();
        let payload =
            wire::google_gemini::build_gemini_payload(&model, &sample_request("google", "gemini-2.5-pro"));
        let model_parts = payload["contents"][1]["parts"].as_array().unwrap();
        assert_eq!(model_parts[0]["thoughtSignature"], "sig_roundtrip_1");
        assert_eq!(model_parts[1]["thoughtSignature"], "gem_sig_1");
        let params = &payload["tools"][0]["functionDeclarations"][0]["parameters"];
        assert!(params.get("$schema").is_none());
        assert!(params.get("additionalProperties").is_none());

        // Deep JSON Schema 2020-12 / MCP schema sanitization (`$defs`, `$ref`, `deprecated`,
        // `anyOf`/`oneOf`, `allOf`, `const`, `type: ["string","null"]`, unknown `format`, cycles)
        let complex_mcp_schema = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$defs": {
                "Attendee": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "email": { "type": "string", "format": "email", "deprecated": false },
                        "status": {
                            "oneOf": [
                                { "const": "accepted" },
                                { "const": "declined" }
                            ]
                        }
                    },
                    "required": ["email", "missing_field"]
                },
                "Node": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "child": { "$ref": "#/$defs/Node" }
                    }
                }
            },
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "attendees": {
                    "type": "array",
                    "items": { "$ref": "#/$defs/Attendee" }
                },
                "oldFlag": {
                    "type": ["boolean", "null"],
                    "deprecated": true,
                    "default": false
                },
                "tree": { "$ref": "#/$defs/Node" },
                "filter": {
                    "anyOf": [
                        { "type": "string", "minLength": 1 },
                        { "type": "null" }
                    ]
                },
                "merged": {
                    "allOf": [
                        { "type": "object", "properties": { "a": { "type": "integer", "format": "int32" } }, "required": ["a"] },
                        { "type": "object", "properties": { "b": { "type": "string", "format": "uri" } } }
                    ]
                }
            },
            "required": ["attendees"]
        });
        let clean = wire::google_gemini::sanitize_gemini_tool_parameters(&complex_mcp_schema)
            .expect("non-empty sanitized schema");
        let serialized = clean.to_string();
        for forbidden in ["$defs", "$ref", "$schema", "deprecated", "additionalProperties", "anyOf", "oneOf", "allOf", "default", "minLength", "\"uri\""] {
            assert!(
                !serialized.contains(forbidden),
                "Gemini schema still contained forbidden token {forbidden}: {serialized}"
            );
        }
        assert!(
            clean["properties"]["attendees"]["items"]["properties"]["email"]
                .get("format")
                .is_none()
        );
        assert_eq!(clean["properties"]["attendees"]["items"]["type"], "object");
        assert_eq!(
            clean["properties"]["attendees"]["items"]["properties"]["status"]["enum"],
            serde_json::json!(["accepted", "declined"])
        );
        assert_eq!(
            clean["properties"]["attendees"]["items"]["required"],
            serde_json::json!(["email"])
        );
        assert_eq!(clean["properties"]["oldFlag"]["type"], "boolean");
        assert_eq!(clean["properties"]["oldFlag"]["nullable"], true);
        assert_eq!(clean["properties"]["filter"]["type"], "string");
        assert_eq!(clean["properties"]["filter"]["nullable"], true);
        assert_eq!(clean["properties"]["merged"]["properties"]["a"]["format"], "int32");
        assert!(clean["properties"]["merged"]["properties"]["b"].get("format").is_none());

        // Zero-parameter tool omits `parameters` cleanly
        assert!(
            wire::google_gemini::sanitize_gemini_tool_parameters(
                &serde_json::json!({ "type": "object", "properties": {} })
            )
            .is_none()
        );

        // Linear-style empty-string const/enum unions must NEVER emit `"enum": [""]`
        let empty_enum_schema = serde_json::json!({
            "type": "object",
            "properties": {
                "title": {
                    "anyOf": [
                        { "const": "" },
                        { "type": "string", "minLength": 1 }
                    ]
                },
                "emptyConst": { "const": "" },
                "emptyEnum": { "type": "string", "enum": [""] },
                "mixedEmptyEnum": { "type": "string", "enum": ["", "open", "closed"] }
            }
        });
        let clean_empty = wire::google_gemini::sanitize_gemini_tool_parameters(&empty_enum_schema)
            .expect("non-empty sanitized schema");
        assert!(clean_empty["properties"]["title"].get("enum").is_none());
        assert_eq!(clean_empty["properties"]["title"]["type"], "string");
        assert!(clean_empty["properties"]["emptyConst"].get("enum").is_none());
        assert!(clean_empty["properties"]["emptyEnum"].get("enum").is_none());
        assert!(clean_empty["properties"]["mixedEmptyEnum"].get("enum").is_none());
    }

    #[test]
    fn wire_5_bedrock_converse_payload_sigv4_and_crc32_binary_eventstream() {
        let cat = ModelCatalog::load_offline().unwrap();
        let (_, model) = cat
            .resolve("amazon-bedrock/us.anthropic.claude-sonnet-4-5-v1:0")
            .unwrap();
        let payload = wire::bedrock_converse::build_bedrock_payload(
            &model,
            &sample_request("amazon-bedrock", "us.anthropic.claude-sonnet-4-5-v1:0"),
        );
        assert!(payload["system"].as_array().unwrap().iter().any(|b| b.get("cachePoint").is_some()));
        assert_eq!(
            payload["additionalModelRequestFields"]["thinking"]["type"],
            "enabled"
        );

        let creds = AwsCredentials {
            access_key_id: "AKIA_TEST".into(),
            secret_access_key: "SECRET_TEST".into(),
            session_token: None,
            region: "us-east-1".into(),
        };
        let url = url::Url::parse(
            "https://bedrock-runtime.us-east-1.amazonaws.com/model/us.anthropic.claude-sonnet-4-5-v1%3A0/converse-stream",
        )
        .unwrap();
        let signed = sign_request(&creds, "bedrock", "POST", &url, &BTreeMap::new(), b"{}", Utc::now());
        assert!(signed["authorization"].starts_with("AWS4-HMAC-SHA256"));

        let mut bin = Vec::new();
        bin.extend_from_slice(&encode_event_frame(
            &[(":message-type", "event"), (":event-type", "contentBlockDelta")],
            br#"{"contentBlockIndex":0,"delta":{"text":"hello bedrock"}}"#,
        ));
        let mut dec = AwsEventStreamDecoder::new();
        let frames = dec.push(&bin).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].event_type(), Some("contentBlockDelta"));
        assert!(String::from_utf8_lossy(&frames[0].payload).contains("hello bedrock"));
    }

    #[test]
    fn wire_6_model_cost_and_local_discovery_parser() {
        let cat = ModelCatalog::load_offline().unwrap();
        let (_, claude) = cat.resolve("anthropic/claude-sonnet-4-5").unwrap();
        let cost = claude.cost.estimate_usd(&TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 100_000,
            cache_read_tokens: 1_000_000,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
        });
        assert!((cost - 4.80).abs() < 1e-6);

        let ollama_models = discovery::parse_discovered_models(
            &serde_json::json!({ "models": [{ "name": "qwen2.5-coder:32b" }] }),
            true,
        );
        assert_eq!(ollama_models, vec!["qwen2.5-coder:32b"]);
        let oai_models = discovery::parse_discovered_models(
            &serde_json::json!({ "data": [{ "id": "mlx-community/Qwen3-Coder" }] }),
            false,
        );
        assert_eq!(oai_models, vec!["mlx-community/Qwen3-Coder"]);
    }
}

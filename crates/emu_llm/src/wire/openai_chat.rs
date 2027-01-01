//! OpenAI Chat Completions API wire adapter (`POST /chat/completions`).
//!
//! Covers 85+ cloud & local providers (OpenRouter, xAI/Grok, Groq, Cerebras, DeepSeek,
//! Mistral, Together, Fireworks, Perplexity, GitHub Copilot, Vercel AI Gateway, Qwen,
//! Moonshot/Kimi, Z.AI, DeepInfra, SambaNova, HuggingFace, Ollama, LM Studio, llama.cpp, vLLM, MLX).

use crate::auth::ResolvedAuth;
use crate::catalog::{ModelSpec, ProviderSpec};
use crate::sse::SseParser;
use crate::types::{
    ContentPart, LlmError, LlmErrorKind, LlmRequest, MessageRole, StopReason, StreamEvent,
    TokenUsage,
};
use crate::wire::{ChannelStream, EventStream, parse_retry_after_ms};
use futures::StreamExt;
use serde_json::{Value, json};
use std::collections::HashSet;
use tokio::sync::mpsc;

pub async fn stream_openai_chat(
    client: &reqwest::Client,
    provider: &ProviderSpec,
    model: &ModelSpec,
    req: &LlmRequest,
    auth: &ResolvedAuth,
    url_override: Option<String>,
) -> Result<EventStream, LlmError> {
    let url = url_override.unwrap_or_else(|| {
        let base = provider.base_url.trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        }
    });

    let body = build_chat_payload(provider, model, req);
    let mut http_req = client
        .post(&url)
        .header("content-type", "application/json");

    match auth {
        ResolvedAuth::ApiKey { key, .. } => {
            http_req = http_req.header("authorization", format!("Bearer {key}"));
        }
        ResolvedAuth::Azure(cfg) => match &cfg.credential {
            crate::auth::azure_entra::AzureCredential::ApiKey(k) => {
                http_req = http_req.header("api-key", k);
            }
            crate::auth::azure_entra::AzureCredential::EntraBearer(t) => {
                http_req = http_req.header("authorization", format!("Bearer {t}"));
            }
        },
        ResolvedAuth::None => {}
        _ => {
            return Err(LlmError::new(
                LlmErrorKind::AuthMissing,
                "OpenAI Chat adapter requires API key or local endpoint",
            ));
        }
    }
    for (k, v) in &provider.quirks.extra_headers {
        http_req = http_req.header(k, v);
    }

    let resp = tokio::select! {
        _ = req.cancel.cancelled() => return Err(LlmError::new(LlmErrorKind::Cancelled, "request cancelled")),
        res = http_req.json(&body).send() => res.map_err(|e| LlmError::new(LlmErrorKind::NetworkTransient, format!("Chat Completions request failed: {e}")))?,
    };

    if !resp.status().is_success() {
        let status = resp.status().as_u16();
        let retry_after = parse_retry_after_ms(resp.headers());
        let text = resp.text().await.unwrap_or_default();
        return Err(LlmError::from_http(status, &text, retry_after));
    }

    let (tx, rx) = mpsc::channel::<Result<StreamEvent, LlmError>>(64);
    let cancel = req.cancel.clone();
    let reasoning_field = provider.quirks.reasoning_delta_field.clone();

    tokio::spawn(async move {
        let mut sse = SseParser::new();
        let mut byte_stream = resp.bytes_stream();
        let mut usage = TokenUsage::default();
        let mut started_tools: HashSet<usize> = HashSet::new();
        let mut stop_reason = StopReason::EndTurn;

        loop {
            let next_chunk = tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = tx.send(Ok(StreamEvent::Done(StopReason::Cancelled))).await;
                    return;
                }
                c = byte_stream.next() => c,
            };

            let Some(chunk_res) = next_chunk else {
                for frame in sse.finish() {
                    handle_chat_frame(
                        &frame.data,
                        reasoning_field.as_deref(),
                        &mut usage,
                        &mut started_tools,
                        &mut stop_reason,
                        &tx,
                    )
                    .await;
                }
                break;
            };

            let bytes = match chunk_res {
                Ok(b) => b,
                Err(e) => {
                    let _ = tx
                        .send(Err(LlmError::new(
                            LlmErrorKind::NetworkTransient,
                            format!("Chat Completions stream error: {e}"),
                        )))
                        .await;
                    return;
                }
            };

            for frame in sse.push(&bytes) {
                handle_chat_frame(
                    &frame.data,
                    reasoning_field.as_deref(),
                    &mut usage,
                    &mut started_tools,
                    &mut stop_reason,
                    &tx,
                )
                .await;
            }
        }

        for idx in &started_tools {
            let _ = tx.send(Ok(StreamEvent::ToolCallEnd { index: *idx })).await;
        }
        let _ = tx.send(Ok(StreamEvent::Usage(usage))).await;
        let final_stop = if !started_tools.is_empty() {
            StopReason::ToolUse
        } else {
            stop_reason
        };
        let _ = tx.send(Ok(StreamEvent::Done(final_stop))).await;
    });

    Ok(Box::pin(ChannelStream::new(rx)))
}

async fn handle_chat_frame(
    data: &str,
    reasoning_field: Option<&str>,
    usage: &mut TokenUsage,
    started_tools: &mut HashSet<usize>,
    stop_reason: &mut StopReason,
    tx: &mpsc::Sender<Result<StreamEvent, LlmError>>,
) {
    if data.trim() == "[DONE]" {
        return;
    }
    let Ok(val) = serde_json::from_str::<Value>(data) else {
        return;
    };
    if let Some(u) = val.get("usage").and_then(|v| v.as_object()) {
        let prompt_tokens = u.get("prompt_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
        let cached = u
            .get("prompt_tokens_details")
            .and_then(|d| d.get("cached_tokens"))
            .and_then(|v| v.as_u64())
            .or_else(|| {
                u.get("prompt_cache_hit_tokens")
                    .and_then(|v| v.as_u64())
            })
            .unwrap_or(0);
        usage.input_tokens = prompt_tokens.saturating_sub(cached);
        usage.cache_read_tokens = cached;
        usage.output_tokens = u
            .get("completion_tokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        usage.reasoning_tokens = u
            .get("completion_tokens_details")
            .and_then(|d| d.get("reasoning_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let _ = tx.send(Ok(StreamEvent::Usage(*usage))).await;
    }

    let Some(choice) = val.pointer("/choices/0") else {
        return;
    };
    if let Some(fr) = choice.get("finish_reason").and_then(|v| v.as_str()) {
        *stop_reason = match fr {
            "tool_calls" | "function_call" => StopReason::ToolUse,
            "length" => StopReason::MaxTokens,
            "content_filter" => StopReason::Refusal,
            _ => StopReason::EndTurn,
        };
    }

    let Some(delta) = choice.get("delta") else {
        return;
    };

    // Reasoning deltas (DeepSeek `reasoning_content`, OpenRouter `reasoning`)
    let r_delta = reasoning_field
        .and_then(|f| delta.get(f).and_then(|v| v.as_str()))
        .or_else(|| delta.get("reasoning_content").and_then(|v| v.as_str()))
        .or_else(|| delta.get("reasoning").and_then(|v| v.as_str()));
    if let Some(rt) = r_delta
        && !rt.is_empty()
    {
        let _ = tx.send(Ok(StreamEvent::ThinkingDelta(rt.to_string()))).await;
    }

    if let Some(txt) = delta.get("content").and_then(|v| v.as_str())
        && !txt.is_empty()
    {
        let _ = tx.send(Ok(StreamEvent::TextDelta(txt.to_string()))).await;
    }

    if let Some(tcs) = delta.get("tool_calls").and_then(|v| v.as_array()) {
        for tc in tcs {
            let idx = tc.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            if !started_tools.contains(&idx) {
                let id = tc
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("call_{idx}"));
                let name = tc
                    .pointer("/function/name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                started_tools.insert(idx);
                let _ = tx
                    .send(Ok(StreamEvent::ToolCallStart {
                        index: idx,
                        id,
                        name,
                        thought_signature: None,
                    }))
                    .await;
            }
            if let Some(arg_delta) = tc.pointer("/function/arguments").and_then(|v| v.as_str())
                && !arg_delta.is_empty()
            {
                let _ = tx
                    .send(Ok(StreamEvent::ToolCallArgsDelta {
                        index: idx,
                        delta: arg_delta.to_string(),
                    }))
                    .await;
            }
        }
    }
}

pub fn build_chat_payload(provider: &ProviderSpec, _model: &ModelSpec, req: &LlmRequest) -> Value {
    let mut messages = Vec::new();
    let sys_text = req
        .system
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    if !sys_text.is_empty() {
        let role = if provider.quirks.supports_developer_role {
            "developer"
        } else {
            "system"
        };
        messages.push(json!({ "role": role, "content": sys_text }));
    }

    for msg in &req.messages {
        match msg.role {
            MessageRole::System => continue,
            MessageRole::User => {
                let has_images = msg
                    .parts
                    .iter()
                    .any(|p| matches!(p, ContentPart::Image(_)));
                let mut tool_results = Vec::new();
                let mut content_parts = Vec::new();
                let mut plain_text = String::new();

                for part in &msg.parts {
                    match part {
                        ContentPart::Text { text } => {
                            if has_images {
                                content_parts.push(json!({ "type": "text", "text": text }));
                            } else {
                                plain_text.push_str(text);
                            }
                        }
                        ContentPart::Image(img) => {
                            content_parts.push(json!({
                                "type": "image_url",
                                "image_url": {
                                    "url": format!("data:{};base64,{}", img.media_type, img.data_base64)
                                }
                            }));
                        }
                        ContentPart::ToolResult {
                            tool_call_id,
                            content,
                            ..
                        } => {
                            tool_results.push(json!({
                                "role": "tool",
                                "tool_call_id": tool_call_id,
                                "content": content
                            }));
                        }
                        _ => {}
                    }
                }
                messages.extend(tool_results);
                if has_images && !content_parts.is_empty() {
                    messages.push(json!({ "role": "user", "content": content_parts }));
                } else if !plain_text.is_empty() {
                    messages.push(json!({ "role": "user", "content": plain_text }));
                }
            }
            MessageRole::Tool => {
                for part in &msg.parts {
                    if let ContentPart::ToolResult {
                        tool_call_id,
                        content,
                        ..
                    } = part
                    {
                        messages.push(json!({
                            "role": "tool",
                            "tool_call_id": tool_call_id,
                            "content": content
                        }));
                    }
                }
            }
            MessageRole::Assistant => {
                let mut text = String::new();
                let mut tool_calls = Vec::new();
                for part in &msg.parts {
                    match part {
                        ContentPart::Text { text: t } => text.push_str(t),
                        ContentPart::ToolCall {
                            id,
                            name,
                            arguments,
                            ..
                        } => {
                            tool_calls.push(json!({
                                "id": id,
                                "type": "function",
                                "function": {
                                    "name": name,
                                    "arguments": serde_json::to_string(arguments).unwrap_or_else(|_| "{}".into())
                                }
                            }));
                        }
                        _ => {}
                    }
                }
                let mut obj = json!({ "role": "assistant" });
                if !text.is_empty() {
                    obj["content"] = json!(text);
                } else if !tool_calls.is_empty() {
                    obj["content"] = Value::Null;
                }
                if !tool_calls.is_empty() {
                    obj["tool_calls"] = Value::Array(tool_calls);
                }
                messages.push(obj);
            }
        }
    }

    let tools: Vec<Value> = req
        .tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters
                }
            })
        })
        .collect();

    let mut payload = json!({
        "model": req.model_id,
        "stream": true,
        "messages": messages,
    });
    if provider.quirks.use_max_completion_tokens {
        payload["max_completion_tokens"] = json!(req.max_output_tokens);
    } else {
        payload["max_tokens"] = json!(req.max_output_tokens);
    }
    if provider.quirks.supports_stream_options_usage {
        payload["stream_options"] = json!({ "include_usage": true });
    }
    if !tools.is_empty() {
        payload["tools"] = Value::Array(tools);
    }
    if let Some(temp) = req.sampling.temperature {
        payload["temperature"] = json!(temp);
    }
    if let Some(top_p) = req.sampling.top_p {
        payload["top_p"] = json!(top_p);
    }
    payload
}

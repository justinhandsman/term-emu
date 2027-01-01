//! Anthropic Messages API wire adapter (`POST /messages`).
//!
//! Preserves native prompt caching (`cache_control` 5m & 1h TTL), extended/adaptive thinking
//! with verbatim `signature` round-tripping, OAuth vs API-key headers, PDF/image content,
//! and incremental tool-call streaming.

use crate::auth::ResolvedAuth;
use crate::catalog::{ModelSpec, ProviderSpec};
use crate::sse::SseParser;
use crate::types::{
    CacheTtl, ContentPart, LlmError, LlmErrorKind, LlmRequest, MessageRole, StopReason,
    StreamEvent, TokenUsage,
};
use crate::wire::{ChannelStream, EventStream, parse_retry_after_ms};
use futures::StreamExt;
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::sync::mpsc;

pub async fn stream_anthropic(
    client: &reqwest::Client,
    provider: &ProviderSpec,
    model: &ModelSpec,
    req: &LlmRequest,
    auth: &ResolvedAuth,
) -> Result<EventStream, LlmError> {
    let mut body = build_anthropic_payload(model, req);

    let (url, mut http_req) = match auth {
        ResolvedAuth::ApiKey { key, is_oauth, .. } => {
            let base = provider.base_url.trim_end_matches('/');
            let url = if base.ends_with("/messages") {
                base.to_string()
            } else if base.ends_with("/v1") {
                format!("{base}/messages")
            } else {
                format!("{base}/v1/messages")
            };
            let mut r = client
                .post(&url)
                .header("content-type", "application/json")
                .header("anthropic-version", "2023-06-01");
            let mut betas = vec!["interleaved-thinking-2025-05-14"];
            if req.cache.enabled && req.cache.ttl == CacheTtl::Extended1h {
                betas.push("extended-cache-ttl-2025-04-11");
            }
            if *is_oauth {
                betas.push("oauth-2025-04-20");
                r = r.header("authorization", format!("Bearer {key}"));
            } else {
                r = r.header("x-api-key", key);
            }
            r = r.header("anthropic-beta", betas.join(","));
            (url, r)
        }
        ResolvedAuth::GoogleVertex(v) => {
            let base = if v.location.eq_ignore_ascii_case("global") {
                "https://aiplatform.googleapis.com/v1".to_string()
            } else {
                format!("https://{}-aiplatform.googleapis.com/v1", v.location)
            };
            let url = format!(
                "{base}/projects/{}/locations/{}/publishers/anthropic/models/{}:streamRawPredict",
                v.project_id, v.location, req.model_id
            );
            if let Some(obj) = body.as_object_mut() {
                obj.remove("model");
                obj.insert("anthropic_version".into(), json!("vertex-2023-10-16"));
            }
            let r = client
                .post(&url)
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", v.access_token));
            (url, r)
        }
        _ => {
            return Err(LlmError::new(
                LlmErrorKind::AuthMissing,
                "Anthropic adapter requires API key, OAuth token, or Google Vertex ADC",
            ));
        }
    };
    let _ = &url;

    if let Some(ref key) = req.cache.session_cache_key {
        http_req = http_req.header("x-session-affinity", key);
    }
    for (k, v) in &provider.quirks.extra_headers {
        http_req = http_req.header(k, v);
    }

    let resp = tokio::select! {
        _ = req.cancel.cancelled() => return Err(LlmError::new(LlmErrorKind::Cancelled, "request cancelled")),
        res = http_req.json(&body).send() => res.map_err(|e| LlmError::new(LlmErrorKind::NetworkTransient, format!("Anthropic request failed: {e}")))?,
    };

    if !resp.status().is_success() {
        let status = resp.status().as_u16();
        let retry_after = parse_retry_after_ms(resp.headers());
        let text = resp.text().await.unwrap_or_default();
        return Err(LlmError::from_http(status, &text, retry_after));
    }

    let (tx, rx) = mpsc::channel::<Result<StreamEvent, LlmError>>(64);
    let cancel = req.cancel.clone();

    tokio::spawn(async move {
        let mut sse = SseParser::new();
        let mut byte_stream = resp.bytes_stream();
        let mut usage = TokenUsage::default();
        let mut block_kinds: HashMap<usize, String> = HashMap::new();
        let mut stop_reason = StopReason::EndTurn;
        let mut saw_tool_use = false;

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
                    if handle_anthropic_frame(
                        &frame.event,
                        &frame.data,
                        &mut usage,
                        &mut block_kinds,
                        &mut stop_reason,
                        &mut saw_tool_use,
                        &tx,
                    )
                    .await
                    {
                        return;
                    }
                }
                break;
            };

            let bytes = match chunk_res {
                Ok(b) => b,
                Err(e) => {
                    let _ = tx
                        .send(Err(LlmError::new(
                            LlmErrorKind::NetworkTransient,
                            format!("Anthropic stream read error: {e}"),
                        )))
                        .await;
                    return;
                }
            };

            for frame in sse.push(&bytes) {
                if handle_anthropic_frame(
                    &frame.event,
                    &frame.data,
                    &mut usage,
                    &mut block_kinds,
                    &mut stop_reason,
                    &mut saw_tool_use,
                    &tx,
                )
                .await
                {
                    return;
                }
            }
        }

        let _ = tx.send(Ok(StreamEvent::Usage(usage))).await;
        let final_stop = if saw_tool_use {
            StopReason::ToolUse
        } else {
            stop_reason
        };
        let _ = tx.send(Ok(StreamEvent::Done(final_stop))).await;
    });

    Ok(Box::pin(ChannelStream::new(rx)))
}

async fn handle_anthropic_frame(
    event_name: &Option<String>,
    data: &str,
    usage: &mut TokenUsage,
    block_kinds: &mut HashMap<usize, String>,
    stop_reason: &mut StopReason,
    saw_tool_use: &mut bool,
    tx: &mpsc::Sender<Result<StreamEvent, LlmError>>,
) -> bool {
    let Ok(val) = serde_json::from_str::<Value>(data) else {
        return false;
    };
    let ev = event_name
        .as_deref()
        .or_else(|| val.get("type").and_then(|v| v.as_str()))
        .unwrap_or("");

    match ev {
        "message_start" => {
            if let Some(u) = val.pointer("/message/usage") {
                usage.input_tokens = u.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                usage.cache_read_tokens = u
                    .get("cache_read_input_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                usage.cache_write_tokens = u
                    .get("cache_creation_input_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let _ = tx.send(Ok(StreamEvent::Usage(*usage))).await;
            }
        }
        "content_block_start" => {
            let idx = val.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            if let Some(cb) = val.get("content_block") {
                let kind = cb
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if kind == "tool_use" {
                    *saw_tool_use = true;
                    let id = cb
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let name = cb
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let _ = tx
                        .send(Ok(StreamEvent::ToolCallStart {
                            index: idx,
                            id,
                            name,
                            thought_signature: None,
                        }))
                        .await;
                }
                block_kinds.insert(idx, kind);
            }
        }
        "content_block_delta" => {
            let idx = val.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            if let Some(delta) = val.get("delta") {
                match delta.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                    "text_delta" => {
                        if let Some(t) = delta.get("text").and_then(|v| v.as_str()) {
                            let _ = tx.send(Ok(StreamEvent::TextDelta(t.to_string()))).await;
                        }
                    }
                    "thinking_delta" => {
                        if let Some(t) = delta.get("thinking").and_then(|v| v.as_str()) {
                            let _ = tx.send(Ok(StreamEvent::ThinkingDelta(t.to_string()))).await;
                        }
                    }
                    "signature_delta" => {
                        if let Some(sig) = delta.get("signature").and_then(|v| v.as_str()) {
                            let _ = tx
                                .send(Ok(StreamEvent::ThinkingSignature {
                                    signature: sig.to_string(),
                                    provider_opaque: None,
                                }))
                                .await;
                        }
                    }
                    "input_json_delta" => {
                        if let Some(part) = delta.get("partial_json").and_then(|v| v.as_str()) {
                            let _ = tx
                                .send(Ok(StreamEvent::ToolCallArgsDelta {
                                    index: idx,
                                    delta: part.to_string(),
                                }))
                                .await;
                        }
                    }
                    _ => {}
                }
            }
        }
        "content_block_stop" => {
            let idx = val.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            if block_kinds.get(&idx).map(String::as_str) == Some("tool_use") {
                let _ = tx.send(Ok(StreamEvent::ToolCallEnd { index: idx })).await;
            }
        }
        "message_delta" => {
            if let Some(sr) = val.pointer("/delta/stop_reason").and_then(|v| v.as_str()) {
                *stop_reason = match sr {
                    "tool_use" => StopReason::ToolUse,
                    "max_tokens" => StopReason::MaxTokens,
                    "refusal" => StopReason::Refusal,
                    _ => StopReason::EndTurn,
                };
            }
            if let Some(u) = val.get("usage")
                && let Some(out) = u.get("output_tokens").and_then(|v| v.as_u64())
            {
                usage.output_tokens = out;
                let _ = tx.send(Ok(StreamEvent::Usage(*usage))).await;
            }
        }
        "error" => {
            let msg = val
                .pointer("/error/message")
                .and_then(|v| v.as_str())
                .unwrap_or("Anthropic stream error");
            let err_type = val
                .pointer("/error/type")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let kind = match err_type {
                "overloaded_error" => LlmErrorKind::Overloaded,
                "rate_limit_error" => LlmErrorKind::RateLimit,
                "authentication_error" => LlmErrorKind::AuthExpired,
                _ => LlmErrorKind::WireProtocol,
            };
            let _ = tx.send(Err(LlmError::new(kind, msg))).await;
            return true;
        }
        _ => {}
    }
    false
}

pub fn build_anthropic_payload(model: &ModelSpec, req: &LlmRequest) -> Value {
    let cache_ctrl = |ttl: CacheTtl| match ttl {
        CacheTtl::Short5m => json!({ "type": "ephemeral" }),
        CacheTtl::Extended1h => json!({ "type": "ephemeral", "ttl": "1h" }),
    };

    let system_blocks: Vec<Value> = req
        .system
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut obj = json!({ "type": "text", "text": s.text });
            let is_last = i + 1 == req.system.len();
            if req.cache.enabled && (s.cache_breakpoint || is_last) {
                obj["cache_control"] = cache_ctrl(req.cache.ttl);
            }
            obj
        })
        .collect();

    let mut messages: Vec<Value> = Vec::new();
    for msg in &req.messages {
        let role = match msg.role {
            MessageRole::Assistant => "assistant",
            MessageRole::User | MessageRole::Tool => "user",
            MessageRole::System => continue,
        };
        let mut content = Vec::new();
        for part in &msg.parts {
            match part {
                ContentPart::Text { text } if !text.is_empty() => {
                    content.push(json!({ "type": "text", "text": text }));
                }
                ContentPart::Thinking {
                    text, signature, ..
                } => {
                    if let Some(sig) = signature {
                        content.push(json!({
                            "type": "thinking",
                            "thinking": text,
                            "signature": sig
                        }));
                    }
                }
                ContentPart::ToolCall {
                    id,
                    name,
                    arguments,
                    ..
                } => {
                    content.push(json!({
                        "type": "tool_use",
                        "id": id,
                        "name": name,
                        "input": arguments
                    }));
                }
                ContentPart::ToolResult {
                    tool_call_id,
                    content: body,
                    is_error,
                    images,
                    ..
                } => {
                    if images.is_empty() {
                        content.push(json!({
                            "type": "tool_result",
                            "tool_use_id": tool_call_id,
                            "content": body,
                            "is_error": is_error
                        }));
                    } else {
                        let mut blocks = vec![json!({ "type": "text", "text": body })];
                        for img in images {
                            blocks.push(json!({
                                "type": "image",
                                "source": {
                                    "type": "base64",
                                    "media_type": img.media_type,
                                    "data": img.data_base64
                                }
                            }));
                        }
                        content.push(json!({
                            "type": "tool_result",
                            "tool_use_id": tool_call_id,
                            "content": blocks,
                            "is_error": is_error
                        }));
                    }
                }
                ContentPart::Image(img) => {
                    content.push(json!({
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": img.media_type,
                            "data": img.data_base64
                        }
                    }));
                }
                ContentPart::Document {
                    media_type,
                    data_base64,
                    ..
                } => {
                    content.push(json!({
                        "type": "document",
                        "source": {
                            "type": "base64",
                            "media_type": media_type,
                            "data": data_base64
                        }
                    }));
                }
                _ => {}
            }
        }
        if !content.is_empty() {
            // Coalesce adjacent same-role messages (Anthropic requires strict alternation)
            if let Some(last) = messages.last_mut()
                && last.get("role").and_then(|v| v.as_str()) == Some(role)
                && let Some(arr) = last.get_mut("content").and_then(|v| v.as_array_mut())
            {
                arr.extend(content);
            } else {
                messages.push(json!({ "role": role, "content": content }));
            }
        }
    }

    // Place a trailing conversation cache breakpoint on the penultimate user/tool block
    if req.cache.enabled
        && let Some(last_msg) = messages.last_mut()
        && let Some(arr) = last_msg.get_mut("content").and_then(|v| v.as_array_mut())
        && let Some(last_block) = arr.last_mut()
    {
        last_block["cache_control"] = cache_ctrl(CacheTtl::Short5m);
    }

    let mut tools: Vec<Value> = req
        .tools
        .iter()
        .map(|t| {
            json!({
                "name": t.name,
                "description": t.description,
                "input_schema": t.parameters
            })
        })
        .collect();
    if req.cache.enabled
        && let Some(last_tool) = tools.last_mut()
    {
        last_tool["cache_control"] = cache_ctrl(req.cache.ttl);
    }

    let thinking_budget = if model.supports_reasoning {
        req.reasoning.budget_for_effort()
    } else {
        None
    };

    let mut max_tokens = req.max_output_tokens.max(1024);
    if let Some(budget) = thinking_budget
        && max_tokens <= budget
    {
        max_tokens = budget.saturating_add(4096).min(model.max_output_tokens as u32);
    }

    let mut payload = json!({
        "model": req.model_id,
        "max_tokens": max_tokens,
        "stream": true,
        "messages": messages,
    });
    if !system_blocks.is_empty() {
        payload["system"] = Value::Array(system_blocks);
    }
    if !tools.is_empty() {
        payload["tools"] = Value::Array(tools);
    }
    if let Some(budget) = thinking_budget {
        let clamped = budget.min(max_tokens.saturating_sub(512).max(1024));
        payload["thinking"] = json!({ "type": "enabled", "budget_tokens": clamped });
        // Per Anthropic API rules (and ADR-011): never send temperature/top_p when thinking is enabled.
    } else {
        if let Some(t) = req.sampling.temperature {
            payload["temperature"] = json!(t);
        }
        if let Some(p) = req.sampling.top_p {
            payload["top_p"] = json!(p);
        }
    }
    payload
}

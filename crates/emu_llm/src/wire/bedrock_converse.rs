//! AWS Bedrock `ConverseStream` wire adapter with SigV4 signing, binary
//! `application/vnd.amazon.eventstream` decoding, and Bedrock `cachePoint` prompt caching.

use crate::auth::ResolvedAuth;
use crate::auth::aws_sigv4::sign_request;
use crate::catalog::{ModelSpec, ProviderSpec};
use crate::eventstream::AwsEventStreamDecoder;
use crate::types::{
    ContentPart, LlmError, LlmErrorKind, LlmRequest, MessageRole, StopReason, StreamEvent,
    TokenUsage,
};
use crate::wire::{ChannelStream, EventStream, parse_retry_after_ms};
use chrono::Utc;
use futures::StreamExt;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use tokio::sync::mpsc;

pub async fn stream_bedrock_converse(
    client: &reqwest::Client,
    provider: &ProviderSpec,
    model: &ModelSpec,
    req: &LlmRequest,
    auth: &ResolvedAuth,
) -> Result<EventStream, LlmError> {
    let encoded_model = req.model_id.replace(':', "%3A");
    let payload_val = build_bedrock_payload(model, req);
    let payload_bytes = serde_json::to_vec(&payload_val)
        .map_err(|e| LlmError::new(LlmErrorKind::InvalidRequest, e.to_string()))?;

    let mut http_req = match auth {
        ResolvedAuth::AwsSigV4(creds) => {
            let base = if provider.base_url.contains("127.0.0.1")
                || provider.base_url.contains("localhost")
            {
                provider.base_url.trim_end_matches('/').to_string()
            } else {
                format!("https://bedrock-runtime.{}.amazonaws.com", creds.region)
            };
            let url_str = format!("{base}/model/{encoded_model}/converse-stream");
            let url = url::Url::parse(&url_str).map_err(|e| {
                LlmError::new(LlmErrorKind::InvalidRequest, format!("bad Bedrock URL: {e}"))
            })?;
            let mut extra = BTreeMap::new();
            extra.insert("content-type".into(), "application/json".into());
            let signed = sign_request(
                creds,
                "bedrock",
                "POST",
                &url,
                &extra,
                &payload_bytes,
                Utc::now(),
            );
            let mut r = client
                .post(url_str)
                .header("content-type", "application/json");
            for (k, v) in signed {
                r = r.header(k, v);
            }
            r
        }
        ResolvedAuth::ApiKey { key, .. } => {
            let base = if !provider.base_url.is_empty() {
                provider.base_url.trim_end_matches('/').to_string()
            } else {
                "https://bedrock-runtime.us-east-1.amazonaws.com".to_string()
            };
            let url_str = format!("{base}/model/{encoded_model}/converse-stream");
            client
                .post(url_str)
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {key}"))
        }
        _ => {
            return Err(LlmError::new(
                LlmErrorKind::AuthMissing,
                "AWS Bedrock requires AWS SigV4 credentials or a Bedrock Bearer API key",
            ));
        }
    };
    for (k, v) in &provider.quirks.extra_headers {
        http_req = http_req.header(k, v);
    }

    let resp = tokio::select! {
        _ = req.cancel.cancelled() => return Err(LlmError::new(LlmErrorKind::Cancelled, "request cancelled")),
        res = http_req.body(payload_bytes).send() => res.map_err(|e| LlmError::new(LlmErrorKind::NetworkTransient, format!("Bedrock request failed: {e}")))?,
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
        let mut decoder = AwsEventStreamDecoder::new();
        let mut byte_stream = resp.bytes_stream();
        let mut usage = TokenUsage::default();
        let mut tool_indices: HashSet<usize> = HashSet::new();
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
                break;
            };
            let bytes = match chunk_res {
                Ok(b) => b,
                Err(e) => {
                    let _ = tx
                        .send(Err(LlmError::new(
                            LlmErrorKind::NetworkTransient,
                            format!("Bedrock stream read error: {e}"),
                        )))
                        .await;
                    return;
                }
            };

            let frames = match decoder.push(&bytes) {
                Ok(f) => f,
                Err(e) => {
                    let _ = tx
                        .send(Err(LlmError::new(
                            LlmErrorKind::WireProtocol,
                            format!("Bedrock EventStream decode error: {e}"),
                        )))
                        .await;
                    return;
                }
            };

            for frame in frames {
                if frame.message_type() == Some("exception") {
                    let body = String::from_utf8_lossy(&frame.payload);
                    let kind = match frame.exception_type() {
                        Some("throttlingException") => LlmErrorKind::RateLimit,
                        Some("serviceUnavailableException") => LlmErrorKind::Overloaded,
                        _ => LlmErrorKind::WireProtocol,
                    };
                    let _ = tx
                        .send(Err(LlmError::new(
                            kind,
                            format!(
                                "Bedrock exception ({}): {body}",
                                frame.exception_type().unwrap_or("unknown")
                            ),
                        )))
                        .await;
                    return;
                }

                let Ok(val) = serde_json::from_slice::<Value>(&frame.payload) else {
                    continue;
                };
                match frame.event_type().unwrap_or("") {
                    "contentBlockStart" => {
                        let idx = val
                            .get("contentBlockIndex")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as usize;
                        if let Some(tu) = val.pointer("/start/toolUse") {
                            let id = tu
                                .get("toolUseId")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let name = tu
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            tool_indices.insert(idx);
                            let _ = tx
                                .send(Ok(StreamEvent::ToolCallStart {
                                    index: idx,
                                    id,
                                    name,
                                    thought_signature: None,
                                }))
                                .await;
                        }
                    }
                    "contentBlockDelta" => {
                        let idx = val
                            .get("contentBlockIndex")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as usize;
                        if let Some(d) = val.get("delta") {
                            if let Some(txt) = d.get("text").and_then(|v| v.as_str()) {
                                let _ = tx.send(Ok(StreamEvent::TextDelta(txt.to_string()))).await;
                            }
                            if let Some(rt) = d
                                .pointer("/reasoningContent/text")
                                .and_then(|v| v.as_str())
                            {
                                let _ =
                                    tx.send(Ok(StreamEvent::ThinkingDelta(rt.to_string()))).await;
                            }
                            if let Some(sig) = d
                                .pointer("/reasoningContent/signature")
                                .and_then(|v| v.as_str())
                            {
                                let _ = tx
                                    .send(Ok(StreamEvent::ThinkingSignature {
                                        signature: sig.to_string(),
                                        provider_opaque: None,
                                    }))
                                    .await;
                            }
                            if let Some(inp) =
                                d.pointer("/toolUse/input").and_then(|v| v.as_str())
                            {
                                let _ = tx
                                    .send(Ok(StreamEvent::ToolCallArgsDelta {
                                        index: idx,
                                        delta: inp.to_string(),
                                    }))
                                    .await;
                            }
                        }
                    }
                    "contentBlockStop" => {
                        let idx = val
                            .get("contentBlockIndex")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as usize;
                        if tool_indices.contains(&idx) {
                            let _ = tx.send(Ok(StreamEvent::ToolCallEnd { index: idx })).await;
                        }
                    }
                    "messageStop" => {
                        if let Some(sr) = val.get("stopReason").and_then(|v| v.as_str()) {
                            stop_reason = match sr {
                                "tool_use" => StopReason::ToolUse,
                                "max_tokens" => StopReason::MaxTokens,
                                "guardrail_intervened" | "content_filtered" => StopReason::Refusal,
                                _ => StopReason::EndTurn,
                            };
                        }
                    }
                    "metadata" => {
                        if let Some(u) = val.get("usage") {
                            usage.input_tokens =
                                u.get("inputTokens").and_then(|v| v.as_u64()).unwrap_or(0);
                            usage.output_tokens =
                                u.get("outputTokens").and_then(|v| v.as_u64()).unwrap_or(0);
                            usage.cache_read_tokens = u
                                .get("cacheReadInputTokens")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0);
                            usage.cache_write_tokens = u
                                .get("cacheWriteInputTokens")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0);
                            let _ = tx.send(Ok(StreamEvent::Usage(usage))).await;
                        }
                    }
                    _ => {}
                }
            }
        }

        let _ = tx.send(Ok(StreamEvent::Usage(usage))).await;
        let final_stop = if !tool_indices.is_empty() {
            StopReason::ToolUse
        } else {
            stop_reason
        };
        let _ = tx.send(Ok(StreamEvent::Done(final_stop))).await;
    });

    Ok(Box::pin(ChannelStream::new(rx)))
}

pub fn build_bedrock_payload(model: &ModelSpec, req: &LlmRequest) -> Value {
    let mut system = Vec::new();
    for s in &req.system {
        system.push(json!({ "text": s.text }));
        if req.cache.enabled && s.cache_breakpoint {
            system.push(json!({ "cachePoint": { "type": "default" } }));
        }
    }
    if req.cache.enabled && !system.is_empty() {
        system.push(json!({ "cachePoint": { "type": "default" } }));
    }

    let mut messages = Vec::new();
    for msg in &req.messages {
        let role = match msg.role {
            MessageRole::Assistant => "assistant",
            MessageRole::User | MessageRole::Tool => "user",
            MessageRole::System => continue,
        };
        let mut content = Vec::new();
        for p in &msg.parts {
            match p {
                ContentPart::Text { text } if !text.is_empty() => {
                    content.push(json!({ "text": text }));
                }
                ContentPart::Thinking {
                    text, signature, ..
                } => {
                    let mut rc = json!({ "reasoningText": { "text": text } });
                    if let Some(sig) = signature {
                        rc["reasoningText"]["signature"] = json!(sig);
                    }
                    content.push(json!({ "reasoningContent": rc }));
                }
                ContentPart::ToolCall {
                    id,
                    name,
                    arguments,
                    ..
                } => {
                    content.push(json!({
                        "toolUse": {
                            "toolUseId": id,
                            "name": name,
                            "input": arguments
                        }
                    }));
                }
                ContentPart::ToolResult {
                    tool_call_id,
                    content: body,
                    is_error,
                    ..
                } => {
                    content.push(json!({
                        "toolResult": {
                            "toolUseId": tool_call_id,
                            "content": [{ "text": body }],
                            "status": if *is_error { "error" } else { "success" }
                        }
                    }));
                }
                _ => {}
            }
        }
        if !content.is_empty() {
            messages.push(json!({ "role": role, "content": content }));
        }
    }

    let mut payload = json!({
        "messages": messages,
        "inferenceConfig": {
            "maxTokens": req.max_output_tokens
        }
    });
    if !system.is_empty() {
        payload["system"] = Value::Array(system);
    }
    if !req.tools.is_empty() {
        let mut tools: Vec<Value> = req
            .tools
            .iter()
            .map(|t| {
                json!({
                    "toolSpec": {
                        "name": t.name,
                        "description": t.description,
                        "inputSchema": { "json": t.parameters }
                    }
                })
            })
            .collect();
        if req.cache.enabled {
            tools.push(json!({ "cachePoint": { "type": "default" } }));
        }
        payload["toolConfig"] = json!({ "tools": tools });
    }
    if model.supports_reasoning
        && req.model_id.contains("anthropic.claude")
        && let Some(raw_budget) = req.reasoning.budget_for_effort()
    {
        let max_cap = (model.max_output_tokens as u32).max(16_384);
        let mut max_tokens = req.max_output_tokens.max(1024).min(max_cap);
        if max_tokens <= raw_budget {
            max_tokens = raw_budget.saturating_add(4096).min(max_cap);
        }
        let budget = raw_budget.min(max_tokens.saturating_sub(512).max(1024));
        payload["inferenceConfig"]["maxTokens"] = json!(max_tokens);
        payload["additionalModelRequestFields"] = json!({
            "thinking": { "type": "enabled", "budget_tokens": budget }
        });
    }
    payload
}

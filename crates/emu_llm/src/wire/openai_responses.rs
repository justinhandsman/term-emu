//! OpenAI Responses API wire adapter (`POST /responses`).
//!
//! Supports GPT-5/Codex/o3/o4 models with reasoning efforts, reasoning summaries,
//! `prompt_cache_key` session affinity, incremental function calls, and cached/reasoning usage.

use crate::auth::ResolvedAuth;
use crate::catalog::{ModelSpec, ProviderSpec};
use crate::sse::SseParser;
use crate::types::{
    ContentPart, LlmError, LlmErrorKind, LlmRequest, MessageRole, StopReason, StreamEvent,
    TokenUsage,
};
use crate::wire::{ChannelStream, EventStream, parse_retry_after_ms};
use emu_protocol::config_schema::ThinkingEffort;
use futures::StreamExt;
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::sync::mpsc;

pub async fn stream_openai_responses(
    client: &reqwest::Client,
    provider: &ProviderSpec,
    model: &ModelSpec,
    req: &LlmRequest,
    auth: &ResolvedAuth,
    url_override: Option<String>,
) -> Result<EventStream, LlmError> {
    let url = url_override.unwrap_or_else(|| {
        let base = provider.base_url.trim_end_matches('/');
        if base.ends_with("/responses") {
            base.to_string()
        } else {
            format!("{base}/responses")
        }
    });

    let body = build_responses_payload(model, req);
    let mut http_req = client
        .post(&url)
        .header("content-type", "application/json");

    match auth {
        ResolvedAuth::ApiKey {
            key, account_id, ..
        } => {
            http_req = http_req.header("authorization", format!("Bearer {key}"));
            if let Some(acct) = account_id {
                http_req = http_req.header("chatgpt-account-id", acct);
            }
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
                "OpenAI Responses adapter requires Bearer or Azure auth",
            ));
        }
    }
    for (k, v) in &provider.quirks.extra_headers {
        http_req = http_req.header(k, v);
    }

    let resp = tokio::select! {
        _ = req.cancel.cancelled() => return Err(LlmError::new(LlmErrorKind::Cancelled, "request cancelled")),
        res = http_req.json(&body).send() => res.map_err(|e| LlmError::new(LlmErrorKind::NetworkTransient, format!("OpenAI Responses request failed: {e}")))?,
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
        let mut item_to_idx: HashMap<String, usize> = HashMap::new();
        let mut next_tool_idx = 0usize;
        let mut saw_tool = false;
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
                    if handle_responses_frame(
                        &frame.event,
                        &frame.data,
                        &mut usage,
                        &mut item_to_idx,
                        &mut next_tool_idx,
                        &mut saw_tool,
                        &mut stop_reason,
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
                            format!("OpenAI Responses stream error: {e}"),
                        )))
                        .await;
                    return;
                }
            };

            for frame in sse.push(&bytes) {
                if handle_responses_frame(
                    &frame.event,
                    &frame.data,
                    &mut usage,
                    &mut item_to_idx,
                    &mut next_tool_idx,
                    &mut saw_tool,
                    &mut stop_reason,
                    &tx,
                )
                .await
                {
                    return;
                }
            }
        }

        let _ = tx.send(Ok(StreamEvent::Usage(usage))).await;
        let final_stop = if saw_tool {
            StopReason::ToolUse
        } else {
            stop_reason
        };
        let _ = tx.send(Ok(StreamEvent::Done(final_stop))).await;
    });

    Ok(Box::pin(ChannelStream::new(rx)))
}

#[allow(clippy::too_many_arguments)]
async fn handle_responses_frame(
    event_name: &Option<String>,
    data: &str,
    usage: &mut TokenUsage,
    item_to_idx: &mut HashMap<String, usize>,
    next_tool_idx: &mut usize,
    saw_tool: &mut bool,
    stop_reason: &mut StopReason,
    tx: &mpsc::Sender<Result<StreamEvent, LlmError>>,
) -> bool {
    if data.trim() == "[DONE]" {
        return false;
    }
    let Ok(val) = serde_json::from_str::<Value>(data) else {
        return false;
    };
    let ev = event_name
        .as_deref()
        .or_else(|| val.get("type").and_then(|v| v.as_str()))
        .unwrap_or("");

    match ev {
        "response.output_text.delta" => {
            if let Some(d) = val.get("delta").and_then(|v| v.as_str()) {
                let _ = tx.send(Ok(StreamEvent::TextDelta(d.to_string()))).await;
            }
        }
        "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
            if let Some(d) = val.get("delta").and_then(|v| v.as_str()) {
                let _ = tx.send(Ok(StreamEvent::ThinkingDelta(d.to_string()))).await;
            }
        }
        "response.output_item.added" => {
            if let Some(item) = val.get("item")
                && item.get("type").and_then(|v| v.as_str()) == Some("function_call")
            {
                *saw_tool = true;
                let item_id = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let call_id = item
                    .get("call_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&item_id)
                    .to_string();
                let name = item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let idx = *next_tool_idx;
                *next_tool_idx += 1;
                if !item_id.is_empty() {
                    item_to_idx.insert(item_id, idx);
                }
                let _ = tx
                    .send(Ok(StreamEvent::ToolCallStart {
                        index: idx,
                        id: call_id,
                        name,
                        thought_signature: None,
                    }))
                    .await;
            }
        }
        "response.function_call_arguments.delta" => {
            let item_id = val.get("item_id").and_then(|v| v.as_str()).unwrap_or("");
            let idx = item_to_idx
                .get(item_id)
                .copied()
                .unwrap_or_else(|| next_tool_idx.saturating_sub(1));
            if let Some(d) = val.get("delta").and_then(|v| v.as_str()) {
                let _ = tx
                    .send(Ok(StreamEvent::ToolCallArgsDelta {
                        index: idx,
                        delta: d.to_string(),
                    }))
                    .await;
            }
        }
        "response.function_call_arguments.done" => {
            let item_id = val.get("item_id").and_then(|v| v.as_str()).unwrap_or("");
            let idx = item_to_idx
                .get(item_id)
                .copied()
                .unwrap_or_else(|| next_tool_idx.saturating_sub(1));
            let _ = tx.send(Ok(StreamEvent::ToolCallEnd { index: idx })).await;
        }
        "response.completed" | "response.incomplete" => {
            if ev == "response.incomplete" {
                *stop_reason = StopReason::MaxTokens;
            }
            if let Some(u) = val.pointer("/response/usage") {
                usage.input_tokens = u.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                usage.output_tokens = u.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                usage.cache_read_tokens = u
                    .pointer("/input_tokens_details/cached_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                // OpenAI input_tokens includes cached_tokens; normalize so input_tokens = non-cached
                usage.input_tokens = usage.input_tokens.saturating_sub(usage.cache_read_tokens);
                usage.reasoning_tokens = u
                    .pointer("/output_tokens_details/reasoning_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let _ = tx.send(Ok(StreamEvent::Usage(*usage))).await;
            }
        }
        "response.failed" | "error" => {
            let msg = val
                .pointer("/response/error/message")
                .or_else(|| val.pointer("/error/message"))
                .or_else(|| val.get("message"))
                .and_then(|v| v.as_str())
                .unwrap_or("OpenAI Responses stream failed");
            let _ = tx
                .send(Err(LlmError::new(LlmErrorKind::WireProtocol, msg)))
                .await;
            return true;
        }
        _ => {}
    }
    false
}

pub fn build_responses_payload(model: &ModelSpec, req: &LlmRequest) -> Value {
    let instructions = req
        .system
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");

    let mut input = Vec::new();
    for msg in &req.messages {
        match msg.role {
            MessageRole::System => continue,
            MessageRole::User => {
                let mut content = Vec::new();
                for part in &msg.parts {
                    match part {
                        ContentPart::Text { text } if !text.is_empty() => {
                            content.push(json!({ "type": "input_text", "text": text }));
                        }
                        ContentPart::Image(img) => {
                            content.push(json!({
                                "type": "input_image",
                                "image_url": format!("data:{};base64,{}", img.media_type, img.data_base64)
                            }));
                        }
                        ContentPart::ToolResult {
                            tool_call_id,
                            content: out,
                            ..
                        } => {
                            input.push(json!({
                                "type": "function_call_output",
                                "call_id": tool_call_id,
                                "output": out
                            }));
                        }
                        _ => {}
                    }
                }
                if !content.is_empty() {
                    input.push(json!({ "role": "user", "content": content }));
                }
            }
            MessageRole::Tool => {
                for part in &msg.parts {
                    if let ContentPart::ToolResult {
                        tool_call_id,
                        content: out,
                        ..
                    } = part
                    {
                        input.push(json!({
                            "type": "function_call_output",
                            "call_id": tool_call_id,
                            "output": out
                        }));
                    }
                }
            }
            MessageRole::Assistant => {
                let mut text_buf = String::new();
                for part in &msg.parts {
                    match part {
                        ContentPart::Text { text } => text_buf.push_str(text),
                        ContentPart::ToolCall {
                            id,
                            name,
                            arguments,
                            ..
                        } => {
                            if !text_buf.is_empty() {
                                input.push(json!({
                                    "role": "assistant",
                                    "content": [{ "type": "output_text", "text": std::mem::take(&mut text_buf) }]
                                }));
                            }
                            input.push(json!({
                                "type": "function_call",
                                "call_id": id,
                                "name": name,
                                "arguments": serde_json::to_string(arguments).unwrap_or_else(|_| "{}".into())
                            }));
                        }
                        _ => {}
                    }
                }
                if !text_buf.is_empty() {
                    input.push(json!({
                        "role": "assistant",
                        "content": [{ "type": "output_text", "text": text_buf }]
                    }));
                }
            }
        }
    }

    let tools: Vec<Value> = req
        .tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "name": t.name,
                "description": t.description,
                "parameters": t.parameters
            })
        })
        .collect();

    let mut payload = json!({
        "model": req.model_id,
        "stream": true,
        "input": input,
        "max_output_tokens": req.max_output_tokens,
    });
    if !instructions.is_empty() {
        payload["instructions"] = json!(instructions);
    }
    if !tools.is_empty() {
        payload["tools"] = Value::Array(tools);
    }
    if req.cache.enabled
        && let Some(ref key) = req.cache.session_cache_key
    {
        payload["prompt_cache_key"] = json!(key);
    }
    if model.supports_reasoning && req.reasoning.effort != ThinkingEffort::Off {
        let effort_str = match req.reasoning.effort {
            ThinkingEffort::Off => "low",
            ThinkingEffort::Minimal | ThinkingEffort::Low => "low",
            ThinkingEffort::Medium => "medium",
            ThinkingEffort::High | ThinkingEffort::Max => "high",
        };
        payload["reasoning"] = json!({
            "effort": effort_str,
            "summary": "auto"
        });
    } else if let Some(temp) = req.sampling.temperature {
        payload["temperature"] = json!(temp);
    }
    payload
}

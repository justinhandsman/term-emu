//! Google Gemini Developer API & Vertex AI streaming adapter (`streamGenerateContent?alt=sse`).
//!
//! Preserves verbatim `thoughtSignature` values on both thought parts and `functionCall` parts
//! across multi-turn tool loops, supports `thinkingConfig`, multimodal inlineData, and exact usage.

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
use tokio::sync::mpsc;

pub async fn stream_google_gemini(
    client: &reqwest::Client,
    provider: &ProviderSpec,
    model: &ModelSpec,
    req: &LlmRequest,
    auth: &ResolvedAuth,
) -> Result<EventStream, LlmError> {
    let (url, auth_header, api_key_header) = match auth {
        ResolvedAuth::GoogleVertex(v) => {
            let base = if provider.base_url.contains("127.0.0.1")
                || provider.base_url.contains("localhost")
            {
                provider.base_url.trim_end_matches('/').to_string()
            } else if v.location.eq_ignore_ascii_case("global") {
                "https://aiplatform.googleapis.com/v1".to_string()
            } else {
                format!("https://{}-aiplatform.googleapis.com/v1", v.location)
            };
            let u = format!(
                "{base}/projects/{}/locations/{}/publishers/google/models/{}:streamGenerateContent?alt=sse",
                v.project_id, v.location, req.model_id
            );
            (u, Some(format!("Bearer {}", v.access_token)), None)
        }
        ResolvedAuth::ApiKey { key, is_oauth, .. } => {
            let base = provider.base_url.trim_end_matches('/');
            let u = format!(
                "{base}/models/{}:streamGenerateContent?alt=sse",
                req.model_id
            );
            if *is_oauth {
                (u, Some(format!("Bearer {key}")), None)
            } else {
                (u, None, Some(key.clone()))
            }
        }
        _ => {
            return Err(LlmError::new(
                LlmErrorKind::AuthMissing,
                "Google Gemini adapter requires GEMINI_API_KEY, OAuth, or Vertex ADC",
            ));
        }
    };

    let body = build_gemini_payload(model, req);
    let mut http_req = client
        .post(&url)
        .header("content-type", "application/json");
    if let Some(h) = auth_header {
        http_req = http_req.header("authorization", h);
    }
    if let Some(k) = api_key_header {
        http_req = http_req.header("x-goog-api-key", k);
    }

    let resp = tokio::select! {
        _ = req.cancel.cancelled() => return Err(LlmError::new(LlmErrorKind::Cancelled, "request cancelled")),
        res = http_req.json(&body).send() => res.map_err(|e| LlmError::new(LlmErrorKind::NetworkTransient, format!("Gemini request failed: {e}")))?,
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
        let mut tool_idx = 0usize;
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
                    handle_gemini_frame(
                        &frame.data,
                        &mut usage,
                        &mut tool_idx,
                        &mut saw_tool,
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
                            format!("Gemini stream error: {e}"),
                        )))
                        .await;
                    return;
                }
            };

            for frame in sse.push(&bytes) {
                handle_gemini_frame(
                    &frame.data,
                    &mut usage,
                    &mut tool_idx,
                    &mut saw_tool,
                    &mut stop_reason,
                    &tx,
                )
                .await;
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

async fn handle_gemini_frame(
    data: &str,
    usage: &mut TokenUsage,
    tool_idx: &mut usize,
    saw_tool: &mut bool,
    stop_reason: &mut StopReason,
    tx: &mpsc::Sender<Result<StreamEvent, LlmError>>,
) {
    let Ok(val) = serde_json::from_str::<Value>(data) else {
        return;
    };

    if let Some(u) = val.get("usageMetadata") {
        let prompt = u
            .get("promptTokenCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let cached = u
            .get("cachedContentTokenCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        usage.input_tokens = prompt.saturating_sub(cached);
        usage.cache_read_tokens = cached;
        usage.output_tokens = u
            .get("candidatesTokenCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        usage.reasoning_tokens = u
            .get("thoughtsTokenCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let _ = tx.send(Ok(StreamEvent::Usage(*usage))).await;
    }

    let Some(cand) = val.pointer("/candidates/0") else {
        return;
    };
    if let Some(fr) = cand.get("finishReason").and_then(|v| v.as_str()) {
        *stop_reason = match fr {
            "MAX_TOKENS" => StopReason::MaxTokens,
            "SAFETY" | "RECITATION" => StopReason::Refusal,
            _ => StopReason::EndTurn,
        };
    }

    if let Some(parts) = cand.pointer("/content/parts").and_then(|v| v.as_array()) {
        for part in parts {
            let sig = part
                .get("thoughtSignature")
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
            let is_thought = part.get("thought").and_then(|v| v.as_bool()).unwrap_or(false);

            if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
                if is_thought {
                    let _ = tx.send(Ok(StreamEvent::ThinkingDelta(text.to_string()))).await;
                    if let Some(ref s) = sig {
                        let _ = tx
                            .send(Ok(StreamEvent::ThinkingSignature {
                                signature: s.clone(),
                                provider_opaque: None,
                            }))
                            .await;
                    }
                } else {
                    let _ = tx.send(Ok(StreamEvent::TextDelta(text.to_string()))).await;
                }
            }

            if let Some(fc) = part.get("functionCall") {
                *saw_tool = true;
                let idx = *tool_idx;
                *tool_idx += 1;
                let name = fc
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let id = fc
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("gemini_call_{idx}"));
                let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                let _ = tx
                    .send(Ok(StreamEvent::ToolCallStart {
                        index: idx,
                        id,
                        name,
                        thought_signature: sig,
                    }))
                    .await;
                let _ = tx
                    .send(Ok(StreamEvent::ToolCallArgsDelta {
                        index: idx,
                        delta: serde_json::to_string(&args).unwrap_or_else(|_| "{}".into()),
                    }))
                    .await;
                let _ = tx.send(Ok(StreamEvent::ToolCallEnd { index: idx })).await;
            }
        }
    }
}

pub fn build_gemini_payload(model: &ModelSpec, req: &LlmRequest) -> Value {
    let sys_text = req
        .system
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");

    let mut contents = Vec::new();
    for msg in &req.messages {
        let role = match msg.role {
            MessageRole::Assistant => "model",
            MessageRole::User | MessageRole::Tool => "user",
            MessageRole::System => continue,
        };
        let mut parts = Vec::new();
        for p in &msg.parts {
            match p {
                ContentPart::Text { text } if !text.is_empty() => {
                    parts.push(json!({ "text": text }));
                }
                ContentPart::Thinking {
                    text, signature, ..
                } => {
                    let mut obj = json!({ "thought": true, "text": text });
                    if let Some(sig) = signature {
                        obj["thoughtSignature"] = json!(sig);
                    }
                    parts.push(obj);
                }
                ContentPart::ToolCall {
                    name,
                    arguments,
                    thought_signature,
                    ..
                } => {
                    let mut obj = json!({
                        "functionCall": {
                            "name": name,
                            "args": arguments
                        }
                    });
                    if let Some(sig) = thought_signature {
                        obj["thoughtSignature"] = json!(sig);
                    }
                    parts.push(obj);
                }
                ContentPart::ToolResult {
                    tool_name,
                    content,
                    is_error,
                    ..
                } => {
                    let response_obj = if *is_error {
                        json!({ "error": content })
                    } else {
                        json!({ "result": content })
                    };
                    parts.push(json!({
                        "functionResponse": {
                            "name": tool_name,
                            "response": response_obj
                        }
                    }));
                }
                ContentPart::Image(img) => {
                    parts.push(json!({
                        "inlineData": {
                            "mimeType": img.media_type,
                            "data": img.data_base64
                        }
                    }));
                }
                ContentPart::Document {
                    media_type,
                    data_base64,
                    ..
                } => {
                    parts.push(json!({
                        "inlineData": {
                            "mimeType": media_type,
                            "data": data_base64
                        }
                    }));
                }
                _ => {}
            }
        }
        if !parts.is_empty() {
            contents.push(json!({ "role": role, "parts": parts }));
        }
    }

    let max_out_cap = (model.max_output_tokens as u32).clamp(8_192, 65_536);
    let mut max_out = req.max_output_tokens.min(max_out_cap);
    let mut gen_cfg = json!({
        "maxOutputTokens": max_out
    });
    if let Some(t) = req.sampling.temperature {
        gen_cfg["temperature"] = json!(t);
    }
    if let Some(p) = req.sampling.top_p {
        gen_cfg["topP"] = json!(p);
    }
    if model.supports_reasoning
        && let Some(raw_budget) = req.reasoning.budget_for_effort()
    {
        let max_budget = if model.id.to_ascii_lowercase().contains("flash") {
            24_576
        } else {
            32_768
        };
        let budget = raw_budget.clamp(1, max_budget);
        max_out = max_out.max(budget.saturating_add(4_096)).min(max_out_cap);
        gen_cfg["maxOutputTokens"] = json!(max_out);
        gen_cfg["thinkingConfig"] = json!({
            "thinkingBudget": budget,
            "includeThoughts": true
        });
    }

    let mut payload = json!({
        "contents": contents,
        "generationConfig": gen_cfg,
    });
    if !sys_text.is_empty() {
        payload["systemInstruction"] = json!({ "parts": [{ "text": sys_text }] });
    }
    if !req.tools.is_empty() {
        let decls: Vec<Value> = req
            .tools
            .iter()
            .map(|t| {
                let mut decl = json!({
                    "name": t.name,
                    "description": t.description,
                });
                if let Some(params) = sanitize_gemini_tool_parameters(&t.parameters) {
                    decl["parameters"] = params;
                }
                decl
            })
            .collect();
        payload["tools"] = json!([{ "functionDeclarations": decls }]);
    }
    payload
}

/// Sanitizes a JSON Schema (Draft 7 / 2020-12 / OpenAPI 3.1) into the strict OpenAPI 3.0
/// `Schema` proto subset accepted by Google Gemini Developer API (`v1beta`) and Vertex AI (`v1`).
///
/// - Inlines `$ref` targets from root `$defs` / `definitions` (with cycle & depth guards)
/// - Flattens `allOf`, `anyOf`, `oneOf`, `const`, and array `type: ["string", "null"]`
/// - Drops all unknown proto fields (`$schema`, `$defs`, `definitions`, `$ref`, `deprecated`,
///   `default`, `examples`, `title`, `additionalProperties`, numeric/string bounds, unknown `format`, etc.)
/// - Returns `None` for zero-parameter tools so `functionDeclaration.parameters` is omitted cleanly.
pub fn sanitize_gemini_tool_parameters(schema: &Value) -> Option<Value> {
    let defs = extract_root_defs(schema);
    let mut visited = std::collections::HashSet::new();
    let mut sanitized = sanitize_schema_node(schema, &defs, &mut visited, 0, true);
    if let Some(obj) = sanitized.as_object_mut() {
        obj.insert("type".into(), json!("object"));
        let has_props = obj
            .get("properties")
            .and_then(Value::as_object)
            .map(|p| !p.is_empty())
            .unwrap_or(false);
        if !has_props {
            return None;
        }
    }
    Some(sanitized)
}

fn extract_root_defs(schema: &Value) -> serde_json::Map<String, Value> {
    let mut defs = serde_json::Map::new();
    if let Some(obj) = schema.as_object() {
        for key in ["$defs", "definitions"] {
            if let Some(map) = obj.get(key).and_then(Value::as_object) {
                for (k, v) in map {
                    defs.insert(k.clone(), v.clone());
                }
            }
        }
    }
    defs
}

fn resolve_local_ref<'a>(
    ref_str: &str,
    defs: &'a serde_json::Map<String, Value>,
) -> Option<&'a Value> {
    let rest = ref_str
        .strip_prefix("#/$defs/")
        .or_else(|| ref_str.strip_prefix("#/definitions/"))?;
    let mut parts = rest.split('/');
    let first = parts.next()?;
    let mut cur = defs.get(first)?;
    for seg in parts {
        let decoded = seg.replace("~1", "/").replace("~0", "~");
        cur = cur.get(&decoded)?;
    }
    Some(cur)
}

fn sanitize_schema_node(
    node: &Value,
    defs: &serde_json::Map<String, Value>,
    visited: &mut std::collections::HashSet<String>,
    depth: usize,
    is_root: bool,
) -> Value {
    if depth > 16 {
        return json!({ "type": if is_root { "object" } else { "string" } });
    }
    let Some(obj) = node.as_object() else {
        return json!({ "type": if is_root { "object" } else { "string" } });
    };

    let own_desc = obj
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    // 1. Resolve local `$ref` inline
    if let Some(ref_str) = obj.get("$ref").and_then(Value::as_str) {
        if visited.contains(ref_str) {
            let mut out = serde_json::Map::new();
            out.insert("type".into(), json!("object"));
            if let Some(d) = own_desc {
                out.insert("description".into(), json!(d));
            }
            return Value::Object(out);
        }
        if let Some(target) = resolve_local_ref(ref_str, defs) {
            visited.insert(ref_str.to_string());
            let mut resolved = sanitize_schema_node(target, defs, visited, depth + 1, is_root);
            visited.remove(ref_str);
            if let Some(d) = own_desc
                && let Some(robj) = resolved.as_object_mut()
                && !robj.contains_key("description")
            {
                robj.insert("description".into(), json!(d));
            }
            return resolved;
        }
        let mut out = serde_json::Map::new();
        out.insert("type".into(), json!("string"));
        if let Some(d) = own_desc {
            out.insert("description".into(), json!(d));
        }
        return Value::Object(out);
    }

    // 2. Flatten `allOf`
    if let Some(all_of) = obj.get("allOf").and_then(Value::as_array)
        && !all_of.is_empty()
    {
        let mut merged_props = serde_json::Map::new();
        let mut merged_req: Vec<String> = Vec::new();
        let mut merged_type: Option<String> = None;
        let mut merged_desc = own_desc.clone();
        let mut merged_items: Option<Value> = None;
        let mut merged_enum: Option<Value> = None;
        for branch in all_of {
            let s = sanitize_schema_node(branch, defs, visited, depth + 1, false);
            if let Some(sobj) = s.as_object() {
                if merged_type.is_none()
                    && let Some(t) = sobj.get("type").and_then(Value::as_str)
                {
                    merged_type = Some(t.to_string());
                }
                if merged_desc.is_none()
                    && let Some(d) = sobj.get("description").and_then(Value::as_str)
                {
                    merged_desc = Some(d.to_string());
                }
                if let Some(props) = sobj.get("properties").and_then(Value::as_object) {
                    merged_type = Some("object".into());
                    for (k, v) in props {
                        merged_props.insert(k.clone(), v.clone());
                    }
                }
                if let Some(req) = sobj.get("required").and_then(Value::as_array) {
                    for r in req.iter().filter_map(Value::as_str) {
                        if !merged_req.iter().any(|x| x == r) {
                            merged_req.push(r.to_string());
                        }
                    }
                }
                if merged_items.is_none()
                    && let Some(it) = sobj.get("items")
                {
                    merged_items = Some(it.clone());
                }
                if let Some(en) = sobj.get("enum").and_then(Value::as_array) {
                    let clean_en: Vec<Value> = en
                        .iter()
                        .filter(|v| v.as_str().is_some_and(|s| !s.is_empty()))
                        .cloned()
                        .collect();
                    if merged_enum.is_none() && !clean_en.is_empty() {
                        merged_enum = Some(Value::Array(clean_en));
                    }
                }
            }
        }
        // Also merge any sibling `properties` / `required` defined alongside `allOf`
        if let Some(props) = obj.get("properties").and_then(Value::as_object) {
            merged_type = Some("object".into());
            for (k, v) in props {
                merged_props.insert(
                    k.clone(),
                    sanitize_schema_node(v, defs, visited, depth + 1, false),
                );
            }
        }
        if let Some(req) = obj.get("required").and_then(Value::as_array) {
            for r in req.iter().filter_map(Value::as_str) {
                if !merged_req.iter().any(|x| x == r) {
                    merged_req.push(r.to_string());
                }
            }
        }
        let mut out = serde_json::Map::new();
        let ty = merged_type.unwrap_or_else(|| {
            if is_root || !merged_props.is_empty() {
                "object".into()
            } else {
                "string".into()
            }
        });
        out.insert("type".into(), json!(ty));
        if let Some(d) = merged_desc {
            out.insert("description".into(), json!(d));
        }
        if ty == "object" && !merged_props.is_empty() {
            merged_req.retain(|k| merged_props.contains_key(k));
            out.insert("properties".into(), Value::Object(merged_props));
            if !merged_req.is_empty() {
                out.insert("required".into(), json!(merged_req));
            }
        } else if ty == "array" {
            out.insert(
                "items".into(),
                merged_items.unwrap_or_else(|| json!({ "type": "string" })),
            );
        } else if ty == "string"
            && let Some(en) = merged_enum
        {
            out.insert("enum".into(), en);
        }
        return Value::Object(out);
    }

    // 3. Flatten `anyOf` / `oneOf`
    let union_branches = obj
        .get("anyOf")
        .or_else(|| obj.get("oneOf"))
        .and_then(Value::as_array);
    if let Some(branches) = union_branches
        && !branches.is_empty()
    {
        let mut nullable = obj.get("nullable").and_then(Value::as_bool).unwrap_or(false);
        let mut non_null: Vec<&Value> = Vec::new();
        for b in branches {
            if b.get("type").and_then(Value::as_str) == Some("null") {
                nullable = true;
            } else {
                non_null.push(b);
            }
        }
        // Pure string const / single-value enum union -> single string enum
        // (Gemini strictly forbids empty strings inside `enum`, so skip empty literals!)
        let mut string_literals: Vec<String> = Vec::new();
        let mut saw_empty_literal = false;
        let mut all_string_literals = !non_null.is_empty();
        for b in &non_null {
            if let Some(c) = b.get("const").and_then(Value::as_str) {
                if c.is_empty() {
                    saw_empty_literal = true;
                } else {
                    string_literals.push(c.to_string());
                }
            } else if let Some(arr) = b.get("enum").and_then(Value::as_array)
                && !arr.is_empty()
                && arr.iter().all(|v| v.is_string())
            {
                for v in arr.iter().filter_map(Value::as_str) {
                    if v.is_empty() {
                        saw_empty_literal = true;
                    } else {
                        string_literals.push(v.to_string());
                    }
                }
            } else {
                all_string_literals = false;
                break;
            }
        }
        if all_string_literals {
            let mut dedup = Vec::new();
            for s in string_literals {
                if !s.is_empty() && !dedup.contains(&s) {
                    dedup.push(s);
                }
            }
            let mut out = serde_json::Map::new();
            out.insert("type".into(), json!("string"));
            if !dedup.is_empty() && !saw_empty_literal {
                out.insert("enum".into(), json!(dedup));
            }
            if nullable {
                out.insert("nullable".into(), json!(true));
            }
            if let Some(d) = own_desc {
                out.insert("description".into(), json!(d));
            }
            return Value::Object(out);
        }

        if non_null.len() == 1 {
            let mut inner = sanitize_schema_node(non_null[0], defs, visited, depth + 1, is_root);
            if let Some(iobj) = inner.as_object_mut() {
                if nullable {
                    iobj.insert("nullable".into(), json!(true));
                }
                if let Some(d) = own_desc {
                    iobj.entry("description").or_insert_with(|| json!(d));
                }
            }
            return inner;
        }

        if !non_null.is_empty() {
            let sanitized_branches: Vec<Value> = non_null
                .iter()
                .map(|b| sanitize_schema_node(b, defs, visited, depth + 1, false))
                .collect();
            let all_objects = sanitized_branches
                .iter()
                .all(|b| b.get("type").and_then(Value::as_str) == Some("object"));
            if all_objects {
                let mut merged_props = serde_json::Map::new();
                for b in &sanitized_branches {
                    if let Some(props) = b.get("properties").and_then(Value::as_object) {
                        for (k, v) in props {
                            merged_props.entry(k.clone()).or_insert_with(|| v.clone());
                        }
                    }
                }
                let mut out = serde_json::Map::new();
                out.insert("type".into(), json!("object"));
                if !merged_props.is_empty() {
                    out.insert("properties".into(), Value::Object(merged_props));
                }
                if nullable {
                    out.insert("nullable".into(), json!(true));
                }
                if let Some(d) = own_desc {
                    out.insert("description".into(), json!(d));
                }
                return Value::Object(out);
            }
            // If every non-null branch is a string (e.g. `anyOf: [{ const: "" }, { type: "string" }]`),
            // collapse cleanly to unconstrained `"string"` when any branch is unconstrained, or merge non-empty enums.
            let all_strings = sanitized_branches
                .iter()
                .all(|b| b.get("type").and_then(Value::as_str) == Some("string"));
            if all_strings {
                let any_unconstrained = sanitized_branches
                    .iter()
                    .any(|b| b.get("enum").is_none());
                let mut out = serde_json::Map::new();
                out.insert("type".into(), json!("string"));
                if !any_unconstrained {
                    let mut merged_enum: Vec<String> = Vec::new();
                    for b in &sanitized_branches {
                        if let Some(arr) = b.get("enum").and_then(Value::as_array) {
                            for s in arr.iter().filter_map(Value::as_str) {
                                if !s.is_empty() && !merged_enum.contains(&s.to_string()) {
                                    merged_enum.push(s.to_string());
                                }
                            }
                        }
                    }
                    if !merged_enum.is_empty() {
                        out.insert("enum".into(), json!(merged_enum));
                    }
                }
                if nullable {
                    out.insert("nullable".into(), json!(true));
                }
                if let Some(d) = own_desc {
                    out.insert("description".into(), json!(d));
                }
                return Value::Object(out);
            }
            // Mixed union (e.g. string | array | object): prefer a non-enum branch if present,
            // else pick the first concrete variant.
            let mut chosen = sanitized_branches
                .iter()
                .find(|b| b.get("enum").is_none())
                .cloned()
                .unwrap_or_else(|| sanitized_branches[0].clone());
            if let Some(cobj) = chosen.as_object_mut() {
                if nullable {
                    cobj.insert("nullable".into(), json!(true));
                }
                if let Some(d) = own_desc {
                    cobj.entry("description").or_insert_with(|| json!(d));
                }
            }
            return chosen;
        }
    }

    // 4. Determine scalar/composite `type` + `nullable`
    let mut nullable = obj.get("nullable").and_then(Value::as_bool).unwrap_or(false);
    let mut ty: Option<String> = None;
    match obj.get("type") {
        Some(Value::String(s)) => {
            let lower = s.to_ascii_lowercase();
            if lower == "null" {
                nullable = true;
                ty = Some("string".into());
            } else {
                ty = Some(lower);
            }
        }
        Some(Value::Array(arr)) => {
            for item in arr.iter().filter_map(Value::as_str) {
                let lower = item.to_ascii_lowercase();
                if lower == "null" {
                    nullable = true;
                } else if ty.is_none() {
                    ty = Some(lower);
                }
            }
        }
        _ => {}
    }

    // Handle `const` (Gemini forbids empty strings inside `enum`)
    let mut extra_enum: Option<Vec<String>> = None;
    let mut desc = own_desc;
    if let Some(cval) = obj.get("const") {
        match cval {
            Value::String(s) => {
                ty = Some("string".into());
                if !s.is_empty() {
                    extra_enum = Some(vec![s.clone()]);
                }
            }
            Value::Bool(_) => {
                ty.get_or_insert_with(|| "boolean".into());
            }
            Value::Number(n) => {
                ty.get_or_insert_with(|| {
                    if n.is_i64() || n.is_u64() {
                        "integer".into()
                    } else {
                        "number".into()
                    }
                });
            }
            _ => {}
        }
        if extra_enum.is_none() {
            let note = format!("(constant: {cval})");
            desc = Some(match desc {
                Some(d) => format!("{d} {note}"),
                None => note,
            });
        }
    }

    let resolved_type = match ty.as_deref() {
        Some(t @ ("object" | "string" | "number" | "integer" | "boolean" | "array")) => {
            t.to_string()
        }
        _ => {
            if is_root || obj.contains_key("properties") {
                "object".into()
            } else if obj.contains_key("items") {
                "array".into()
            } else {
                "string".into()
            }
        }
    };

    // 5. Emit ONLY the strict allowlist of Gemini Schema proto fields
    let mut out = serde_json::Map::new();
    out.insert("type".into(), json!(resolved_type));
    if let Some(d) = desc {
        out.insert("description".into(), json!(d));
    }
    if nullable && !is_root {
        out.insert("nullable".into(), json!(true));
    }

    // `enum` — Gemini ONLY allows non-empty string enums on `type: "string"`
    if resolved_type == "string" {
        if let Some(en) = extra_enum {
            let non_empty: Vec<String> = en.into_iter().filter(|s| !s.is_empty()).collect();
            if !non_empty.is_empty() {
                out.insert("enum".into(), json!(non_empty));
            }
        } else if let Some(arr) = obj.get("enum").and_then(Value::as_array) {
            let mut vals: Vec<String> = Vec::new();
            let mut saw_empty = false;
            for item in arr {
                let s = match item {
                    Value::String(s) => {
                        if s.is_empty() {
                            saw_empty = true;
                            continue;
                        }
                        s.clone()
                    }
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    Value::Null => {
                        nullable = true;
                        continue;
                    }
                    _ => continue,
                };
                if !s.is_empty() && !vals.contains(&s) {
                    vals.push(s);
                }
            }
            if !vals.is_empty() && !saw_empty {
                out.insert("enum".into(), json!(vals));
            }
            if nullable && !is_root {
                out.insert("nullable".into(), json!(true));
            }
        }
    }

    // `format` — allow only Gemini-documented formats (never `"enum"` without an `enum` list)
    if let Some(fmt) = obj.get("format").and_then(Value::as_str) {
        let valid_fmt = match resolved_type.as_str() {
            "string" => fmt == "date-time" || (fmt == "enum" && out.contains_key("enum")),
            "integer" => matches!(fmt, "int32" | "int64"),
            "number" => matches!(fmt, "float" | "double"),
            _ => false,
        };
        if valid_fmt {
            out.insert("format".into(), json!(fmt));
        }
    }

    // `properties` + `required` for `object`
    if resolved_type == "object"
        && let Some(props) = obj.get("properties").and_then(Value::as_object)
    {
        let mut clean_props = serde_json::Map::new();
        for (k, v) in props {
            clean_props.insert(
                k.clone(),
                sanitize_schema_node(v, defs, visited, depth + 1, false),
            );
        }
        if !clean_props.is_empty() {
            if let Some(req) = obj.get("required").and_then(Value::as_array) {
                let mut clean_req: Vec<String> = Vec::new();
                for r in req.iter().filter_map(Value::as_str) {
                    if clean_props.contains_key(r) && !clean_req.iter().any(|x| x == r) {
                        clean_req.push(r.to_string());
                    }
                }
                if !clean_req.is_empty() {
                    out.insert("required".into(), json!(clean_req));
                }
            }
            out.insert("properties".into(), Value::Object(clean_props));
        }
    }

    // `items` required for `array`
    if resolved_type == "array" {
        let items_schema = match obj.get("items") {
            Some(Value::Object(_)) => {
                sanitize_schema_node(obj.get("items").unwrap(), defs, visited, depth + 1, false)
            }
            Some(Value::Array(arr)) if !arr.is_empty() => {
                sanitize_schema_node(&arr[0], defs, visited, depth + 1, false)
            }
            _ => json!({ "type": "string" }),
        };
        out.insert("items".into(), items_schema);
    }

    Value::Object(out)
}

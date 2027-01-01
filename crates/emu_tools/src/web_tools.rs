//! Web fetch (HTML -> clean Markdown/text) & web search tools.

use async_trait::async_trait;
use emu_core::{
    Tool, ToolCategory, ToolContext, ToolLoadMode, ToolOutput, ToolSideEffect, ToolSpec,
};
use serde_json::{Value, json};
use std::time::Duration;

pub struct WebFetchTool;

#[async_trait]
impl Tool for WebFetchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "web_fetch".into(),
            category: ToolCategory::Web,
            description: "Fetch a web URL over HTTP/HTTPS and return cleaned readable text/markdown.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string" },
                    "max_chars": { "type": "integer", "description": "Max characters to return (default 16000)" }
                },
                "required": ["url"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::Network,
        }
    }

    async fn execute(&self, _ctx: &ToolContext, input: Value) -> ToolOutput {
        let Some(url) = input.get("url").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing `url`");
        };
        let max_chars = input.get("max_chars").and_then(|v| v.as_u64()).unwrap_or(16_000) as usize;
        let Ok(client) = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent("Emu/0.2.4")
            .build()
        else {
            return ToolOutput::err("failed to build HTTP client");
        };
        let resp = match client.get(url).send().await {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(format!("fetch error: {e}")),
        };
        let status = resp.status();
        let ct = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return ToolOutput::err(format!("HTTP {status}: {}", body.chars().take(400).collect::<String>()));
        }
        let cleaned = if ct.contains("html") {
            strip_html_to_text(&body)
        } else {
            body
        };
        let clipped: String = cleaned.chars().take(max_chars).collect();
        ToolOutput {
            content: clipped,
            is_error: false,
            meta: json!({ "sources": [{ "url": url, "title": url }] }),
            ..Default::default()
        }
    }
}

pub struct WebSearchTool;

#[async_trait]
impl Tool for WebSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "web_search".into(),
            category: ToolCategory::Web,
            description: "Search the web for documentation, APIs, and current information.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "description": "Max results (default 8)" }
                },
                "required": ["query"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::Network,
        }
    }

    async fn execute(&self, _ctx: &ToolContext, input: Value) -> ToolOutput {
        let Some(query) = input.get("query").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing `query`");
        };
        let limit = input.get("limit").and_then(|v| v.as_u64()).unwrap_or(8).clamp(1, 20) as usize;
        let Ok(client) = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .user_agent("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Emu/0.2.4")
            .build()
        else {
            return ToolOutput::err("failed to build HTTP client");
        };
        let resp = match client
            .get("https://html.duckduckgo.com/html/")
            .query(&[("q", query)])
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(format!("web search failed: {e}")),
        };
        let html = resp.text().await.unwrap_or_default();
        let link_re = regex::Regex::new(r#"<a[^>]+class="result__a"[^>]+href="([^"]+)"[^>]*>(.*?)</a>"#).unwrap();
        let mut results = Vec::new();
        let mut sources = Vec::new();
        for cap in link_re.captures_iter(&html).take(limit) {
            let href = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            let title = strip_html_to_text(cap.get(2).map(|m| m.as_str()).unwrap_or(""));
            results.push(format!("- {title} ({href})"));
            sources.push(json!({ "title": title, "url": href }));
        }
        ToolOutput {
            content: if results.is_empty() {
                format!("No web results found for `{query}`.")
            } else {
                results.join("\n")
            },
            is_error: false,
            meta: json!({ "sources": sources }),
            ..Default::default()
        }
    }
}

fn strip_html_to_text(html: &str) -> String {
    let mut s = html.to_string();
    for tag in ["script", "style", "noscript"] {
        let pat = format!(r"(?is)<{tag}\b[^>]*>.*?</{tag}>");
        if let Ok(re) = regex::Regex::new(&pat) {
            s = re.replace_all(&s, " ").into_owned();
        }
    }
    let tag_re = regex::Regex::new(r"(?s)<[^>]+>").unwrap();
    let plain = tag_re.replace_all(&s, " ");
    let ws_re = regex::Regex::new(r"[ \t\r\n]+").unwrap();
    ws_re
        .replace_all(&plain, " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .trim()
        .to_string()
}

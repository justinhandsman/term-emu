//! Context Window Guard (`guard-the-context-window`):
//! - Deterministic token estimation
//! - Stale-read superseding (replaces outdated reads of edited files with compact pointers)
//! - Large tool output spilling to `~/.emu/artifacts/<session>/`
//! - Repeated failing tool-call loop guard
//! - Auto & manual compaction with guaranteed `tokens_before` and `tokens_after`

use emu_llm::{ContentPart, LlmMessage, MessageRole};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Conservative token estimator (~3.7 chars per token + image token budget).
pub fn estimate_tokens(messages: &[LlmMessage], system_chars: usize) -> u64 {
    let mut chars = system_chars;
    let mut extra = 0u64;
    for msg in messages {
        chars += 16;
        for part in &msg.parts {
            match part {
                ContentPart::Text { text } | ContentPart::Thinking { text, .. } => {
                    chars += text.len();
                }
                ContentPart::ToolCall {
                    name, arguments, ..
                } => {
                    chars += name.len() + arguments.to_string().len() + 24;
                }
                ContentPart::ToolResult {
                    content, images, ..
                } => {
                    chars += content.len() + 24;
                    extra += (images.len() as u64) * 1200;
                }
                ContentPart::Image(_) => extra += 1200,
                ContentPart::Document { data_base64, .. } => {
                    extra += (data_base64.len() as u64 / 12).max(1500);
                }
            }
        }
    }
    ((chars as f64 / 3.7).ceil() as u64) + extra
}

/// Spills oversized tool outputs (> `max_bytes`) to disk and returns a head+tail preview with pointer.
pub fn spill_large_tool_output(
    artifacts_dir: &Path,
    tool_call_id: &str,
    tool_name: &str,
    output: &str,
    max_bytes: usize,
) -> (String, Option<PathBuf>) {
    if output.len() <= max_bytes || max_bytes < 512 {
        return (output.to_string(), None);
    }
    let _ = std::fs::create_dir_all(artifacts_dir);
    let safe_id: String = tool_call_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let file_path = artifacts_dir.join(format!("{tool_name}_{safe_id}.txt"));
    let _ = std::fs::write(&file_path, output);

    let head_budget = max_bytes / 2;
    let tail_budget = max_bytes / 3;
    let head_end = floor_char_boundary(output, head_budget);
    let tail_start = ceil_char_boundary(output, output.len().saturating_sub(tail_budget));
    let omitted = output.len().saturating_sub(head_end + (output.len() - tail_start));

    let compact = format!(
        "{}\n\n... [{} bytes omitted — full output saved to {}] ...\n\n{}",
        &output[..head_end],
        omitted,
        file_path.display(),
        &output[tail_start..]
    );
    (compact, Some(file_path))
}

/// Replaces earlier `read` tool results for files that have since been re-read or edited
/// with a compact 1-line tombstone, freeing massive context on long sessions.
pub fn supersede_stale_reads(messages: &[LlmMessage]) -> Vec<LlmMessage> {
    // Map tool_call_id -> (tool_name, path)
    let mut call_meta: HashMap<String, (String, String)> = HashMap::new();
    for msg in messages {
        for part in &msg.parts {
            if let ContentPart::ToolCall {
                id,
                name,
                arguments,
                ..
            } = part
                && let Some(path) = arguments
                    .get("path")
                    .or_else(|| arguments.get("file_path"))
                    .and_then(|v| v.as_str())
            {
                call_meta.insert(id.clone(), (name.clone(), path.to_string()));
            }
        }
    }

    // Walk backwards: the latest `read` or `edit`/`write` per path invalidates all older reads of that path
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut stale_read_ids: HashSet<String> = HashSet::new();
    for msg in messages.iter().rev() {
        for part in msg.parts.iter().rev() {
            if let ContentPart::ToolResult { tool_call_id, .. } = part
                && let Some((name, path)) = call_meta.get(tool_call_id)
            {
                if name == "read" {
                    if seen_paths.contains(path) {
                        stale_read_ids.insert(tool_call_id.clone());
                    } else {
                        seen_paths.insert(path.clone());
                    }
                } else if matches!(name.as_str(), "edit" | "write" | "delete") {
                    seen_paths.insert(path.clone());
                }
            }
        }
    }

    if stale_read_ids.is_empty() {
        return messages.to_vec();
    }

    messages
        .iter()
        .map(|msg| {
            let parts = msg
                .parts
                .iter()
                .map(|part| match part {
                    ContentPart::ToolResult {
                        tool_call_id,
                        tool_name,
                        is_error,
                        ..
                    } if !is_error && stale_read_ids.contains(tool_call_id) => {
                        let path = call_meta
                            .get(tool_call_id)
                            .map(|(_, p)| p.as_str())
                            .unwrap_or("file");
                        ContentPart::ToolResult {
                            tool_call_id: tool_call_id.clone(),
                            tool_name: tool_name.clone(),
                            content: format!(
                                "[superseded earlier read of `{path}` — newer read or edit appears later in context]"
                            ),
                            is_error: false,
                            images: Vec::new(),
                        }
                    }
                    other => other.clone(),
                })
                .collect();
            LlmMessage {
                role: msg.role,
                parts,
            }
        })
        .collect()
}

/// Detects repeated identical failing tool invocations so the runtime can break retry spirals.
#[derive(Debug, Default)]
pub struct LoopGuard {
    max_repeats: u32,
    last_sig: Option<String>,
    repeat_count: u32,
}

impl LoopGuard {
    pub fn new(max_repeats: u32) -> Self {
        Self {
            max_repeats: max_repeats.max(2),
            last_sig: None,
            repeat_count: 0,
        }
    }

    /// Returns `Some(nudge)` if the same failing tool call repeated >= `max_repeats` times.
    pub fn observe(&mut self, tool_name: &str, args_json: &str, is_error: bool) -> Option<String> {
        if !is_error {
            self.last_sig = None;
            self.repeat_count = 0;
            return None;
        }
        let sig = format!("{tool_name}:{args_json}");
        if self.last_sig.as_deref() == Some(sig.as_str()) {
            self.repeat_count += 1;
        } else {
            self.last_sig = Some(sig);
            self.repeat_count = 1;
        }
        if self.repeat_count >= self.max_repeats {
            self.repeat_count = 0;
            Some(format!(
                "Loop guard: `{tool_name}` failed {} consecutive times with identical arguments. Stop repeating the same call; inspect the root error or choose a different approach.",
                self.max_repeats
            ))
        } else {
            None
        }
    }
}

/// Builds a deterministic local fallback compaction summary (used when offline or if the summarizer call fails)
/// and extracts the prompt needed for LLM-assisted compaction.
pub fn build_compaction_prompt(messages: &[LlmMessage], active_plan: Option<&str>) -> String {
    let mut transcript = String::new();
    for msg in messages {
        let role = match msg.role {
            MessageRole::User => "USER",
            MessageRole::Assistant => "ASSISTANT",
            MessageRole::Tool => "TOOL",
            MessageRole::System => "SYSTEM",
        };
        let txt = msg.text_concat();
        if !txt.is_empty() {
            let clipped: String = txt.chars().take(1200).collect();
            transcript.push_str(&format!("[{role}]: {clipped}\n"));
        }
    }
    let plan_note = active_plan
        .map(|p| format!("\nActive plan to preserve verbatim:\n{p}\n"))
        .unwrap_or_default();
    format!(
        "Summarize the conversation below into a concise, high-density engineering handoff preserving:\n\
         1. User goals & constraints\n\
         2. Key files read/edited and exact current state\n\
         3. Commands/tests run and exact results\n\
         4. Remaining work & next steps\n\
         {plan_note}\nConversation:\n{transcript}"
    )
}

pub fn deterministic_fallback_summary(messages: &[LlmMessage], keep_recent: usize) -> String {
    let cutoff = messages.len().saturating_sub(keep_recent);
    let mut bullets = Vec::new();
    for msg in &messages[..cutoff] {
        let txt = msg.text_concat();
        let first_line = txt.lines().next().unwrap_or("").trim();
        if !first_line.is_empty() {
            let prefix = match msg.role {
                MessageRole::User => "User",
                MessageRole::Assistant => "Assistant",
                MessageRole::Tool => "Tool",
                MessageRole::System => "System",
            };
            let snippet: String = first_line.chars().take(140).collect();
            bullets.push(format!("- {prefix}: {snippet}"));
        }
    }
    if bullets.len() > 24 {
        let tail = bullets.split_off(bullets.len() - 24);
        bullets = tail;
    }
    format!(
        "Compacted {} earlier messages:\n{}",
        cutoff,
        bullets.join("\n")
    )
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

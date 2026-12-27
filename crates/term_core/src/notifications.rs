use crate::osc::OscUrgency;
use crate::split_tree::PaneId;
use crate::workspace::TabId;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;
use uuid::Uuid;

pub const MAX_NOTIFICATIONS: usize = 100;
pub const DEFAULT_TOAST_DURATION_MS: u64 = 6_500;
const DEDUP_WINDOW_MS: u64 = 1_500;

/// Built-in macOS system sounds verified in `/System/Library/Sounds`.
pub const NOTIFICATION_SOUNDS: &[&str] = &[
    "Off",
    "Glass",
    "Ping",
    "Pop",
    "Tink",
    "Submarine",
    "Hero",
    "Purr",
    "Funk",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NotificationId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NotificationKind {
    NeedsInput,
    Completed,
    Error,
    #[default]
    Info,
}

impl NotificationKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsInput => "Needs input",
            Self::Completed => "Completed",
            Self::Error => "Error",
            Self::Info => "Info",
        }
    }

    pub fn priority(self) -> u8 {
        match self {
            Self::Error => 4,
            Self::NeedsInput => 3,
            Self::Completed => 2,
            Self::Info => 1,
        }
    }

    pub fn parse_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "needs-input" | "needs_input" | "input" | "permission" | "warning" | "ask" => {
                Some(Self::NeedsInput)
            }
            "completed" | "complete" | "done" | "success" | "finished" => Some(Self::Completed),
            "error" | "err" | "failed" | "fail" | "danger" | "critical" => Some(Self::Error),
            "info" | "notice" | "neutral" => Some(Self::Info),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationOrigin {
    AgentHook,
    Osc,
    Bell,
    ProcessExit,
    System,
}

impl NotificationOrigin {
    pub fn label(self) -> &'static str {
        match self {
            Self::AgentHook => "Hook",
            Self::Osc => "Terminal",
            Self::Bell => "Bell",
            Self::ProcessExit => "Exit",
            Self::System => "System",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotificationFilter {
    #[default]
    All,
    Unread,
    NeedsInput,
    Completed,
    Error,
}

impl NotificationFilter {
    pub const ALL: &[Self] = &[
        Self::All,
        Self::Unread,
        Self::NeedsInput,
        Self::Completed,
        Self::Error,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Unread => "Unread",
            Self::NeedsInput => "Input",
            Self::Completed => "Done",
            Self::Error => "Errors",
        }
    }

    pub fn matches(self, item: &AgentNotification) -> bool {
        match self {
            Self::All => true,
            Self::Unread => !item.read,
            Self::NeedsInput => item.kind == NotificationKind::NeedsInput,
            Self::Completed => item.kind == NotificationKind::Completed,
            Self::Error => item.kind == NotificationKind::Error,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentNotification {
    pub id: NotificationId,
    pub pane_id: Option<PaneId>,
    pub tab_id: Option<TabId>,
    pub tab_label: Option<String>,
    pub agent: Option<String>,
    pub kind: NotificationKind,
    pub origin: NotificationOrigin,
    pub title: String,
    pub body: String,
    pub cwd: Option<String>,
    pub created_at_ms: u64,
    pub read: bool,
    pub toast_dismissed: bool,
}

/// Wire payload delivered by `term-emu notify` over the local Unix socket.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct IncomingHookPayload {
    #[serde(default)]
    pub pane_id: Option<String>,
    #[serde(default)]
    pub tab_id: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub kind: Option<NotificationKind>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub event: Option<String>,
}

impl IncomingHookPayload {
    pub fn parsed_pane_id(&self) -> Option<PaneId> {
        self.pane_id
            .as_deref()
            .and_then(|s| Uuid::parse_str(s.trim()).ok())
            .map(PaneId)
    }

    pub fn parsed_tab_id(&self) -> Option<TabId> {
        self.tab_id
            .as_deref()
            .and_then(|s| Uuid::parse_str(s.trim()).ok())
            .map(TabId)
    }
}

/// Classifies a notification's semantic kind from title, body, event hint, and OSC urgency.
pub fn classify_notification_kind(
    title: &str,
    body: &str,
    event_hint: Option<&str>,
    urgency: OscUrgency,
) -> NotificationKind {
    let event_lc = event_hint.unwrap_or_default().to_ascii_lowercase();
    let combined = format!("{title} {body}").to_ascii_lowercase();

    if event_lc.contains("permission")
        || event_lc.contains("ask")
        || event_lc.contains("elicitation")
        || event_lc.contains("idle_prompt")
    {
        return NotificationKind::NeedsInput;
    }

    const INPUT_KEYWORDS: &[&str] = &[
        "permission",
        "approve",
        "approval",
        "waiting for",
        "needs your",
        "needs attention",
        "needs input",
        "input required",
        "confirm",
        "confirmation",
        "question",
        "allow tool",
        "action required",
        "awaiting",
        "review plan",
    ];
    if INPUT_KEYWORDS.iter().any(|kw| combined.contains(kw)) {
        return NotificationKind::NeedsInput;
    }

    const ERROR_KEYWORDS: &[&str] = &[
        "error",
        "failed",
        "failure",
        "crashed",
        "aborted",
        "panic",
        "exception",
        "timed out",
        "timeout",
    ];
    if event_lc.contains("error") || ERROR_KEYWORDS.iter().any(|kw| combined.contains(kw)) {
        return NotificationKind::Error;
    }

    if urgency == OscUrgency::Critical {
        return NotificationKind::NeedsInput;
    }

    const DONE_KEYWORDS: &[&str] = &[
        "finished",
        "completed",
        "complete",
        "done",
        "ready",
        "turn complete",
        "task complete",
        "succeeded",
        "passed",
    ];
    if event_lc.contains("stop")
        || event_lc.contains("afteragent")
        || event_lc.contains("turn-complete")
        || DONE_KEYWORDS.iter().any(|kw| combined.contains(kw))
    {
        return NotificationKind::Completed;
    }

    NotificationKind::Info
}

/// Parses raw JSON (or plain text) emitted by Antigravity, Claude Code, Codex, Gemini CLI,
/// or custom scripts into a normalized `IncomingHookPayload`. Returns `Ok(None)` when the
/// event should intentionally be ignored (for example, `USER_CANCELED`).
pub fn parse_agent_hook_payload(
    raw: &str,
    agent_hint: Option<&str>,
    pane_id: Option<String>,
    tab_id: Option<String>,
    cwd_hint: Option<String>,
) -> Option<IncomingHookPayload> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        let agent = normalize_agent_label(agent_hint);
        let title = agent
            .as_deref()
            .map(|a| format!("{a} notification"))
            .unwrap_or_else(|| "Agent notification".to_string());
        let body = truncate_chars(trimmed, 240);
        let kind = classify_notification_kind(&title, &body, None, OscUrgency::Normal);
        return Some(IncomingHookPayload {
            pane_id,
            tab_id,
            agent,
            kind: Some(kind),
            title,
            body,
            cwd: cwd_hint,
            event: None,
        });
    };

    let obj = val.as_object()?;
    let cwd = str_field(obj, &["cwd"])
        .or_else(|| {
            obj.get("workspacePaths")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.as_str())
                .map(str::to_string)
        })
        .or(cwd_hint);

    // 1. Antigravity camelCase lifecycle hooks (`~/.gemini/config/hooks.json`)
    if let Some(ev) = str_field(obj, &["hookEventName"]) {
        let agent = normalize_agent_label(agent_hint.or(Some("Antigravity")));
        let agent_name = agent.as_deref().unwrap_or("Antigravity");
        match ev.as_str() {
            "Stop" => {
                let reason = str_field(obj, &["terminationReason"]).unwrap_or_default();
                if reason == "USER_CANCELED" {
                    return None;
                }
                let err_msg = str_field(obj, &["error"]).unwrap_or_default();
                let is_err = reason == "ERROR" || !err_msg.is_empty();
                let kind = if is_err {
                    NotificationKind::Error
                } else {
                    NotificationKind::Completed
                };
                let title = if is_err {
                    format!("{agent_name} hit an error")
                } else {
                    format!("{agent_name} finished")
                };
                let body = if !err_msg.is_empty() {
                    truncate_chars(&err_msg, 220)
                } else if let Some(prompt) = str_field(obj, &["lastUserInput"]) {
                    truncate_chars(&prompt, 200)
                } else if let Some(dir) = cwd.as_deref().and_then(short_dir_name) {
                    format!("Task completed in {dir}")
                } else {
                    "Ready for your next prompt".to_string()
                };
                return Some(IncomingHookPayload {
                    pane_id,
                    tab_id,
                    agent,
                    kind: Some(kind),
                    title,
                    body,
                    cwd,
                    event: Some(ev),
                });
            }
            "PreToolUse" => {
                let tool_name = obj
                    .get("toolCall")
                    .and_then(|t| t.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("tool");
                let question = obj
                    .get("toolCall")
                    .and_then(|t| t.get("args"))
                    .and_then(|a| a.get("questions"))
                    .and_then(|q| q.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|first| first.get("question"))
                    .and_then(|v| v.as_str())
                    .map(|s| truncate_chars(s, 220));
                let title = format!("{agent_name} needs input");
                let body = question.unwrap_or_else(|| format!("Waiting on {tool_name}"));
                return Some(IncomingHookPayload {
                    pane_id,
                    tab_id,
                    agent,
                    kind: Some(NotificationKind::NeedsInput),
                    title,
                    body,
                    cwd,
                    event: Some(ev),
                });
            }
            _ => {
                let title = format!("{agent_name} · {ev}");
                let body = str_field(obj, &["message", "lastUserInput"])
                    .map(|s| truncate_chars(&s, 220))
                    .unwrap_or_default();
                let kind = classify_notification_kind(&title, &body, Some(&ev), OscUrgency::Normal);
                return Some(IncomingHookPayload {
                    pane_id,
                    tab_id,
                    agent,
                    kind: Some(kind),
                    title,
                    body,
                    cwd,
                    event: Some(ev),
                });
            }
        }
    }

    // 2. Claude Code / Gemini CLI snake_case hooks (`hook_event_name`)
    if let Some(ev) = str_field(obj, &["hook_event_name"]) {
        let inferred = if agent_hint.is_some() {
            agent_hint
        } else if ev == "AfterAgent" || ev == "BeforeAgent" {
            Some("Gemini CLI")
        } else {
            Some("Claude Code")
        };
        let agent = normalize_agent_label(inferred);
        let agent_name = agent.as_deref().unwrap_or("Agent");
        let ntype = str_field(obj, &["notification_type"]);
        let raw_title = str_field(obj, &["title"]);
        let raw_msg = str_field(
            obj,
            &[
                "message",
                "last_assistant_message",
                "prompt_response",
                "body",
            ],
        );
        let tool_name = str_field(obj, &["tool_name"]);

        let (kind, default_title, default_body) = match ev.as_str() {
            "Notification" => {
                let k = match ntype.as_deref() {
                    Some("permission_prompt" | "elicitation_dialog" | "idle_prompt") => {
                        NotificationKind::NeedsInput
                    }
                    _ => classify_notification_kind(
                        raw_title.as_deref().unwrap_or_default(),
                        raw_msg.as_deref().unwrap_or_default(),
                        ntype.as_deref().or(Some("Notification")),
                        OscUrgency::Normal,
                    ),
                };
                let t = match k {
                    NotificationKind::NeedsInput => format!("{agent_name} needs input"),
                    NotificationKind::Error => format!("{agent_name} error"),
                    NotificationKind::Completed => format!("{agent_name} finished"),
                    NotificationKind::Info => format!("{agent_name} notification"),
                };
                (k, t, "Waiting for your response".to_string())
            }
            "PermissionRequest" => (
                NotificationKind::NeedsInput,
                format!("{agent_name} permission request"),
                tool_name
                    .map(|t| format!("Approve tool call: {t}"))
                    .unwrap_or_else(|| "Approval required to continue".to_string()),
            ),
            "Stop" | "SubagentStop" | "AfterAgent" => (
                NotificationKind::Completed,
                format!("{agent_name} finished"),
                cwd.as_deref()
                    .and_then(short_dir_name)
                    .map(|d| format!("Turn complete in {d}"))
                    .unwrap_or_else(|| "Ready for your next prompt".to_string()),
            ),
            _ => (
                classify_notification_kind(
                    raw_title.as_deref().unwrap_or_default(),
                    raw_msg.as_deref().unwrap_or_default(),
                    Some(&ev),
                    OscUrgency::Normal,
                ),
                format!("{agent_name} · {ev}"),
                String::new(),
            ),
        };

        let title = raw_title
            .map(|s| truncate_chars(&s, 120))
            .unwrap_or(default_title);
        let body = raw_msg
            .map(|s| truncate_chars(&s, 220))
            .unwrap_or(default_body);

        return Some(IncomingHookPayload {
            pane_id,
            tab_id,
            agent,
            kind: Some(kind),
            title,
            body,
            cwd,
            event: Some(ev),
        });
    }

    // 3. Codex CLI (`notify = [...]` passes JSON with `"type": "agent-turn-complete"`)
    if let Some(ev_type) = str_field(obj, &["type"]) {
        let agent = normalize_agent_label(agent_hint.or(Some("Codex")));
        let agent_name = agent.as_deref().unwrap_or("Codex");
        let last_msg = str_field(obj, &["last-assistant-message", "message", "body"]);
        let (kind, title) = match ev_type.as_str() {
            "agent-turn-complete" => (NotificationKind::Completed, format!("{agent_name} finished")),
            t if t.contains("approval") || t.contains("permission") || t.contains("input") => (
                NotificationKind::NeedsInput,
                format!("{agent_name} needs input"),
            ),
            t if t.contains("error") || t.contains("fail") => {
                (NotificationKind::Error, format!("{agent_name} error"))
            }
            _ => (
                classify_notification_kind(
                    &ev_type,
                    last_msg.as_deref().unwrap_or_default(),
                    Some(&ev_type),
                    OscUrgency::Normal,
                ),
                format!("{agent_name} notification"),
            ),
        };
        let body = last_msg
            .map(|s| truncate_chars(&s, 220))
            .or_else(|| {
                cwd.as_deref()
                    .and_then(short_dir_name)
                    .map(|d| format!("Turn complete in {d}"))
            })
            .unwrap_or_else(|| "Turn complete".to_string());
        return Some(IncomingHookPayload {
            pane_id,
            tab_id,
            agent,
            kind: Some(kind),
            title,
            body,
            cwd,
            event: Some(ev_type),
        });
    }

    // 4. Generic custom JSON (`title`, `body` / `message`, `kind`, `agent`)
    let agent = normalize_agent_label(
        str_field(obj, &["agent"])
            .as_deref()
            .or(agent_hint),
    );
    let title = str_field(obj, &["title"]).unwrap_or_else(|| {
        agent
            .as_deref()
            .map(|a| format!("{a} notification"))
            .unwrap_or_else(|| "Agent notification".to_string())
    });
    let body = str_field(obj, &["body", "message"])
        .map(|s| truncate_chars(&s, 240))
        .unwrap_or_default();
    let kind = str_field(obj, &["kind"])
        .and_then(|k| NotificationKind::parse_loose(&k))
        .unwrap_or_else(|| classify_notification_kind(&title, &body, None, OscUrgency::Normal));

    Some(IncomingHookPayload {
        pane_id: str_field(obj, &["pane_id"]).or(pane_id),
        tab_id: str_field(obj, &["tab_id"]).or(tab_id),
        agent,
        kind: Some(kind),
        title: truncate_chars(&title, 120),
        body,
        cwd,
        event: str_field(obj, &["event"]),
    })
}

pub fn normalize_agent_label(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = match trimmed.to_ascii_lowercase().as_str() {
        "agy" | "antigravity" | "antigravity-cli" => "Antigravity",
        "claude" | "claude-code" | "claude code" => "Claude Code",
        "codex" | "openai-codex" => "Codex",
        "gemini" | "gemini-cli" | "gemini cli" => "Gemini CLI",
        "omp" | "oh-my-pi" => "OMP",
        "pi" => "Pi",
        "opencode" => "OpenCode",
        "aider" => "Aider",
        "goose" => "Goose",
        "copilot" => "Copilot",
        "cursor-agent" => "Cursor Agent",
        _ => return Some(trimmed.to_string()),
    };
    Some(normalized.to_string())
}

fn str_field(obj: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    for &k in keys {
        if let Some(s) = obj.get(k).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn short_dir_name(path: &str) -> Option<String> {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
}

pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    let compact: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = compact.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}

/// Formats a compact relative timestamp (`now`, `12s`, `4m`, `2h`).
pub fn format_relative_time(created_at_ms: u64, now_ms: u64) -> String {
    let diff_s = now_ms.saturating_sub(created_at_ms) / 1000;
    if diff_s < 10 {
        "now".to_string()
    } else if diff_s < 60 {
        format!("{diff_s}s")
    } else if diff_s < 3600 {
        format!("{}m", diff_s / 60)
    } else if diff_s < 86_400 {
        format!("{}h", diff_s / 3600)
    } else {
        format!("{}d", diff_s / 86_400)
    }
}

/// In-memory notification inbox & toast queue owned by the shell.
#[derive(Debug, Default)]
pub struct NotificationCenter {
    next_id: u64,
    items: VecDeque<AgentNotification>,
}

impl NotificationCenter {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            items: VecDeque::with_capacity(MAX_NOTIFICATIONS),
        }
    }

    pub fn items(&self) -> &VecDeque<AgentNotification> {
        &self.items
    }

    pub fn push(
        &mut self,
        pane_id: Option<PaneId>,
        tab_id: Option<TabId>,
        tab_label: Option<String>,
        agent: Option<String>,
        kind: NotificationKind,
        origin: NotificationOrigin,
        title: String,
        body: String,
        cwd: Option<String>,
        already_read: bool,
        toast_dismissed: bool,
        now_ms: u64,
    ) -> Option<NotificationId> {
        // Deduplicate rapid duplicate notifications on the same pane (e.g. an agent emitting
        // both OSC 9/777 and BEL, or both OSC and a hook within 1.5s).
        if let Some(pid) = pane_id
            && let Some(recent) = self.items.front_mut()
            && recent.pane_id == Some(pid)
            && now_ms.saturating_sub(recent.created_at_ms) <= DEDUP_WINDOW_MS
        {
            // Ignore a generic Bell right after a richer OSC or AgentHook alert.
            if origin == NotificationOrigin::Bell
                && matches!(
                    recent.origin,
                    NotificationOrigin::AgentHook | NotificationOrigin::Osc
                )
            {
                return None;
            }
            // Upgrade a recent Bell in place if a richer Hook/OSC arrives immediately after.
            if recent.origin == NotificationOrigin::Bell
                && matches!(
                    origin,
                    NotificationOrigin::AgentHook | NotificationOrigin::Osc
                )
            {
                recent.origin = origin;
                recent.kind = kind;
                if agent.is_some() {
                    recent.agent = agent;
                }
                recent.title = title;
                recent.body = body;
                recent.created_at_ms = now_ms;
                if !already_read {
                    recent.read = false;
                }
                if !toast_dismissed {
                    recent.toast_dismissed = false;
                }
                return Some(recent.id);
            }
            // Exact same title & body within the dedup window -> suppress duplicate.
            if recent.title == title && recent.body == body {
                return None;
            }
        }

        let id = NotificationId(self.next_id);
        self.next_id += 1;
        self.items.push_front(AgentNotification {
            id,
            pane_id,
            tab_id,
            tab_label,
            agent,
            kind,
            origin,
            title,
            body,
            cwd,
            created_at_ms: now_ms,
            read: already_read,
            toast_dismissed,
        });
        while self.items.len() > MAX_NOTIFICATIONS {
            self.items.pop_back();
        }
        Some(id)
    }

    pub fn unread_count(&self) -> usize {
        self.items.iter().filter(|n| !n.read).count()
    }

    pub fn unread_count_for_pane(&self, pane_id: PaneId) -> usize {
        self.items
            .iter()
            .filter(|n| !n.read && n.pane_id == Some(pane_id))
            .count()
    }

    pub fn highest_unread_kind_for_pane(&self, pane_id: PaneId) -> Option<NotificationKind> {
        self.items
            .iter()
            .filter(|n| !n.read && n.pane_id == Some(pane_id))
            .map(|n| n.kind)
            .max_by_key(|k| k.priority())
    }

    pub fn unread_for_tab(&self, tab_id: TabId, pane_ids: &[PaneId]) -> (usize, Option<NotificationKind>) {
        let mut count = 0usize;
        let mut best: Option<NotificationKind> = None;
        for n in &self.items {
            if n.read {
                continue;
            }
            let in_tab = n.tab_id == Some(tab_id)
                || n.pane_id.is_some_and(|pid| pane_ids.contains(&pid));
            if in_tab {
                count += 1;
                best = match best {
                    Some(cur) if cur.priority() >= n.kind.priority() => Some(cur),
                    _ => Some(n.kind),
                };
            }
        }
        (count, best)
    }

    pub fn latest_unread(&self) -> Option<&AgentNotification> {
        self.items.iter().find(|n| !n.read)
    }

    pub fn highest_unread_kind(&self) -> Option<NotificationKind> {
        self.items
            .iter()
            .filter(|n| !n.read)
            .map(|n| n.kind)
            .max_by_key(|k| k.priority())
    }

    pub fn mark_read(&mut self, id: NotificationId) -> bool {
        if let Some(item) = self.items.iter_mut().find(|n| n.id == id) {
            let changed = !item.read || !item.toast_dismissed;
            item.read = true;
            item.toast_dismissed = true;
            return changed;
        }
        false
    }

    pub fn mark_pane_read(&mut self, pane_id: PaneId) -> bool {
        let mut changed = false;
        for item in &mut self.items {
            if item.pane_id == Some(pane_id) && (!item.read || !item.toast_dismissed) {
                item.read = true;
                item.toast_dismissed = true;
                changed = true;
            }
        }
        changed
    }

    pub fn mark_all_read(&mut self) -> bool {
        let mut changed = false;
        for item in &mut self.items {
            if !item.read || !item.toast_dismissed {
                item.read = true;
                item.toast_dismissed = true;
                changed = true;
            }
        }
        changed
    }

    pub fn dismiss_toast(&mut self, id: NotificationId) -> bool {
        if let Some(item) = self.items.iter_mut().find(|n| n.id == id)
            && !item.toast_dismissed
        {
            item.toast_dismissed = true;
            return true;
        }
        false
    }

    pub fn remove(&mut self, id: NotificationId) -> bool {
        if let Some(pos) = self.items.iter().position(|n| n.id == id) {
            self.items.remove(pos);
            return true;
        }
        false
    }

    pub fn clear_all(&mut self) -> bool {
        if self.items.is_empty() {
            return false;
        }
        self.items.clear();
        true
    }

    /// Returns up to `max_toasts` currently active floating toasts.
    pub fn visible_toasts(
        &self,
        now_ms: u64,
        sticky_needs_input: bool,
        max_toasts: usize,
    ) -> Vec<&AgentNotification> {
        self.items
            .iter()
            .filter(|n| {
                if n.toast_dismissed {
                    return false;
                }
                if sticky_needs_input && n.kind == NotificationKind::NeedsInput {
                    return true;
                }
                now_ms.saturating_sub(n.created_at_ms) < DEFAULT_TOAST_DURATION_MS
            })
            .take(max_toasts)
            .collect()
    }
}

// ============================================================================
// Local Unix Domain Socket Bridge (`term-emu notify`)
// ============================================================================

pub fn default_notify_socket_path() -> Option<PathBuf> {
    dirs::data_dir().map(|base| base.join("term-emu").join("notify.sock"))
}

pub struct NotifySocketGuard {
    path: PathBuf,
    stop: Arc<AtomicBool>,
}

impl NotifySocketGuard {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for NotifySocketGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Unblock the accept loop cleanly with a short loopback poke.
        let _ = UnixStream::connect(&self.path);
        let _ = fs::remove_file(&self.path);
    }
}

/// Control command delivered by CLI invocations (e.g. `term-emu skills [query]`)
/// to a running TermEmu instance over the local Unix socket.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum ShellCommand {
    OpenSkillsMarketplace {
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        source: Option<String>,
        #[serde(default)]
        cwd: Option<String>,
    },
    OpenMcpMarketplace {
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        category: Option<String>,
        #[serde(default)]
        cwd: Option<String>,
    },
}

/// Unified message envelope received on the TermEmu local Unix socket.
/// `Command` is tried first because it carries an explicit `"cmd"` tag.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum IncomingSocketMessage {
    Command(ShellCommand),
    Notification(IncomingHookPayload),
}

/// Starts a background Unix domain socket listener that receives newline-delimited
/// `IncomingSocketMessage` JSON lines (both agent hook notifications and CLI commands).
pub fn start_ipc_listener<F>(socket_path: PathBuf, on_message: F) -> Result<NotifySocketGuard>
where
    F: Fn(IncomingSocketMessage) + Send + Sync + 'static,
{
    if let Some(parent) = socket_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create socket dir {}", parent.display()))?;
    }
    if socket_path.exists() {
        let _ = fs::remove_file(&socket_path);
    }
    let listener = UnixListener::bind(&socket_path)
        .with_context(|| format!("failed to bind notify socket {}", socket_path.display()))?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let callback = Arc::new(on_message);

    thread::Builder::new()
        .name("termemu-notify-sock".to_string())
        .spawn(move || {
            for stream in listener.incoming() {
                if stop_bg.load(Ordering::Acquire) {
                    break;
                }
                let Ok(stream) = stream else {
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let reader = BufReader::new(stream);
                for line in reader.lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(msg) = serde_json::from_str::<IncomingSocketMessage>(trimmed) {
                        callback(msg);
                    }
                }
            }
        })
        .context("failed to spawn notify listener thread")?;

    Ok(NotifySocketGuard {
        path: socket_path,
        stop,
    })
}

/// Starts a background Unix domain socket listener that receives newline-delimited
/// `IncomingHookPayload` JSON lines from `term-emu notify` and agent hooks.
pub fn start_notify_listener<F>(socket_path: PathBuf, on_payload: F) -> Result<NotifySocketGuard>
where
    F: Fn(IncomingHookPayload) + Send + Sync + 'static,
{
    start_ipc_listener(socket_path, move |msg| {
        if let IncomingSocketMessage::Notification(payload) = msg {
            on_payload(payload);
        }
    })
}

/// Sends a hook notification payload to a running TermEmu instance over the Unix socket.
pub fn send_hook_notification(socket_path: &Path, payload: &IncomingHookPayload) -> Result<()> {
    let mut stream = UnixStream::connect(socket_path)
        .with_context(|| format!("failed to connect to {}", socket_path.display()))?;
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let line = serde_json::to_string(payload)?;
    stream.write_all(line.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;
    Ok(())
}

/// Sends a CLI control command to a running TermEmu instance over the Unix socket.
pub fn send_shell_command(socket_path: &Path, command: &ShellCommand) -> Result<()> {
    let mut stream = UnixStream::connect(socket_path)
        .with_context(|| format!("failed to connect to {}", socket_path.display()))?;
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let line = serde_json::to_string(command)?;
    stream.write_all(line.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;
    Ok(())
}

// ============================================================================
// One-Click Agent Hook Detection & Safe Installation
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentHookKind {
    Antigravity,
    ClaudeCode,
    Codex,
    GeminiCli,
}

impl AgentHookKind {
    pub const ALL: &[Self] = &[
        Self::Antigravity,
        Self::ClaudeCode,
        Self::Codex,
        Self::GeminiCli,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Antigravity => "Antigravity (agy)",
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex CLI",
            Self::GeminiCli => "Gemini CLI",
        }
    }

    pub fn events_summary(self) -> &'static str {
        match self {
            Self::Antigravity => "Stop & ask_question hooks",
            Self::ClaudeCode => "Notification & Stop hooks",
            Self::Codex => "notify = agent-turn-complete",
            Self::GeminiCli => "Notification & AfterAgent hooks",
        }
    }

    pub fn config_path_in(self, home: &Path) -> PathBuf {
        match self {
            Self::Antigravity => home.join(".gemini").join("config").join("hooks.json"),
            Self::ClaudeCode => home.join(".claude").join("settings.json"),
            Self::Codex => home.join(".codex").join("config.toml"),
            Self::GeminiCli => home.join(".gemini").join("settings.json"),
        }
    }

    pub fn detect_dir_in(self, home: &Path) -> PathBuf {
        match self {
            Self::Antigravity => home.join(".gemini").join("antigravity-cli"),
            Self::ClaudeCode => home.join(".claude"),
            Self::Codex => home.join(".codex"),
            Self::GeminiCli => home.join(".gemini"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentHookStatus {
    pub kind: AgentHookKind,
    pub detected: bool,
    pub installed: bool,
    pub config_path: PathBuf,
}

/// Resolves the most stable `term-emu` executable path to embed in agent hook configs.
pub fn resolve_notify_binary_path() -> PathBuf {
    let app_bundle_bin = PathBuf::from("/Applications/TermEmu.app/Contents/MacOS/term-emu");
    if let Ok(exe) = std::env::current_exe() {
        // Prefer the running binary when running from `/Applications` or a local release build;
        // fall back to the installed app bundle if the current binary is a cargo test binary.
        let is_test_bin = exe
            .to_string_lossy()
            .contains("/target/debug/deps/");
        if !is_test_bin {
            return exe;
        }
    }
    if app_bundle_bin.is_file() {
        return app_bundle_bin;
    }
    PathBuf::from("term-emu")
}

pub fn detect_all_agent_hooks() -> Vec<AgentHookStatus> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    detect_all_agent_hooks_in(&home)
}

pub fn detect_all_agent_hooks_in(home: &Path) -> Vec<AgentHookStatus> {
    AgentHookKind::ALL
        .iter()
        .map(|&kind| {
            let config_path = kind.config_path_in(home);
            let detected = kind.detect_dir_in(home).exists() || config_path.exists();
            let installed = is_hook_installed(kind, &config_path);
            AgentHookStatus {
                kind,
                detected,
                installed,
                config_path,
            }
        })
        .collect()
}

const ANTIGRAVITY_HOOK_KEY: &str = "term-emu-notify";
const HOOK_SIGNATURE: &str = "notify --agent";

fn is_hook_installed(kind: AgentHookKind, path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    match kind {
        AgentHookKind::Antigravity => serde_json::from_str::<Value>(&raw)
            .ok()
            .and_then(|v| v.as_object().map(|o| o.contains_key(ANTIGRAVITY_HOOK_KEY)))
            .unwrap_or(false),
        AgentHookKind::ClaudeCode | AgentHookKind::GeminiCli => raw.contains(HOOK_SIGNATURE),
        AgentHookKind::Codex => raw
            .lines()
            .any(|l| l.trim_start().starts_with("notify") && l.contains("term-emu")),
    }
}

pub fn install_agent_hook(kind: AgentHookKind, binary: &Path) -> Result<PathBuf> {
    let home = dirs::home_dir().context("could not resolve home directory")?;
    install_agent_hook_in(kind, &home, binary)
}

pub fn uninstall_agent_hook(kind: AgentHookKind) -> Result<PathBuf> {
    let home = dirs::home_dir().context("could not resolve home directory")?;
    uninstall_agent_hook_in(kind, &home)
}

pub fn install_agent_hook_in(kind: AgentHookKind, home: &Path, binary: &Path) -> Result<PathBuf> {
    let path = kind.config_path_in(home);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let bin_escaped = shell_quote(binary);

    match kind {
        AgentHookKind::Antigravity => {
            let mut root = read_json_object(&path)?;
            let cmd = format!("{bin_escaped} notify --agent antigravity --reply-empty-json");
            root.insert(
                ANTIGRAVITY_HOOK_KEY.to_string(),
                json!({
                    "enabled": true,
                    "Stop": [
                        {
                            "type": "command",
                            "command": cmd,
                            "timeout": 5
                        }
                    ],
                    "PreToolUse": [
                        {
                            "matcher": "ask_question",
                            "hooks": [
                                {
                                    "type": "command",
                                    "command": cmd,
                                    "timeout": 5
                                }
                            ]
                        }
                    ]
                }),
            );
            write_json_atomic(&path, &Value::Object(root))?;
        }
        AgentHookKind::ClaudeCode => {
            let cmd = format!("{bin_escaped} notify --agent claude");
            install_settings_json_hooks(&path, &["Notification", "Stop"], &cmd)?;
        }
        AgentHookKind::GeminiCli => {
            let cmd = format!("{bin_escaped} notify --agent gemini");
            install_settings_json_hooks(&path, &["Notification", "AfterAgent"], &cmd)?;
        }
        AgentHookKind::Codex => {
            let raw = fs::read_to_string(&path).unwrap_or_default();
            let bin_toml = binary.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
            let notify_line = format!("notify = [\"{bin_toml}\", \"notify\", \"--agent\", \"codex\"]");
            let mut lines: Vec<String> = raw
                .lines()
                .filter(|l| !(l.trim_start().starts_with("notify") && l.contains("term-emu")))
                .map(str::to_string)
                .collect();
            // Insert before the first `[table]` header so `notify` remains top-level in TOML.
            let insert_idx = lines
                .iter()
                .position(|l| l.trim_start().starts_with('['))
                .unwrap_or(lines.len());
            lines.insert(insert_idx, notify_line);
            let mut out = lines.join("\n");
            if !out.ends_with('\n') {
                out.push('\n');
            }
            write_text_atomic(&path, &out)?;
        }
    }
    Ok(path)
}

pub fn uninstall_agent_hook_in(kind: AgentHookKind, home: &Path) -> Result<PathBuf> {
    let path = kind.config_path_in(home);
    if !path.exists() {
        return Ok(path);
    }
    match kind {
        AgentHookKind::Antigravity => {
            let mut root = read_json_object(&path)?;
            root.remove(ANTIGRAVITY_HOOK_KEY);
            write_json_atomic(&path, &Value::Object(root))?;
        }
        AgentHookKind::ClaudeCode => {
            uninstall_settings_json_hooks(&path, &["Notification", "Stop"])?;
        }
        AgentHookKind::GeminiCli => {
            uninstall_settings_json_hooks(&path, &["Notification", "AfterAgent"])?;
        }
        AgentHookKind::Codex => {
            let raw = fs::read_to_string(&path)?;
            let kept: Vec<&str> = raw
                .lines()
                .filter(|l| !(l.trim_start().starts_with("notify") && l.contains("term-emu")))
                .collect();
            let mut out = kept.join("\n");
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            write_text_atomic(&path, &out)?;
        }
    }
    Ok(path)
}

fn install_settings_json_hooks(path: &Path, events: &[&str], command: &str) -> Result<()> {
    let mut root = read_json_object(path)?;
    let hooks_val = root
        .entry("hooks".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !hooks_val.is_object() {
        *hooks_val = Value::Object(Map::new());
    }
    let hooks_obj = hooks_val.as_object_mut().unwrap();
    let entry = json!({
        "matcher": "",
        "hooks": [
            {
                "type": "command",
                "command": command,
                "timeout": 5
            }
        ]
    });

    for &event in events {
        let arr_val = hooks_obj
            .entry(event.to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        if !arr_val.is_array() {
            *arr_val = Value::Array(Vec::new());
        }
        let arr = arr_val.as_array_mut().unwrap();
        // Remove any prior TermEmu entry before appending fresh path.
        arr.retain(|item| !json_entry_is_termemu(item));
        arr.push(entry.clone());
    }
    write_json_atomic(path, &Value::Object(root))
}

fn uninstall_settings_json_hooks(path: &Path, events: &[&str]) -> Result<()> {
    let mut root = read_json_object(path)?;
    if let Some(hooks_obj) = root.get_mut("hooks").and_then(|v| v.as_object_mut()) {
        for &event in events {
            if let Some(arr) = hooks_obj.get_mut(event).and_then(|v| v.as_array_mut()) {
                arr.retain(|item| !json_entry_is_termemu(item));
            }
        }
    }
    write_json_atomic(path, &Value::Object(root))
}

fn json_entry_is_termemu(item: &Value) -> bool {
    item.get("hooks")
        .and_then(|v| v.as_array())
        .is_some_and(|arr| {
            arr.iter().any(|h| {
                h.get("command")
                    .and_then(|c| c.as_str())
                    .is_some_and(|c| c.contains(HOOK_SIGNATURE))
            })
        })
}

fn read_json_object(path: &Path) -> Result<Map<String, Value>> {
    if !path.exists() {
        return Ok(Map::new());
    }
    let raw = fs::read_to_string(path)?;
    if raw.trim().is_empty() {
        return Ok(Map::new());
    }
    let val: Value = serde_json::from_str(&raw)
        .with_context(|| format!("invalid JSON in {}", path.display()))?;
    val.as_object()
        .cloned()
        .with_context(|| format!("expected JSON object in {}", path.display()))
}

fn write_json_atomic(path: &Path, value: &Value) -> Result<()> {
    let pretty = serde_json::to_string_pretty(value)?;
    write_text_atomic(path, &(pretty + "\n"))
}

fn write_text_atomic(path: &Path, content: &str) -> Result<()> {
    let tmp = path.with_extension(format!("tmp.{}", Uuid::new_v4().simple()));
    fs::write(&tmp, content)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn shell_quote(path: &Path) -> String {
    let s = path.to_string_lossy();
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_'))
    {
        s.into_owned()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

// ============================================================================
// Native macOS Desktop Banner & Sound Delivery (Detached, Non-Blocking)
// ============================================================================

/// Plays a named macOS system sound (`/System/Library/Sounds/<name>.aiff`) on a
/// detached background thread. `"Off"` or empty string is a no-op.
pub fn play_notification_sound(sound_name: &str) {
    let trimmed = sound_name.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("off") {
        return;
    }
    // Validate against alphanumeric names only to avoid path traversal.
    if !trimmed.chars().all(|c| c.is_ascii_alphanumeric()) {
        return;
    }
    let aiff = PathBuf::from(format!("/System/Library/Sounds/{trimmed}.aiff"));
    if !aiff.is_file() {
        return;
    }
    let _ = thread::Builder::new()
        .name("termemu-sound".to_string())
        .spawn(move || {
            let _ = Command::new("/usr/bin/afplay")
                .arg(aiff)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        });
}

/// Posts a native macOS Notification Center banner asynchronously using `osascript`
/// with safe `argv` passing (immune to quoting/injection issues).
pub fn deliver_os_notification(title: String, subtitle: String, body: String) {
    let _ = thread::Builder::new()
        .name("termemu-os-notify".to_string())
        .spawn(move || {
            let script = r#"on run argv
set nTitle to item 1 of argv
set nSubtitle to item 2 of argv
set nBody to item 3 of argv
if nSubtitle is not "" then
    display notification nBody with title nTitle subtitle nSubtitle
else
    display notification nBody with title nTitle
end if
end run"#;
            let safe_body = if body.trim().is_empty() {
                title.clone()
            } else {
                body
            };
            let _ = Command::new("/usr/bin/osascript")
                .arg("-e")
                .arg(script)
                .arg(&title)
                .arg(&subtitle)
                .arg(&safe_body)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_antigravity_claude_codex_and_gemini_hook_payloads() {
        let agy_stop = parse_agent_hook_payload(
            r#"{"hookEventName":"Stop","terminationReason":"NO_TOOL_CALL","lastUserInput":"Refactor notifications","cwd":"/tmp/term-emu"}"#,
            Some("antigravity"),
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(agy_stop.agent.as_deref(), Some("Antigravity"));
        assert_eq!(agy_stop.kind, Some(NotificationKind::Completed));
        assert!(agy_stop.title.contains("Antigravity"));
        assert!(agy_stop.body.contains("Refactor notifications"));

        let agy_cancel = parse_agent_hook_payload(
            r#"{"hookEventName":"Stop","terminationReason":"USER_CANCELED"}"#,
            Some("antigravity"),
            None,
            None,
            None,
        );
        assert!(agy_cancel.is_none());

        let agy_ask = parse_agent_hook_payload(
            r#"{"hookEventName":"PreToolUse","toolCall":{"name":"ask_question","args":{"questions":[{"question":"Deploy to prod?"}]}}}"#,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(agy_ask.kind, Some(NotificationKind::NeedsInput));
        assert_eq!(agy_ask.body, "Deploy to prod?");

        let claude_perm = parse_agent_hook_payload(
            r#"{"hook_event_name":"Notification","notification_type":"permission_prompt","message":"Allow bash: cargo test?"}"#,
            Some("claude"),
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(claude_perm.agent.as_deref(), Some("Claude Code"));
        assert_eq!(claude_perm.kind, Some(NotificationKind::NeedsInput));
        assert_eq!(claude_perm.body, "Allow bash: cargo test?");

        let codex_done = parse_agent_hook_payload(
            r#"{"type":"agent-turn-complete","last-assistant-message":"Updated all 4 layouts.","cwd":"/Users/test/repo"}"#,
            Some("codex"),
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(codex_done.agent.as_deref(), Some("Codex"));
        assert_eq!(codex_done.kind, Some(NotificationKind::Completed));
        assert_eq!(codex_done.body, "Updated all 4 layouts.");
    }

    #[test]
    fn notification_center_dedups_bell_and_tracks_tab_severity() {
        let mut nc = NotificationCenter::new();
        let pid = PaneId::new();
        let tid = TabId::new();

        let id1 = nc.push(
            Some(pid),
            Some(tid),
            Some("api".into()),
            Some("Claude Code".into()),
            NotificationKind::Info,
            NotificationOrigin::Bell,
            "Claude Code needs attention".into(),
            "Bell in api".into(),
            None,
            false,
            false,
            1_000,
        );
        assert!(id1.is_some());

        // Richer hook arrives 300ms later -> upgrades Bell in place rather than duplicating.
        let id2 = nc.push(
            Some(pid),
            Some(tid),
            Some("api".into()),
            Some("Claude Code".into()),
            NotificationKind::NeedsInput,
            NotificationOrigin::AgentHook,
            "Claude Code needs input".into(),
            "Approve git push?".into(),
            None,
            false,
            false,
            1_300,
        );
        assert_eq!(id1, id2);
        assert_eq!(nc.items().len(), 1);
        assert_eq!(
            nc.unread_for_tab(tid, &[pid]),
            (1, Some(NotificationKind::NeedsInput))
        );

        // Trailing Bell within dedup window is suppressed.
        let id3 = nc.push(
            Some(pid),
            Some(tid),
            Some("api".into()),
            Some("Claude Code".into()),
            NotificationKind::Info,
            NotificationOrigin::Bell,
            "Bell".into(),
            String::new(),
            None,
            false,
            false,
            1_600,
        );
        assert!(id3.is_none());

        assert!(nc.mark_pane_read(pid));
        assert_eq!(nc.unread_count(), 0);
    }

    #[test]
    fn unix_socket_bridge_roundtrips_payload() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("notify.sock");
        let (tx, rx) = std::sync::mpsc::channel();
        let _guard = start_notify_listener(sock.clone(), move |p| {
            let _ = tx.send(p);
        })
        .unwrap();

        let sent = IncomingHookPayload {
            agent: Some("Antigravity".into()),
            kind: Some(NotificationKind::NeedsInput),
            title: "Antigravity needs input".into(),
            body: "Approve migration?".into(),
            ..Default::default()
        };
        send_hook_notification(&sock, &sent).unwrap();
        let recv = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(recv.title, "Antigravity needs input");
        assert_eq!(recv.body, "Approve migration?");
        assert_eq!(recv.kind, Some(NotificationKind::NeedsInput));
    }

    #[test]
    fn unix_socket_bridge_roundtrips_shell_command_and_notification() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("ipc.sock");
        let (tx, rx) = std::sync::mpsc::channel();
        let _guard = start_ipc_listener(sock.clone(), move |msg| {
            let _ = tx.send(msg);
        })
        .unwrap();

        let cmd = ShellCommand::OpenSkillsMarketplace {
            query: Some("react".into()),
            source: Some("vercel-labs/agent-skills".into()),
            cwd: Some("/tmp/demo".into()),
        };
        send_shell_command(&sock, &cmd).unwrap();
        match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            IncomingSocketMessage::Command(received) => assert_eq!(received, cmd),
            IncomingSocketMessage::Notification(_) => panic!("expected ShellCommand"),
        }

        let mcp_cmd = ShellCommand::OpenMcpMarketplace {
            query: Some("linear".into()),
            category: Some("issues-docs".into()),
            cwd: Some("/tmp/demo".into()),
        };
        send_shell_command(&sock, &mcp_cmd).unwrap();
        match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            IncomingSocketMessage::Command(received) => assert_eq!(received, mcp_cmd),
            IncomingSocketMessage::Notification(_) => panic!("expected ShellCommand"),
        }


        let notif = IncomingHookPayload {
            title: "Build done".into(),
            ..Default::default()
        };
        send_hook_notification(&sock, &notif).unwrap();
        match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            IncomingSocketMessage::Notification(p) => assert_eq!(p.title, "Build done"),
            IncomingSocketMessage::Command(_) => panic!("expected Notification"),
        }
    }


    #[test]
    fn installs_and_uninstalls_all_agent_hooks_cleanly() {
        let home = tempfile::tempdir().unwrap();
        let bin = Path::new("/Applications/TermEmu.app/Contents/MacOS/term-emu");

        // Pre-populate existing Codex TOML with table to verify top-level placement.
        let codex_cfg = AgentHookKind::Codex.config_path_in(home.path());
        fs::create_dir_all(codex_cfg.parent().unwrap()).unwrap();
        fs::write(&codex_cfg, "model = \"o3\"\n\n[tui]\nanimations = true\n").unwrap();

        for &kind in AgentHookKind::ALL {
            install_agent_hook_in(kind, home.path(), bin).unwrap();
        }
        let statuses = detect_all_agent_hooks_in(home.path());
        assert!(statuses.iter().all(|s| s.installed));

        let codex_after = fs::read_to_string(&codex_cfg).unwrap();
        assert!(codex_after.find("notify =").unwrap() < codex_after.find("[tui]").unwrap());

        for &kind in AgentHookKind::ALL {
            uninstall_agent_hook_in(kind, home.path()).unwrap();
        }
        let after = detect_all_agent_hooks_in(home.path());
        assert!(after.iter().all(|s| !s.installed));
    }
}

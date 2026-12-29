use crate::automations::model::{
    EventSource, EventTriggerFilter, IncomingAutomationEvent, WebhookSecrets, automations_now_ms,
    truncate_one_line,
};
use anyhow::{Context, Result, bail};
use parking_lot::RwLock;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use uuid::Uuid;

// ── Pure-Rust SHA-256 & HMAC-SHA256 (FIPS 180-4 / RFC 2104) ──────────────────

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for chunk in msg.chunks_exact(64) {
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn hmac_sha256_hex(key: &[u8], msg: &[u8]) -> String {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let digest = sha256(key);
        k_block[..32].copy_from_slice(&digest);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }

    let mut i_pad = Vec::with_capacity(64 + msg.len());
    for b in k_block {
        i_pad.push(b ^ 0x36);
    }
    i_pad.extend_from_slice(msg);
    let inner = sha256(&i_pad);

    let mut o_pad = [0u8; 96];
    for (i, b) in k_block.iter().enumerate() {
        o_pad[i] = b ^ 0x5c;
    }
    o_pad[64..96].copy_from_slice(&inner);
    let digest = sha256(&o_pad);

    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Verifies incoming webhook HMAC-SHA256 signatures for GitHub, Slack, Linear, and Sentry.
/// Returns `Ok(())` when `secret` is empty (unsigned local dev) or signature matches.
pub fn verify_webhook_signature(
    source: EventSource,
    secret: &str,
    headers: &HashMap<String, String>,
    body: &[u8],
) -> Result<(), String> {
    let secret = secret.trim();
    if secret.is_empty() {
        return Ok(());
    }
    match source {
        EventSource::GitHub => {
            let sig = headers
                .get("x-hub-signature-256")
                .ok_or_else(|| "Missing X-Hub-Signature-256 header".to_string())?;
            let expected = format!("sha256={}", hmac_sha256_hex(secret.as_bytes(), body));
            if constant_time_eq(&sig.to_ascii_lowercase(), &expected) {
                Ok(())
            } else {
                Err("Invalid GitHub X-Hub-Signature-256".to_string())
            }
        }
        EventSource::Slack => {
            let ts = headers
                .get("x-slack-request-timestamp")
                .ok_or_else(|| "Missing X-Slack-Request-Timestamp header".to_string())?;
            let sig = headers
                .get("x-slack-signature")
                .ok_or_else(|| "Missing X-Slack-Signature header".to_string())?;
            let mut base = format!("v0:{ts}:").into_bytes();
            base.extend_from_slice(body);
            let expected = format!("v0={}", hmac_sha256_hex(secret.as_bytes(), &base));
            if constant_time_eq(&sig.to_ascii_lowercase(), &expected) {
                Ok(())
            } else {
                Err("Invalid Slack X-Slack-Signature".to_string())
            }
        }
        EventSource::Linear => {
            let sig = headers
                .get("linear-signature")
                .ok_or_else(|| "Missing Linear-Signature header".to_string())?;
            let expected = hmac_sha256_hex(secret.as_bytes(), body);
            if constant_time_eq(&sig.to_ascii_lowercase(), &expected) {
                Ok(())
            } else {
                Err("Invalid Linear-Signature".to_string())
            }
        }
        EventSource::Sentry => {
            let sig = headers
                .get("sentry-hook-signature")
                .ok_or_else(|| "Missing Sentry-Hook-Signature header".to_string())?;
            let expected = hmac_sha256_hex(secret.as_bytes(), body);
            if constant_time_eq(&sig.to_ascii_lowercase(), &expected) {
                Ok(())
            } else {
                Err("Invalid Sentry-Hook-Signature".to_string())
            }
        }
    }
}

/// Handles Slack Events API `url_verification` handshake payloads.
pub fn slack_url_verification_challenge(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    if v.get("type").and_then(Value::as_str) == Some("url_verification") {
        v.get("challenge")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
    } else {
        None
    }
}

// ── Event Normalization (GitHub, Slack, Linear, Sentry) ──────────────────────

pub fn parse_incoming_event(
    source: EventSource,
    headers: &HashMap<String, String>,
    body: &str,
    simulated: bool,
) -> IncomingAutomationEvent {
    let val: Value = serde_json::from_str(body).unwrap_or_else(|_| json!({ "text": body }));
    let now = automations_now_ms();

    match source {
        EventSource::GitHub => parse_github_event(headers, &val, body, now, simulated),
        EventSource::Slack => parse_slack_event(&val, body, now, simulated),
        EventSource::Linear => parse_linear_event(headers, &val, body, now, simulated),
        EventSource::Sentry => parse_sentry_event(headers, &val, body, now, simulated),
    }
}

fn str_at<'a>(val: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut cur = val;
    for key in path {
        cur = cur.get(*key)?;
    }
    cur.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn parse_github_event(
    headers: &HashMap<String, String>,
    val: &Value,
    raw: &str,
    now: u64,
    simulated: bool,
) -> IncomingAutomationEvent {
    let base_event = headers
        .get("x-github-event")
        .map(String::as_str)
        .or_else(|| str_at(val, &["event"]))
        .unwrap_or_else(|| {
            if val.get("pull_request").is_some() {
                "pull_request"
            } else if val.get("issue").is_some() {
                "issues"
            } else if val.get("check_run").is_some() {
                "check_run"
            } else if val.get("workflow_run").is_some() {
                "workflow_run"
            } else {
                "push"
            }
        });
    let action = str_at(val, &["action"]);
    let event_type = match action {
        Some(a) => format!("{base_event}.{a}"),
        None => base_event.to_string(),
    };

    let repo = str_at(val, &["repository", "full_name"])
        .or_else(|| str_at(val, &["repository", "name"]))
        .or_else(|| str_at(val, &["repo"]))
        .unwrap_or("")
        .to_string();

    let branch = str_at(val, &["pull_request", "head", "ref"])
        .or_else(|| str_at(val, &["workflow_run", "head_branch"]))
        .or_else(|| str_at(val, &["check_run", "check_suite", "head_branch"]))
        .or_else(|| {
            str_at(val, &["ref"]).map(|r| r.strip_prefix("refs/heads/").unwrap_or(r))
        })
        .or_else(|| str_at(val, &["branch"]))
        .unwrap_or("")
        .to_string();

    let author = str_at(val, &["sender", "login"])
        .or_else(|| str_at(val, &["pull_request", "user", "login"]))
        .or_else(|| str_at(val, &["pusher", "name"]))
        .or_else(|| str_at(val, &["author"]))
        .unwrap_or("")
        .to_string();

    let title = str_at(val, &["pull_request", "title"])
        .map(|t| {
            if let Some(num) = val
                .get("pull_request")
                .and_then(|p| p.get("number"))
                .and_then(Value::as_u64)
            {
                format!("PR #{num}: {t}")
            } else {
                t.to_string()
            }
        })
        .or_else(|| {
            str_at(val, &["issue", "title"]).map(|t| {
                if let Some(num) = val
                    .get("issue")
                    .and_then(|p| p.get("number"))
                    .and_then(Value::as_u64)
                {
                    format!("Issue #{num}: {t}")
                } else {
                    t.to_string()
                }
            })
        })
        .or_else(|| str_at(val, &["head_commit", "message"]).map(|m| truncate_one_line(m, 110)))
        .or_else(|| str_at(val, &["check_run", "name"]).map(ToOwned::to_owned))
        .or_else(|| str_at(val, &["workflow_run", "name"]).map(ToOwned::to_owned))
        .or_else(|| str_at(val, &["title"]).map(ToOwned::to_owned))
        .unwrap_or_else(|| format!("GitHub {event_type}"));

    let body = str_at(val, &["pull_request", "body"])
        .or_else(|| str_at(val, &["comment", "body"]))
        .or_else(|| str_at(val, &["issue", "body"]))
        .or_else(|| str_at(val, &["head_commit", "message"]))
        .or_else(|| str_at(val, &["body"]))
        .or_else(|| str_at(val, &["text"]))
        .unwrap_or("")
        .to_string();

    let url = str_at(val, &["pull_request", "html_url"])
        .or_else(|| str_at(val, &["issue", "html_url"]))
        .or_else(|| str_at(val, &["check_run", "html_url"]))
        .or_else(|| str_at(val, &["workflow_run", "html_url"]))
        .or_else(|| str_at(val, &["compare"]))
        .or_else(|| str_at(val, &["url"]))
        .unwrap_or("")
        .to_string();

    let mut labels = Vec::new();
    for container in ["pull_request", "issue"] {
        if let Some(arr) = val
            .get(container)
            .and_then(|c| c.get("labels"))
            .and_then(Value::as_array)
        {
            for lbl in arr {
                if let Some(name) = lbl.get("name").and_then(Value::as_str) {
                    labels.push(name.to_string());
                }
            }
        }
    }

    IncomingAutomationEvent {
        id: Uuid::new_v4(),
        received_at_ms: now,
        source: EventSource::GitHub,
        event_type,
        repo_or_project: repo,
        branch_or_channel: branch,
        author,
        title,
        body,
        url,
        labels,
        raw_json: raw.to_string(),
        matched_workflows: Vec::new(),
        simulated,
    }
}

fn parse_slack_event(val: &Value, raw: &str, now: u64, simulated: bool) -> IncomingAutomationEvent {
    let event_type = str_at(val, &["event", "type"])
        .or_else(|| str_at(val, &["command"]).map(|_| "slash_command"))
        .or_else(|| str_at(val, &["type"]))
        .unwrap_or("message")
        .to_string();

    let channel = str_at(val, &["event", "channel_name"])
        .or_else(|| str_at(val, &["event", "channel"]))
        .or_else(|| str_at(val, &["channel_name"]))
        .or_else(|| str_at(val, &["channel"]))
        .unwrap_or("")
        .to_string();

    let author = str_at(val, &["event", "user_name"])
        .or_else(|| str_at(val, &["event", "user"]))
        .or_else(|| str_at(val, &["user_name"]))
        .or_else(|| str_at(val, &["user"]))
        .unwrap_or("")
        .to_string();

    let text = str_at(val, &["event", "text"])
        .or_else(|| str_at(val, &["text"]))
        .or_else(|| str_at(val, &["body"]))
        .unwrap_or("")
        .to_string();

    let title = str_at(val, &["title"])
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            if !text.is_empty() {
                truncate_one_line(&text, 96)
            } else {
                format!("Slack {event_type}")
            }
        });

    let team = str_at(val, &["team_domain"])
        .or_else(|| str_at(val, &["team_id"]))
        .unwrap_or(&channel)
        .to_string();

    let url = str_at(val, &["event", "permalink"])
        .or_else(|| str_at(val, &["url"]))
        .unwrap_or("")
        .to_string();

    let mut labels = Vec::new();
    if let Some(reaction) = str_at(val, &["event", "reaction"]) {
        labels.push(reaction.to_string());
    }

    IncomingAutomationEvent {
        id: Uuid::new_v4(),
        received_at_ms: now,
        source: EventSource::Slack,
        event_type,
        repo_or_project: team,
        branch_or_channel: channel,
        author,
        title,
        body: text,
        url,
        labels,
        raw_json: raw.to_string(),
        matched_workflows: Vec::new(),
        simulated,
    }
}

fn parse_linear_event(
    headers: &HashMap<String, String>,
    val: &Value,
    raw: &str,
    now: u64,
    simulated: bool,
) -> IncomingAutomationEvent {
    let base_type = headers
        .get("linear-event")
        .map(String::as_str)
        .or_else(|| str_at(val, &["type"]))
        .unwrap_or("Issue");
    let action = str_at(val, &["action"]);
    let event_type = match action {
        Some(a) => format!("{base_type}.{a}"),
        None => base_type.to_string(),
    };

    let team = str_at(val, &["data", "team", "key"])
        .or_else(|| str_at(val, &["data", "team", "name"]))
        .or_else(|| str_at(val, &["team"]))
        .unwrap_or("")
        .to_string();

    let state = str_at(val, &["data", "state", "name"])
        .or_else(|| str_at(val, &["state"]))
        .unwrap_or("")
        .to_string();

    let author = str_at(val, &["data", "assignee", "name"])
        .or_else(|| str_at(val, &["actor", "name"]))
        .or_else(|| str_at(val, &["author"]))
        .unwrap_or("")
        .to_string();

    let ident = str_at(val, &["data", "identifier"]);
    let raw_title = str_at(val, &["data", "title"])
        .or_else(|| str_at(val, &["title"]))
        .unwrap_or("");
    let title = match (ident, raw_title) {
        (Some(id), t) if !t.is_empty() => format!("{id}: {t}"),
        (Some(id), _) => id.to_string(),
        (None, t) if !t.is_empty() => t.to_string(),
        _ => format!("Linear {event_type}"),
    };

    let body = str_at(val, &["data", "description"])
        .or_else(|| str_at(val, &["data", "body"]))
        .or_else(|| str_at(val, &["body"]))
        .unwrap_or("")
        .to_string();

    let url = str_at(val, &["url"])
        .or_else(|| str_at(val, &["data", "url"]))
        .unwrap_or("")
        .to_string();

    let mut labels = Vec::new();
    if let Some(arr) = val
        .get("data")
        .and_then(|d| d.get("labels"))
        .and_then(Value::as_array)
    {
        for lbl in arr {
            if let Some(name) = lbl.get("name").and_then(Value::as_str) {
                labels.push(name.to_string());
            }
        }
    }

    IncomingAutomationEvent {
        id: Uuid::new_v4(),
        received_at_ms: now,
        source: EventSource::Linear,
        event_type,
        repo_or_project: team,
        branch_or_channel: state,
        author,
        title,
        body,
        url,
        labels,
        raw_json: raw.to_string(),
        matched_workflows: Vec::new(),
        simulated,
    }
}

fn parse_sentry_event(
    headers: &HashMap<String, String>,
    val: &Value,
    raw: &str,
    now: u64,
    simulated: bool,
) -> IncomingAutomationEvent {
    let resource = headers
        .get("sentry-hook-resource")
        .map(String::as_str)
        .or_else(|| str_at(val, &["resource"]))
        .unwrap_or("issue");
    let action = str_at(val, &["action"]);
    let event_type = match action {
        Some(a) => format!("{resource}.{a}"),
        None => resource.to_string(),
    };

    let project = str_at(val, &["data", "issue", "project", "slug"])
        .or_else(|| str_at(val, &["data", "event", "project"]))
        .or_else(|| str_at(val, &["project"]))
        .unwrap_or("")
        .to_string();

    let level = str_at(val, &["data", "issue", "level"])
        .or_else(|| str_at(val, &["data", "event", "level"]))
        .or_else(|| str_at(val, &["level"]))
        .unwrap_or("error")
        .to_string();

    let title = str_at(val, &["data", "issue", "title"])
        .or_else(|| str_at(val, &["data", "event", "title"]))
        .or_else(|| str_at(val, &["title"]))
        .unwrap_or("Sentry alert")
        .to_string();

    let culprit = str_at(val, &["data", "issue", "culprit"])
        .or_else(|| str_at(val, &["data", "event", "culprit"]))
        .unwrap_or("");
    let detail = str_at(val, &["data", "issue", "metadata", "value"])
        .or_else(|| str_at(val, &["data", "event", "message"]))
        .or_else(|| str_at(val, &["body"]))
        .unwrap_or("");
    let body = match (culprit.is_empty(), detail.is_empty()) {
        (false, false) => format!("Culprit: {culprit}\n{detail}"),
        (false, true) => format!("Culprit: {culprit}"),
        (true, false) => detail.to_string(),
        (true, true) => String::new(),
    };

    let url = str_at(val, &["data", "issue", "permalink"])
        .or_else(|| str_at(val, &["data", "event", "web_url"]))
        .or_else(|| str_at(val, &["url"]))
        .unwrap_or("")
        .to_string();

    let author = str_at(val, &["actor", "name"])
        .or_else(|| str_at(val, &["data", "issue", "assignedTo", "name"]))
        .unwrap_or("sentry")
        .to_string();

    let mut labels = vec![level.clone()];
    if let Some(env) = str_at(val, &["data", "event", "environment"])
        .or_else(|| str_at(val, &["environment"]))
    {
        labels.push(env.to_string());
    }

    IncomingAutomationEvent {
        id: Uuid::new_v4(),
        received_at_ms: now,
        source: EventSource::Sentry,
        event_type,
        repo_or_project: project,
        branch_or_channel: level,
        author,
        title,
        body,
        url,
        labels,
        raw_json: raw.to_string(),
        matched_workflows: Vec::new(),
        simulated,
    }
}

/// Evaluates whether an incoming event matches a workflow's `EventTriggerFilter`.
pub fn matches_event_trigger(
    filter: &EventTriggerFilter,
    event: &IncomingAutomationEvent,
) -> bool {
    if filter.source != event.source {
        return false;
    }

    if !filter.event_types.is_empty() {
        let ev_lower = event.event_type.to_ascii_lowercase();
        let matched = filter.event_types.iter().any(|want| {
            let w = want.trim().to_ascii_lowercase();
            if w.is_empty() || w == "*" {
                return true;
            }
            ev_lower == w || ev_lower.starts_with(&format!("{w}."))
        });
        if !matched {
            return false;
        }
    }

    let repo_f = filter.repo_or_project.trim();
    if !repo_f.is_empty()
        && !event
            .repo_or_project
            .to_ascii_lowercase()
            .contains(&repo_f.to_ascii_lowercase())
    {
        return false;
    }

    let branch_f = filter.branch_or_label.trim();
    if !branch_f.is_empty() {
        let bf = branch_f.to_ascii_lowercase();
        let branch_ok = event.branch_or_channel.to_ascii_lowercase().contains(&bf);
        let label_ok = event
            .labels
            .iter()
            .any(|l| l.to_ascii_lowercase().contains(&bf));
        if !branch_ok && !label_ok {
            return false;
        }
    }

    let text_f = filter.text_contains.trim();
    if !text_f.is_empty() {
        let tf = text_f.to_ascii_lowercase();
        if !event.title.to_ascii_lowercase().contains(&tf)
            && !event.body.to_ascii_lowercase().contains(&tf)
        {
            return false;
        }
    }

    true
}

/// Generates a realistic sample event payload for testing & simulating each integration.
pub fn sample_event_for_source(source: EventSource) -> IncomingAutomationEvent {
    let (headers, body) = sample_webhook_payload(source);
    parse_incoming_event(source, &headers, &body, true)
}

pub fn sample_webhook_payload(source: EventSource) -> (HashMap<String, String>, String) {
    let mut headers = HashMap::new();
    let payload = match source {
        EventSource::GitHub => {
            headers.insert("x-github-event".to_string(), "pull_request".to_string());
            json!({
                "action": "opened",
                "repository": { "full_name": "acme/term-emu" },
                "sender": { "login": "alex" },
                "pull_request": {
                    "number": 418,
                    "title": "Refactor PTY resize coalescing and add split-pane recovery",
                    "body": "Reduces redundant resize syscalls during window drag and adds regression tests.",
                    "html_url": "https://github.com/acme/term-emu/pull/418",
                    "head": { "ref": "feat/pty-resize-coalescing" },
                    "user": { "login": "alex" },
                    "labels": [{ "name": "performance" }, { "name": "needs-review" }]
                }
            })
        }
        EventSource::Slack => {
            json!({
                "type": "event_callback",
                "team_domain": "acme-eng",
                "event": {
                    "type": "app_mention",
                    "channel": "#eng-builds",
                    "user": "maya",
                    "text": "@omp check why CI clippy failed on main and draft a minimal fix",
                    "permalink": "https://acme-eng.slack.com/archives/C01/p1735200000"
                }
            })
        }
        EventSource::Linear => {
            headers.insert("linear-event".to_string(), "Issue".to_string());
            json!({
                "action": "create",
                "type": "Issue",
                "url": "https://linear.app/acme/issue/ENG-412",
                "data": {
                    "identifier": "ENG-412",
                    "title": "Add keyboard shortcut to export workflow run logs",
                    "description": "Users should be able to copy or save step outputs from the Run Inspector.",
                    "team": { "key": "ENG", "name": "Engineering" },
                    "state": { "name": "Todo" },
                    "assignee": { "name": "omp-agent" },
                    "labels": [{ "name": "automations" }, { "name": "agent-ready" }]
                }
            })
        }
        EventSource::Sentry => {
            headers.insert("sentry-hook-resource".to_string(), "issue".to_string());
            json!({
                "action": "created",
                "data": {
                    "issue": {
                        "title": "Panic: index out of bounds in terminal scrollback ring",
                        "culprit": "crates/term_core/src/terminal.rs:412",
                        "level": "error",
                        "permalink": "https://sentry.io/organizations/acme/issues/98123/",
                        "project": { "slug": "term-emu-desktop" },
                        "metadata": {
                            "value": "index out of bounds: the len is 128 but the index is 128 (42 events in 5m)"
                        }
                    }
                }
            })
        }
    };
    (
        headers,
        serde_json::to_string_pretty(&payload).unwrap_or_default(),
    )
}

// ── Local Loopback HTTP Webhook Receiver ─────────────────────────────────────

pub struct AutomationWebhookServer {
    pub addr: SocketAddr,
    stop: Arc<AtomicBool>,
    secrets: Arc<RwLock<WebhookSecrets>>,
    handle: Option<JoinHandle<()>>,
}

impl AutomationWebhookServer {
    pub fn start<F>(port: u16, secrets: WebhookSecrets, on_event: F) -> Result<Self>
    where
        F: Fn(IncomingAutomationEvent, bool) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind(("127.0.0.1", port))
            .with_context(|| format!("Could not bind webhook listener on 127.0.0.1:{port}"))?;
        let addr = listener.local_addr()?;

        let stop = Arc::new(AtomicBool::new(false));
        let secrets = Arc::new(RwLock::new(secrets));
        let stop_bg = Arc::clone(&stop);
        let secrets_bg = Arc::clone(&secrets);
        let callback = Arc::new(on_event);

        // Blocking accept() yields 0 Hz idle CPU; Drop wakes it via loopback connect.
        let handle = thread::Builder::new()
            .name("term-emu-webhooks".to_string())
            .spawn(move || {
                while !stop_bg.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _peer)) => {
                            if stop_bg.load(Ordering::Acquire) {
                                break;
                            }
                            let cb = Arc::clone(&callback);
                            let sec = Arc::clone(&secrets_bg);
                            let _ = handle_http_connection(stream, &sec, &*cb, addr.port());
                        }
                        Err(_) => {
                            if stop_bg.load(Ordering::Acquire) {
                                break;
                            }
                            thread::sleep(Duration::from_millis(120));
                        }
                    }
                }
            })?;

        Ok(Self {
            addr,
            stop,
            secrets,
            handle: Some(handle),
        })
    }

    pub fn update_secrets(&self, secrets: WebhookSecrets) {
        *self.secrets.write() = secrets;
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }
}

impl Drop for AutomationWebhookServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let woke = TcpStream::connect_timeout(&self.addr, Duration::from_millis(150)).is_ok()
            || TcpStream::connect_timeout(&self.addr, Duration::from_millis(150)).is_ok();
        // Only join if loopback wake succeeded so a firewall/sandbox block cannot deadlock Drop.
        if woke && let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn handle_http_connection<F>(
    mut stream: TcpStream,
    secrets: &Arc<RwLock<WebhookSecrets>>,
    on_event: &F,
    port: u16,
) -> Result<()>
where
    F: Fn(IncomingAutomationEvent, bool),
{
    stream.set_nonblocking(false)?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let mut header_end = None;
    let mut content_length = 0usize;

    while buf.len() < 2 * 1024 * 1024 {
        let n = match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        buf.extend_from_slice(&chunk[..n]);
        if header_end.is_none()
            && let Some(pos) = find_bytes(&buf, b"\r\n\r\n")
        {
            header_end = Some(pos + 4);
            let head_str = String::from_utf8_lossy(&buf[..pos]);
            for line in head_str.lines().skip(1) {
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    content_length = v.trim().parse().unwrap_or(0);
                }
            }
        }
        if let Some(hend) = header_end
            && buf.len() >= hend + content_length
        {
            break;
        }
    }

    let Some(hend) = header_end else {
        write_http_json(&mut stream, 400, "Bad Request", &json!({ "error": "Malformed HTTP request" }));
        return Ok(());
    };

    let head_str = String::from_utf8_lossy(&buf[..hend - 4]);
    let mut lines = head_str.lines();
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");
    let (path, query) = raw_target
        .split_once('?')
        .unwrap_or((raw_target, ""));

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let body_bytes = &buf[hend..buf.len().min(hend + content_length.max(buf.len() - hend))];
    let body_str = String::from_utf8_lossy(body_bytes).to_string();

    if method == "GET" && (path == "/health" || path == "/") {
        write_http_json(
            &mut stream,
            200,
            "OK",
            &json!({
                "status": "ok",
                "service": "term-emu-automations",
                "port": port,
                "endpoints": ["/hooks/github", "/hooks/slack", "/hooks/linear", "/hooks/sentry"]
            }),
        );
        return Ok(());
    }

    if method != "POST" {
        write_http_json(
            &mut stream,
            405,
            "Method Not Allowed",
            &json!({ "error": "Use POST /hooks/{github|slack|linear|sentry}" }),
        );
        return Ok(());
    }

    let source = match path.trim_end_matches('/') {
        "/hooks/github" | "/webhooks/github" => Some(EventSource::GitHub),
        "/hooks/slack" | "/webhooks/slack" => Some(EventSource::Slack),
        "/hooks/linear" | "/webhooks/linear" => Some(EventSource::Linear),
        "/hooks/sentry" | "/webhooks/sentry" => Some(EventSource::Sentry),
        _ => None,
    };

    let Some(source) = source else {
        write_http_json(
            &mut stream,
            404,
            "Not Found",
            &json!({ "error": "Unknown webhook path. Expected /hooks/{github|slack|linear|sentry}" }),
        );
        return Ok(());
    };

    let secret = secrets.read().for_source(source).to_string();
    if let Err(reason) = verify_webhook_signature(source, &secret, &headers, body_bytes) {
        write_http_json(&mut stream, 401, "Unauthorized", &json!({ "error": reason }));
        return Ok(());
    }

    if source == EventSource::Slack
        && let Some(challenge) = slack_url_verification_challenge(&body_str)
    {
        write_http_json(&mut stream, 200, "OK", &json!({ "challenge": challenge }));
        return Ok(());
    }

    let force_simulate = query
        .split('&')
        .any(|kv| kv == "simulate=1" || kv == "simulate=true")
        || headers
            .get("x-termemu-simulate")
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));

    let event = parse_incoming_event(source, &headers, &body_str, force_simulate);
    let event_id = event.id.to_string();
    let event_type = event.event_type.clone();
    on_event(event, force_simulate);

    write_http_json(
        &mut stream,
        202,
        "Accepted",
        &json!({
            "accepted": true,
            "event_id": event_id,
            "source": source.id(),
            "event_type": event_type,
            "simulate": force_simulate
        }),
    );
    Ok(())
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|w| w == needle)
}

fn write_http_json(stream: &mut TcpStream, status: u16, reason: &str, body: &Value) {
    let payload = serde_json::to_string(body).unwrap_or_else(|_| "{}".to_string());
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        payload.len(),
        payload
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

/// CLI helper (`term-emu trigger`) that posts an event payload to TermEmu's local webhook server.
pub fn post_event_to_local_webhook(
    port: u16,
    source: EventSource,
    event_header: Option<&str>,
    body_json: &str,
    simulate: bool,
) -> Result<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).with_context(|| {
        format!("Could not connect to TermEmu webhook listener on 127.0.0.1:{port}. Is TermEmu running with Webhooks enabled?")
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let path = if simulate {
        format!("{}?simulate=1", source.webhook_path())
    } else {
        source.webhook_path().to_string()
    };
    let mut extra_hdr = String::new();
    if let Some(ev) = event_header {
        match source {
            EventSource::GitHub => extra_hdr.push_str(&format!("X-GitHub-Event: {ev}\r\n")),
            EventSource::Linear => extra_hdr.push_str(&format!("Linear-Event: {ev}\r\n")),
            EventSource::Sentry => extra_hdr.push_str(&format!("Sentry-Hook-Resource: {ev}\r\n")),
            EventSource::Slack => {}
        }
    }
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n{extra_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
        body_json.len(),
        body_json
    );
    stream.write_all(req.as_bytes())?;
    stream.flush()?;

    let mut resp = String::new();
    let _ = stream.read_to_string(&mut resp);
    if !resp.starts_with("HTTP/1.1 2") {
        bail!("Webhook server rejected event: {}", resp.lines().next().unwrap_or("unknown"));
    }
    let body = resp
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or(resp);
    Ok(body)
}

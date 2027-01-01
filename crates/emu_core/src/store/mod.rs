//! SQLite WAL tree-structured session store (`~/.emu/emu.db`).
//!
//! Combines `opencode`'s atomic SQLite WAL reliability & instant telemetry aggregation
//! with `pi`'s tree-structured session branching (`/tree`, `/fork`, `/btw`) and
//! `fx`'s crash recovery (`recover_interrupted_turns`).

use anyhow::{Context, Result};
use emu_llm::{LlmMessage, MessageRole};
use emu_protocol::acp::SessionSummary;
use emu_protocol::emu_ext::TreeNodeSummary;
use emu_protocol::usage::UsageEventRecord;
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const SCHEMA_SQL: &str = include_str!("schema.sql");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub repo_root: Option<String>,
    pub active_head_node_id: Option<String>,
    pub default_model: String,
    pub created_ms: u64,
    pub updated_ms: u64,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionNode {
    pub id: String,
    pub session_id: String,
    pub parent_id: Option<String>,
    pub branch_name: Option<String>,
    pub turn_idx: usize,
    /// `message`, `compaction`, `checkpoint`, `turn_in_progress`, `system_note`
    pub kind: String,
    pub role: String,
    pub payload: Value,
    pub snapshot_oid: Option<String>,
    pub preview: String,
    pub created_ms: u64,
}

pub struct SessionStore {
    path: PathBuf,
    conn: Mutex<Connection>,
}

impl SessionStore {
    pub fn default_db_path() -> PathBuf {
        dirs::home_dir()
            .map(|h| h.join(".emu").join("emu.db"))
            .unwrap_or_else(|| PathBuf::from(".emu/emu.db"))
    }

    pub fn open_default() -> Result<Self> {
        Self::open_path(Self::default_db_path())
    }

    pub fn open_path(path: PathBuf) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).context("creating ~/.emu directory")?;
        }
        let conn = Connection::open(&path)
            .with_context(|| format!("opening SQLite session DB at {}", path.display()))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(Self {
            path,
            conn: Mutex::new(conn),
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.path
    }

    pub fn create_session(
        &self,
        id: Option<String>,
        title: impl Into<String>,
        cwd: impl Into<String>,
        repo_root: Option<String>,
        default_model: impl Into<String>,
    ) -> Result<SessionRecord> {
        let now = now_ms();
        let rec = SessionRecord {
            id: id.unwrap_or_else(|| Uuid::new_v4().to_string()),
            title: title.into(),
            cwd: cwd.into(),
            repo_root,
            active_head_node_id: None,
            default_model: default_model.into(),
            created_ms: now,
            updated_ms: now,
            metadata: Value::Object(Default::default()),
        };
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO sessions (id, title, cwd, repo_root, active_head_node_id, default_model, created_ms, updated_ms, metadata_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                rec.id,
                rec.title,
                rec.cwd,
                rec.repo_root,
                rec.active_head_node_id,
                rec.default_model,
                rec.created_ms as i64,
                rec.updated_ms as i64,
                rec.metadata.to_string(),
            ],
        )?;
        Ok(rec)
    }

    pub fn get_session(&self, session_id: &str) -> Result<Option<SessionRecord>> {
        let conn = self.conn.lock();
        let row = conn
            .query_row(
                "SELECT id, title, cwd, repo_root, active_head_node_id, default_model, created_ms, updated_ms, metadata_json
                 FROM sessions WHERE id = ?1",
                params![session_id],
                |r| {
                    let meta_str: String = r.get(8)?;
                    Ok(SessionRecord {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        cwd: r.get(2)?,
                        repo_root: r.get(3)?,
                        active_head_node_id: r.get(4)?,
                        default_model: r.get(5)?,
                        created_ms: r.get::<_, i64>(6)? as u64,
                        updated_ms: r.get::<_, i64>(7)? as u64,
                        metadata: serde_json::from_str(&meta_str)
                            .unwrap_or(Value::Object(Default::default())),
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn update_session_title(&self, session_id: &str, title: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE sessions SET title = ?1, updated_ms = ?2 WHERE id = ?3",
            params![title, now_ms() as i64, session_id],
        )?;
        Ok(())
    }

    pub fn update_session_model(&self, session_id: &str, model: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE sessions SET default_model = ?1, updated_ms = ?2 WHERE id = ?3",
            params![model, now_ms() as i64, session_id],
        )?;
        Ok(())
    }

    pub fn delete_session(&self, session_id: &str) -> Result<bool> {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM nodes_fts WHERE session_id = ?1", params![session_id])?;
        let rows = conn.execute("DELETE FROM sessions WHERE id = ?1", params![session_id])?;
        Ok(rows > 0)
    }

    pub fn list_sessions(
        &self,
        cwd_filter: Option<&str>,
        query: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SessionSummary>> {
        let conn = self.conn.lock();
        let mut matched_ids: Option<HashSet<String>> = None;
        if let Some(q) = query.filter(|s| !s.trim().is_empty()) {
            let fts_q = sanitize_fts_query(q);
            let mut stmt = conn.prepare(
                "SELECT DISTINCT session_id FROM nodes_fts WHERE nodes_fts MATCH ?1 LIMIT 200",
            )?;
            let ids = stmt
                .query_map(params![fts_q], |r| r.get::<_, String>(0))?
                .filter_map(|r| r.ok())
                .collect::<HashSet<_>>();
            matched_ids = Some(ids);
        }

        let mut stmt = conn.prepare(
            "SELECT s.id, s.title, s.cwd, s.created_ms, s.updated_ms, s.default_model,
                    (SELECT COUNT(*) FROM nodes n WHERE n.session_id = s.id AND n.kind = 'message') AS msg_cnt,
                    (SELECT COUNT(DISTINCT COALESCE(n.branch_name, 'main')) FROM nodes n WHERE n.session_id = s.id) AS br_cnt,
                    (SELECT COALESCE(SUM(u.cost_usd), 0.0) FROM usage_events u WHERE u.session_id = s.id) AS cost_sum
             FROM sessions s
             ORDER BY s.updated_ms DESC
             LIMIT ?1",
        )?;

        let all = stmt
            .query_map(params![(limit.max(1) * 4) as i64], |r| {
                Ok(SessionSummary {
                    session_id: r.get(0)?,
                    title: r.get(1)?,
                    cwd: r.get(2)?,
                    created_ms: r.get::<_, i64>(3)? as u64,
                    updated_ms: r.get::<_, i64>(4)? as u64,
                    model: Some(r.get::<_, String>(5)?),
                    message_count: r.get::<_, i64>(6)? as usize,
                    branch_count: (r.get::<_, i64>(7)? as usize).max(1),
                    total_cost_usd: r.get(8)?,
                })
            })?
            .filter_map(|r| r.ok())
            .filter(|s| {
                if let Some(cwd) = cwd_filter
                    && !cwd.is_empty()
                    && s.cwd != cwd
                {
                    return false;
                }
                if let Some(ref ids) = matched_ids {
                    let title_hit = query
                        .map(|q| s.title.to_ascii_lowercase().contains(&q.to_ascii_lowercase()))
                        .unwrap_or(false);
                    if !title_hit && !ids.contains(&s.session_id) {
                        return false;
                    }
                }
                true
            })
            .take(limit.max(1))
            .collect();
        Ok(all)
    }

    /// Appends a node to the active head (or specified parent) and advances `active_head_node_id`.
    #[allow(clippy::too_many_arguments)]
    pub fn append_node(
        &self,
        session_id: &str,
        parent_override: Option<Option<String>>,
        branch_name: Option<String>,
        turn_idx: usize,
        kind: &str,
        role: &str,
        payload: &Value,
        snapshot_oid: Option<String>,
        preview: &str,
    ) -> Result<SessionNode> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;

        let parent_id = match parent_override {
            Some(p) => p,
            None => tx
                .query_row(
                    "SELECT active_head_node_id FROM sessions WHERE id = ?1",
                    params![session_id],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten(),
        };

        let now = now_ms();
        let node = SessionNode {
            id: Uuid::new_v4().to_string(),
            session_id: session_id.to_string(),
            parent_id,
            branch_name,
            turn_idx,
            kind: kind.to_string(),
            role: role.to_string(),
            payload: payload.clone(),
            snapshot_oid,
            preview: preview.chars().take(240).collect(),
            created_ms: now,
        };

        tx.execute(
            "INSERT INTO nodes (id, session_id, parent_id, branch_name, turn_idx, kind, role, payload_json, snapshot_oid, preview, created_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                node.id,
                node.session_id,
                node.parent_id,
                node.branch_name,
                node.turn_idx as i64,
                node.kind,
                node.role,
                node.payload.to_string(),
                node.snapshot_oid,
                node.preview,
                node.created_ms as i64,
            ],
        )?;

        tx.execute(
            "UPDATE sessions SET active_head_node_id = ?1, updated_ms = ?2 WHERE id = ?3",
            params![node.id, now as i64, session_id],
        )?;

        if !node.preview.is_empty() {
            tx.execute(
                "INSERT INTO nodes_fts (node_id, session_id, content) VALUES (?1, ?2, ?3)",
                params![node.id, session_id, node.preview],
            )?;
        }

        tx.commit()?;
        Ok(node)
    }

    pub fn append_message(
        &self,
        session_id: &str,
        turn_idx: usize,
        msg: &LlmMessage,
        snapshot_oid: Option<String>,
    ) -> Result<SessionNode> {
        let role = match msg.role {
            MessageRole::System => "system",
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
            MessageRole::Tool => "tool",
        };
        let payload = serde_json::to_value(msg)?;
        let preview = msg.text_concat();
        self.append_node(
            session_id,
            None,
            None,
            turn_idx,
            "message",
            role,
            &payload,
            snapshot_oid,
            &preview,
        )
    }

    pub fn all_nodes(&self, session_id: &str) -> Result<Vec<SessionNode>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, session_id, parent_id, branch_name, turn_idx, kind, role, payload_json, snapshot_oid, preview, created_ms
             FROM nodes WHERE session_id = ?1 ORDER BY created_ms ASC",
        )?;
        let rows = stmt
            .query_map(params![session_id], |r| {
                let pstr: String = r.get(7)?;
                Ok(SessionNode {
                    id: r.get(0)?,
                    session_id: r.get(1)?,
                    parent_id: r.get(2)?,
                    branch_name: r.get(3)?,
                    turn_idx: r.get::<_, i64>(4)? as usize,
                    kind: r.get(5)?,
                    role: r.get(6)?,
                    payload: serde_json::from_str(&pstr).unwrap_or(Value::Null),
                    snapshot_oid: r.get(8)?,
                    preview: r.get(9)?,
                    created_ms: r.get::<_, i64>(10)? as u64,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Walks from `active_head_node_id` back to root and reverses, yielding the active branch lineage.
    pub fn active_lineage(&self, session_id: &str) -> Result<Vec<SessionNode>> {
        let Some(sess) = self.get_session(session_id)? else {
            return Ok(Vec::new());
        };
        let Some(head) = sess.active_head_node_id else {
            return Ok(Vec::new());
        };
        let nodes = self.all_nodes(session_id)?;
        let by_id: HashMap<String, SessionNode> =
            nodes.into_iter().map(|n| (n.id.clone(), n)).collect();

        let mut lineage = Vec::new();
        let mut cursor = Some(head);
        let mut visited = HashSet::new();
        while let Some(id) = cursor {
            if !visited.insert(id.clone()) {
                break;
            }
            if let Some(node) = by_id.get(&id) {
                cursor = node.parent_id.clone();
                lineage.push(node.clone());
            } else {
                break;
            }
        }
        lineage.reverse();
        Ok(lineage)
    }

    /// Extracts LLM messages along the active branch, starting after the latest compaction node if present.
    pub fn active_messages_for_llm(&self, session_id: &str) -> Result<Vec<LlmMessage>> {
        let lineage = self.active_lineage(session_id)?;
        let last_compaction = lineage.iter().rposition(|n| n.kind == "compaction");
        let start = last_compaction.unwrap_or(0);
        let mut out = Vec::new();
        for node in &lineage[start..] {
            if node.kind == "compaction" {
                if let Some(summary) = node.payload.get("summary").and_then(|v| v.as_str()) {
                    out.push(LlmMessage::user_text(format!(
                        "<compacted-conversation-summary>\n{summary}\n</compacted-conversation-summary>"
                    )));
                }
            } else if node.kind == "message"
                && let Ok(msg) = serde_json::from_value::<LlmMessage>(node.payload.clone())
            {
                out.push(msg);
            }
        }
        Ok(out)
    }

    /// Returns a tree overview suitable for `/tree` and `_emu/tree/list`.
    pub fn tree_summary(&self, session_id: &str) -> Result<Vec<TreeNodeSummary>> {
        let active_ids: HashSet<String> = self
            .active_lineage(session_id)?
            .into_iter()
            .map(|n| n.id)
            .collect();
        let nodes = self.all_nodes(session_id)?;
        Ok(nodes
            .into_iter()
            .map(|n| TreeNodeSummary {
                is_active: active_ids.contains(&n.id),
                node_id: n.id,
                parent_id: n.parent_id,
                branch_name: n.branch_name,
                turn_idx: n.turn_idx,
                kind: n.kind,
                preview: n.preview,
                created_ms: n.created_ms,
            })
            .collect())
    }

    /// Moves the session's active head to any prior node in the tree (`/tree` checkout).
    pub fn checkout_node(&self, session_id: &str, node_id: &str) -> Result<()> {
        let conn = self.conn.lock();
        let exists: Option<String> = conn
            .query_row(
                "SELECT id FROM nodes WHERE id = ?1 AND session_id = ?2",
                params![node_id, session_id],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            anyhow::bail!("node `{node_id}` not found in session `{session_id}`");
        }
        conn.execute(
            "UPDATE sessions SET active_head_node_id = ?1, updated_ms = ?2 WHERE id = ?3",
            params![node_id, now_ms() as i64, session_id],
        )?;
        Ok(())
    }

    /// Forks a session (at `node_id` or current head) into a new independent session (`/fork` / `/btw`).
    pub fn fork_session(
        &self,
        source_session_id: &str,
        at_node_id: Option<&str>,
        branch_name: Option<&str>,
    ) -> Result<SessionRecord> {
        let src = self
            .get_session(source_session_id)?
            .with_context(|| format!("session `{source_session_id}` not found"))?;
        let all = self.all_nodes(source_session_id)?;
        let by_id: HashMap<String, SessionNode> =
            all.into_iter().map(|n| (n.id.clone(), n)).collect();

        let target_head = at_node_id
            .map(ToString::to_string)
            .or(src.active_head_node_id.clone());

        let mut lineage = Vec::new();
        let mut cursor = target_head;
        let mut seen = HashSet::new();
        while let Some(id) = cursor {
            if !seen.insert(id.clone()) {
                break;
            }
            if let Some(node) = by_id.get(&id) {
                cursor = node.parent_id.clone();
                lineage.push(node.clone());
            } else {
                break;
            }
        }
        lineage.reverse();

        let title = match branch_name {
            Some(b) if !b.trim().is_empty() => format!("{} ({})", src.title, b.trim()),
            _ => format!("{} (fork)", src.title),
        };
        let forked = self.create_session(None, title, src.cwd, src.repo_root, src.default_model)?;

        let mut prev_id: Option<String> = None;
        for node in lineage {
            let inserted = self.append_node(
                &forked.id,
                Some(prev_id.clone()),
                branch_name.map(ToString::to_string).or(node.branch_name),
                node.turn_idx,
                &node.kind,
                &node.role,
                &node.payload,
                node.snapshot_oid,
                &node.preview,
            )?;
            prev_id = Some(inserted.id);
        }

        self.get_session(&forked.id)?
            .context("forked session vanished")
    }

    pub fn record_usage(&self, rec: &UsageEventRecord) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT OR REPLACE INTO usage_events
             (id, session_id, node_id, day_epoch, created_ms, project_key, project_label, provider, model, role, harness,
              input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens, total_tokens, cost_usd)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
            params![
                rec.id,
                rec.session_id,
                rec.node_id,
                rec.day_epoch,
                rec.created_ms as i64,
                rec.project_key,
                rec.project_label,
                rec.provider,
                rec.model,
                rec.role,
                rec.harness,
                rec.input_tokens as i64,
                rec.output_tokens as i64,
                rec.cache_read_tokens as i64,
                rec.cache_write_tokens as i64,
                rec.reasoning_tokens as i64,
                rec.total_tokens as i64,
                rec.cost_usd,
            ],
        )?;
        Ok(())
    }

    pub fn query_all_usage(&self) -> Result<Vec<UsageEventRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, session_id, node_id, day_epoch, created_ms, project_key, project_label,
                    provider, model, role, harness, input_tokens, output_tokens, cache_read_tokens,
                    cache_write_tokens, reasoning_tokens, total_tokens, cost_usd
             FROM usage_events ORDER BY created_ms ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(UsageEventRecord {
                    id: r.get(0)?,
                    session_id: r.get(1)?,
                    node_id: r.get(2)?,
                    day_epoch: r.get(3)?,
                    created_ms: r.get::<_, i64>(4)? as u64,
                    project_key: r.get(5)?,
                    project_label: r.get(6)?,
                    provider: r.get(7)?,
                    model: r.get(8)?,
                    role: r.get(9)?,
                    harness: r.get(10)?,
                    input_tokens: r.get::<_, i64>(11)? as u64,
                    output_tokens: r.get::<_, i64>(12)? as u64,
                    cache_read_tokens: r.get::<_, i64>(13)? as u64,
                    cache_write_tokens: r.get::<_, i64>(14)? as u64,
                    reasoning_tokens: r.get::<_, i64>(15)? as u64,
                    total_tokens: r.get::<_, i64>(16)? as u64,
                    cost_usd: r.get(17)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Idempotent crash recovery (`make-operations-idempotent`):
    /// Marks any stale `running` subagents as `failed` and removes dangling `turn_in_progress` sentinels.
    pub fn recover_interrupted_turns(&self) -> Result<usize> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let sub_fixed = tx.execute(
            "UPDATE subagents SET status = 'failed', finished_ms = ?1 WHERE status IN ('queued', 'running')",
            params![now_ms() as i64],
        )?;
        // Rewind any session whose active_head points to a `turn_in_progress` sentinel
        let stale: Vec<(String, String, Option<String>)> = {
            let mut stmt = tx.prepare(
                "SELECT s.id, n.id, n.parent_id FROM sessions s
                 JOIN nodes n ON s.active_head_node_id = n.id
                 WHERE n.kind = 'turn_in_progress'",
            )?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .filter_map(|r| r.ok())
                .collect()
        };
        for (sid, nid, parent) in &stale {
            tx.execute(
                "UPDATE sessions SET active_head_node_id = ?1 WHERE id = ?2",
                params![parent, sid],
            )?;
            tx.execute("DELETE FROM nodes WHERE id = ?1", params![nid])?;
        }
        tx.commit()?;
        Ok(sub_fixed + stale.len())
    }

    /// Lossless JSONL export of a session tree (`emu session export`).
    pub fn export_jsonl(&self, session_id: &str) -> Result<String> {
        let sess = self
            .get_session(session_id)?
            .with_context(|| format!("session `{session_id}` not found"))?;
        let nodes = self.all_nodes(session_id)?;
        let mut out = String::new();
        out.push_str(&serde_json::to_string(&serde_json::json!({
            "type": "emu_session",
            "version": 1,
            "session": sess,
        }))?);
        out.push('\n');
        for n in nodes {
            out.push_str(&serde_json::to_string(&serde_json::json!({
                "type": "emu_node",
                "node": n,
            }))?);
            out.push('\n');
        }
        Ok(out)
    }

    /// Imports an `emu`, `omp`, or `pi` JSONL transcript cleanly into SQLite WAL.
    pub fn import_jsonl(&self, raw: &str, fallback_cwd: &str) -> Result<SessionRecord> {
        let mut title = "Imported session".to_string();
        let mut cwd = fallback_cwd.to_string();
        let mut model = "anthropic/claude-sonnet-4-5".to_string();
        let mut imported_nodes: Vec<(String, String, Value, String)> = Vec::new();

        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            match val.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                "emu_session" | "session" => {
                    if let Some(s) = val.get("session") {
                        if let Some(t) = s.get("title").and_then(|v| v.as_str()) {
                            title = t.to_string();
                        }
                        if let Some(c) = s.get("cwd").and_then(|v| v.as_str()) {
                            cwd = c.to_string();
                        }
                        if let Some(m) = s.get("default_model").and_then(|v| v.as_str()) {
                            model = m.to_string();
                        }
                    } else if let Some(c) = val.get("cwd").and_then(|v| v.as_str()) {
                        cwd = c.to_string();
                    }
                }
                "emu_node" => {
                    if let Some(n) = val.get("node") {
                        let kind = n
                            .get("kind")
                            .and_then(|v| v.as_str())
                            .unwrap_or("message")
                            .to_string();
                        let role = n
                            .get("role")
                            .and_then(|v| v.as_str())
                            .unwrap_or("user")
                            .to_string();
                        let payload = n.get("payload").cloned().unwrap_or(Value::Null);
                        let preview = n
                            .get("preview")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        imported_nodes.push((kind, role, payload, preview));
                    }
                }
                "message" => {
                    // Legacy `omp` / `pi` JSONL message row
                    if let Some(m) = val.get("message") {
                        let role = m.get("role").and_then(|v| v.as_str()).unwrap_or("user");
                        let text = extract_legacy_text(m.get("content"));
                        if !text.is_empty() {
                            let llm_msg = if role == "assistant" {
                                LlmMessage::assistant_text(text.clone())
                            } else {
                                LlmMessage::user_text(text.clone())
                            };
                            imported_nodes.push((
                                "message".into(),
                                role.into(),
                                serde_json::to_value(llm_msg)?,
                                text,
                            ));
                        }
                    }
                }
                _ => {}
            }
        }

        let sess = self.create_session(None, title, cwd, None, model)?;
        for (i, (kind, role, payload, preview)) in imported_nodes.into_iter().enumerate() {
            self.append_node(&sess.id, None, None, i, &kind, &role, &payload, None, &preview)?;
        }
        self.get_session(&sess.id)?
            .context("imported session vanished")
    }
}

fn extract_legacy_text(content: Option<&Value>) -> String {
    let Some(c) = content else {
        return String::new();
    };
    if let Some(s) = c.as_str() {
        return s.to_string();
    }
    if let Some(arr) = c.as_array() {
        return arr
            .iter()
            .filter_map(|p| p.get("text").and_then(|v| v.as_str()))
            .collect::<Vec<_>>()
            .join("\n");
    }
    String::new()
}

fn sanitize_fts_query(q: &str) -> String {
    q.split_whitespace()
        .map(|tok| format!("\"{}\"*", tok.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

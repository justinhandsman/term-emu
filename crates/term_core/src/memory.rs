use crate::agent::{McpConfigScope, McpServerEntry, McpTransport};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

pub const MEMORY_MCP_SERVER_NAME: &str = "termemu-memory";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryDocumentKind {
    Summary,
    LongTerm,
    Raw,
    Skill,
    Rollout,
    Global,
}

impl MemoryDocumentKind {
    pub fn label(self) -> &'static str {
        match self {
            MemoryDocumentKind::Summary => "Summary",
            MemoryDocumentKind::LongTerm => "Memory",
            MemoryDocumentKind::Raw => "Raw Notes",
            MemoryDocumentKind::Skill => "Skill",
            MemoryDocumentKind::Rollout => "Rollout",
            MemoryDocumentKind::Global => "Global",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryDocument {
    /// Relative key inside the workspace memory directory (e.g. `memory_summary.md`, `MEMORY.md`, `skills/foo/SKILL.md`).
    pub key: String,
    pub title: String,
    pub kind: MemoryDocumentKind,
    pub path: PathBuf,
    pub content: String,
    pub bytes: usize,
    pub updated_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceMemorySet {
    pub workspace_slug: String,
    pub root_dir: PathBuf,
    pub documents: Vec<MemoryDocument>,
}

/// Encodes a workspace path into OMP's exact canonical memory directory slug:
/// `/Users/foo/Projects/bar` → `--Users-foo-Projects-bar--`.
pub fn encode_omp_workspace_slug(cwd: &Path) -> String {
    let canonical = fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let raw = canonical.to_string_lossy();
    let trimmed = raw.trim_matches('/');
    let replaced = trimmed.replace(['/', '\\', ':'], "-");
    format!("--{replaced}--")
}

/// Returns OMP's base memories root (`~/.omp/agent/memories`).
pub fn resolve_omp_memories_root() -> Option<PathBuf> {
    if let Ok(raw) = std::env::var("OMP_AGENT_DIR") {
        let t = raw.trim();
        if !t.is_empty() {
            return Some(PathBuf::from(t).join("memories"));
        }
    }
    dirs::home_dir().map(|h| h.join(".omp").join("agent").join("memories"))
}

/// Returns the shared global cross-project memory file (`~/.omp/agent/memories/GLOBAL.md`).
pub fn resolve_global_memory_path() -> Option<PathBuf> {
    resolve_omp_memories_root().map(|r| r.join("GLOBAL.md"))
}

/// Returns the OMP workspace memory directory for `cwd` (`~/.omp/agent/memories/--<slug>--`).
pub fn resolve_workspace_memory_dir(cwd: &Path) -> Option<PathBuf> {
    let root = resolve_omp_memories_root()?;
    Some(root.join(encode_omp_workspace_slug(cwd)))
}

/// Loads all OMP memory documents for `cwd` (plus global shared `GLOBAL.md` if present).
pub fn load_workspace_memories(cwd: &Path) -> WorkspaceMemorySet {
    let slug = encode_omp_workspace_slug(cwd);
    let root_dir = resolve_workspace_memory_dir(cwd)
        .unwrap_or_else(|| cwd.join(".omp-memory"));
    load_memories_from_dir(&root_dir, &slug, resolve_global_memory_path().as_deref())
}

pub fn load_memories_from_dir(
    root_dir: &Path,
    slug: &str,
    global_path: Option<&Path>,
) -> WorkspaceMemorySet {
    let mut docs = Vec::new();

    // 1. Primary OMP workspace files in priority order
    let primary: &[(&str, &str, MemoryDocumentKind)] = &[
        ("memory_summary.md", "Memory Summary", MemoryDocumentKind::Summary),
        ("MEMORY.md", "Project Memory", MemoryDocumentKind::LongTerm),
        ("raw_memories.md", "Raw Memories", MemoryDocumentKind::Raw),
    ];
    for &(rel, title, kind) in primary {
        let p = root_dir.join(rel);
        if p.is_file()
            && let Some(doc) = read_memory_doc(&p, rel.to_string(), title.to_string(), kind)
        {
            docs.push(doc);
        }
    }

    // 2. Global shared memory across all projects & agents
    if let Some(gp) = global_path
        && gp.is_file()
        && let Some(doc) = read_memory_doc(
            gp,
            "GLOBAL.md".to_string(),
            "Global Shared Memory".to_string(),
            MemoryDocumentKind::Global,
        )
    {
        docs.push(doc);
    }

    // 3. Learned skills under `skills/<name>/SKILL.md`
    let skills_dir = root_dir.join("skills");
    if let Ok(entries) = fs::read_dir(&skills_dir) {
        let mut skill_docs = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let skill_file = path.join("SKILL.md");
                if skill_file.is_file() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let key = format!("skills/{name}/SKILL.md");
                    if let Some(doc) = read_memory_doc(
                        &skill_file,
                        key,
                        format!("Skill: {name}"),
                        MemoryDocumentKind::Skill,
                    ) {
                        skill_docs.push(doc);
                    }
                }
            }
        }
        skill_docs.sort_by(|a, b| a.key.cmp(&b.key));
        docs.extend(skill_docs);
    }

    // 4. Extra top-level markdown notes inside the workspace memory directory
    if let Ok(entries) = fs::read_dir(root_dir) {
        let mut extras = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !fname.ends_with(".md")
                || matches!(fname, "memory_summary.md" | "MEMORY.md" | "raw_memories.md")
            {
                continue;
            }
            let title = fname.trim_end_matches(".md").replace(['_', '-'], " ");
            if let Some(doc) =
                read_memory_doc(&path, fname.to_string(), title, MemoryDocumentKind::LongTerm)
            {
                extras.push(doc);
            }
        }
        extras.sort_by(|a, b| a.key.cmp(&b.key));
        docs.extend(extras);
    }

    WorkspaceMemorySet {
        workspace_slug: slug.to_string(),
        root_dir: root_dir.to_path_buf(),
        documents: docs,
    }
}

fn read_memory_doc(
    path: &Path,
    key: String,
    title: String,
    kind: MemoryDocumentKind,
) -> Option<MemoryDocument> {
    let content = fs::read_to_string(path).ok()?;
    let updated_secs = fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let bytes = content.len();
    Some(MemoryDocument {
        key,
        title,
        kind,
        path: path.to_path_buf(),
        content,
        bytes,
        updated_secs,
    })
}

/// Lists all workspace slugs stored in `~/.omp/agent/memories`.
pub fn list_omp_memory_workspaces() -> Vec<(String, PathBuf)> {
    let Some(root) = resolve_omp_memories_root() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("--") && name.ends_with("--") {
                out.push((name, path));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Writes or creates a memory document cleanly inside the OMP workspace memory directory
/// (or `GLOBAL.md` when `key == "GLOBAL.md"`), so OMP and all other agents immediately see it.
pub fn write_memory_document(cwd: &Path, key: &str, content: &str) -> Result<PathBuf> {
    let clean_key = sanitize_memory_key(key)?;
    let target = if clean_key == "GLOBAL.md" {
        resolve_global_memory_path()
            .ok_or_else(|| anyhow::anyhow!("unable to resolve global memory path"))?
    } else {
        let dir = resolve_workspace_memory_dir(cwd)
            .ok_or_else(|| anyhow::anyhow!("unable to resolve workspace memory directory"))?;
        dir.join(&clean_key)
    };
    write_memory_file_at(&target, content)?;
    Ok(target)
}

pub fn write_memory_file_at(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create memory dir {}", parent.display()))?;
    }
    fs::write(path, content)
        .with_context(|| format!("failed to write memory file {}", path.display()))?;
    Ok(())
}

/// Appends a timestamped bullet note into `MEMORY.md` (and creates `memory_summary.md` if absent)
/// so learnings written by Claude Code, Codex, Antigravity, or Pi immediately land in OMP's memory.
pub fn append_shared_memory_note(cwd: &Path, heading: &str, note: &str) -> Result<PathBuf> {
    let dir = resolve_workspace_memory_dir(cwd)
        .ok_or_else(|| anyhow::anyhow!("unable to resolve workspace memory directory"))?;
    append_memory_note_in_dir(&dir, heading, note)
}

pub fn append_memory_note_in_dir(dir: &Path, heading: &str, note: &str) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let mem_path = dir.join("MEMORY.md");
    let mut existing = fs::read_to_string(&mem_path).unwrap_or_default();
    if !existing.is_empty() && !existing.ends_with('\n') {
        existing.push('\n');
    }
    let clean_head = heading.trim();
    if !clean_head.is_empty() {
        existing.push_str(&format!("\n## {clean_head}\n"));
    }
    existing.push_str(note.trim());
    existing.push('\n');
    fs::write(&mem_path, &existing)?;

    // Keep `memory_summary.md` seeded if it doesn't exist yet
    let summary_path = dir.join("memory_summary.md");
    if !summary_path.exists() {
        let snippet: String = existing.chars().take(1800).collect();
        let _ = fs::write(&summary_path, snippet);
    }
    Ok(mem_path)
}

pub fn delete_memory_document(path: &Path) -> Result<()> {
    if path.is_file() {
        fs::remove_file(path)
            .with_context(|| format!("failed to delete memory file {}", path.display()))?;
    }
    Ok(())
}

fn sanitize_memory_key(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_start_matches('/');
    if trimmed.is_empty() || trimmed.contains("..") || trimmed.contains('\\') {
        anyhow::bail!("invalid memory document key '{raw}'");
    }
    if trimmed.ends_with(".md") {
        Ok(trimmed.to_string())
    } else {
        Ok(format!("{trimmed}.md"))
    }
}

/// Formats a compact shared-memory context block from OMP's workspace `memory_summary.md`
/// and `GLOBAL.md` so non-OMP agents (Claude Code, Antigravity, Codex, Pi) automatically
/// inherit the exact same persistent memory as OMP.
pub fn build_shared_memory_prompt_block(cwd: &Path, max_chars: usize) -> Option<String> {
    let set = load_workspace_memories(cwd);
    build_shared_memory_prompt_from_set(&set, max_chars)
}

pub fn build_shared_memory_prompt_from_set(
    set: &WorkspaceMemorySet,
    max_chars: usize,
) -> Option<String> {
    let mut sections = Vec::new();
    let mut budget = max_chars.max(400);

    // Priority: memory_summary.md -> GLOBAL.md -> MEMORY.md (if no summary)
    let has_summary = set
        .documents
        .iter()
        .any(|d| d.kind == MemoryDocumentKind::Summary && !d.content.trim().is_empty());

    for doc in &set.documents {
        let include = match doc.kind {
            MemoryDocumentKind::Summary => true,
            MemoryDocumentKind::Global => true,
            MemoryDocumentKind::LongTerm if !has_summary && doc.key == "MEMORY.md" => true,
            _ => false,
        };
        if !include || doc.content.trim().is_empty() || budget == 0 {
            continue;
        }
        let body: String = doc.content.trim().chars().take(budget).collect();
        budget = budget.saturating_sub(body.len());
        sections.push(format!("### {} ({})\n{}", doc.title, doc.key, body));
    }

    if sections.is_empty() {
        return None;
    }

    Some(format!(
        "Shared OMP Workspace Memory (synced across OMP, Claude Code, Antigravity, Codex, Pi — update via `termemu-memory` MCP tools):\n{}",
        sections.join("\n\n")
    ))
}

/// Builds the built-in `termemu-memory` stdio MCP server entry that launches
/// `term-emu memory-mcp --cwd <cwd>` so every agent reads/writes the shared OMP memory.
pub fn build_builtin_memory_mcp_server(cwd: &Path) -> Option<McpServerEntry> {
    let exe = std::env::current_exe().ok()?;
    Some(McpServerEntry {
        name: MEMORY_MCP_SERVER_NAME.to_string(),
        source: "TermEmu Shared OMP Memory".to_string(),
        scope: McpConfigScope::Custom,
        transport: McpTransport::Stdio {
            command: exe.to_string_lossy().into_owned(),
            args: vec![
                "memory-mcp".to_string(),
                "--cwd".to_string(),
                cwd.to_string_lossy().into_owned(),
            ],
        },
        enabled: true,
    })
}

pub fn memory_mcp_tools_manifest() -> Value {
    json!([
        {
            "name": "memory_list",
            "description": "List all shared OMP memory documents (memory_summary.md, MEMORY.md, GLOBAL.md, skills) for the current workspace.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "memory_read",
            "description": "Read a shared OMP memory document by key (default: 'memory_summary.md', or 'MEMORY.md', 'GLOBAL.md', 'skills/<name>/SKILL.md').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "Document key (e.g. memory_summary.md, MEMORY.md, GLOBAL.md)" }
                }
            }
        },
        {
            "name": "memory_append",
            "description": "Append a durable learning or project fact into the shared OMP MEMORY.md so all agents (OMP, Claude Code, Codex, Antigravity, Pi) share it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "heading": { "type": "string", "description": "Short section heading" },
                    "note": { "type": "string", "description": "Concise markdown content to persist" }
                },
                "required": ["note"]
            }
        },
        {
            "name": "memory_write",
            "description": "Write or update a named shared OMP memory document (e.g. MEMORY.md, memory_summary.md, GLOBAL.md, or skills/<name>/SKILL.md).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["key", "content"]
            }
        },
        {
            "name": "memory_search",
            "description": "Search across all shared OMP memory documents for a keyword or phrase.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string" }
                },
                "required": ["query"]
            }
        }
    ])
}

/// Runs the built-in MCP JSON-RPC 2.0 stdio server (`term-emu memory-mcp --cwd <DIR>`).
pub fn run_memory_mcp_stdio(cwd: PathBuf) {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();

    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(req_id) = msg.get("id").cloned() else {
            continue;
        };
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

        let reply = match method {
            "initialize" => {
                let proto = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or("2024-11-05");
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "protocolVersion": proto,
                        "capabilities": { "tools": { "listChanged": false } },
                        "serverInfo": {
                            "name": MEMORY_MCP_SERVER_NAME,
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }
                })
            }
            "ping" => json!({ "jsonrpc": "2.0", "id": req_id, "result": {} }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": { "tools": memory_mcp_tools_manifest() }
            }),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let (text, is_err) = execute_memory_mcp_tool(&cwd, name, &args);
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "content": [{ "type": "text", "text": text }],
                        "isError": is_err
                    }
                })
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32601, "message": format!("Method not found: {method}") }
            }),
        };

        if let Ok(encoded) = serde_json::to_string(&reply) {
            let _ = writeln!(stdout, "{encoded}");
            let _ = stdout.flush();
        }
    }
}

fn execute_memory_mcp_tool(cwd: &Path, name: &str, args: &Value) -> (String, bool) {
    match name {
        "memory_list" => {
            let set = load_workspace_memories(cwd);
            let items: Vec<Value> = set
                .documents
                .iter()
                .map(|d| {
                    json!({
                        "key": d.key,
                        "title": d.title,
                        "kind": d.kind.label(),
                        "bytes": d.bytes,
                        "path": d.path.display().to_string(),
                    })
                })
                .collect();
            (
                serde_json::to_string_pretty(&json!({
                    "workspace": set.workspace_slug,
                    "root": set.root_dir.display().to_string(),
                    "documents": items
                }))
                .unwrap_or_default(),
                false,
            )
        }
        "memory_read" => {
            let key = args
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or("memory_summary.md");
            let set = load_workspace_memories(cwd);
            if let Some(doc) = set.documents.iter().find(|d| d.key == key) {
                (doc.content.clone(), false)
            } else {
                (format!("Memory document '{key}' not found"), true)
            }
        }
        "memory_append" => {
            let heading = args.get("heading").and_then(Value::as_str).unwrap_or("");
            let note = args.get("note").and_then(Value::as_str).unwrap_or("");
            if note.trim().is_empty() {
                return ("missing required argument 'note'".to_string(), true);
            }
            match append_shared_memory_note(cwd, heading, note) {
                Ok(path) => (format!("Saved to shared OMP memory: {}", path.display()), false),
                Err(e) => (e.to_string(), true),
            }
        }
        "memory_write" => {
            let key = args.get("key").and_then(Value::as_str).unwrap_or("");
            let content = args.get("content").and_then(Value::as_str).unwrap_or("");
            match write_memory_document(cwd, key, content) {
                Ok(path) => (format!("Updated shared OMP memory: {}", path.display()), false),
                Err(e) => (e.to_string(), true),
            }
        }
        "memory_search" => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if query.is_empty() {
                return ("missing required argument 'query'".to_string(), true);
            }
            let set = load_workspace_memories(cwd);
            let mut hits = Vec::new();
            for doc in &set.documents {
                for (ln, line) in doc.content.lines().enumerate() {
                    if line.to_ascii_lowercase().contains(&query) {
                        hits.push(format!("{}:{}: {}", doc.key, ln + 1, line.trim()));
                        if hits.len() >= 40 {
                            break;
                        }
                    }
                }
            }
            if hits.is_empty() {
                (format!("No matches for '{query}'"), false)
            } else {
                (hits.join("\n"), false)
            }
        }
        other => (format!("unknown memory tool '{other}'"), true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_omp_workspace_slug_format() {
        let p = Path::new("/tmp/term-emu-test-slug-nonexistent");
        assert_eq!(
            encode_omp_workspace_slug(p),
            "--tmp-term-emu-test-slug-nonexistent--"
        );
    }

    #[test]
    fn appends_loads_and_builds_shared_memory_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let mem_dir = dir.path().join("--demo--");
        append_memory_note_in_dir(&mem_dir, "Build Rules", "- Always run cargo check").unwrap();

        let set = load_memories_from_dir(&mem_dir, "--demo--", None);
        assert!(set.documents.iter().any(|d| d.key == "MEMORY.md"));
        assert!(set.documents.iter().any(|d| d.key == "memory_summary.md"));

        let prompt = build_shared_memory_prompt_from_set(&set, 2000).unwrap();
        assert!(prompt.contains("Always run cargo check"));
        assert!(prompt.contains("Shared OMP Workspace Memory"));
    }
}

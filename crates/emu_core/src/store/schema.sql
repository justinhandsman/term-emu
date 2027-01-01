CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    cwd TEXT NOT NULL,
    repo_root TEXT,
    active_head_node_id TEXT,
    default_model TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}'
);

CREATE TABLE IF NOT EXISTS nodes (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    parent_id TEXT,
    branch_name TEXT,
    turn_idx INTEGER NOT NULL DEFAULT 0,
    kind TEXT NOT NULL,
    role TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    snapshot_oid TEXT,
    preview TEXT NOT NULL DEFAULT '',
    created_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_nodes_session ON nodes(session_id, created_ms);
CREATE INDEX IF NOT EXISTS idx_nodes_parent ON nodes(parent_id);

CREATE TABLE IF NOT EXISTS usage_events (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    node_id TEXT,
    day_epoch INTEGER NOT NULL,
    created_ms INTEGER NOT NULL,
    project_key TEXT NOT NULL,
    project_label TEXT NOT NULL,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    role TEXT NOT NULL DEFAULT 'default',
    harness TEXT NOT NULL DEFAULT 'emu',
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    cache_read_tokens INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens INTEGER NOT NULL DEFAULT 0,
    total_tokens INTEGER NOT NULL DEFAULT 0,
    cost_usd REAL NOT NULL DEFAULT 0.0
);

CREATE INDEX IF NOT EXISTS idx_usage_day ON usage_events(day_epoch);
CREATE INDEX IF NOT EXISTS idx_usage_session ON usage_events(session_id);

CREATE TABLE IF NOT EXISTS subagents (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    parent_tool_call_id TEXT,
    title TEXT NOT NULL,
    role TEXT NOT NULL,
    model TEXT NOT NULL,
    worktree_path TEXT,
    status TEXT NOT NULL,
    result_json TEXT,
    created_ms INTEGER NOT NULL,
    finished_ms INTEGER
);

CREATE VIRTUAL TABLE IF NOT EXISTS nodes_fts USING fts5(
    node_id UNINDEXED,
    session_id UNINDEXED,
    content
);

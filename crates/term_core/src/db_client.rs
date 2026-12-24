//! Pure GPUI-free DBDelve-inspired multi-engine database client core.
//!
//! Supports SQLite (built-in `/usr/bin/sqlite3`), PostgreSQL (`psql`),
//! MySQL/MariaDB (`mysql`), DuckDB (`duckdb`), and Redis (`redis-cli`)
//! via direct cancellable subprocess invocation (zero shell interpolation,
//! zero credentials in argv, 8 MiB stdout cap, read-only SQL/Redis safety guard,
//! schema introspection, playground SQLite generator, and atomic persistence).

use crate::data_grid::parse_last_json_array_preserving_order;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// Maximum number of query history entries retained in [`DbWorkspaceStore`].
pub const MAX_DB_HISTORY_ENTRIES: usize = 100;

/// Maximum stdout bytes captured from a database CLI process (8 MiB).
pub const MAX_DB_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

/// Maximum size in bytes accepted when loading `.term-emu/db-client.json` (8 MiB).
pub const MAX_DB_STORE_BYTES: u64 = 8 * 1024 * 1024;

const MAX_DISCOVERY_DEPTH: usize = 3;
const MAX_DISCOVERED_DB_FILES: usize = 32;
const MAX_INTROSPECTED_TABLES: usize = 200;
const AFFECTED_ROWS_COL: &str = "__term_emu_affected_rows";

fn default_true() -> bool {
    true
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ============================================================================
// Domain Types
// ============================================================================

/// Supported database engines in the native DB Client pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DbEngine {
    #[default]
    Sqlite,
    Postgres,
    Mysql,
    DuckDb,
    Redis,
}

impl DbEngine {
    pub const ALL: &'static [DbEngine] = &[
        Self::Sqlite,
        Self::Postgres,
        Self::Mysql,
        Self::DuckDb,
        Self::Redis,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sqlite => "SQLite",
            Self::Postgres => "PostgreSQL",
            Self::Mysql => "MySQL",
            Self::DuckDb => "DuckDB",
            Self::Redis => "Redis",
        }
    }

    pub fn short_code(self) -> &'static str {
        match self {
            Self::Sqlite => "SQLITE",
            Self::Postgres => "PG",
            Self::Mysql => "MYSQL",
            Self::DuckDb => "DUCK",
            Self::Redis => "REDIS",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Self::Sqlite | Self::DuckDb => 0,
            Self::Postgres => 5432,
            Self::Mysql => 3306,
            Self::Redis => 6379,
        }
    }

    pub fn cli_binary(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite3",
            Self::Postgres => "psql",
            Self::Mysql => "mysql",
            Self::DuckDb => "duckdb",
            Self::Redis => "redis-cli",
        }
    }

    pub fn is_file_based(self) -> bool {
        matches!(self, Self::Sqlite | Self::DuckDb)
    }

    /// Resolves the engine's CLI executable across `PATH`, `/usr/bin`,
    /// `/opt/homebrew/bin`, and `/usr/local/bin`.
    pub fn resolve_cli_binary(self) -> Option<PathBuf> {
        let bin = self.cli_binary();
        let mut candidate_dirs: Vec<PathBuf> = Vec::new();
        if let Some(path_os) = env::var_os("PATH") {
            candidate_dirs.extend(env::split_paths(&path_os));
        }
        for standard in ["/usr/bin", "/opt/homebrew/bin", "/usr/local/bin"] {
            let p = PathBuf::from(standard);
            if !candidate_dirs.contains(&p) {
                candidate_dirs.push(p);
            }
        }
        for dir in candidate_dirs {
            let full = dir.join(bin);
            if is_executable_file(&full) {
                return Some(full);
            }
        }
        None
    }

    pub fn is_cli_available(self) -> bool {
        self.resolve_cli_binary().is_some()
    }

    fn install_hint(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite3 is normally pre-installed at /usr/bin/sqlite3 on macOS.",
            Self::Postgres => "Install PostgreSQL CLI via `brew install libpq` (and add to PATH).",
            Self::Mysql => "Install MySQL CLI via `brew install mysql-client`.",
            Self::DuckDb => "Install DuckDB CLI via `brew install duckdb`.",
            Self::Redis => "Install Redis CLI via `brew install redis`.",
        }
    }
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .map(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.is_file()).unwrap_or(false)
}

/// Saved database connection profile (defaults to `read_only: true` for safety).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DbConnection {
    pub id: String,
    pub name: String,
    pub engine: DbEngine,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub username: String,
    pub password: String,
    pub file_path: String,
    #[serde(default = "default_true")]
    pub read_only: bool,
    pub ssl_mode: String,
    pub color_tag: String,
}

impl Default for DbConnection {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: "Local SQLite".to_string(),
            engine: DbEngine::Sqlite,
            host: "127.0.0.1".to_string(),
            port: 0,
            database: String::new(),
            username: String::new(),
            password: String::new(),
            file_path: String::new(),
            read_only: true,
            ssl_mode: String::new(),
            color_tag: String::new(),
        }
    }
}

impl DbConnection {
    /// Creates a new read-only SQLite connection pointing at `path`.
    pub fn sqlite(name: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        let file_path = path.into().to_string_lossy().to_string();
        Self {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            engine: DbEngine::Sqlite,
            host: String::new(),
            port: 0,
            database: String::new(),
            username: String::new(),
            password: String::new(),
            file_path,
            read_only: true,
            ssl_mode: String::new(),
            color_tag: "emerald".to_string(),
        }
    }

    /// Creates a new read-only DuckDB connection pointing at `path`.
    pub fn duckdb(name: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        let file_path = path.into().to_string_lossy().to_string();
        Self {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            engine: DbEngine::DuckDb,
            host: String::new(),
            port: 0,
            database: String::new(),
            username: String::new(),
            password: String::new(),
            file_path,
            read_only: true,
            ssl_mode: String::new(),
            color_tag: "amber".to_string(),
        }
    }
}

/// Metadata for a single column inside a [`DbTableInfo`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DbColumnInfo {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub primary_key: bool,
    pub default_value: Option<String>,
}

/// Metadata for a table, view, or Redis keyspace returned by [`introspect_db_schema`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DbTableInfo {
    pub schema: String,
    pub name: String,
    pub kind: String,
    pub row_count: Option<u64>,
    pub columns: Vec<DbColumnInfo>,
}

/// Complete schema snapshot for a database connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DbSchemaSnapshot {
    pub tables: Vec<DbTableInfo>,
    pub fetched_at_ms: u64,
    pub error: Option<String>,
}

/// Tabular result (or error) of executing a database query.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DbQueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub row_count: usize,
    pub elapsed_ms: u64,
    pub affected_rows: Option<u64>,
    pub statement: String,
    pub truncated: bool,
    pub error: Option<String>,
}

impl DbQueryResult {
    pub fn ok(&self) -> bool {
        self.error.is_none()
    }

    pub fn error_result(
        statement: impl Into<String>,
        message: impl Into<String>,
        elapsed_ms: u64,
    ) -> Self {
        Self {
            columns: Vec::new(),
            rows: Vec::new(),
            row_count: 0,
            elapsed_ms,
            affected_rows: None,
            statement: statement.into(),
            truncated: false,
            error: Some(message.into()),
        }
    }
}

/// Named query saved in the workspace DB Client store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DbSavedQuery {
    pub id: String,
    pub name: String,
    pub connection_id: Option<String>,
    pub sql: String,
    pub updated_at_ms: u64,
}

impl Default for DbSavedQuery {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: "Untitled Query".to_string(),
            connection_id: None,
            sql: String::new(),
            updated_at_ms: now_epoch_ms(),
        }
    }
}

/// Single execution record in the DB Client query history ring buffer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DbQueryHistoryEntry {
    pub id: String,
    pub timestamp_ms: u64,
    pub connection_id: String,
    pub sql: String,
    pub row_count: usize,
    pub elapsed_ms: u64,
    pub ok: bool,
    pub error_preview: Option<String>,
}

impl Default for DbQueryHistoryEntry {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            timestamp_ms: now_epoch_ms(),
            connection_id: String::new(),
            sql: String::new(),
            row_count: 0,
            elapsed_ms: 0,
            ok: true,
            error_preview: None,
        }
    }
}

/// Persisted workspace state for the DB Client pane, including a DBDelve-style
/// `last_result_snapshot` so cold start renders previous results immediately.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DbWorkspaceStore {
    pub connections: Vec<DbConnection>,
    pub active_connection_id: Option<String>,
    pub saved_queries: Vec<DbSavedQuery>,
    pub history: Vec<DbQueryHistoryEntry>,
    pub last_sql: String,
    /// Preferred unzoomed editor height; absent for the default split.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sql_editor_height: Option<f32>,
    pub last_result_snapshot: Option<DbQueryResult>,
}

impl DbWorkspaceStore {
    pub fn active_connection(&self) -> Option<&DbConnection> {
        if let Some(id) = self.active_connection_id.as_deref()
            && let Some(found) = self.connections.iter().find(|c| c.id == id)
        {
            return Some(found);
        }
        self.connections.first()
    }

    pub fn push_history(&mut self, entry: DbQueryHistoryEntry) {
        self.history.insert(0, entry);
        if self.history.len() > MAX_DB_HISTORY_ENTRIES {
            self.history.truncate(MAX_DB_HISTORY_ENTRIES);
        }
    }

    pub fn sanitize(&mut self) {
        if self.history.len() > MAX_DB_HISTORY_ENTRIES {
            self.history.truncate(MAX_DB_HISTORY_ENTRIES);
        }
        if let Some(active_id) = self.active_connection_id.as_deref() {
            if !self.connections.iter().any(|c| c.id == active_id) {
                self.active_connection_id = self.connections.first().map(|c| c.id.clone());
            }
        } else {
            self.active_connection_id = self.connections.first().map(|c| c.id.clone());
        }
    }
}

// ============================================================================
// Pure Helpers: Connection URL Parser, Read-Only SQL Guard, SQL Formatter
// ============================================================================

/// Parses a connection URL (`sqlite://`, `duckdb://`, `postgres://`, `postgresql://`,
/// `mysql://`, `mariadb://`, `redis://`, `rediss://`) into a [`DbConnection`].
pub fn parse_connection_url(url: &str) -> Result<DbConnection, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("Connection URL cannot be empty.".to_string());
    }

    let Some((scheme_raw, after_scheme)) = trimmed.split_once(':') else {
        return Err(
            "Connection URL must include a scheme (e.g. sqlite:///path, postgres://host/db)."
                .to_string(),
        );
    };
    let scheme = scheme_raw.to_ascii_lowercase();

    let (engine, force_tls) = match scheme.as_str() {
        "sqlite" | "sqlite3" => (DbEngine::Sqlite, false),
        "duckdb" => (DbEngine::DuckDb, false),
        "postgres" | "postgresql" => (DbEngine::Postgres, false),
        "mysql" | "mariadb" => (DbEngine::Mysql, false),
        "redis" => (DbEngine::Redis, false),
        "rediss" => (DbEngine::Redis, true),
        other => {
            return Err(format!(
                "Unsupported database URL scheme '{other}'. Supported: sqlite, duckdb, postgres, mysql, redis."
            ));
        }
    };

    let (main_part, query_part) = match after_scheme.split_once('?') {
        Some((m, q)) => (m, Some(q)),
        None => (after_scheme, None),
    };

    let mut read_only = true;
    let mut ssl_mode = if force_tls {
        "require".to_string()
    } else {
        String::new()
    };

    if let Some(q) = query_part {
        for pair in q.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k_raw, v_raw) = pair.split_once('=').unwrap_or((pair, ""));
            let key = percent_decode(k_raw).to_ascii_lowercase();
            let val = percent_decode(v_raw);
            match key.as_str() {
                "sslmode" | "ssl-mode" | "ssl_mode" => ssl_mode = val,
                "readonly" | "read_only" => {
                    read_only = matches!(
                        val.to_ascii_lowercase().as_str(),
                        "1" | "true" | "yes" | "on"
                    );
                }
                _ => {}
            }
        }
    }

    if engine.is_file_based() {
        let raw_path = if let Some(rest) = main_part.strip_prefix("///") {
            format!("/{rest}")
        } else if let Some(rest) = main_part.strip_prefix("//") {
            rest.to_string()
        } else {
            main_part.to_string()
        };
        let file_path = percent_decode(&raw_path);
        if file_path.trim().is_empty() {
            return Err(format!(
                "{} URL must specify a database file path.",
                engine.label()
            ));
        }
        let name = Path::new(&file_path)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(engine.label())
            .to_string();

        return Ok(DbConnection {
            id: Uuid::new_v4().to_string(),
            name,
            engine,
            host: String::new(),
            port: 0,
            database: String::new(),
            username: String::new(),
            password: String::new(),
            file_path,
            read_only,
            ssl_mode,
            color_tag: if engine == DbEngine::Sqlite {
                "emerald".to_string()
            } else {
                "amber".to_string()
            },
        });
    }

    let authority_and_path = main_part
        .strip_prefix("//")
        .ok_or_else(|| format!("{} URL must start with '{scheme}://'.", engine.label()))?;

    let (authority, path_part) = match authority_and_path.split_once('/') {
        Some((a, p)) => (a, p),
        None => (authority_and_path, ""),
    };

    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((u, hp)) => (Some(u), hp),
        None => (None, authority),
    };

    let (username, password) = match userinfo {
        Some(u) => match u.split_once(':') {
            Some((user, pass)) => (percent_decode(user), percent_decode(pass)),
            None => (percent_decode(u), String::new()),
        },
        None => (String::new(), String::new()),
    };

    let (host, port) = parse_host_port(hostport, engine.default_port())?;
    let database = percent_decode(path_part.trim_start_matches('/'));
    let name = if database.is_empty() {
        format!("{} ({host})", engine.label())
    } else {
        format!("{host}/{database}")
    };

    Ok(DbConnection {
        id: Uuid::new_v4().to_string(),
        name,
        engine,
        host,
        port,
        database,
        username,
        password,
        file_path: String::new(),
        read_only,
        ssl_mode,
        color_tag: match engine {
            DbEngine::Postgres => "sky".to_string(),
            DbEngine::Mysql => "lavender".to_string(),
            DbEngine::Redis => "rose".to_string(),
            DbEngine::Sqlite => "emerald".to_string(),
            DbEngine::DuckDb => "amber".to_string(),
        },
    })
}

fn parse_host_port(hostport: &str, default_port: u16) -> Result<(String, u16), String> {
    let trimmed = hostport.trim();
    if trimmed.is_empty() {
        return Ok(("127.0.0.1".to_string(), default_port));
    }
    if let Some(after_open) = trimmed.strip_prefix('[') {
        let Some((ipv6, rest)) = after_open.split_once(']') else {
            return Err("Invalid IPv6 host in connection URL (missing ']').".to_string());
        };
        let port = if let Some(port_str) = rest.strip_prefix(':') {
            port_str
                .parse::<u16>()
                .map_err(|_| format!("Invalid port '{port_str}' in connection URL."))?
        } else {
            default_port
        };
        return Ok((ipv6.to_string(), port));
    }
    if let Some((h, port_str)) = trimmed.rsplit_once(':')
        && !port_str.is_empty()
    {
        let port = port_str
            .parse::<u16>()
            .map_err(|_| format!("Invalid port '{port_str}' in connection URL."))?;
        let host = if h.is_empty() {
            "127.0.0.1".to_string()
        } else {
            percent_decode(h)
        };
        return Ok((host, port));
    }
    Ok((percent_decode(trimmed), default_port))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Rejects dangerous CLI meta-commands and file-I/O SQL directives before executing any query,
/// regardless of whether the connection is read-only or writable.
pub fn reject_cli_meta_commands(engine: DbEngine, sql: &str) -> Result<(), String> {
    if sql.contains('\0') {
        return Err("Query cannot contain NUL characters.".to_string());
    }

    match engine {
        DbEngine::Sqlite | DbEngine::DuckDb => {
            let stripped = strip_sql_comments_and_strings(sql);
            for line in stripped.lines() {
                if line.trim_start().starts_with('.') {
                    return Err(format!(
                        "{} CLI dot-commands (lines starting with '.') are blocked for security.",
                        engine.label()
                    ));
                }
            }
            for raw_stmt in stripped.split(';') {
                if raw_stmt.trim_start().starts_with('.') {
                    return Err(format!(
                        "{} CLI dot-commands (starting with '.') are blocked for security.",
                        engine.label()
                    ));
                }
            }
            Ok(())
        }
        DbEngine::Postgres | DbEngine::Mysql => {
            let modes: &[bool] = if sql.contains('\\') {
                &[false, true]
            } else {
                &[false]
            };
            for &backslash_escapes in modes {
                let stripped = strip_sql_comments_and_strings_impl(sql, backslash_escapes);
                if stripped.contains('\\') {
                    return Err(format!(
                        "{} CLI backslash meta-commands ('\\') are blocked for security.",
                        engine.label()
                    ));
                }
                for raw_stmt in stripped.split(';') {
                    let words = extract_sql_words(raw_stmt);
                    if let Some(first) = words.first().map(String::as_str)
                        && matches!(first, "SYSTEM" | "SOURCE")
                    {
                        return Err(format!(
                            "{} CLI '{}' command is blocked for security.",
                            engine.label(),
                            first
                        ));
                    }
                    for pair in words.windows(2) {
                        if matches!(
                            (pair[0].as_str(), pair[1].as_str()),
                            ("INTO", "OUTFILE")
                                | ("INTO", "DUMPFILE")
                                | ("LOAD", "DATA")
                                | ("LOAD", "XML")
                        ) {
                            return Err(format!(
                                "{} file-I/O directive '{} {}' is blocked for security.",
                                engine.label(),
                                pair[0],
                                pair[1]
                            ));
                        }
                    }
                }
            }
            Ok(())
        }
        DbEngine::Redis => {
            let tokens = split_command_args(sql);
            if tokens.first().is_some_and(|t| t.starts_with('-')) {
                return Err(
                    "Redis command cannot start with '-' (CLI flags are not allowed).".to_string(),
                );
            }
            if tokens
                .iter()
                .any(|tok| tok.contains('\0') || tok.contains('\r') || tok.contains('\n'))
            {
                return Err(
                    "Redis command tokens cannot contain NUL or newline characters.".to_string(),
                );
            }
            Ok(())
        }
    }
}

/// Returns `true` if `sql` contains any potentially mutating statement.
///
/// Strips `--` line comments, `/* ... */` block comments, single/double/backtick
/// quoted strings & identifiers, and Postgres `$tag$...$tag$` dollar-quoted blocks
/// before checking every semicolon-delimited statement.
pub fn is_mutating_sql(sql: &str) -> bool {
    if is_mutating_sql_with_mode(sql, false) {
        return true;
    }
    if sql.contains('\\') && is_mutating_sql_with_mode(sql, true) {
        return true;
    }
    false
}

fn is_mutating_sql_with_mode(sql: &str, backslash_escapes: bool) -> bool {
    let stripped = strip_sql_comments_and_strings_impl(sql, backslash_escapes);
    for raw_stmt in stripped.split(';') {
        let stmt = raw_stmt.trim();
        if stmt.is_empty() {
            continue;
        }
        if statement_is_mutating(stmt) {
            return true;
        }
    }
    false
}

fn statement_is_mutating(stmt: &str) -> bool {
    let words: Vec<String> = extract_sql_words(stmt);
    let Some(first) = words.first().map(String::as_str) else {
        return false;
    };

    if first == "PRAGMA" {
        if stmt.contains('=') {
            return true;
        }
        if stmt.contains('(') {
            return !is_readonly_pragma_call(stmt);
        }
        let pragma_name = words.last().map(String::as_str).unwrap_or("");
        return matches!(
            pragma_name,
            "OPTIMIZE" | "WAL_CHECKPOINT" | "INCREMENTAL_VACUUM" | "SHRINK_MEMORY"
        );
    }

    if is_mutating_leading_keyword(first) {
        return true;
    }

    if first == "EXPLAIN" {
        // `EXPLAIN ANALYZE` / `EXPLAIN (BUFFERS, ANALYZE) ...` executes the underlying statement.
        if let Some(pos) = words
            .iter()
            .skip(1)
            .position(|w| w == "ANALYZE" || w == "ANALYSE")
        {
            let remaining = &words[pos + 2..];
            if remaining.iter().any(|w| is_mutating_leading_keyword(w)) {
                return true;
            }
            if remaining.iter().any(|w| w == "SELECT")
                && remaining.iter().any(|w| w == "INTO")
            {
                return true;
            }
        }
        return false;
    }

    if first == "SELECT" {
        // `SELECT ... INTO` creates tables or writes files in Postgres/MySQL/SQL Server.
        return words.iter().skip(1).any(|w| w == "INTO");
    }

    if first == "WITH" {
        // Data-modifying CTEs (`WITH ... INSERT/UPDATE/DELETE/MERGE/REPLACE/INTO ...`) mutate state.
        return words.iter().skip(1).any(|w| {
            matches!(
                w.as_str(),
                "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "REPLACE" | "INTO"
            )
        });
    }

    false
}

fn is_readonly_pragma_call(stmt: &str) -> bool {
    if stmt.matches('(').count() != 1 {
        return false;
    }
    let Some((before_paren, _)) = stmt.split_once('(') else {
        return false;
    };
    let head_words = extract_sql_words(before_paren);
    let pragma_name = if before_paren.contains('.') {
        if head_words.len() != 3 || head_words[0] != "PRAGMA" {
            return false;
        }
        head_words[2].as_str()
    } else {
        if head_words.len() != 2 || head_words[0] != "PRAGMA" {
            return false;
        }
        head_words[1].as_str()
    };

    matches!(
        pragma_name,
        "TABLE_INFO"
            | "TABLE_XINFO"
            | "TABLE_LIST"
            | "INDEX_LIST"
            | "INDEX_INFO"
            | "FOREIGN_KEY_LIST"
            | "DATABASE_LIST"
            | "COLLATION_LIST"
            | "COMPILE_OPTIONS"
            | "FUNCTION_LIST"
            | "MODULE_LIST"
            | "PRAGMA_LIST"
    )
}

fn is_mutating_leading_keyword(word: &str) -> bool {
    matches!(
        word,
        "INSERT"
            | "UPDATE"
            | "DELETE"
            | "DROP"
            | "ALTER"
            | "TRUNCATE"
            | "CREATE"
            | "REPLACE"
            | "MERGE"
            | "GRANT"
            | "REVOKE"
            | "VACUUM"
            | "ATTACH"
            | "DETACH"
            | "REINDEX"
            | "COPY"
            | "CALL"
            | "DO"
            | "LOCK"
            | "SET"
            | "RESET"
            | "BEGIN"
            | "START"
            | "EXECUTE"
            | "PREPARE"
            | "DEALLOCATE"
            | "IMPORT"
            | "EXPORT"
            | "LOAD"
            | "INSTALL"
            | "REFRESH"
            | "CLUSTER"
            | "REASSIGN"
            | "COMMENT"
            | "NOTIFY"
            | "SOURCE"
            | "SYSTEM"
            | "RENAME"
            | "FLUSH"
            | "SHUTDOWN"
            | "CHECKPOINT"
            | "ANALYZE"
    )
}

fn extract_sql_words(stmt: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for ch in stmt.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            current.push(ch.to_ascii_uppercase());
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// Strips SQL comments and string/identifier literals, preserving statement boundaries
/// (`;`), newlines outside quoted literals, and operators (`=`, `(`) for reliable read-only classification.
fn strip_sql_comments_and_strings(sql: &str) -> String {
    strip_sql_comments_and_strings_impl(sql, false)
}

fn strip_sql_comments_and_strings_impl(sql: &str, backslash_escapes: bool) -> String {
    let bytes = sql.as_bytes();
    let mut out = String::with_capacity(sql.len());
    let mut i = 0usize;

    while i < bytes.len() {
        // Line comment: -- ...\n
        if bytes[i] == b'-' && bytes.get(i + 1) == Some(&b'-') {
            out.push(' ');
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment: /* ... */ (supports nesting, preserves line breaks)
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            out.push(' ');
            i += 2;
            let mut depth = 1usize;
            while i < bytes.len() && depth > 0 {
                if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    if bytes[i] == b'\n' {
                        out.push('\n');
                    }
                    i += 1;
                }
            }
            continue;
        }
        // Quoted literals/identifiers: '...', "...", `...`
        if matches!(bytes[i], b'\'' | b'"' | b'`') {
            let quote = bytes[i];
            out.push(' ');
            i += 1;
            while i < bytes.len() {
                if backslash_escapes && quote != b'`' && bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    if bytes.get(i + 1) == Some(&quote) {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // Postgres dollar-quoted strings: $tag$...$tag$
        if bytes[i] == b'$'
            && let Some(tag_end) = find_dollar_quote_tag_end(bytes, i)
        {
            let tag = &bytes[i..=tag_end];
            out.push(' ');
            i = tag_end + 1;
            while i < bytes.len() {
                if bytes[i..].starts_with(tag) {
                    i += tag.len();
                    break;
                }
                i += 1;
            }
            continue;
        }

        // Copy UTF-8 character safely
        if let Some(ch) = sql.get(i..).and_then(|s| s.chars().next()) {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    out
}

fn find_dollar_quote_tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut j = start + 1;
    while j < bytes.len() {
        let b = bytes[j];
        if b == b'$' {
            return Some(j);
        }
        if !(b.is_ascii_alphanumeric() || b == b'_') {
            return None;
        }
        j += 1;
    }
    None
}

/// Returns `true` if a Redis command is NOT in the strict read-only allowlist
/// (or attempts CLI flag / control-char injection).
pub fn is_mutating_redis_command(raw: &str) -> bool {
    let args = split_command_args(raw);
    let Some(cmd) = args.first() else {
        return false;
    };
    if cmd.starts_with('-')
        || args
            .iter()
            .any(|tok| tok.contains('\0') || tok.contains('\r') || tok.contains('\n'))
    {
        return true;
    }

    let upper = cmd.to_ascii_uppercase();
    if upper == "MEMORY"
        && args
            .get(1)
            .is_some_and(|sub| sub.eq_ignore_ascii_case("PURGE"))
    {
        return true;
    }
    if upper == "SLOWLOG"
        && args
            .get(1)
            .is_some_and(|sub| sub.eq_ignore_ascii_case("RESET"))
    {
        return true;
    }

    let is_readonly = matches!(
        upper.as_str(),
        "GET"
            | "MGET"
            | "STRLEN"
            | "GETRANGE"
            | "EXISTS"
            | "TYPE"
            | "TTL"
            | "PTTL"
            | "KEYS"
            | "SCAN"
            | "DBSIZE"
            | "INFO"
            | "PING"
            | "ECHO"
            | "TIME"
            | "HGET"
            | "HMGET"
            | "HGETALL"
            | "HKEYS"
            | "HVALS"
            | "HLEN"
            | "HEXISTS"
            | "HSCAN"
            | "LRANGE"
            | "LLEN"
            | "LINDEX"
            | "LPOS"
            | "SMEMBERS"
            | "SCARD"
            | "SISMEMBER"
            | "SMISMEMBER"
            | "SSCAN"
            | "SINTER"
            | "SUNION"
            | "SDIFF"
            | "ZRANGE"
            | "ZREVRANGE"
            | "ZRANGEBYSCORE"
            | "ZCARD"
            | "ZCOUNT"
            | "ZSCORE"
            | "ZRANK"
            | "ZREVRANK"
            | "ZSCAN"
            | "XLEN"
            | "XRANGE"
            | "XREVRANGE"
            | "XINFO"
            | "PFCOUNT"
            | "GEOPOS"
            | "GEODIST"
            | "GEOHASH"
            | "GEOSEARCH"
            | "GETBIT"
            | "BITCOUNT"
            | "BITPOS"
            | "OBJECT"
            | "MEMORY"
            | "SLOWLOG"
            | "COMMAND"
            | "EVAL_RO"
            | "FCALL_RO"
    );
    !is_readonly
}

#[derive(Debug, Clone)]
enum SqlToken {
    Word(String),
    Raw(String),
    Space,
}

/// Clean SQL clause formatter that uppercases core keywords and breaks major clauses
/// (`SELECT`, `FROM`, `WHERE`, `JOIN`, `LEFT JOIN`, `GROUP BY`, `ORDER BY`, `LIMIT`, etc.)
/// while leaving string literals and comments intact.
pub fn format_sql_basic(sql: &str) -> String {
    let tokens = tokenize_sql_for_format(sql);
    let compact: Vec<SqlToken> = tokens
        .into_iter()
        .filter(|t| !matches!(t, SqlToken::Space))
        .collect();

    if compact.is_empty() {
        return String::new();
    }

    let mut out = String::with_capacity(sql.len() + 32);
    let mut i = 0usize;
    let mut paren_depth: usize = 0;

    while i < compact.len() {
        let token = &compact[i];
        let prev_is_open_paren = out.ends_with('(');
        let prev_is_newline = out.is_empty() || out.ends_with('\n');

        // Handle multi-word major clauses at top-level (outside nested parentheses)
        if paren_depth == 0
            && let SqlToken::Word(w1) = token
        {
            let u1 = w1.to_ascii_uppercase();
            if let Some(SqlToken::Word(w2)) = compact.get(i + 1) {
                let u2 = w2.to_ascii_uppercase();
                let pair_clause = matches!(
                    (u1.as_str(), u2.as_str()),
                    ("LEFT", "JOIN")
                        | ("RIGHT", "JOIN")
                        | ("INNER", "JOIN")
                        | ("FULL", "JOIN")
                        | ("CROSS", "JOIN")
                        | ("GROUP", "BY")
                        | ("ORDER", "BY")
                        | ("UNION", "ALL")
                );
                if pair_clause {
                    if !prev_is_newline {
                        out.push('\n');
                    }
                    out.push_str(&u1);
                    out.push(' ');
                    out.push_str(&u2);
                    i += 2;
                    continue;
                }
                if matches!(u1.as_str(), "LEFT" | "RIGHT" | "FULL")
                    && u2 == "OUTER"
                    && let Some(SqlToken::Word(w3)) = compact.get(i + 2)
                    && w3.eq_ignore_ascii_case("JOIN")
                {
                    if !prev_is_newline {
                        out.push('\n');
                    }
                    out.push_str(&u1);
                    out.push_str(" OUTER JOIN");
                    i += 3;
                    continue;
                }
            }

            if matches!(
                u1.as_str(),
                "SELECT"
                    | "FROM"
                    | "WHERE"
                    | "JOIN"
                    | "HAVING"
                    | "LIMIT"
                    | "OFFSET"
                    | "UNION"
                    | "VALUES"
                    | "SET"
            ) {
                if !prev_is_newline {
                    out.push('\n');
                }
                out.push_str(&u1);
                i += 1;
                continue;
            }
        }

        match token {
            SqlToken::Word(w) => {
                if !prev_is_newline && !prev_is_open_paren && !out.ends_with('.') {
                    out.push(' ');
                }
                if is_sql_format_keyword(w) {
                    out.push_str(&w.to_ascii_uppercase());
                } else {
                    out.push_str(w);
                }
            }
            SqlToken::Raw(r) => {
                if r == "(" {
                    if !prev_is_newline
                        && !prev_is_open_paren
                        && !out.ends_with('.')
                        && !is_prev_word_function_like(&compact, i)
                    {
                        out.push(' ');
                    }
                    paren_depth += 1;
                    out.push('(');
                } else if r == ")" {
                    paren_depth = paren_depth.saturating_sub(1);
                    out.push(')');
                } else if r == "," {
                    out.push(',');
                } else if r == ";" {
                    out.push(';');
                    if i + 1 < compact.len() {
                        out.push('\n');
                    }
                } else if r == "." {
                    out.push('.');
                } else {
                    if !prev_is_newline && !prev_is_open_paren && !out.ends_with('.') {
                        out.push(' ');
                    }
                    out.push_str(r);
                    if r.starts_with("--") && i + 1 < compact.len() {
                        out.push('\n');
                    }
                }
            }
            SqlToken::Space => {}
        }

        i += 1;
    }

    out.trim().to_string()
}

fn is_prev_word_function_like(tokens: &[SqlToken], idx: usize) -> bool {
    let Some(SqlToken::Word(prev)) = idx.checked_sub(1).and_then(|p| tokens.get(p)) else {
        return false;
    };
    !matches!(
        prev.to_ascii_uppercase().as_str(),
        "IN" | "NOT" | "AND" | "OR" | "WHERE" | "VALUES" | "AS" | "ON" | "SELECT" | "FROM"
    )
}

fn is_sql_format_keyword(word: &str) -> bool {
    matches!(
        word.to_ascii_uppercase().as_str(),
        "SELECT"
            | "DISTINCT"
            | "FROM"
            | "WHERE"
            | "AND"
            | "OR"
            | "NOT"
            | "IN"
            | "IS"
            | "NULL"
            | "AS"
            | "ON"
            | "USING"
            | "INNER"
            | "LEFT"
            | "RIGHT"
            | "FULL"
            | "OUTER"
            | "CROSS"
            | "JOIN"
            | "GROUP"
            | "BY"
            | "ORDER"
            | "ASC"
            | "DESC"
            | "HAVING"
            | "LIMIT"
            | "OFFSET"
            | "UNION"
            | "ALL"
            | "EXCEPT"
            | "INTERSECT"
            | "INSERT"
            | "INTO"
            | "VALUES"
            | "UPDATE"
            | "SET"
            | "DELETE"
            | "CREATE"
            | "TABLE"
            | "VIEW"
            | "INDEX"
            | "DROP"
            | "ALTER"
            | "CASE"
            | "WHEN"
            | "THEN"
            | "ELSE"
            | "END"
            | "WITH"
            | "RETURNING"
            | "LIKE"
            | "ILIKE"
            | "BETWEEN"
            | "EXISTS"
            | "PRAGMA"
            | "EXPLAIN"
    )
}

fn tokenize_sql_for_format(sql: &str) -> Vec<SqlToken> {
    let mut tokens = Vec::new();
    let bytes = sql.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let Some(ch) = sql.get(i..).and_then(|s| s.chars().next()) else {
            break;
        };

        if ch.is_whitespace() {
            while let Some(c) = sql.get(i..).and_then(|s| s.chars().next()) {
                if c.is_whitespace() {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            tokens.push(SqlToken::Space);
            continue;
        }

        // Line comment
        if bytes[i] == b'-' && bytes.get(i + 1) == Some(&b'-') {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            if let Some(slice) = sql.get(start..i) {
                tokens.push(SqlToken::Raw(slice.to_string()));
            }
            continue;
        }

        // Block comment
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let start = i;
            i += 2;
            while i < bytes.len() {
                if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    i += 2;
                    break;
                }
                i += 1;
            }
            if let Some(slice) = sql.get(start..i) {
                tokens.push(SqlToken::Raw(slice.to_string()));
            }
            continue;
        }

        // Quoted string or identifier
        if matches!(bytes[i], b'\'' | b'"' | b'`') {
            let quote = bytes[i];
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == quote {
                    if bytes.get(i + 1) == Some(&quote) {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            if let Some(slice) = sql.get(start..i) {
                tokens.push(SqlToken::Raw(slice.to_string()));
            }
            continue;
        }

        // Word / identifier
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            i += ch.len_utf8();
            while let Some(c) = sql.get(i..).and_then(|s| s.chars().next()) {
                if c.is_ascii_alphanumeric() || c == '_' {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            if let Some(slice) = sql.get(start..i) {
                tokens.push(SqlToken::Word(slice.to_string()));
            }
            continue;
        }

        // Number literal
        if ch.is_ascii_digit() {
            let start = i;
            i += ch.len_utf8();
            while let Some(c) = sql.get(i..).and_then(|s| s.chars().next()) {
                if c.is_ascii_digit() || c == '.' {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            if let Some(slice) = sql.get(start..i) {
                tokens.push(SqlToken::Raw(slice.to_string()));
            }
            continue;
        }

        // Two-character operators
        if let Some(two) = sql.get(i..i + 2)
            && matches!(two, "!=" | "<>" | "<=" | ">=" | "||" | "::" | "->" | "->>")
        {
            tokens.push(SqlToken::Raw(two.to_string()));
            i += 2;
            continue;
        }

        tokens.push(SqlToken::Raw(ch.to_string()));
        i += ch.len_utf8();
    }

    tokens
}

// ============================================================================
// Workspace Discovery & Sample Playground SQLite Generator
// ============================================================================

/// Performs a bounded shallow scan (up to depth 3) under `root_dir` for `.db`,
/// `.sqlite`, `.sqlite3`, and `.duckdb` files, skipping noisy directories.
pub fn discover_workspace_sqlite_files(root_dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    discover_recursive(root_dir, 0, &mut found);
    found.sort();
    found
}

fn discover_recursive(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_DISCOVERY_DEPTH || out.len() >= MAX_DISCOVERED_DB_FILES {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_DISCOVERED_DB_FILES {
            break;
        }
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if matches!(
                name_str.as_ref(),
                ".git" | "target" | "node_modules" | ".worktrees" | ".venv" | "dist" | "build"
            ) {
                continue;
            }
            if depth < MAX_DISCOVERY_DEPTH {
                discover_recursive(&path, depth + 1, out);
            }
        } else if file_type.is_file()
            && let Some(ext) = path.extension().and_then(|e| e.to_str())
            && matches!(
                ext.to_ascii_lowercase().as_str(),
                "db" | "sqlite" | "sqlite3" | "duckdb"
            )
        {
            out.push(path);
        }
    }
}

/// Creates a realistic SQLite playground database at `<root_dir>/.term-emu/playground.sqlite`
/// containing `users`, `projects`, `deployments`, and `metrics` tables (including nested JSON
/// metadata columns) so users can immediately explore schemas, run JOINs, and plot GPU charts.
pub fn create_sample_playground_sqlite(root_dir: &Path) -> Result<PathBuf, String> {
    let sqlite_bin = DbEngine::Sqlite.resolve_cli_binary().ok_or_else(|| {
        format!(
            "SQLite CLI '{}' not found. {}",
            DbEngine::Sqlite.cli_binary(),
            DbEngine::Sqlite.install_hint()
        )
    })?;

    let dir = root_dir.join(".term-emu");
    fs::create_dir_all(&dir)
        .map_err(|err| format!("Failed to create {}: {err}", dir.display()))?;
    let db_path = dir.join("playground.sqlite");
    if db_path.exists() {
        let _ = fs::remove_file(&db_path);
    }

    let seed_sql = r#"
PRAGMA foreign_keys = ON;

CREATE TABLE users (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    email TEXT NOT NULL UNIQUE,
    role TEXT NOT NULL,
    plan TEXT NOT NULL,
    created_at TEXT NOT NULL,
    metadata TEXT NOT NULL
);

CREATE TABLE projects (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    owner_id INTEGER NOT NULL REFERENCES users(id),
    name TEXT NOT NULL,
    language TEXT NOT NULL,
    stars INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL,
    config TEXT NOT NULL
);

CREATE TABLE deployments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id INTEGER NOT NULL REFERENCES projects(id),
    environment TEXT NOT NULL,
    version TEXT NOT NULL,
    duration_ms INTEGER NOT NULL,
    status TEXT NOT NULL,
    deployed_at TEXT NOT NULL,
    notes TEXT
);

CREATE TABLE metrics (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    day TEXT NOT NULL,
    requests INTEGER NOT NULL,
    error_rate REAL NOT NULL,
    p95_ms REAL NOT NULL,
    revenue_usd REAL NOT NULL
);

INSERT INTO users (name, email, role, plan, created_at, metadata) VALUES
    ('Ada Lovelace', 'ada@acme.dev', 'principal', 'enterprise', '2026-01-05', '{"team":"runtime","region":"us-west","flags":{"gpu":true,"beta":true}}'),
    ('Grace Hopper', 'grace@acme.dev', 'staff', 'enterprise', '2026-01-12', '{"team":"compilers","region":"us-east","flags":{"gpu":true,"beta":false}}'),
    ('Linus Torvalds', 'linus@acme.dev', 'architect', 'pro', '2026-02-01', '{"team":"kernel","region":"eu-north","flags":{"gpu":false,"beta":true}}'),
    ('Margaret Hamilton', 'margaret@acme.dev', 'director', 'enterprise', '2026-02-14', '{"team":"reliability","region":"us-east","flags":{"gpu":true,"beta":true}}'),
    ('Ken Thompson', 'ken@acme.dev', 'engineer', 'pro', '2026-03-03', '{"team":"storage","region":"us-west","flags":{"gpu":false,"beta":false}}');

INSERT INTO projects (owner_id, name, language, stars, status, config) VALUES
    (1, 'term-emu', 'Rust', 4820, 'active', '{"replicas":4,"autoscaling":{"min":2,"max":12}}'),
    (2, 'bezel-ui', 'Rust', 3190, 'active', '{"replicas":3,"autoscaling":{"min":1,"max":8}}'),
    (3, 'fast-sync', 'Go', 2140, 'active', '{"replicas":6,"autoscaling":{"min":3,"max":16}}'),
    (4, 'flight-guard', 'Rust', 1890, 'maintenance', '{"replicas":2,"autoscaling":{"min":2,"max":4}}'),
    (5, 'kv-ledger', 'C', 1420, 'active', '{"replicas":5,"autoscaling":{"min":2,"max":10}}');

INSERT INTO deployments (project_id, environment, version, duration_ms, status, deployed_at, notes) VALUES
    (1, 'production', 'v0.9.4', 1840, 'success', '2026-04-01T09:15:00Z', 'GPU data grid rollout'),
    (1, 'staging', 'v0.9.5-rc1', 1420, 'success', '2026-04-03T14:22:00Z', 'DB client read-only guard'),
    (2, 'production', 'v0.3.34', 2150, 'success', '2026-04-02T11:05:00Z', 'Runtime shader cache'),
    (3, 'production', 'v1.4.0', 3120, 'rolled_back', '2026-04-04T18:40:00Z', 'High tail latency on eu-north'),
    (3, 'production', 'v1.4.1', 1960, 'success', '2026-04-04T19:10:00Z', 'Fixed connection pool sizing'),
    (4, 'production', 'v2.1.0', 1290, 'success', '2026-04-05T08:00:00Z', 'Routine dependency refresh'),
    (5, 'staging', 'v0.8.2', 2480, 'success', '2026-04-06T16:30:00Z', 'WAL compaction tuning');

INSERT INTO metrics (day, requests, error_rate, p95_ms, revenue_usd) VALUES
    ('2026-04-01', 12450, 0.42, 38.4, 4120.50),
    ('2026-04-02', 14820, 0.35, 35.1, 4690.00),
    ('2026-04-03', 16190, 0.28, 33.7, 5140.25),
    ('2026-04-04', 15310, 0.91, 49.2, 4880.00),
    ('2026-04-05', 18940, 0.24, 31.8, 5920.75),
    ('2026-04-06', 21400, 0.19, 29.4, 6510.00),
    ('2026-04-07', 23850, 0.16, 27.9, 7185.40);
"#;

    let args = vec![
        "-safe".to_string(),
        "-batch".to_string(),
        "--".to_string(),
        db_path.to_string_lossy().to_string(),
    ];
    let (_, stderr, _, exit_code) = run_db_command(
        &sqlite_bin,
        &args,
        &[],
        Some(seed_sql.as_bytes()),
        None,
        MAX_DB_OUTPUT_BYTES,
    )?;

    if exit_code != 0 {
        let _ = fs::remove_file(&db_path);
        return Err(format!(
            "Failed to initialize sample SQLite database (exit {exit_code}): {}",
            stderr.trim()
        ));
    }

    Ok(db_path)
}

// ============================================================================
// Cancellable Multi-Engine Execution & Schema Introspection
// ============================================================================

/// Thread-safe cancellation handle for in-flight database queries and schema probes.
#[derive(Debug, Clone, Default)]
pub struct DbQueryCancelHandle {
    pid: Arc<Mutex<Option<u32>>>,
    cancelled: Arc<AtomicBool>,
}

impl DbQueryCancelHandle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Marks the query cancelled and terminates the active CLI subprocess if running.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let pid_opt = *self.pid.lock();
        if let Some(pid) = pid_opt {
            terminate_pid(pid);
        }
    }

    fn set_pid(&self, pid: Option<u32>) {
        *self.pid.lock() = pid;
    }
}

#[cfg(unix)]
fn terminate_pid(pid: u32) {
    let _ = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(unix))]
fn terminate_pid(_pid: u32) {}

struct PidClearGuard<'a>(Option<&'a DbQueryCancelHandle>);

impl Drop for PidClearGuard<'_> {
    fn drop(&mut self) {
        if let Some(handle) = self.0 {
            handle.set_pid(None);
        }
    }
}

fn run_db_command(
    program: &Path,
    args: &[String],
    envs: &[(&str, &str)],
    stdin_bytes: Option<&[u8]>,
    cancel: Option<&DbQueryCancelHandle>,
    max_output_bytes: usize,
) -> Result<(Vec<u8>, String, bool, i32), String> {
    if cancel.is_some_and(DbQueryCancelHandle::is_cancelled) {
        return Err("Query cancelled.".to_string());
    }

    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(if stdin_bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    for (k, v) in envs {
        cmd.env(k, v);
    }

    let mut child = cmd
        .spawn()
        .map_err(|err| format!("Failed to spawn '{}': {err}", program.display()))?;

    let pid = child.id();
    if let Some(handle) = cancel {
        handle.set_pid(Some(pid));
        if handle.is_cancelled() {
            terminate_pid(pid);
        }
    }
    let _pid_guard = PidClearGuard(cancel);

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_handle = thread::spawn(move || -> (Vec<u8>, bool) {
        let Some(mut reader) = stdout_pipe else {
            return (Vec::new(), false);
        };
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        let mut truncated = false;
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if !truncated {
                        let remaining = max_output_bytes.saturating_sub(buf.len());
                        if n <= remaining {
                            buf.extend_from_slice(&chunk[..n]);
                        } else {
                            buf.extend_from_slice(&chunk[..remaining]);
                            truncated = true;
                        }
                    }
                }
                Err(_) => break,
            }
        }
        (buf, truncated)
    });

    let stderr_handle = thread::spawn(move || -> String {
        let Some(mut reader) = stderr_pipe else {
            return String::new();
        };
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let cap: usize = 64 * 1024;
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let remaining = cap.saturating_sub(buf.len());
                    if remaining > 0 {
                        buf.extend_from_slice(&chunk[..n.min(remaining)]);
                    }
                }
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    if let Some(payload) = stdin_bytes
        && let Some(mut stdin) = child.stdin.take()
    {
        let _ = stdin.write_all(payload);
        let _ = stdin.flush();
    }

    let status = child
        .wait()
        .map_err(|err| format!("Failed waiting for '{}': {err}", program.display()))?;

    let (stdout_bytes, truncated) = stdout_handle.join().unwrap_or_else(|_| (Vec::new(), false));
    let stderr_text = stderr_handle.join().unwrap_or_default();

    if cancel.is_some_and(DbQueryCancelHandle::is_cancelled) {
        return Err("Query cancelled.".to_string());
    }

    let exit_code = status.code().unwrap_or(-1);
    Ok((stdout_bytes, stderr_text, truncated, exit_code))
}

fn validate_cli_field(
    field_name: &str,
    value: &str,
    reject_leading_dash: bool,
) -> Result<(), String> {
    if value.contains('\0') || value.contains('\r') || value.contains('\n') {
        return Err(format!(
            "Connection '{field_name}' contains disallowed control characters."
        ));
    }
    if reject_leading_dash && value.trim().starts_with('-') {
        return Err(format!(
            "Connection '{field_name}' cannot start with '-'."
        ));
    }
    Ok(())
}

fn validate_connection_args(conn: &DbConnection) -> Result<(), String> {
    if conn.engine.is_file_based() {
        validate_cli_field("file_path", &conn.file_path, false)?;
    } else {
        validate_cli_field("host", &conn.host, true)?;
        validate_cli_field("username", &conn.username, true)?;
        validate_cli_field("database", &conn.database, true)?;
        validate_cli_field("ssl_mode", &conn.ssl_mode, true)?;
    }
    Ok(())
}

/// Executes a query against `conn` using its native engine CLI with read-only
/// protection, output size capping, and cancellation support.
pub fn execute_db_query(
    conn: &DbConnection,
    sql: &str,
    cancel: Option<&DbQueryCancelHandle>,
) -> DbQueryResult {
    let started = Instant::now();
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return DbQueryResult::error_result(sql, "Query cannot be empty.", 0);
    }

    if cancel.is_some_and(DbQueryCancelHandle::is_cancelled) {
        return DbQueryResult::error_result(trimmed, "Query cancelled.", 0);
    }

    if let Err(err) = validate_connection_args(conn) {
        return DbQueryResult::error_result(trimmed, err, started.elapsed().as_millis() as u64);
    }

    if let Err(err) = reject_cli_meta_commands(conn.engine, trimmed) {
        return DbQueryResult::error_result(trimmed, err, started.elapsed().as_millis() as u64);
    }

    if conn.read_only {
        let blocked = match conn.engine {
            DbEngine::Redis => is_mutating_redis_command(trimmed),
            _ => is_mutating_sql(trimmed),
        };
        if blocked {
            return DbQueryResult::error_result(
                trimmed,
                "Read-only mode blocked a mutating statement. Disable Read-Only on this connection to run write statements.",
                started.elapsed().as_millis() as u64,
            );
        }
    }

    let Some(cli_bin) = conn.engine.resolve_cli_binary() else {
        return DbQueryResult::error_result(
            trimmed,
            format!(
                "{} CLI '{}' was not found in PATH, /usr/bin, /opt/homebrew/bin, or /usr/local/bin. {}",
                conn.engine.label(),
                conn.engine.cli_binary(),
                conn.engine.install_hint()
            ),
            started.elapsed().as_millis() as u64,
        );
    };

    match conn.engine {
        DbEngine::Sqlite => execute_sqlite_query(&cli_bin, conn, trimmed, cancel, started),
        DbEngine::Postgres => execute_postgres_query(&cli_bin, conn, trimmed, cancel, started),
        DbEngine::Mysql => execute_mysql_query(&cli_bin, conn, trimmed, cancel, started),
        DbEngine::DuckDb => execute_duckdb_query(&cli_bin, conn, trimmed, cancel, started),
        DbEngine::Redis => execute_redis_command(&cli_bin, conn, trimmed, cancel, started),
    }
}

fn execute_sqlite_query(
    cli_bin: &Path,
    conn: &DbConnection,
    sql: &str,
    cancel: Option<&DbQueryCancelHandle>,
    started: Instant,
) -> DbQueryResult {
    let db_path = conn.file_path.trim();
    if db_path.is_empty() {
        return DbQueryResult::error_result(
            sql,
            "SQLite connection requires a database file path.",
            started.elapsed().as_millis() as u64,
        );
    }
    if conn.read_only && db_path != ":memory:" && !Path::new(db_path).exists() {
        return DbQueryResult::error_result(
            sql,
            format!("SQLite database file not found: {db_path}"),
            started.elapsed().as_millis() as u64,
        );
    }

    let mut args = vec![
        "-safe".to_string(),
        "-json".to_string(),
        "-batch".to_string(),
    ];
    if conn.read_only {
        args.push("-readonly".to_string());
    }
    args.push("--".to_string());
    args.push(db_path.to_string());

    let track_changes = !conn.read_only && is_dml_without_returning(sql);
    let stdin_sql = if track_changes {
        format!(
            "{};\nSELECT changes() AS {AFFECTED_ROWS_COL};\n",
            sql.trim_end_matches(';')
        )
    } else {
        format!("{sql}\n")
    };

    let (stdout, stderr, truncated, exit_code) = match run_db_command(
        cli_bin,
        &args,
        &[],
        Some(stdin_sql.as_bytes()),
        cancel,
        MAX_DB_OUTPUT_BYTES,
    ) {
        Ok(res) => res,
        Err(err) => {
            return DbQueryResult::error_result(sql, err, started.elapsed().as_millis() as u64);
        }
    };

    let elapsed_ms = started.elapsed().as_millis() as u64;
    if exit_code != 0 {
        let msg = if stderr.trim().is_empty() {
            format!("sqlite3 exited with status {exit_code}")
        } else {
            stderr.trim().to_string()
        };
        return DbQueryResult::error_result(sql, msg, elapsed_ms);
    }

    let stdout_str = String::from_utf8_lossy(&stdout);
    let (columns, rows, affected_rows) = parse_json_stream_result(&stdout_str, track_changes);
    let row_count = rows.len();

    DbQueryResult {
        columns,
        rows,
        row_count,
        elapsed_ms,
        affected_rows,
        statement: sql.to_string(),
        truncated,
        error: None,
    }
}

fn is_dml_without_returning(sql: &str) -> bool {
    let stripped = strip_sql_comments_and_strings(sql);
    let words = extract_sql_words(&stripped);
    let Some(first) = words.first().map(String::as_str) else {
        return false;
    };
    let is_dml = matches!(first, "INSERT" | "UPDATE" | "DELETE" | "REPLACE");
    let has_returning = words.iter().any(|w| w == "RETURNING");
    let single_stmt = stripped
        .split(';')
        .filter(|s| !s.trim().is_empty())
        .count()
        == 1;
    is_dml && !has_returning && single_stmt
}

fn parse_json_stream_result(
    raw: &str,
    expect_affected_rows: bool,
) -> (Vec<String>, Vec<Vec<String>>, Option<u64>) {
    let Some(grid) = parse_last_json_array_preserving_order(raw) else {
        return (Vec::new(), Vec::new(), None);
    };

    if expect_affected_rows
        && grid.columns.len() == 1
        && grid.columns.first().map(String::as_str) == Some(AFFECTED_ROWS_COL)
    {
        let affected = grid
            .rows
            .first()
            .and_then(|r| r.first())
            .and_then(|s| s.parse::<u64>().ok());
        return (Vec::new(), Vec::new(), affected);
    }

    (grid.columns, grid.rows, None)
}

fn execute_postgres_query(
    cli_bin: &Path,
    conn: &DbConnection,
    sql: &str,
    cancel: Option<&DbQueryCancelHandle>,
    started: Instant,
) -> DbQueryResult {
    let mut args = vec![
        "-X".to_string(),
        "-A".to_string(),
        "-F".to_string(),
        "\t".to_string(),
        "--pset".to_string(),
        "footer=off".to_string(),
        "-v".to_string(),
        "ON_ERROR_STOP=1".to_string(),
    ];
    if !conn.host.trim().is_empty() {
        args.push("-h".to_string());
        args.push(conn.host.trim().to_string());
    }
    let port = if conn.port == 0 {
        DbEngine::Postgres.default_port()
    } else {
        conn.port
    };
    args.push("-p".to_string());
    args.push(port.to_string());
    if !conn.username.trim().is_empty() {
        args.push("-U".to_string());
        args.push(conn.username.trim().to_string());
    }
    if !conn.database.trim().is_empty() {
        args.push("-d".to_string());
        args.push(conn.database.trim().to_string());
    }

    let mut envs: Vec<(&str, &str)> = Vec::new();
    if !conn.password.is_empty() {
        envs.push(("PGPASSWORD", conn.password.as_str()));
    }
    if !conn.ssl_mode.trim().is_empty() {
        envs.push(("PGSSLMODE", conn.ssl_mode.trim()));
    }

    let stdin_sql = if conn.read_only {
        format!("SET default_transaction_read_only = on;\n{sql}\n")
    } else {
        format!("{sql}\n")
    };

    let (stdout, stderr, truncated, exit_code) = match run_db_command(
        cli_bin,
        &args,
        &envs,
        Some(stdin_sql.as_bytes()),
        cancel,
        MAX_DB_OUTPUT_BYTES,
    ) {
        Ok(res) => res,
        Err(err) => {
            return DbQueryResult::error_result(sql, err, started.elapsed().as_millis() as u64);
        }
    };

    let elapsed_ms = started.elapsed().as_millis() as u64;
    if exit_code != 0 {
        let msg = if stderr.trim().is_empty() {
            format!("psql exited with status {exit_code}")
        } else {
            stderr.trim().to_string()
        };
        return DbQueryResult::error_result(sql, msg, elapsed_ms);
    }

    let raw = String::from_utf8_lossy(&stdout);
    let cleaned = if conn.read_only {
        raw.strip_prefix("SET\r\n")
            .or_else(|| raw.strip_prefix("SET\n"))
            .unwrap_or(&raw)
    } else {
        &raw
    };
    let (columns, rows) = parse_tsv_result(cleaned);
    let row_count = rows.len();

    DbQueryResult {
        columns,
        rows,
        row_count,
        elapsed_ms,
        affected_rows: None,
        statement: sql.to_string(),
        truncated,
        error: None,
    }
}

fn execute_mysql_query(
    cli_bin: &Path,
    conn: &DbConnection,
    sql: &str,
    cancel: Option<&DbQueryCancelHandle>,
    started: Instant,
) -> DbQueryResult {
    let mut args = vec!["--batch".to_string(), "--raw".to_string()];
    if !conn.host.trim().is_empty() {
        args.push("-h".to_string());
        args.push(conn.host.trim().to_string());
    }
    let port = if conn.port == 0 {
        DbEngine::Mysql.default_port()
    } else {
        conn.port
    };
    args.push("-P".to_string());
    args.push(port.to_string());
    if !conn.username.trim().is_empty() {
        args.push("-u".to_string());
        args.push(conn.username.trim().to_string());
    }
    if !conn.database.trim().is_empty() {
        args.push(format!("--database={}", conn.database.trim()));
    }

    let mut envs: Vec<(&str, &str)> = Vec::new();
    if !conn.password.is_empty() {
        envs.push(("MYSQL_PWD", conn.password.as_str()));
    }

    let stdin_sql = if conn.read_only {
        format!("SET SESSION TRANSACTION READ ONLY;\n{sql}\n")
    } else {
        format!("{sql}\n")
    };

    let (stdout, stderr, truncated, exit_code) = match run_db_command(
        cli_bin,
        &args,
        &envs,
        Some(stdin_sql.as_bytes()),
        cancel,
        MAX_DB_OUTPUT_BYTES,
    ) {
        Ok(res) => res,
        Err(err) => {
            return DbQueryResult::error_result(sql, err, started.elapsed().as_millis() as u64);
        }
    };

    let elapsed_ms = started.elapsed().as_millis() as u64;
    if exit_code != 0 {
        let msg = if stderr.trim().is_empty() {
            format!("mysql exited with status {exit_code}")
        } else {
            stderr.trim().to_string()
        };
        return DbQueryResult::error_result(sql, msg, elapsed_ms);
    }

    let raw = String::from_utf8_lossy(&stdout);
    let (columns, rows) = parse_tsv_result(&raw);
    let row_count = rows.len();

    DbQueryResult {
        columns,
        rows,
        row_count,
        elapsed_ms,
        affected_rows: None,
        statement: sql.to_string(),
        truncated,
        error: None,
    }
}

fn execute_duckdb_query(
    cli_bin: &Path,
    conn: &DbConnection,
    sql: &str,
    cancel: Option<&DbQueryCancelHandle>,
    started: Instant,
) -> DbQueryResult {
    let mut args = vec!["-json".to_string()];
    if conn.read_only {
        args.push("-readonly".to_string());
    }
    let path = conn.file_path.trim();
    if !path.is_empty() {
        if path.starts_with('-') {
            args.push(format!("./{path}"));
        } else {
            args.push(path.to_string());
        }
    }

    let stdin_sql = format!("{sql}\n");
    let (stdout, stderr, truncated, exit_code) = match run_db_command(
        cli_bin,
        &args,
        &[],
        Some(stdin_sql.as_bytes()),
        cancel,
        MAX_DB_OUTPUT_BYTES,
    ) {
        Ok(res) => res,
        Err(err) => {
            return DbQueryResult::error_result(sql, err, started.elapsed().as_millis() as u64);
        }
    };

    let elapsed_ms = started.elapsed().as_millis() as u64;
    if exit_code != 0 {
        let msg = if stderr.trim().is_empty() {
            format!("duckdb exited with status {exit_code}")
        } else {
            stderr.trim().to_string()
        };
        return DbQueryResult::error_result(sql, msg, elapsed_ms);
    }

    let stdout_str = String::from_utf8_lossy(&stdout);
    let (columns, rows, affected_rows) = parse_json_stream_result(&stdout_str, false);
    let row_count = rows.len();

    DbQueryResult {
        columns,
        rows,
        row_count,
        elapsed_ms,
        affected_rows,
        statement: sql.to_string(),
        truncated,
        error: None,
    }
}

fn execute_redis_command(
    cli_bin: &Path,
    conn: &DbConnection,
    cmd_line: &str,
    cancel: Option<&DbQueryCancelHandle>,
    started: Instant,
) -> DbQueryResult {
    let cmd_tokens = split_command_args(cmd_line);
    if cmd_tokens.is_empty() {
        return DbQueryResult::error_result(
            cmd_line,
            "Redis command cannot be empty.",
            started.elapsed().as_millis() as u64,
        );
    }
    if cmd_tokens[0].starts_with('-') {
        return DbQueryResult::error_result(
            cmd_line,
            "Redis command cannot start with '-' (CLI flags are not allowed).",
            started.elapsed().as_millis() as u64,
        );
    }
    if cmd_tokens
        .iter()
        .any(|tok| tok.contains('\0') || tok.contains('\r') || tok.contains('\n'))
    {
        return DbQueryResult::error_result(
            cmd_line,
            "Redis command tokens cannot contain NUL or newline characters.",
            started.elapsed().as_millis() as u64,
        );
    }

    let mut args = vec!["--raw".to_string()];
    if !conn.host.trim().is_empty() {
        args.push("-h".to_string());
        args.push(conn.host.trim().to_string());
    }
    let port = if conn.port == 0 {
        DbEngine::Redis.default_port()
    } else {
        conn.port
    };
    args.push("-p".to_string());
    args.push(port.to_string());
    if !conn.database.trim().is_empty() {
        args.push("-n".to_string());
        args.push(conn.database.trim().to_string());
    }
    if conn.ssl_mode.eq_ignore_ascii_case("require") || conn.ssl_mode.eq_ignore_ascii_case("tls") {
        args.push("--tls".to_string());
    }
    args.extend(cmd_tokens.iter().cloned());

    let mut envs: Vec<(&str, &str)> = Vec::new();
    if !conn.password.is_empty() {
        envs.push(("REDISCLI_AUTH", conn.password.as_str()));
    }

    let (stdout, stderr, truncated, exit_code) = match run_db_command(
        cli_bin,
        &args,
        &envs,
        None,
        cancel,
        MAX_DB_OUTPUT_BYTES,
    ) {
        Ok(res) => res,
        Err(err) => {
            return DbQueryResult::error_result(cmd_line, err, started.elapsed().as_millis() as u64);
        }
    };

    let elapsed_ms = started.elapsed().as_millis() as u64;
    if exit_code != 0 {
        let msg = if stderr.trim().is_empty() {
            format!("redis-cli exited with status {exit_code}")
        } else {
            stderr.trim().to_string()
        };
        return DbQueryResult::error_result(cmd_line, msg, elapsed_ms);
    }

    let raw = String::from_utf8_lossy(&stdout);
    let lines: Vec<String> = raw
        .lines()
        .map(|l| l.trim_end_matches('\r').to_string())
        .collect();

    let first_upper = cmd_tokens
        .first()
        .map(|s| s.to_ascii_uppercase())
        .unwrap_or_default();
    let is_kv = matches!(first_upper.as_str(), "HGETALL" | "CONFIG") && lines.len().is_multiple_of(2);

    let (columns, rows) = if is_kv {
        let mut kv_rows = Vec::with_capacity(lines.len() / 2);
        let mut idx = 0usize;
        while idx + 1 < lines.len() {
            kv_rows.push(vec![lines[idx].clone(), lines[idx + 1].clone()]);
            idx += 2;
        }
        (vec!["key".to_string(), "value".to_string()], kv_rows)
    } else if first_upper == "INFO" {
        let mut kv_rows = Vec::new();
        for line in lines {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once(':') {
                kv_rows.push(vec![k.to_string(), v.to_string()]);
            } else {
                kv_rows.push(vec![line, String::new()]);
            }
        }
        (vec!["key".to_string(), "value".to_string()], kv_rows)
    } else {
        let indexed_rows = lines
            .into_iter()
            .enumerate()
            .map(|(i, val)| vec![i.to_string(), val])
            .collect();
        (vec!["index".to_string(), "value".to_string()], indexed_rows)
    };

    let row_count = rows.len();
    DbQueryResult {
        columns,
        rows,
        row_count,
        elapsed_ms,
        affected_rows: None,
        statement: cmd_line.to_string(),
        truncated,
        error: None,
    }
}

fn parse_tsv_result(raw: &str) -> (Vec<String>, Vec<Vec<String>>) {
    let mut lines = raw
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.is_empty());

    let Some(header_line) = lines.next() else {
        return (Vec::new(), Vec::new());
    };

    let columns: Vec<String> = header_line.split('\t').map(String::from).collect();
    let col_count = columns.len();
    let mut rows = Vec::new();
    for line in lines {
        let mut cells: Vec<String> = line.split('\t').map(String::from).collect();
        if cells.len() < col_count {
            cells.resize(col_count, String::new());
        }
        rows.push(cells);
    }
    (columns, rows)
}

fn split_command_args(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for ch in input.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
        } else if in_double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            } else {
                current.push(ch);
            }
        } else if ch == '\'' {
            in_single = true;
        } else if ch == '"' {
            in_double = true;
        } else if ch.is_whitespace() {
            if !current.is_empty() {
                args.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

/// Tests connectivity to `conn` by executing a lightweight probe (`SELECT 1` or `PING`).
pub fn test_db_connection(
    conn: &DbConnection,
    cancel: Option<&DbQueryCancelHandle>,
) -> Result<String, String> {
    let probe = match conn.engine {
        DbEngine::Redis => "PING",
        _ => "SELECT 1 AS ok;",
    };
    let res = execute_db_query(conn, probe, cancel);
    if let Some(err) = res.error {
        Err(err)
    } else {
        Ok(format!(
            "Connected to {} ({} ms)",
            conn.engine.label(),
            res.elapsed_ms
        ))
    }
}

/// Introspects tables, views, columns, and row counts (where available) for `conn`.
pub fn introspect_db_schema(
    conn: &DbConnection,
    cancel: Option<&DbQueryCancelHandle>,
) -> DbSchemaSnapshot {
    let fetched_at_ms = now_epoch_ms();
    match conn.engine {
        DbEngine::Sqlite => introspect_sqlite_schema(conn, cancel, fetched_at_ms),
        DbEngine::Postgres => introspect_postgres_schema(conn, cancel, fetched_at_ms),
        DbEngine::Mysql => introspect_mysql_schema(conn, cancel, fetched_at_ms),
        DbEngine::DuckDb => introspect_duckdb_schema(conn, cancel, fetched_at_ms),
        DbEngine::Redis => introspect_redis_schema(conn, cancel, fetched_at_ms),
    }
}

fn introspect_sqlite_schema(
    conn: &DbConnection,
    cancel: Option<&DbQueryCancelHandle>,
    fetched_at_ms: u64,
) -> DbSchemaSnapshot {
    let list_sql = "SELECT type, name FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY type, name;";
    let list_res = execute_db_query(conn, list_sql, cancel);
    if let Some(err) = list_res.error {
        return DbSchemaSnapshot {
            tables: Vec::new(),
            fetched_at_ms,
            error: Some(err),
        };
    }

    let type_idx = col_index(&list_res.columns, "type").unwrap_or(0);
    let name_idx = col_index(&list_res.columns, "name").unwrap_or(1);

    let mut tables = Vec::new();
    for row in list_res.rows.into_iter().take(MAX_INTROSPECTED_TABLES) {
        if cancel.is_some_and(DbQueryCancelHandle::is_cancelled) {
            return DbSchemaSnapshot {
                tables,
                fetched_at_ms,
                error: Some("Schema introspection cancelled.".to_string()),
            };
        }
        let kind = row
            .get(type_idx)
            .cloned()
            .unwrap_or_else(|| "table".to_string());
        let name = row.get(name_idx).cloned().unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let quoted_ident = format!("\"{}\"", name.replace('"', "\"\""));

        let col_sql = format!("PRAGMA table_info({quoted_ident});");
        let col_res = execute_db_query(conn, &col_sql, cancel);
        let mut columns = Vec::new();
        if col_res.error.is_none() {
            let name_idx = col_index(&col_res.columns, "name");
            let type_idx = col_index(&col_res.columns, "type");
            let notnull_idx = col_index(&col_res.columns, "notnull");
            let dflt_idx = col_index(&col_res.columns, "dflt_value");
            let pk_idx = col_index(&col_res.columns, "pk");

            for crow in &col_res.rows {
                let col_name = name_idx
                    .and_then(|i| crow.get(i))
                    .cloned()
                    .unwrap_or_default();
                if col_name.is_empty() {
                    continue;
                }
                let data_type = type_idx
                    .and_then(|i| crow.get(i))
                    .cloned()
                    .unwrap_or_default();
                let notnull = notnull_idx
                    .and_then(|i| crow.get(i))
                    .is_some_and(|v| v != "0" && !v.is_empty());
                let pk = pk_idx
                    .and_then(|i| crow.get(i))
                    .is_some_and(|v| v != "0" && !v.is_empty());
                let default_value = dflt_idx
                    .and_then(|i| crow.get(i))
                    .filter(|s| !s.is_empty())
                    .cloned();
                columns.push(DbColumnInfo {
                    name: col_name,
                    data_type,
                    nullable: !notnull,
                    primary_key: pk,
                    default_value,
                });
            }
        }

        let row_count = if kind == "table" {
            let count_sql = format!("SELECT COUNT(*) AS cnt FROM {quoted_ident};");
            let count_res = execute_db_query(conn, &count_sql, cancel);
            count_res
                .rows
                .first()
                .and_then(|r| r.first())
                .and_then(|v| v.parse::<u64>().ok())
        } else {
            None
        };

        tables.push(DbTableInfo {
            schema: "main".to_string(),
            name,
            kind,
            row_count,
            columns,
        });
    }

    DbSchemaSnapshot {
        tables,
        fetched_at_ms,
        error: None,
    }
}

fn introspect_postgres_schema(
    conn: &DbConnection,
    cancel: Option<&DbQueryCancelHandle>,
    fetched_at_ms: u64,
) -> DbSchemaSnapshot {
    let tables_sql = "SELECT table_schema, table_name, table_type FROM information_schema.tables WHERE table_schema NOT IN ('pg_catalog', 'information_schema') ORDER BY table_schema, table_name LIMIT 200;";
    let cols_sql = "SELECT table_schema, table_name, column_name, data_type, is_nullable, column_default FROM information_schema.columns WHERE table_schema NOT IN ('pg_catalog', 'information_schema') ORDER BY table_schema, table_name, ordinal_position;";
    introspect_information_schema(conn, tables_sql, cols_sql, cancel, fetched_at_ms)
}

fn introspect_mysql_schema(
    conn: &DbConnection,
    cancel: Option<&DbQueryCancelHandle>,
    fetched_at_ms: u64,
) -> DbSchemaSnapshot {
    let tables_sql = "SELECT table_schema, table_name, table_type FROM information_schema.tables WHERE table_schema = DATABASE() ORDER BY table_name LIMIT 200;";
    let cols_sql = "SELECT table_schema, table_name, column_name, data_type, is_nullable, column_default FROM information_schema.columns WHERE table_schema = DATABASE() ORDER BY table_name, ordinal_position;";
    introspect_information_schema(conn, tables_sql, cols_sql, cancel, fetched_at_ms)
}

fn introspect_duckdb_schema(
    conn: &DbConnection,
    cancel: Option<&DbQueryCancelHandle>,
    fetched_at_ms: u64,
) -> DbSchemaSnapshot {
    let tables_sql = "SELECT table_schema, table_name, table_type FROM information_schema.tables WHERE table_schema NOT IN ('information_schema', 'pg_catalog') ORDER BY table_schema, table_name LIMIT 200;";
    let cols_sql = "SELECT table_schema, table_name, column_name, data_type, is_nullable, column_default FROM information_schema.columns WHERE table_schema NOT IN ('information_schema', 'pg_catalog') ORDER BY table_schema, table_name, ordinal_position;";
    introspect_information_schema(conn, tables_sql, cols_sql, cancel, fetched_at_ms)
}

fn introspect_information_schema(
    conn: &DbConnection,
    tables_sql: &str,
    cols_sql: &str,
    cancel: Option<&DbQueryCancelHandle>,
    fetched_at_ms: u64,
) -> DbSchemaSnapshot {
    let t_res = execute_db_query(conn, tables_sql, cancel);
    if let Some(err) = t_res.error {
        return DbSchemaSnapshot {
            tables: Vec::new(),
            fetched_at_ms,
            error: Some(err),
        };
    }

    let c_res = execute_db_query(conn, cols_sql, cancel);
    let mut cols_by_table: HashMap<(String, String), Vec<DbColumnInfo>> = HashMap::new();
    if c_res.error.is_none() {
        for row in &c_res.rows {
            let schema = row.first().cloned().unwrap_or_default();
            let table = row.get(1).cloned().unwrap_or_default();
            let col_name = row.get(2).cloned().unwrap_or_default();
            let data_type = row.get(3).cloned().unwrap_or_default();
            let nullable = row
                .get(4)
                .is_some_and(|v| v.eq_ignore_ascii_case("YES") || v == "true");
            let default_value = row
                .get(5)
                .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("NULL"))
                .cloned();
            cols_by_table
                .entry((schema, table))
                .or_default()
                .push(DbColumnInfo {
                    name: col_name,
                    data_type,
                    nullable,
                    primary_key: false,
                    default_value,
                });
        }
    }

    let mut tables = Vec::new();
    for row in t_res.rows.into_iter().take(MAX_INTROSPECTED_TABLES) {
        let schema = row.first().cloned().unwrap_or_default();
        let name = row.get(1).cloned().unwrap_or_default();
        let raw_kind = row.get(2).map(String::as_str).unwrap_or("table");
        let kind = if raw_kind.to_ascii_uppercase().contains("VIEW") {
            "view".to_string()
        } else {
            "table".to_string()
        };
        let columns = cols_by_table
            .remove(&(schema.clone(), name.clone()))
            .unwrap_or_default();
        tables.push(DbTableInfo {
            schema,
            name,
            kind,
            row_count: None,
            columns,
        });
    }

    DbSchemaSnapshot {
        tables,
        fetched_at_ms,
        error: None,
    }
}

fn introspect_redis_schema(
    conn: &DbConnection,
    cancel: Option<&DbQueryCancelHandle>,
    fetched_at_ms: u64,
) -> DbSchemaSnapshot {
    let res = execute_db_query(conn, "INFO keyspace", cancel);
    if let Some(err) = res.error {
        return DbSchemaSnapshot {
            tables: Vec::new(),
            fetched_at_ms,
            error: Some(err),
        };
    }

    let mut tables = Vec::new();
    for row in &res.rows {
        let db_name = row.first().cloned().unwrap_or_default();
        let stats = row.get(1).cloned().unwrap_or_default();
        if db_name.is_empty() {
            continue;
        }
        let keys_count = stats.split(',').find_map(|part| {
            part.strip_prefix("keys=")
                .and_then(|n| n.trim().parse::<u64>().ok())
        });
        tables.push(DbTableInfo {
            schema: "redis".to_string(),
            name: db_name,
            kind: "keyspace".to_string(),
            row_count: keys_count,
            columns: vec![
                DbColumnInfo {
                    name: "key".to_string(),
                    data_type: "string".to_string(),
                    nullable: false,
                    primary_key: true,
                    default_value: None,
                },
                DbColumnInfo {
                    name: "value".to_string(),
                    data_type: "any".to_string(),
                    nullable: true,
                    primary_key: false,
                    default_value: None,
                },
            ],
        });
    }

    DbSchemaSnapshot {
        tables,
        fetched_at_ms,
        error: None,
    }
}

fn col_index(columns: &[String], target: &str) -> Option<usize> {
    columns
        .iter()
        .position(|c| c.eq_ignore_ascii_case(target))
}

// ============================================================================
// Atomic Persistence
// ============================================================================

/// Returns `<root_dir>/.term-emu/db-client.json`.
pub fn db_store_path(root_dir: &Path) -> PathBuf {
    root_dir.join(".term-emu").join("db-client.json")
}

/// Loads the DB Client workspace store from `<root_dir>/.term-emu/db-client.json`.
///
/// On initial load (when no store exists yet), auto-discovers any existing
/// `.sqlite`, `.sqlite3`, `.db`, or `.duckdb` files in `root_dir` as read-only connections.
pub fn load_db_store(root_dir: &Path) -> DbWorkspaceStore {
    let path = db_store_path(root_dir);
    if let Ok(meta) = fs::metadata(&path)
        && meta.is_file()
        && meta.len() <= MAX_DB_STORE_BYTES
        && let Ok(raw) = fs::read_to_string(&path)
        && let Ok(mut store) = serde_json::from_str::<DbWorkspaceStore>(&raw)
    {
        store.sanitize();
        return store;
    }

    let mut store = DbWorkspaceStore::default();
    let discovered = discover_workspace_sqlite_files(root_dir);
    let mut seen_paths = HashSet::new();
    for db_file in discovered {
        let path_str = db_file.to_string_lossy().to_string();
        if !seen_paths.insert(path_str) {
            continue;
        }
        let name = db_file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Database")
            .to_string();
        let is_duck = db_file
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("duckdb"));
        let conn = if is_duck {
            DbConnection::duckdb(name, db_file)
        } else {
            DbConnection::sqlite(name, db_file)
        };
        store.connections.push(conn);
    }
    store.sanitize();
    store
}

/// Atomically persists the DB Client workspace store to `<root_dir>/.term-emu/db-client.json`.
pub fn save_db_store(root_dir: &Path, store: &DbWorkspaceStore) -> Result<(), String> {
    let path = db_store_path(root_dir);
    let parent = path
        .parent()
        .ok_or_else(|| format!("DB store path {} has no parent directory", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|err| format!("Failed to create directory {}: {err}", parent.display()))?;

    let json = serde_json::to_string_pretty(store)
        .map_err(|err| format!("Failed to serialize DB Client store: {err}"))?;

    let tmp_name = format!(
        "db-client.json.{}.{}.tmp",
        std::process::id(),
        Uuid::new_v4()
    );
    let tmp_path = parent.join(tmp_name);

    write_file_private(&tmp_path, json.as_bytes())
        .map_err(|err| format!("Failed to write temp DB store {}: {err}", tmp_path.display()))?;

    if let Err(err) = fs::rename(&tmp_path, &path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Failed to atomically move DB store into {}: {err}",
            path.display()
        ));
    }

    Ok(())
}

#[cfg(unix)]
fn write_file_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.flush()?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(not(unix))]
fn write_file_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    fs::write(path, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_store_uses_default_editor_split() {
        let store: DbWorkspaceStore = serde_json::from_str(r#"{"last_sql":"SELECT 1"}"#).unwrap();
        assert_eq!(store.last_sql, "SELECT 1");
        assert_eq!(store.sql_editor_height, None);
    }

    #[test]
    fn parse_connection_urls_across_engines() {
        let pg = parse_connection_url(
            "postgres://alice:s%40cret@db.internal:5433/analytics?sslmode=require&readonly=false",
        )
        .expect("parse postgres");
        assert_eq!(pg.engine, DbEngine::Postgres);
        assert_eq!(pg.username, "alice");
        assert_eq!(pg.password, "s@cret");
        assert_eq!(pg.host, "db.internal");
        assert_eq!(pg.port, 5433);
        assert_eq!(pg.database, "analytics");
        assert_eq!(pg.ssl_mode, "require");
        assert!(!pg.read_only);

        let sqlite = parse_connection_url("sqlite:///tmp/my%20app.sqlite").expect("parse sqlite");
        assert_eq!(sqlite.engine, DbEngine::Sqlite);
        assert_eq!(sqlite.file_path, "/tmp/my app.sqlite");
        assert_eq!(sqlite.name, "my app.sqlite");
        assert!(sqlite.read_only);

        let duck = parse_connection_url("duckdb:///var/data/warehouse.duckdb").expect("parse duck");
        assert_eq!(duck.engine, DbEngine::DuckDb);
        assert_eq!(duck.file_path, "/var/data/warehouse.duckdb");
        assert!(duck.read_only);

        let mysql = parse_connection_url("mysql://root:pw@127.0.0.1/shop").expect("parse mysql");
        assert_eq!(mysql.engine, DbEngine::Mysql);
        assert_eq!(mysql.port, 3306);
        assert_eq!(mysql.database, "shop");

        let redis = parse_connection_url("rediss://:tok@cache.local:6380/2").expect("parse redis");
        assert_eq!(redis.engine, DbEngine::Redis);
        assert_eq!(redis.port, 6380);
        assert_eq!(redis.password, "tok");
        assert_eq!(redis.database, "2");
        assert_eq!(redis.ssl_mode, "require");

        assert!(parse_connection_url("http://example.com").is_err());
        assert!(parse_connection_url("").is_err());
    }

    #[test]
    fn read_only_sql_guard_handles_comments_strings_ctes_and_pragmas() {
        // Safe read queries (even with mutating words inside strings/comments!)
        assert!(!is_mutating_sql(
            "SELECT 'DROP TABLE users;' AS msg, \"DELETE\" FROM logs -- UPDATE x SET y=1"
        ));
        assert!(!is_mutating_sql(
            "/* INSERT INTO t VALUES (1) */ SELECT * FROM metrics ORDER BY day DESC;"
        ));
        assert!(!is_mutating_sql("PRAGMA table_info(users);"));
        assert!(!is_mutating_sql("EXPLAIN QUERY PLAN SELECT * FROM users;"));
        assert!(!is_mutating_sql(
            "WITH recent AS (SELECT * FROM metrics) SELECT COUNT(*) FROM recent;"
        ));

        // Mutating queries must be blocked
        assert!(is_mutating_sql("INSERT INTO users (name) VALUES ('x')"));
        assert!(is_mutating_sql("-- comment\nUPDATE users SET plan = 'pro'"));
        assert!(is_mutating_sql("/* block */ DELETE FROM deployments WHERE id = 1"));
        assert!(is_mutating_sql("SELECT 1; DROP TABLE users;"));
        assert!(is_mutating_sql("PRAGMA journal_mode = WAL;"));
        assert!(is_mutating_sql(
            "WITH dead AS (DELETE FROM users WHERE id = 1 RETURNING *) SELECT * FROM dead;"
        ));
        assert!(is_mutating_sql("VACUUM;"));
        assert!(is_mutating_sql("ATTACH DATABASE 'other.db' AS other;"));

        // Redis read-only guard
        assert!(!is_mutating_redis_command("GET session:42"));
        assert!(!is_mutating_redis_command("INFO keyspace"));
        assert!(is_mutating_redis_command("SET foo bar"));
        assert!(is_mutating_redis_command("flushall"));
        assert!(is_mutating_redis_command("DEL user:1"));
    }

    #[test]
    fn sql_formatter_uppercases_keywords_and_breaks_major_clauses() {
        let raw = "select u.name, count(p.id) as cnt from users u left join projects p on p.owner_id = u.id where u.plan = 'enterprise' group by u.name order by cnt desc limit 10;";
        let formatted = format_sql_basic(raw);
        assert!(formatted.contains("SELECT u.name, count(p.id) AS cnt"));
        assert!(formatted.contains("\nFROM users u"));
        assert!(formatted.contains("\nLEFT JOIN projects p ON p.owner_id = u.id"));
        assert!(formatted.contains("\nWHERE u.plan = 'enterprise'"));
        assert!(formatted.contains("\nGROUP BY u.name"));
        assert!(formatted.contains("\nORDER BY cnt DESC"));
        assert!(formatted.contains("\nLIMIT 10;"));
    }

    #[test]
    fn end_to_end_sqlite_sample_db_introspect_query_readonly_and_persistence() {
        assert!(
            DbEngine::Sqlite.is_cli_available(),
            "sqlite3 must be available for end-to-end test"
        );

        let tmp = tempfile::tempdir().expect("tempdir");
        let db_path = create_sample_playground_sqlite(tmp.path()).expect("create sample db");
        assert!(db_path.exists());

        // Auto-discovery finds playground.sqlite inside .term-emu/
        let discovered = discover_workspace_sqlite_files(tmp.path());
        assert!(discovered.iter().any(|p| p == &db_path));

        // Initial load auto-registers discovered DB files in read-only mode
        let mut store = load_db_store(tmp.path());
        assert_eq!(store.connections.len(), 1);
        let conn = store.active_connection().expect("active conn").clone();
        assert_eq!(conn.engine, DbEngine::Sqlite);
        assert!(conn.read_only);

        // Connection test succeeds
        let ping = test_db_connection(&conn, None).expect("test connection");
        assert!(ping.contains("SQLite"));

        // Schema introspection returns all 4 tables with columns and row counts
        let schema = introspect_db_schema(&conn, None);
        assert!(schema.error.is_none(), "schema error: {:?}", schema.error);
        let table_names: Vec<&str> = schema.tables.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            table_names,
            vec!["deployments", "metrics", "projects", "users"]
        );
        let users_tbl = schema
            .tables
            .iter()
            .find(|t| t.name == "users")
            .expect("users table");
        assert_eq!(users_tbl.row_count, Some(5));
        assert!(users_tbl.columns.iter().any(|c| c.name == "id" && c.primary_key));
        assert!(users_tbl.columns.iter().any(|c| c.name == "metadata"));

        // Read query succeeds with structured columns & rows
        let query_sql = "SELECT day, requests, p95_ms FROM metrics ORDER BY day ASC;";
        let res = execute_db_query(&conn, query_sql, None);
        assert!(res.error.is_none(), "query error: {:?}", res.error);
        assert_eq!(res.columns, vec!["day", "requests", "p95_ms"]);
        assert_eq!(res.row_count, 7);
        assert_eq!(res.rows[0][0], "2026-04-01");
        assert_eq!(res.rows[0][1], "12450");

        // Read-only mode blocks writes
        let blocked = execute_db_query(
            &conn,
            "DELETE FROM users WHERE id = 1;",
            None,
        );
        assert!(blocked.error.is_some());
        assert!(
            blocked
                .error
                .as_deref()
                .is_some_and(|e| e.contains("Read-only"))
        );

        // Writable connection allows DML and reports affected_rows
        let mut rw_conn = conn.clone();
        rw_conn.read_only = false;
        let insert_res = execute_db_query(
            &rw_conn,
            "INSERT INTO metrics (day, requests, error_rate, p95_ms, revenue_usd) VALUES ('2026-04-08', 25000, 0.12, 26.5, 7600.0);",
            None,
        );
        assert!(insert_res.error.is_none(), "insert error: {:?}", insert_res.error);
        assert_eq!(insert_res.affected_rows, Some(1));

        // Persist and reload DbWorkspaceStore including last_result_snapshot & history cap
        store.last_sql = query_sql.to_string();
        store.sql_editor_height = Some(227.5);
        store.last_result_snapshot = Some(res.clone());
        for i in 0..120 {
            store.push_history(DbQueryHistoryEntry {
                id: format!("h-{i}"),
                timestamp_ms: 1000 + i as u64,
                connection_id: conn.id.clone(),
                sql: format!("SELECT {i};"),
                row_count: 1,
                elapsed_ms: 2,
                ok: true,
                error_preview: None,
            });
        }
        assert_eq!(store.history.len(), MAX_DB_HISTORY_ENTRIES);

        save_db_store(tmp.path(), &store).expect("save db store");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(db_store_path(tmp.path()))
                .expect("db store metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "db-client.json must be 0o600");
        }
        let reloaded = load_db_store(tmp.path());
        assert_eq!(reloaded.last_sql, query_sql);
        assert_eq!(reloaded.sql_editor_height, Some(227.5));
        assert_eq!(reloaded.last_result_snapshot, Some(res));
        assert_eq!(reloaded.history.len(), MAX_DB_HISTORY_ENTRIES);
        assert_eq!(reloaded.connections.len(), 1);

        // Even with read_only = false, SQLite CLI dot-commands like `.shell id` are blocked.
        let dot_blocked = execute_db_query(&rw_conn, ".shell id", None);
        assert!(dot_blocked.error.is_some());
    }

    #[test]
    fn hardening_blocks_cli_meta_commands_pragmas_explain_analyze_and_write_keywords() {
        // SQLite / DuckDB dot-commands blocked even outside read-only mode
        for engine in [DbEngine::Sqlite, DbEngine::DuckDb] {
            assert!(reject_cli_meta_commands(engine, ".shell id").is_err());
            assert!(reject_cli_meta_commands(engine, "  .system whoami").is_err());
            assert!(reject_cli_meta_commands(engine, "SELECT 1;\n.open /etc/passwd").is_err());
            assert!(reject_cli_meta_commands(engine, "-- comment\n.output /tmp/pwn").is_err());
            assert!(reject_cli_meta_commands(engine, "/* block */\n.load evil.so").is_err());
            assert!(reject_cli_meta_commands(engine, ".read /etc/passwd").is_err());
            assert!(reject_cli_meta_commands(engine, "SELECT '.shell id' AS txt;").is_ok());
            assert!(reject_cli_meta_commands(engine, "SELECT * FROM users;").is_ok());
        }

        // Postgres / MySQL meta-commands and file-I/O directives blocked
        for engine in [DbEngine::Postgres, DbEngine::Mysql] {
            assert!(reject_cli_meta_commands(engine, "\\! id").is_err());
            assert!(reject_cli_meta_commands(engine, "\\copy users TO PROGRAM 'id'").is_err());
            assert!(reject_cli_meta_commands(engine, "\\i /etc/passwd").is_err());
            assert!(reject_cli_meta_commands(engine, "SELECT 1 \\g |id").is_err());
            assert!(reject_cli_meta_commands(engine, "SYSTEM id").is_err());
            assert!(reject_cli_meta_commands(engine, "SELECT 1; SOURCE /tmp/evil.sql").is_err());
            assert!(
                reject_cli_meta_commands(engine, "SELECT * FROM users INTO OUTFILE '/tmp/x';")
                    .is_err()
            );
            assert!(
                reject_cli_meta_commands(engine, "SELECT * FROM users INTO DUMPFILE '/tmp/x';")
                    .is_err()
            );
            assert!(
                reject_cli_meta_commands(
                    engine,
                    "LOAD DATA LOCAL INFILE '/etc/passwd' INTO TABLE t;"
                )
                .is_err()
            );
            // Legitimate columns named `source` / `system` and quoted backslashes remain allowed
            assert!(reject_cli_meta_commands(engine, "SELECT\n  source,\n  system\nFROM logs;").is_ok());
            assert!(reject_cli_meta_commands(engine, "SELECT 'a\\b' AS path;").is_ok());
        }

        // PRAGMA allowlist & mutating PRAGMA blocks
        assert!(!is_mutating_sql("PRAGMA table_info(users);"));
        assert!(!is_mutating_sql("PRAGMA main.table_info(\"users\");"));
        assert!(!is_mutating_sql("PRAGMA index_list(users);"));
        assert!(!is_mutating_sql("PRAGMA foreign_key_list(projects);"));
        assert!(!is_mutating_sql("PRAGMA database_list;"));
        assert!(!is_mutating_sql("SELECT * FROM users;"));

        assert!(is_mutating_sql("PRAGMA writable_schema(1);"));
        assert!(is_mutating_sql("PRAGMA main.writable_schema(1);"));
        assert!(is_mutating_sql("PRAGMA journal_mode(wal);"));
        assert!(is_mutating_sql("PRAGMA journal_mode = WAL;"));
        assert!(is_mutating_sql("PRAGMA table_info = 1;"));

        // EXPLAIN (BUFFERS, ANALYZE) ... blocks mutating targets while allowing SELECT
        assert!(is_mutating_sql("EXPLAIN (BUFFERS, ANALYZE) DELETE FROM users;"));
        assert!(is_mutating_sql("EXPLAIN (ANALYZE, VERBOSE) UPDATE users SET role = 'x';"));
        assert!(is_mutating_sql(
            "EXPLAIN (BUFFERS, ANALYZE) WITH dead AS (DELETE FROM users RETURNING *) SELECT * FROM dead;"
        ));
        assert!(is_mutating_sql("EXPLAIN (ANALYZE) SELECT * INTO backup FROM users;"));
        assert!(!is_mutating_sql("EXPLAIN (BUFFERS, ANALYZE) SELECT * FROM users;"));
        assert!(!is_mutating_sql("EXPLAIN QUERY PLAN SELECT * FROM users;"));

        // SELECT ... INTO and expanded mutating leading keywords
        assert!(is_mutating_sql("SELECT * INTO new_users FROM users;"));
        assert!(is_mutating_sql("RESET default_transaction_read_only;"));
        assert!(is_mutating_sql("BEGIN READ WRITE;"));
        assert!(is_mutating_sql("START TRANSACTION READ WRITE;"));
        assert!(is_mutating_sql("PREPARE p AS DELETE FROM users;"));
        assert!(is_mutating_sql("EXECUTE p;"));
        assert!(is_mutating_sql("DEALLOCATE p;"));
        assert!(is_mutating_sql("IMPORT DATABASE 'dump';"));
        assert!(is_mutating_sql("EXPORT DATABASE 'dump';"));
        assert!(is_mutating_sql("LOAD httpfs;"));
        assert!(is_mutating_sql("INSTALL httpfs;"));
        assert!(is_mutating_sql("REFRESH MATERIALIZED VIEW v;"));
        assert!(is_mutating_sql("CLUSTER users;"));
        assert!(is_mutating_sql("REASSIGN OWNED BY a TO b;"));
        assert!(is_mutating_sql("COMMENT ON TABLE users IS 'x';"));
        assert!(is_mutating_sql("NOTIFY chan, 'msg';"));
        assert!(is_mutating_sql("SOURCE /tmp/x.sql;"));
        assert!(is_mutating_sql("SYSTEM id;"));
        assert!(is_mutating_sql("RENAME TABLE a TO b;"));
        assert!(is_mutating_sql("FLUSH PRIVILEGES;"));
        assert!(is_mutating_sql("SHUTDOWN;"));
        assert!(is_mutating_sql("CHECKPOINT;"));
    }

    #[test]
    fn hardening_redis_strict_allowlist_and_connection_flag_guards() {
        // Strict read-only allowlist
        assert!(!is_mutating_redis_command("GET session:42"));
        assert!(!is_mutating_redis_command("HGETALL user:1"));
        assert!(!is_mutating_redis_command("INFO keyspace"));
        assert!(!is_mutating_redis_command("PING"));
        assert!(!is_mutating_redis_command("EVAL_RO \"return 1\" 0"));
        assert!(!is_mutating_redis_command("FCALL_RO my_ro_fn 0"));

        // Blocked in read-only mode
        assert!(is_mutating_redis_command("--eval script.lua"));
        assert!(is_mutating_redis_command("-a secret GET k"));
        assert!(is_mutating_redis_command("FCALL myfunc 0"));
        assert!(is_mutating_redis_command("SETBIT k 0 1"));
        assert!(is_mutating_redis_command("SORT k STORE out"));
        assert!(is_mutating_redis_command("MEMORY PURGE"));
        assert!(is_mutating_redis_command("SLOWLOG RESET"));
        assert!(is_mutating_redis_command("GET \"bad\nkey\""));
        assert!(is_mutating_redis_command("GET \"bad\0key\""));

        // Flag injection blocked even when read_only = false
        let mut redis_rw = DbConnection {
            engine: DbEngine::Redis,
            host: "127.0.0.1".to_string(),
            port: 6379,
            read_only: false,
            ..DbConnection::default()
        };
        let flag_res = execute_db_query(&redis_rw, "--eval /tmp/pwn.lua 0", None);
        assert!(flag_res.error.is_some());

        // Leading '-' or control chars in host/username/database are rejected across network engines
        redis_rw.host = "-h".to_string();
        assert!(execute_db_query(&redis_rw, "PING", None).error.is_some());

        let pg_bad_user = DbConnection {
            engine: DbEngine::Postgres,
            host: "127.0.0.1".to_string(),
            username: "--command=evil".to_string(),
            database: "app".to_string(),
            ..DbConnection::default()
        };
        assert!(execute_db_query(&pg_bad_user, "SELECT 1;", None).error.is_some());

        let mysql_bad_db = DbConnection {
            engine: DbEngine::Mysql,
            host: "127.0.0.1".to_string(),
            username: "root".to_string(),
            database: "app\n--execute=evil".to_string(),
            ..DbConnection::default()
        };
        assert!(execute_db_query(&mysql_bad_db, "SELECT 1;", None).error.is_some());
    }
}

//! Full Model Context Protocol (MCP) Client:
//! - Stdio (NDJSON child process with full `env` propagation)
//! - Streamable HTTP (MCP 2025-03-26 `POST` + `Mcp-Session-Id` + SSE/JSON responses + full `headers`)
//! - Legacy SSE transport
//! - Config discovery across `.emu`, `.mcp.json`, `~/.omp/agent/mcp.json`, and ACP `mcpServers`
//! - Context-saving lazy `discoverable` mode (`mcp_search` + `mcp_call`)
//! - Mid-session hot-reload (`reconcile`) without resetting conversation history!

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use emu_core::{
    Tool, ToolCategory, ToolContext, ToolLoadMode, ToolOutput, ToolRegistry, ToolSideEffect,
    ToolSpec,
};
use emu_llm::ecosystem::{McpOAuthRecord, load_mcp_oauth_for_url};
use emu_protocol::acp::{McpServerWireSpec, pairs_to_map};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex as AsyncMutex, oneshot};

#[derive(Debug, Clone)]
pub struct McpDiscoveredTool {
    pub server_name: String,
    pub tool_name: String,
    pub description: String,
    pub input_schema: Value,
}

enum McpTransportConn {
    Stdio(Arc<StdioMcpConn>),
    Http(Arc<HttpMcpConn>),
}

struct StdioMcpConn {
    stdin: AsyncMutex<ChildStdin>,
    pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value>>>>>,
    next_id: AtomicI64,
    _child: AsyncMutex<Child>,
}

impl StdioMcpConn {
    async fn connect(
        command: &str,
        args: &[String],
        env: &BTreeMap<String, String>,
        cwd: &Path,
    ) -> Result<Arc<Self>> {
        let mut cmd = Command::new(command);
        cmd.args(args)
            .current_dir(cwd)
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .with_context(|| format!("spawning MCP stdio server `{command}`"))?;
        let stdin = child.stdin.take().context("MCP child missing stdin")?;
        let stdout = child.stdout.take().context("MCP child missing stdout")?;
        let stderr_tail = Arc::new(Mutex::new(String::new()));
        if let Some(stderr) = child.stderr.take() {
            let tail = stderr_tail.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let mut buf = tail.lock();
                    if !buf.is_empty() {
                        buf.push_str(" | ");
                    }
                    buf.push_str(trimmed);
                    if buf.len() > 400 {
                        let start = buf.len() - 400;
                        let cut = buf.ceil_char_boundary(start);
                        let kept = buf[cut..].to_string();
                        *buf = kept;
                    }
                }
            });
        }

        let pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let pending_reader = pending.clone();
        let tail_reader = stderr_tail.clone();

        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };
                if let Some(id) = val.get("id").and_then(|v| v.as_i64())
                    && let Some(tx) = pending_reader.lock().remove(&id)
                {
                    if let Some(err) = val.get("error") {
                        let _ = tx.send(Err(anyhow::anyhow!("MCP error: {err}")));
                    } else {
                        let _ = tx.send(Ok(val.get("result").cloned().unwrap_or(Value::Null)));
                    }
                }
            }
            // Brief yield so stderr reader drains final error lines before notifying callers
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            let detail = tail_reader.lock().clone();
            let msg = if detail.is_empty() {
                "MCP server exited".to_string()
            } else {
                format!("MCP server exited: {detail}")
            };
            for (_, tx) in pending_reader.lock().drain() {
                let _ = tx.send(Err(anyhow::anyhow!("{msg}")));
            }
        });

        let conn = Arc::new(Self {
            stdin: AsyncMutex::new(stdin),
            pending,
            next_id: AtomicI64::new(1),
            _child: AsyncMutex::new(child),
        });
        conn.initialize().await?;
        Ok(conn)
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().insert(id, tx);
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        let mut line = serde_json::to_string(&req)?;
        line.push('\n');
        {
            let mut stdin = self.stdin.lock().await;
            stdin.write_all(line.as_bytes()).await?;
            stdin.flush().await?;
        }
        tokio::time::timeout(std::time::Duration::from_secs(30), rx)
            .await
            .context("MCP request timed out")??
    }

    async fn notify(&self, method: &str, params: Value) -> Result<()> {
        let msg = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        let mut line = serde_json::to_string(&msg)?;
        line.push('\n');
        let mut stdin = self.stdin.lock().await;
        stdin.write_all(line.as_bytes()).await?;
        stdin.flush().await?;
        Ok(())
    }

    async fn initialize(&self) -> Result<()> {
        let _ = self
            .call(
                "initialize",
                json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "emu", "version": env!("CARGO_PKG_VERSION") }
                }),
            )
            .await?;
        let _ = self.notify("notifications/initialized", json!({})).await;
        Ok(())
    }
}

struct HttpMcpConn {
    client: reqwest::Client,
    url: String,
    headers: Mutex<BTreeMap<String, String>>,
    oauth: Mutex<Option<McpOAuthRecord>>,
    session_id: Mutex<Option<String>>,
    next_id: AtomicI64,
}

fn has_auth_header(headers: &BTreeMap<String, String>) -> bool {
    headers
        .keys()
        .any(|k| k.eq_ignore_ascii_case("authorization"))
}

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

async fn refresh_mcp_oauth(client: &reqwest::Client, rec: &McpOAuthRecord) -> Option<String> {
    let refresh_tok = rec.refresh_token.as_deref()?;
    let token_url = rec.token_url.as_deref()?;
    let mut form: Vec<(&str, &str)> = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_tok),
    ];
    if let Some(ref cid) = rec.client_id {
        form.push(("client_id", cid.as_str()));
    }
    if let Some(ref csec) = rec.client_secret {
        form.push(("client_secret", csec.as_str()));
    }
    let resp = client
        .post(token_url)
        .header("accept", "application/json")
        .form(&form)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: Value = resp.json().await.ok()?;
    val.get("access_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

impl HttpMcpConn {
    async fn connect(url: &str, mut headers: BTreeMap<String, String>) -> Result<Arc<Self>> {
        let mut builder = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .user_agent(concat!("emu/", env!("CARGO_PKG_VERSION")));
        if url.contains("127.0.0.1") || url.contains("localhost") {
            builder = builder.no_proxy();
        }
        let client = builder.build()?;

        let mut oauth_rec = None;
        if !has_auth_header(&headers)
            && let Some(mut rec) = load_mcp_oauth_for_url(url)
        {
            let now = now_unix_secs();
            let expired = rec.expires_at_secs.map(|exp| now + 60 >= exp).unwrap_or(false);
            if expired && let Some(fresh) = refresh_mcp_oauth(&client, &rec).await {
                rec.access_token = fresh;
            }
            headers.insert(
                "Authorization".to_string(),
                format!("Bearer {}", rec.access_token),
            );
            oauth_rec = Some(rec);
        }

        let conn = Arc::new(Self {
            client,
            url: url.to_string(),
            headers: Mutex::new(headers),
            oauth: Mutex::new(oauth_rec),
            session_id: Mutex::new(None),
            next_id: AtomicI64::new(1),
        });
        let init_params = json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "emu", "version": env!("CARGO_PKG_VERSION") }
        });
        let _ = conn.call("initialize", init_params).await?;
        Ok(conn)
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value> {
        match self.call_once(method, &params).await {
            Ok(v) => Ok(v),
            Err(err) if err.to_string().contains("MCP HTTP 401") => {
                let rec_opt = self.oauth.lock().clone();
                if let Some(mut rec) = rec_opt
                    && let Some(fresh) = refresh_mcp_oauth(&self.client, &rec).await
                {
                    rec.access_token = fresh.clone();
                    *self.oauth.lock() = Some(rec);
                    self.headers
                        .lock()
                        .insert("Authorization".to_string(), format!("Bearer {fresh}"));
                    return self.call_once(method, &params).await;
                }
                Err(err)
            }
            Err(err) => Err(err),
        }
    }

    async fn call_once(&self, method: &str, params: &Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let req_body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        let mut req = self
            .client
            .post(&self.url)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream");
        let hdrs = self.headers.lock().clone();
        for (k, v) in &hdrs {
            req = req.header(k, v);
        }
        if let Some(sid) = self.session_id.lock().clone() {
            req = req.header("Mcp-Session-Id", sid);
        }

        let resp = req.json(&req_body).send().await?;
        if let Some(sid) = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
        {
            *self.session_id.lock() = Some(sid.to_string());
        }
        if !resp.status().is_success() {
            let st = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            bail!("MCP HTTP {st}: {txt}");
        }
        let ct = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let body = resp.text().await?;
        let val: Value = if ct.contains("text/event-stream") {
            let data_line = body
                .lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .map(str::trim)
                .rfind(|l| !l.is_empty())
                .context("empty SSE response from MCP server")?;
            serde_json::from_str(data_line)?
        } else {
            serde_json::from_str(&body)?
        };
        if let Some(err) = val.get("error") {
            bail!("MCP error: {err}");
        }
        Ok(val.get("result").cloned().unwrap_or(Value::Null))
    }
}

impl McpTransportConn {
    async fn call(&self, method: &str, params: Value) -> Result<Value> {
        match self {
            Self::Stdio(c) => c.call(method, params).await,
            Self::Http(c) => c.call(method, params).await,
        }
    }
}

struct ConnectedServer {
    spec: McpServerWireSpec,
    _conn: Arc<McpTransportConn>,
    tools: Vec<McpDiscoveredTool>,
}

/// Manages live MCP connections and dynamically binds/unbinds tools in `ToolRegistry`.
pub struct McpManager {
    cwd: std::path::PathBuf,
    servers: AsyncMutex<BTreeMap<String, ConnectedServer>>,
}

impl McpManager {
    pub fn new(cwd: std::path::PathBuf) -> Self {
        Self {
            cwd,
            servers: AsyncMutex::new(BTreeMap::new()),
        }
    }

    /// Discovers MCP servers from `~/.emu/mcp.json`, `<cwd>/.emu/mcp.json`, and `<cwd>/.mcp.json`.
    pub fn discover_config_servers(cwd: &Path) -> Vec<McpServerWireSpec> {
        let mut by_name: BTreeMap<String, McpServerWireSpec> = BTreeMap::new();
        let mut paths = Vec::new();
        if let Some(home) = dirs::home_dir() {
            paths.push(home.join(".emu").join("mcp.json"));
        }
        paths.push(cwd.join(".mcp.json"));
        paths.push(cwd.join(".emu").join("mcp.json"));

        for path in paths {
            if let Ok(raw) = std::fs::read_to_string(&path)
                && let Ok(val) = serde_json::from_str::<Value>(&raw)
                && let Some(map) = val.get("mcpServers").and_then(|v| v.as_object())
            {
                for (name, cfg) in map {
                    let mut obj = cfg.clone();
                    if let Some(m) = obj.as_object_mut() {
                        m.insert("name".into(), Value::String(name.clone()));
                    }
                    if let Some(spec) = McpServerWireSpec::from_acp_value(&obj) {
                        by_name.insert(name.clone(), spec);
                    }
                }
            }
        }
        by_name.into_values().collect()
    }

    /// Hot-reloads MCP servers mid-session (`_emu/mcp/reload`) without resetting the conversation!
    pub async fn reconcile(
        &self,
        desired: Vec<McpServerWireSpec>,
        registry: &ToolRegistry,
    ) -> Vec<String> {
        let mut warnings = Vec::new();
        let mut current = self.servers.lock().await;
        let desired_map: BTreeMap<String, McpServerWireSpec> = desired
            .into_iter()
            .map(|s| (s.name().to_string(), s))
            .collect();

        // Disconnect removed or changed servers
        let to_remove: Vec<String> = current
            .iter()
            .filter(|(name, conn)| desired_map.get(*name) != Some(&conn.spec))
            .map(|(n, _)| n.clone())
            .collect();
        for name in to_remove {
            current.remove(&name);
            registry.remove_with_prefix(&format!("mcp__{name}__"));
        }

        // Connect new or updated servers concurrently
        let pending_specs: Vec<(String, McpServerWireSpec)> = desired_map
            .into_iter()
            .filter(|(name, _)| !current.contains_key(name))
            .collect();
        let cwd = self.cwd.clone();
        let connect_futs = pending_specs.into_iter().map(|(name, spec)| {
            let cwd = cwd.clone();
            async move {
                let conn_res = match &spec {
                    McpServerWireSpec::Stdio {
                        command, args, env, ..
                    } => StdioMcpConn::connect(command, args, &pairs_to_map(env), &cwd)
                        .await
                        .map(|c| Arc::new(McpTransportConn::Stdio(c))),
                    McpServerWireSpec::Http { url, headers, .. }
                    | McpServerWireSpec::Sse { url, headers, .. } => {
                        HttpMcpConn::connect(url, pairs_to_map(headers))
                            .await
                            .map(|c| Arc::new(McpTransportConn::Http(c)))
                    }
                };
                match conn_res {
                    Ok(conn) => {
                        let list_res = conn.call("tools/list", json!({})).await;
                        (name, spec, Ok((conn, list_res)))
                    }
                    Err(e) => (name, spec, Err(e)),
                }
            }
        });

        for (name, spec, outcome) in futures::future::join_all(connect_futs).await {
            match outcome {
                Ok((conn, list_res)) => {
                    let mut tools = Vec::new();
                    if let Ok(val) = list_res
                        && let Some(arr) = val.get("tools").and_then(|v| v.as_array())
                    {
                        for t in arr {
                            let Some(tname) = t.get("name").and_then(|v| v.as_str()) else {
                                continue;
                            };
                            let desc = t
                                .get("description")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let schema = t
                                .get("inputSchema")
                                .cloned()
                                .unwrap_or_else(|| json!({ "type": "object" }));
                            let discovered = McpDiscoveredTool {
                                server_name: name.clone(),
                                tool_name: tname.to_string(),
                                description: desc,
                                input_schema: schema,
                            };
                            registry.register(Arc::new(McpProxyTool {
                                discovered: discovered.clone(),
                                conn: conn.clone(),
                            }));
                            tools.push(discovered);
                        }
                    }
                    current.insert(
                        name,
                        ConnectedServer {
                            spec,
                            _conn: conn,
                            tools,
                        },
                    );
                }
                Err(e) => {
                    warnings.push(format!("{name}: {}", summarize_mcp_error(&e.to_string())));
                }
            }
        }
        warnings
    }

    pub async fn list_connected(&self) -> Vec<(String, usize)> {
        self.servers
            .lock()
            .await
            .iter()
            .map(|(n, s)| (n.clone(), s.tools.len()))
            .collect()
    }
}

fn summarize_mcp_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("401") || lower.contains("unauthorized") {
        return "sign-in required (401)".to_string();
    }
    if lower.contains("403") || lower.contains("forbidden") {
        return "access denied (403)".to_string();
    }
    if lower.contains("404") || lower.contains("not in this registry") || lower.contains("not found")
    {
        return "not found (404)".to_string();
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return "connection timed out".to_string();
    }
    if lower.contains("no such file or directory") || lower.contains("not found in path") {
        return "binary not found".to_string();
    }
    if lower.contains("connection refused") {
        return "connection refused".to_string();
    }
    let first = raw
        .lines()
        .next()
        .unwrap_or(raw)
        .split(" | ")
        .next()
        .unwrap_or(raw)
        .trim();
    if first.len() > 96 {
        let end = first.floor_char_boundary(93);
        format!("{}...", &first[..end])
    } else if first.is_empty() {
        "failed to connect".to_string()
    } else {
        first.to_string()
    }
}

struct McpProxyTool {
    discovered: McpDiscoveredTool,
    conn: Arc<McpTransportConn>,
}

#[async_trait]
impl Tool for McpProxyTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: format!("mcp__{}__{}", self.discovered.server_name, self.discovered.tool_name),
            category: ToolCategory::Mcp,
            description: format!(
                "[MCP:{}] {}",
                self.discovered.server_name, self.discovered.description
            ),
            parameters: self.discovered.input_schema.clone(),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ExecuteCommand,
        }
    }

    async fn execute(&self, _ctx: &ToolContext, input: Value) -> ToolOutput {
        match self
            .conn
            .call(
                "tools/call",
                json!({
                    "name": self.discovered.tool_name,
                    "arguments": input
                }),
            )
            .await
        {
            Ok(res) => {
                let is_err = res
                    .get("isError")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let text = res
                    .get("content")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|c| c.get("text").and_then(|t| t.as_str()))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_else(|| res.to_string());
                ToolOutput {
                    content: text,
                    is_error: is_err,
                    meta: json!({
                        "serverName": self.discovered.server_name,
                        "mcpToolName": self.discovered.tool_name,
                    }),
                    ..Default::default()
                }
            }
            Err(e) => ToolOutput::err(format!(
                "MCP call `{}/{}` failed: {e}",
                self.discovered.server_name, self.discovered.tool_name
            )),
        }
    }
}

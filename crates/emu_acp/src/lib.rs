//! Complete Agent Client Protocol (ACP) v1 + `_emu/*` JSON-RPC 2.0 NDJSON server.
//!
//! Works seamlessly with both TermEmu (negotiating `_meta.emu_protocol = 1` to eliminate
//! all 10 OMP-era workarounds) and standard ACP editors (Zed, Neovim, JetBrains).

use anyhow::Result;
use async_trait::async_trait;
use emu_core::{
    AgentEvent, AgentRuntime, EmuConfig, InteractionHandler, PermissionPromptRequest,
    PermissionResolution, SessionStore, SubagentManager, ToolRegistry,
    tools_api::ClientFsBridge,
};
use emu_ide::IdeBundle;
use emu_llm::{AuthManager, ImageAttachment, LlmBackend, LlmClient, ModelCatalog};
use emu_protocol::acp::{
    ACP_SESSION_NOT_FOUND, AgentCapabilities, AuthMethod, ClientCapabilities, ConfigOption,
    ConfigOptionChoice, InitializeParams, InitializeResult, JsonRpcError, JsonRpcId,
    JsonRpcNotification, JsonRpcResponse, McpCapabilities, McpServerWireSpec, PeerInfo,
    PromptCapabilities, PromptContentBlock, PromptResultUsage, SessionForkParams,
    SessionForkResult, SessionListParams, SessionListResult, SessionLoadParams, SessionLoadResult,
    SessionNewParams, SessionNewResult, SessionPromptParams, SessionPromptResult,
    SlashCommandInputHint, SlashCommandWire, StopReason,
};
use emu_protocol::config_schema::{PermissionMode, SandboxMode, ThinkingEffort};
use emu_protocol::emu_ext::{
    EmuAuthUpdateParams, EmuConfigUpdateParams, EmuMcpReloadParams, EmuPolicyUpdateParams,
    EmuSteeringParams, EmuSubagentSteerParams, EmuUsageNotification, METHOD_EMU_AUTH_UPDATE,
    METHOD_EMU_CHECKPOINT_RECORDED, METHOD_EMU_COMPACTION_END, METHOD_EMU_COMPACTION_START,
    METHOD_EMU_CONFIG_UPDATE, METHOD_EMU_IRC, METHOD_EMU_MCP_RELOAD, METHOD_EMU_MODELS_LIST,
    METHOD_EMU_POLICY_UPDATE, METHOD_EMU_REDO, METHOD_EMU_RETRY_END, METHOD_EMU_RETRY_START,
    METHOD_EMU_SKILLS_RELOAD, METHOD_EMU_STARTUP_NOTICE, METHOD_EMU_STEERING,
    METHOD_EMU_SUBAGENT_PROGRESS, METHOD_EMU_SUBAGENT_STEER, METHOD_EMU_TREE_CHECKOUT,
    METHOD_EMU_TREE_LIST, METHOD_EMU_UNDO, METHOD_EMU_USAGE, NoticeSeverity, SkillInvocationMeta,
    StartupNoticeNotification, SteeringQueueMode,
};
use emu_protocol::{ACP_PROTOCOL_VERSION, EMU_PROTOCOL_VERSION};
use emu_tools::mcp::McpManager;
use emu_tools::shell_tool::BackgroundJobRegistry;
use emu_tools::termemu::{TermEmuSocketConfig, register_termemu_tools};
use parking_lot::{Mutex, RwLock};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Mutex as AsyncMutex, Notify, oneshot};

#[derive(Clone)]
pub struct AcpServerOptions {
    pub default_permission_mode: Option<PermissionMode>,
    pub default_sandbox_mode: Option<SandboxMode>,
    pub default_cwd: Option<PathBuf>,
}

impl Default for AcpServerOptions {
    fn default() -> Self {
        Self {
            default_permission_mode: None,
            default_sandbox_mode: None,
            default_cwd: None,
        }
    }
}

struct WireWriter {
    writer: AsyncMutex<Box<dyn AsyncWrite + Unpin + Send>>,
    pending_client_reqs: Mutex<HashMap<i64, oneshot::Sender<Result<Value>>>>,
    next_server_id: AtomicI64,
}

impl WireWriter {
    fn new(w: Box<dyn AsyncWrite + Unpin + Send>) -> Self {
        Self {
            writer: AsyncMutex::new(w),
            pending_client_reqs: Mutex::new(HashMap::new()),
            next_server_id: AtomicI64::new(10_000),
        }
    }

    async fn send_raw(&self, val: &Value) -> Result<()> {
        let mut line = serde_json::to_string(val)?;
        line.push('\n');
        let mut w = self.writer.lock().await;
        w.write_all(line.as_bytes()).await?;
        w.flush().await?;
        Ok(())
    }

    async fn send_response(&self, resp: JsonRpcResponse) {
        if let Ok(v) = serde_json::to_value(resp) {
            let _ = self.send_raw(&v).await;
        }
    }

    async fn send_notification(&self, method: &str, params: Value) {
        let notif = JsonRpcNotification {
            jsonrpc: "2.0".into(),
            method: method.into(),
            params: Some(params),
        };
        if let Ok(v) = serde_json::to_value(notif) {
            let _ = self.send_raw(&v).await;
        }
    }

    async fn call_client(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_server_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending_client_reqs.lock().insert(id, tx);
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        self.send_raw(&req).await?;
        tokio::time::timeout(std::time::Duration::from_secs(600), rx)
            .await
            .map_err(|_| anyhow::anyhow!("client callback `{method}` timed out"))??
    }

    fn complete_client_response(&self, id: i64, result: Option<Value>, error: Option<Value>) {
        if let Some(tx) = self.pending_client_reqs.lock().remove(&id) {
            if let Some(err) = error {
                let _ = tx.send(Err(anyhow::anyhow!("client error: {err}")));
            } else {
                let _ = tx.send(Ok(result.unwrap_or(Value::Null)));
            }
        }
    }
}

struct AcpInteractionHandler {
    wire: Arc<WireWriter>,
}

#[async_trait]
impl InteractionHandler for AcpInteractionHandler {
    async fn request_permission(&self, req: PermissionPromptRequest) -> PermissionResolution {
        let params = json!({
            "sessionId": req.session_id,
            "toolCall": {
                "toolCallId": req.tool_call_id,
                "title": req.title,
                "name": req.tool_name,
                "summary": req.reason,
                "rawInput": req.raw_input
            },
            "options": [
                { "optionId": "allow_once", "name": "Allow once", "kind": "allow_once" },
                { "optionId": "allow_session", "name": "Allow for session", "kind": "allow_always" },
                { "optionId": "reject_once", "name": "Deny", "kind": "reject_once" }
            ]
        });
        match self.wire.call_client("session/request_permission", params).await {
            Ok(val) => {
                let opt = val
                    .pointer("/outcome/optionId")
                    .or_else(|| val.get("optionId"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("reject_once");
                match opt {
                    "allow_once" | "allow" => PermissionResolution::AllowOnce,
                    "allow_session" | "allow_always" => PermissionResolution::AllowSession,
                    _ => PermissionResolution::Deny,
                }
            }
            Err(_) => PermissionResolution::Deny,
        }
    }

    async fn request_elicitation(
        &self,
        session_id: &str,
        message: String,
        schema: Value,
        meta: Option<Value>,
    ) -> Result<Value> {
        let mut params = json!({
            "sessionId": session_id,
            "message": message,
            "requestedSchema": schema,
        });
        if let Some(m) = meta {
            params["_meta"] = m;
        }
        self.wire.call_client("elicitation/create", params).await
    }
}

struct AcpClientFs {
    session_id: String,
    wire: Arc<WireWriter>,
    can_read: bool,
    can_write: bool,
}

#[async_trait]
impl ClientFsBridge for AcpClientFs {
    async fn read_text_file(&self, path: &str) -> Option<(String, bool)> {
        if !self.can_read {
            return None;
        }
        let res = self
            .wire
            .call_client(
                "fs/read_text_file",
                json!({ "sessionId": self.session_id, "path": path }),
            )
            .await
            .ok()?;
        let content = res.get("content")?.as_str()?.to_string();
        let dirty = res.get("dirty").and_then(|v| v.as_bool()).unwrap_or(false);
        Some((content, dirty))
    }

    async fn write_text_file(&self, path: &str, content: &str) -> Option<Result<()>> {
        if !self.can_write {
            return None;
        }
        let res = self
            .wire
            .call_client(
                "fs/write_text_file",
                json!({
                    "sessionId": self.session_id,
                    "path": path,
                    "content": content
                }),
            )
            .await
            .map(|_| ());
        Some(res)
    }
}

struct LiveAcpSession {
    runtime: AgentRuntime,
    subagents: Arc<SubagentManager>,
    mcp: Arc<McpManager>,
    flushed_turns: Arc<AtomicU64>,
    turn_flushed_notify: Arc<Notify>,
    _ide: IdeBundle,
    _event_task: tokio::task::JoinHandle<()>,
}

struct ServerState {
    opts: AcpServerOptions,
    llm: Arc<dyn LlmBackend>,
    catalog: Arc<RwLock<ModelCatalog>>,
    auth: Arc<AuthManager>,
    store: Arc<SessionStore>,
    wire: Arc<WireWriter>,
    client_caps: RwLock<ClientCapabilities>,
    client_is_termemu: RwLock<bool>,
    emu_ext_enabled: RwLock<bool>,
    sessions: AsyncMutex<HashMap<String, Arc<LiveAcpSession>>>,
}

/// Runs the production ACP v1 + `_emu/*` server on stdin/stdout.
pub async fn run_stdio_acp_server(opts: AcpServerOptions) -> Result<()> {
    let client = LlmClient::load_default()?;
    let catalog = client.catalog.clone();
    let auth = client.auth.clone();
    let store = Arc::new(SessionStore::open_default()?);
    let _ = store.recover_interrupted_turns();

    let stdin = tokio::io::BufReader::new(tokio::io::stdin());
    let stdout = Box::new(tokio::io::stdout());
    run_acp_server_io(stdin, stdout, Arc::new(client), catalog, auth, store, opts).await
}

/// Generic IO ACP server entrypoint (used by both production stdio and automated pipe conformance tests).
pub async fn run_acp_server_io<R>(
    reader: R,
    writer: Box<dyn AsyncWrite + Unpin + Send>,
    llm: Arc<dyn LlmBackend>,
    catalog: Arc<RwLock<ModelCatalog>>,
    auth: Arc<AuthManager>,
    store: Arc<SessionStore>,
    opts: AcpServerOptions,
) -> Result<()>
where
    R: AsyncBufRead + Unpin,
{
    let wire = Arc::new(WireWriter::new(writer));
    let state = Arc::new(ServerState {
        opts,
        llm,
        catalog,
        auth,
        store,
        wire: wire.clone(),
        client_caps: RwLock::new(ClientCapabilities::default()),
        client_is_termemu: RwLock::new(false),
        emu_ext_enabled: RwLock::new(false),
        sessions: AsyncMutex::new(HashMap::new()),
    });

    let mut lines = reader.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        // Case 1: Response from client to one of our outgoing requests (permission / elicitation / fs)
        if val.get("method").is_none()
            && let Some(id) = val.get("id").and_then(|v| v.as_i64())
        {
            wire.complete_client_response(id, val.get("result").cloned(), val.get("error").cloned());
            continue;
        }

        let Some(method) = val.get("method").and_then(|v| v.as_str()).map(ToString::to_string)
        else {
            continue;
        };
        let params = val.get("params").cloned().unwrap_or(Value::Null);
        let req_id: Option<JsonRpcId> = val
            .get("id")
            .and_then(|v| serde_json::from_value(v.clone()).ok());

        // Handle `session/prompt` asynchronously on a spawned task so `session/cancel`,
        // `_emu/steering`, and permission replies are never blocked!
        if method == "session/prompt" {
            let st = state.clone();
            tokio::spawn(async move {
                let resp = handle_session_prompt(&st, params).await;
                if let Some(id) = req_id {
                    match resp {
                        Ok(res) => st.wire.send_response(JsonRpcResponse::ok(id, res)).await,
                        Err(e) => st.wire.send_response(JsonRpcResponse::err(id, e)).await,
                    }
                }
            });
            continue;
        }

        let res = dispatch_method(&state, &method, params).await;
        if let Some(id) = req_id {
            match res {
                Ok(v) => wire.send_response(JsonRpcResponse::ok(id, v)).await,
                Err(e) => wire.send_response(JsonRpcResponse::err(id, e)).await,
            }
        }
    }

    Ok(())
}

async fn dispatch_method(
    state: &Arc<ServerState>,
    method: &str,
    params: Value,
) -> std::result::Result<Value, JsonRpcError> {
    match method {
        "initialize" => {
            let init: InitializeParams = serde_json::from_value(params)
                .map_err(|e| JsonRpcError::invalid_params(e.to_string()))?;
            let is_termemu = init
                .client_info
                .as_ref()
                .map(|ci| ci.name.eq_ignore_ascii_case("termemu"))
                .unwrap_or(false);
            let emu_ver = init
                .client_capabilities
                .meta
                .as_ref()
                .and_then(|m| m.get("emu_protocol"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            *state.client_caps.write() = init.client_capabilities;
            *state.client_is_termemu.write() = is_termemu;
            *state.emu_ext_enabled.write() = is_termemu || emu_ver >= 1;

            let result = InitializeResult {
                protocol_version: ACP_PROTOCOL_VERSION,
                agent_capabilities: AgentCapabilities {
                    load_session: true,
                    prompt_capabilities: PromptCapabilities {
                        image: true,
                        audio: false,
                        embedded_context: true,
                    },
                    mcp_capabilities: McpCapabilities {
                        http: true,
                        sse: true,
                    },
                    meta: Some(json!({ "emu_protocol": EMU_PROTOCOL_VERSION })),
                },
                agent_info: PeerInfo {
                    name: "emu".into(),
                    version: env!("CARGO_PKG_VERSION").into(),
                    title: Some("Emu Coding Agent".into()),
                },
                auth_methods: vec![
                    AuthMethod {
                        id: "vault_or_env".into(),
                        name: "TermEmu Secrets Vault / Environment".into(),
                        description: Some("Automatic API keys from TermEmu Vault or environment".into()),
                    },
                    AuthMethod {
                        id: "oauth".into(),
                        name: "Subscription OAuth (`emu login`)".into(),
                        description: Some("Sign in via `emu login <provider>`".into()),
                    },
                ],
            };
            serde_json::to_value(result).map_err(|e| JsonRpcError::internal(e.to_string()))
        }

        "authenticate" => {
            state.auth.reload_vault_cache();
            Ok(json!({ "authenticated": true }))
        }

        "session/new" => {
            let p: SessionNewParams = serde_json::from_value(params)
                .map_err(|e| JsonRpcError::invalid_params(e.to_string()))?;
            let cwd = PathBuf::from(&p.cwd);
            let cfg = load_session_config(state, &cwd);
            let default_model = format!("{}/{}", cfg.default_provider, cfg.default_model);
            let sess = state
                .store
                .create_session(None, "New Emu Session", &p.cwd, None, default_model)
                .map_err(|e| JsonRpcError::internal(e.to_string()))?;
            let live = mount_live_session(state, sess.id.clone(), cwd, cfg, p.mcp_servers).await;
            let config_options = build_config_options(state, &live.runtime);
            emit_available_commands(&state.wire, &sess.id, &live.runtime).await;
            state.sessions.lock().await.insert(sess.id.clone(), live);
            serde_json::to_value(SessionNewResult {
                session_id: sess.id,
                config_options,
            })
            .map_err(|e| JsonRpcError::internal(e.to_string()))
        }

        "session/load" => {
            let p: SessionLoadParams = serde_json::from_value(params)
                .map_err(|e| JsonRpcError::invalid_params(e.to_string()))?;
            let rec = state
                .store
                .get_session(&p.session_id)
                .map_err(|e| JsonRpcError::internal(e.to_string()))?
                .ok_or_else(|| JsonRpcError {
                    code: ACP_SESSION_NOT_FOUND,
                    message: format!("session `{}` not found", p.session_id),
                    data: None,
                })?;
            let cwd = if p.cwd.is_empty() {
                PathBuf::from(&rec.cwd)
            } else {
                PathBuf::from(&p.cwd)
            };
            let mut cfg = load_session_config(state, &cwd);
            if let Some((prov, model)) = rec.default_model.split_once('/') {
                cfg.default_provider = prov.to_string();
                cfg.default_model = model.to_string();
            }
            let live = mount_live_session(state, rec.id.clone(), cwd, cfg, p.mcp_servers).await;
            // Replay existing active branch messages ONLY during session/load (never echoed live!)
            if let Ok(msgs) = state.store.active_messages_for_llm(&rec.id) {
                for (idx, m) in msgs.into_iter().enumerate() {
                    let txt = m.text_concat();
                    if txt.is_empty() {
                        continue;
                    }
                    let update_kind = match m.role {
                        emu_llm::MessageRole::User => "user_message_chunk",
                        emu_llm::MessageRole::Assistant => "agent_message_chunk",
                        _ => continue,
                    };
                    state
                        .wire
                        .send_notification(
                            "session/update",
                            json!({
                                "sessionId": rec.id,
                                "update": {
                                    "sessionUpdate": update_kind,
                                    "messageId": format!("replay-{idx}"),
                                    "content": { "type": "text", "text": txt }
                                }
                            }),
                        )
                        .await;
                }
            }
            let config_options = build_config_options(state, &live.runtime);
            emit_available_commands(&state.wire, &rec.id, &live.runtime).await;
            state.sessions.lock().await.insert(rec.id.clone(), live);
            serde_json::to_value(SessionLoadResult {
                session_id: rec.id,
                config_options,
            })
            .map_err(|e| JsonRpcError::internal(e.to_string()))
        }

        "session/list" => {
            let p: SessionListParams = serde_json::from_value(params).unwrap_or_default();
            let sessions = state
                .store
                .list_sessions(p.cwd.as_deref(), p.query.as_deref(), p.limit.unwrap_or(50))
                .map_err(|e| JsonRpcError::internal(e.to_string()))?;
            serde_json::to_value(SessionListResult { sessions })
                .map_err(|e| JsonRpcError::internal(e.to_string()))
        }

        "session/fork" => {
            let p: SessionForkParams = serde_json::from_value(params)
                .map_err(|e| JsonRpcError::invalid_params(e.to_string()))?;
            let forked = state
                .store
                .fork_session(&p.session_id, p.node_id.as_deref(), p.branch_name.as_deref())
                .map_err(|e| JsonRpcError::internal(e.to_string()))?;
            let cwd = PathBuf::from(&forked.cwd);
            let cfg = load_session_config(state, &cwd);
            let live = mount_live_session(state, forked.id.clone(), cwd, cfg, Vec::new()).await;
            let config_options = build_config_options(state, &live.runtime);
            state.sessions.lock().await.insert(forked.id.clone(), live);
            serde_json::to_value(SessionForkResult {
                session_id: forked.id,
                parent_session_id: p.session_id,
                head_node_id: forked.active_head_node_id,
                config_options,
            })
            .map_err(|e| JsonRpcError::internal(e.to_string()))
        }

        "session/delete" => {
            let sid = params
                .get("sessionId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| JsonRpcError::invalid_params("missing sessionId"))?;
            state.sessions.lock().await.remove(sid);
            let deleted = state
                .store
                .delete_session(sid)
                .map_err(|e| JsonRpcError::internal(e.to_string()))?;
            Ok(json!({ "deleted": deleted }))
        }

        "session/cancel" => {
            if let Some(sid) = params.get("sessionId").and_then(|v| v.as_str())
                && let Some(live) = state.sessions.lock().await.get(sid).cloned()
            {
                live.runtime.cancel_active_turn();
            }
            Ok(json!({ "cancelled": true }))
        }

        "session/set_config_option" => {
            let sid = params
                .get("sessionId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| JsonRpcError::invalid_params("missing sessionId"))?;
            let cid = params
                .get("configId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| JsonRpcError::invalid_params("missing configId"))?;
            let val = params
                .get("value")
                .and_then(|v| v.as_str())
                .ok_or_else(|| JsonRpcError::invalid_params("missing value"))?;
            let live = get_session(state, sid).await?;
            match cid {
                "model" => live.runtime.set_model_and_effort(Some(val), None),
                "effort" | "thinking" | "thought_level" => {
                    if let Some(eff) = ThinkingEffort::parse_loose(val) {
                        live.runtime.set_model_and_effort(None, Some(eff));
                    }
                }
                "mode" | "permission_mode" => {
                    if let Some(pm) = PermissionMode::parse_loose(val) {
                        live.runtime.update_policy(Some(pm), None, None);
                    }
                }
                _ => {}
            }
            let opts = build_config_options(state, &live.runtime);
            Ok(json!({ "configOptions": opts }))
        }

        "session/set_mode" => {
            let sid = params
                .get("sessionId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| JsonRpcError::invalid_params("missing sessionId"))?;
            let mode_str = params
                .get("modeId")
                .or_else(|| params.get("mode"))
                .and_then(|v| v.as_str())
                .ok_or_else(|| JsonRpcError::invalid_params("missing modeId"))?;
            let live = get_session(state, sid).await?;
            if let Some(pm) = PermissionMode::parse_loose(mode_str) {
                live.runtime.update_policy(Some(pm), None, None);
            }
            Ok(json!({ "configOptions": build_config_options(state, &live.runtime) }))
        }

        "session/set_model" => {
            let sid = params
                .get("sessionId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| JsonRpcError::invalid_params("missing sessionId"))?;
            let model_str = params
                .get("modelId")
                .or_else(|| params.get("model"))
                .and_then(|v| v.as_str())
                .ok_or_else(|| JsonRpcError::invalid_params("missing modelId"))?;
            let live = get_session(state, sid).await?;
            live.runtime.set_model_and_effort(Some(model_str), None);
            Ok(json!({ "configOptions": build_config_options(state, &live.runtime) }))
        }

        // --- First-Party `_emu/*` Control Extensions ---
        METHOD_EMU_STEERING | "_session/steering" => {
            let p: EmuSteeringParams = if method == "_session/steering" {
                let sid = params.get("sessionId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let queue = match params.pointer("/_meta/steering/queue").and_then(|v| v.as_str()) {
                    Some("followUp") => SteeringQueueMode::FollowUp,
                    _ => SteeringQueueMode::Steering,
                };
                let prompt: Vec<PromptContentBlock> = params
                    .get("prompt")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                EmuSteeringParams {
                    session_id: sid,
                    queue,
                    prompt,
                }
            } else {
                serde_json::from_value(params)
                    .map_err(|e| JsonRpcError::invalid_params(e.to_string()))?
            };
            let live = get_session(state, &p.session_id).await?;
            let text = extract_prompt_text(&p.prompt);
            match p.queue {
                SteeringQueueMode::Steering => live.runtime.enqueue_steering(text),
                SteeringQueueMode::FollowUp => live.runtime.enqueue_followup(text),
            }
            Ok(json!({ "queued": true }))
        }

        METHOD_EMU_SUBAGENT_STEER => {
            let p: EmuSubagentSteerParams = serde_json::from_value(params)
                .map_err(|e| JsonRpcError::invalid_params(e.to_string()))?;
            let live = get_session(state, &p.session_id).await?;
            live.subagents
                .steer_worker(&p.subagent_id, p.message)
                .map_err(|e| JsonRpcError::internal(e.to_string()))?;
            Ok(json!({ "steered": true }))
        }

        METHOD_EMU_POLICY_UPDATE => {
            let p: EmuPolicyUpdateParams = serde_json::from_value(params)
                .map_err(|e| JsonRpcError::invalid_params(e.to_string()))?;
            let live = get_session(state, &p.session_id).await?;
            live.runtime
                .update_policy(p.permission_mode, p.sandbox_mode, p.network_access);
            Ok(json!({ "configOptions": build_config_options(state, &live.runtime) }))
        }

        METHOD_EMU_MCP_RELOAD => {
            let p: EmuMcpReloadParams = serde_json::from_value(params)
                .map_err(|e| JsonRpcError::invalid_params(e.to_string()))?;
            let live = get_session(state, &p.session_id).await?;
            let warnings = live
                .mcp
                .reconcile(p.mcp_servers, &live.runtime.tools())
                .await;
            if *state.emu_ext_enabled.read() {
                for w in &warnings {
                    state
                        .wire
                        .send_notification(
                            METHOD_EMU_STARTUP_NOTICE,
                            serde_json::to_value(StartupNoticeNotification {
                                severity: NoticeSeverity::Warning,
                                source: "mcp".into(),
                                message: w.clone(),
                            })
                            .unwrap_or_default(),
                        )
                        .await;
                }
            }
            Ok(json!({ "reloaded": true, "warnings": warnings }))
        }

        METHOD_EMU_SKILLS_RELOAD => {
            if let Some(sid) = params.get("sessionId").and_then(|v| v.as_str())
                && let Some(live) = state.sessions.lock().await.get(sid).cloned()
            {
                live.runtime.skills().reload();
                emit_available_commands(&state.wire, sid, &live.runtime).await;
            }
            Ok(json!({ "reloaded": true }))
        }

        METHOD_EMU_AUTH_UPDATE => {
            let _p: EmuAuthUpdateParams = serde_json::from_value(params).unwrap_or(EmuAuthUpdateParams { providers: Vec::new() });
            state.auth.reload_vault_cache();
            let secrets = state.auth.collect_secret_values_for_redaction();
            for live in state.sessions.lock().await.values() {
                live.runtime.set_secret_values(secrets.clone());
            }
            Ok(json!({ "reloaded": true }))
        }

        METHOD_EMU_CONFIG_UPDATE => {
            let p: EmuConfigUpdateParams = serde_json::from_value(params)
                .map_err(|e| JsonRpcError::invalid_params(e.to_string()))?;
            for live in state.sessions.lock().await.values() {
                live.runtime
                    .update_config_key(&p.key, p.value.clone())
                    .map_err(|e| JsonRpcError::invalid_params(e.to_string()))?;
            }
            Ok(json!({ "updated": true }))
        }

        METHOD_EMU_MODELS_LIST => {
            let cat = state.catalog.read();
            let models: Vec<Value> = cat
                .all_models()
                .into_iter()
                .filter(|(p, _)| !cat.disabled_providers.contains(&p.id))
                .map(|(p, m)| {
                    let st = state.auth.status_for_provider(p);
                    json!({
                        "id": m.qualified_id(),
                        "provider": p.id,
                        "name": m.name,
                        "connected": st.connected,
                        "authSource": st.source,
                        "configured": cat.configured_providers.contains(&p.id),
                        "meta": m.to_acp_meta()
                    })
                })
                .collect();
            Ok(json!({ "models": models }))
        }

        METHOD_EMU_TREE_LIST => {
            let sid = params
                .get("sessionId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| JsonRpcError::invalid_params("missing sessionId"))?;
            let nodes = state
                .store
                .tree_summary(sid)
                .map_err(|e| JsonRpcError::internal(e.to_string()))?;
            Ok(json!({ "nodes": nodes }))
        }

        METHOD_EMU_TREE_CHECKOUT => {
            let sid = params
                .get("sessionId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| JsonRpcError::invalid_params("missing sessionId"))?;
            let nid = params
                .get("nodeId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| JsonRpcError::invalid_params("missing nodeId"))?;
            state
                .store
                .checkout_node(sid, nid)
                .map_err(|e| JsonRpcError::internal(e.to_string()))?;
            Ok(json!({ "checkedOut": nid }))
        }

        METHOD_EMU_UNDO => {
            let sid = params
                .get("sessionId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| JsonRpcError::invalid_params("missing sessionId"))?;
            let live = get_session(state, sid).await?;
            let res = live.runtime.undo_last_turn();
            serde_json::to_value(res).map_err(|e| JsonRpcError::internal(e.to_string()))
        }

        METHOD_EMU_REDO => {
            let sid = params
                .get("sessionId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| JsonRpcError::invalid_params("missing sessionId"))?;
            let live = get_session(state, sid).await?;
            let res = live.runtime.redo_last_turn();
            serde_json::to_value(res).map_err(|e| JsonRpcError::internal(e.to_string()))
        }

        other => Err(JsonRpcError::method_not_found(other)),
    }
}

async fn handle_session_prompt(
    state: &Arc<ServerState>,
    params: Value,
) -> std::result::Result<Value, JsonRpcError> {
    let p: SessionPromptParams = serde_json::from_value(params)
        .map_err(|e| JsonRpcError::invalid_params(e.to_string()))?;
    let live = get_session(state, &p.session_id).await?;
    let text = extract_prompt_text(&p.prompt);
    let images: Vec<ImageAttachment> = p
        .prompt
        .iter()
        .filter_map(|b| match b {
            PromptContentBlock::Image { data, mime_type } => Some(ImageAttachment {
                media_type: mime_type.clone(),
                data_base64: data.clone(),
            }),
            _ => None,
        })
        .collect();
    let skill: Option<SkillInvocationMeta> = p
        .meta
        .as_ref()
        .and_then(|m| m.get("skill"))
        .and_then(|v| serde_json::from_value(v.clone()).ok());

    // Handle built-in slash commands cleanly over ACP (`/compact`, `/undo`, `/redo`)
    let trimmed = text.trim();
    if trimmed == "/compact" {
        let _ = live.runtime.compact_now("manual").await;
        return serde_json::to_value(SessionPromptResult {
            stop_reason: StopReason::EndTurn,
            usage: None,
        })
        .map_err(|e| JsonRpcError::internal(e.to_string()));
    }
    if trimmed == "/undo" {
        let res = live.runtime.undo_last_turn();
        let msg = res.message.unwrap_or_else(|| "Undo completed.".into());
        state
            .wire
            .send_notification(
                "session/update",
                json!({
                    "sessionId": p.session_id,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": msg }
                    }
                }),
            )
            .await;
        return serde_json::to_value(SessionPromptResult {
            stop_reason: StopReason::EndTurn,
            usage: None,
        })
        .map_err(|e| JsonRpcError::internal(e.to_string()));
    }
    if trimmed == "/redo" {
        let res = live.runtime.redo_last_turn();
        let msg = res.message.unwrap_or_else(|| "Redo completed.".into());
        state
            .wire
            .send_notification(
                "session/update",
                json!({
                    "sessionId": p.session_id,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": msg }
                    }
                }),
            )
            .await;
        return serde_json::to_value(SessionPromptResult {
            stop_reason: StopReason::EndTurn,
            usage: None,
        })
        .map_err(|e| JsonRpcError::internal(e.to_string()));
    }

    let before_flushed = live.flushed_turns.load(Ordering::Acquire);
    let out = live
        .runtime
        .run_turn_text(&text, images, skill)
        .await
        .map_err(|e| JsonRpcError::internal(e.to_string()))?;

    // Guarantee every session/update and _emu/* notification emitted during this turn
    // is flushed to stdout BEFORE sending the session/prompt JSON-RPC response.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while live.flushed_turns.load(Ordering::Acquire) <= before_flushed {
        let notified = live.turn_flushed_notify.notified();
        if live.flushed_turns.load(Ordering::Acquire) > before_flushed {
            break;
        }
        if tokio::time::timeout_at(deadline, notified).await.is_err() {
            break;
        }
    }

    let stop_reason = match out.stop_reason {
        emu_llm::StopReason::EndTurn | emu_llm::StopReason::ToolUse => StopReason::EndTurn,
        emu_llm::StopReason::MaxTokens => StopReason::MaxTokens,
        emu_llm::StopReason::Refusal => StopReason::Refusal,
        emu_llm::StopReason::Cancelled => StopReason::Cancelled,
    };

    serde_json::to_value(SessionPromptResult {
        stop_reason,
        usage: Some(PromptResultUsage {
            input_tokens: out.usage.input_tokens,
            output_tokens: out.usage.output_tokens,
            cached_read_tokens: out.usage.cache_read_tokens,
            cached_write_tokens: out.usage.cache_write_tokens,
            reasoning_tokens: out.usage.reasoning_tokens,
            cost_usd: out.usage.cost_usd,
        }),
    })
    .map_err(|e| JsonRpcError::internal(e.to_string()))
}

async fn get_session(
    state: &Arc<ServerState>,
    sid: &str,
) -> std::result::Result<Arc<LiveAcpSession>, JsonRpcError> {
    state
        .sessions
        .lock()
        .await
        .get(sid)
        .cloned()
        .ok_or_else(|| JsonRpcError {
            code: ACP_SESSION_NOT_FOUND,
            message: format!("session `{sid}` not loaded"),
            data: None,
        })
}

fn load_session_config(state: &ServerState, cwd: &std::path::Path) -> EmuConfig {
    let mut cfg = EmuConfig::load_for_workspace(cwd);
    if let Some(pm) = state.opts.default_permission_mode {
        cfg.permission_mode = pm;
    }
    if let Some(sm) = state.opts.default_sandbox_mode {
        cfg.sandbox_mode = sm;
    }
    cfg
}

async fn mount_live_session(
    state: &Arc<ServerState>,
    session_id: String,
    cwd: PathBuf,
    cfg: EmuConfig,
    acp_mcp_raw: Vec<Value>,
) -> Arc<LiveAcpSession> {
    let tools = Arc::new(ToolRegistry::new());
    let interaction = Arc::new(AcpInteractionHandler {
        wire: state.wire.clone(),
    });
    let connected_to_termemu = *state.client_is_termemu.read() || TermEmuSocketConfig::detect().is_some();

    let runtime = AgentRuntime::new(
        session_id.clone(),
        cwd.clone(),
        cfg.clone(),
        state.llm.clone(),
        state.store.clone(),
        tools.clone(),
        interaction,
        connected_to_termemu,
    );
    runtime.set_secret_values(state.auth.collect_secret_values_for_redaction());

    // Optional client-hosted `fs/*` delegation when client advertises capability
    let caps = state.client_caps.read().clone();
    if caps.fs.read_text_file || caps.fs.write_text_file {
        runtime.set_client_fs(Some(Arc::new(AcpClientFs {
            session_id: session_id.clone(),
            wire: state.wire.clone(),
            can_read: caps.fs.read_text_file,
            can_write: caps.fs.write_text_file,
        })));
    }

    let subagents = Arc::new(SubagentManager::new(
        session_id.clone(),
        cwd.clone(),
        state.llm.clone(),
        state.store.clone(),
        tools.clone(),
        runtime.irc(),
        runtime.event_sender(),
        cfg.subagent_max_concurrency,
        cfg.subagent_cleanup_worktrees,
    ));

    let rt_cfg = runtime.clone();
    let jobs = Arc::new(BackgroundJobRegistry::new());
    emu_tools::register_core_tools(
        &tools,
        jobs,
        Some((subagents.clone(), Arc::new(move || rt_cfg.config_snapshot()))),
        Some(runtime.irc()),
    );

    let ide = IdeBundle::new(cwd.clone());
    ide.register_tools(&tools, cfg.lsp_enabled, cfg.dap_enabled, cfg.repl_enabled);
    if cfg.lsp_enabled && cfg.lsp_post_edit_diagnostics {
        runtime.set_post_edit_hook(Some(ide.lsp.clone()));
    }

    // Native TermEmu direct Unix-socket tools (zero extra MCP child processes!)
    if let Some(sock_cfg) = TermEmuSocketConfig::detect() {
        register_termemu_tools(&tools, Arc::new(sock_cfg));
    }

    // Reconcile MCP servers passed in `session/new` / `session/load` (carrying full env & headers)
    // Skip TermEmu's built-in MCPs for `emu` because `emu` talks to TermEmu's sockets natively!
    let mcp = Arc::new(McpManager::new(cwd.clone()));
    let mcp_specs: Vec<McpServerWireSpec> = acp_mcp_raw
        .iter()
        .filter_map(McpServerWireSpec::from_acp_value)
        .filter(|s| {
            !connected_to_termemu
                || !matches!(
                    s.name(),
                    "termemu-browser" | "termemu-workspace" | "termemu-memory"
                )
        })
        .collect();
    if !mcp_specs.is_empty() {
        let warnings = mcp.reconcile(mcp_specs, &tools).await;
        for w in warnings {
            if *state.emu_ext_enabled.read() {
                state
                    .wire
                    .send_notification(
                        METHOD_EMU_STARTUP_NOTICE,
                        serde_json::to_value(StartupNoticeNotification {
                            severity: NoticeSeverity::Warning,
                            source: "mcp".into(),
                            message: w,
                        })
                        .unwrap_or_default(),
                    )
                    .await;
            }
        }
    }

    // Spawn event forwarder translating `AgentEvent` -> ACP `session/update` + `_emu/*`
    let mut rx = runtime.subscribe();
    let wire = state.wire.clone();
    let emu_ext = *state.emu_ext_enabled.read();
    let flushed_turns = Arc::new(AtomicU64::new(0));
    let turn_flushed_notify = Arc::new(Notify::new());
    let ft_c = flushed_turns.clone();
    let fn_c = turn_flushed_notify.clone();
    let event_task = tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            let is_turn_done = matches!(ev, AgentEvent::TurnFinished { .. });
            forward_agent_event(&wire, emu_ext, ev).await;
            if is_turn_done {
                ft_c.fetch_add(1, Ordering::Release);
                fn_c.notify_waiters();
            }
        }
    });

    Arc::new(LiveAcpSession {
        runtime,
        subagents,
        mcp,
        flushed_turns,
        turn_flushed_notify,
        _ide: ide,
        _event_task: event_task,
    })
}

async fn forward_agent_event(wire: &WireWriter, emu_ext: bool, ev: AgentEvent) {
    match ev {
        AgentEvent::ThinkingDelta { session_id, delta } => {
            wire.send_notification(
                "session/update",
                json!({
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "agent_thought_chunk",
                        "content": { "type": "text", "text": delta }
                    }
                }),
            )
            .await;
        }
        AgentEvent::TextDelta { session_id, delta } => {
            wire.send_notification(
                "session/update",
                json!({
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": delta }
                    }
                }),
            )
            .await;
        }
        AgentEvent::ToolCallStarted {
            session_id,
            call_id,
            tool_name,
            category,
            title,
            raw_input,
        } => {
            wire.send_notification(
                "session/update",
                json!({
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": call_id,
                        "name": tool_name,
                        "title": title,
                        "kind": category.acp_kind(),
                        "status": "in_progress",
                        "rawInput": raw_input
                    }
                }),
            )
            .await;
        }
        AgentEvent::ToolCallOutputDelta {
            session_id,
            call_id,
            chunk,
        } => {
            wire.send_notification(
                "session/update",
                json!({
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": call_id,
                        "status": "in_progress",
                        "_meta": { "terminal_output_delta": { "data": chunk } }
                    }
                }),
            )
            .await;
        }
        AgentEvent::ToolCallCompleted {
            session_id,
            call_id,
            tool_name,
            category,
            content,
            is_error,
            diffs,
            exit_code,
            duration_ms,
            meta,
        } => {
            let mut content_blocks: Vec<Value> = diffs
                .iter()
                .map(|d| {
                    json!({
                        "type": "diff",
                        "path": d.path,
                        "oldText": d.old_text,
                        "newText": d.new_text
                    })
                })
                .collect();
            content_blocks.push(json!({
                "type": "content",
                "content": { "type": "text", "text": content }
            }));
            let mut wire_meta = json!({});
            if let Some(code) = exit_code {
                wire_meta["terminal_exit"] = json!({ "exitCode": code });
            }
            wire.send_notification(
                "session/update",
                json!({
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": call_id,
                        "name": tool_name,
                        "kind": category.acp_kind(),
                        "status": if is_error { "failed" } else { "completed" },
                        "durationMs": duration_ms,
                        "content": content_blocks,
                        "rawOutput": { "details": meta, "text": content },
                        "_meta": wire_meta
                    }
                }),
            )
            .await;
        }
        AgentEvent::UsageUpdated {
            session_id,
            step,
            cumulative,
        } => {
            wire.send_notification(
                "session/update",
                json!({
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "usage_update",
                        "used": cumulative.context_tokens,
                        "size": cumulative.context_window,
                        "cost": { "amount": cumulative.cost_usd, "currency": "USD" }
                    }
                }),
            )
            .await;
            if emu_ext
                && let Ok(v) = serde_json::to_value(EmuUsageNotification {
                    session_id,
                    step,
                    cumulative,
                })
            {
                wire.send_notification(METHOD_EMU_USAGE, v).await;
            }
        }
        AgentEvent::PlanUpdated {
            session_id,
            entries,
        } => {
            wire.send_notification(
                "session/update",
                json!({
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "plan",
                        "entries": entries
                    }
                }),
            )
            .await;
        }
        AgentEvent::SessionTitleUpdated { session_id, title } => {
            wire.send_notification(
                "session/update",
                json!({
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "session_info_update",
                        "title": title
                    }
                }),
            )
            .await;
        }
        AgentEvent::SubagentProgress(p) if emu_ext => {
            if let Ok(v) = serde_json::to_value(p) {
                wire.send_notification(METHOD_EMU_SUBAGENT_PROGRESS, v).await;
            }
        }
        AgentEvent::IrcMessage(pkt) if emu_ext => {
            if let Ok(v) = serde_json::to_value(pkt) {
                wire.send_notification(METHOD_EMU_IRC, v).await;
            }
        }
        AgentEvent::CompactionStarted(c) if emu_ext => {
            if let Ok(v) = serde_json::to_value(c) {
                wire.send_notification(METHOD_EMU_COMPACTION_START, v).await;
            }
        }
        AgentEvent::CompactionEnded(c) if emu_ext => {
            if let Ok(v) = serde_json::to_value(c) {
                wire.send_notification(METHOD_EMU_COMPACTION_END, v).await;
            }
        }
        AgentEvent::RetryStarted(r) if emu_ext => {
            if let Ok(v) = serde_json::to_value(r) {
                wire.send_notification(METHOD_EMU_RETRY_START, v).await;
            }
        }
        AgentEvent::RetryEnded(r) if emu_ext => {
            if let Ok(v) = serde_json::to_value(r) {
                wire.send_notification(METHOD_EMU_RETRY_END, v).await;
            }
        }
        AgentEvent::CheckpointRecorded(cp) if emu_ext => {
            if let Ok(v) = serde_json::to_value(cp) {
                wire.send_notification(METHOD_EMU_CHECKPOINT_RECORDED, v).await;
            }
        }
        AgentEvent::Notice {
            severity,
            source,
            message,
            ..
        } if emu_ext => {
            if let Ok(v) = serde_json::to_value(StartupNoticeNotification {
                severity,
                source,
                message,
            }) {
                wire.send_notification(METHOD_EMU_STARTUP_NOTICE, v).await;
            }
        }
        _ => {}
    }
}

fn build_config_options(state: &ServerState, runtime: &AgentRuntime) -> Vec<ConfigOption> {
    let cfg = runtime.config_snapshot();
    let current_model = format!("{}/{}", cfg.default_provider, cfg.default_model);
    let cat = state.catalog.read();

    // Determine which providers are active (connected via auth/local OR explicitly configured
    // in models.yml / models.json / providers.toml), excluding explicitly disabled providers.
    let active_entries: Vec<(&emu_llm::ProviderSpec, &emu_llm::ModelSpec, bool)> = cat
        .all_models()
        .into_iter()
        .filter(|(p, _)| !cat.disabled_providers.contains(&p.id))
        .filter_map(|(p, m)| {
            let connected = state.auth.status_for_provider(p).connected;
            let configured = cat.configured_providers.contains(&p.id);
            let is_current = m.qualified_id() == current_model;
            if connected || configured || is_current {
                Some((p, m, is_current))
            } else {
                None
            }
        })
        .collect();

    // Fall back to all non-disabled models only when no providers are configured yet.
    let chosen_entries: Vec<(&emu_llm::ProviderSpec, &emu_llm::ModelSpec, bool)> =
        if !active_entries.is_empty() {
            active_entries
        } else {
            cat.all_models()
                .into_iter()
                .filter(|(p, _)| !cat.disabled_providers.contains(&p.id))
                .map(|(p, m)| {
                    let is_current = m.qualified_id() == current_model;
                    (p, m, is_current)
                })
                .collect()
        };

    let mut model_choices: Vec<ConfigOptionChoice> = chosen_entries
        .into_iter()
        .map(|(p, m, _)| ConfigOptionChoice {
            value: m.qualified_id(),
            name: format!("{} · {}", p.name, m.name),
            description: Some(format!(
                "{}k ctx · ${:.2}/${:.2} per 1M",
                m.context_window / 1000,
                m.cost.input_per_m,
                m.cost.output_per_m
            )),
            meta: serde_json::to_value(m.to_acp_meta()).ok(),
        })
        .collect();

    // Sort active model first, then configured providers before generic fallback, then alphabetically.
    model_choices.sort_by(|a, b| {
        let a_cur = a.value == current_model;
        let b_cur = b.value == current_model;
        b_cur.cmp(&a_cur).then_with(|| a.value.cmp(&b.value))
    });

    let effort_choices: Vec<ConfigOptionChoice> = ThinkingEffort::ALL
        .iter()
        .map(|e| ConfigOptionChoice {
            value: e.as_str().into(),
            name: e.as_str().into(),
            description: None,
            meta: None,
        })
        .collect();

    let mode_choices = vec![
        ("supervised", "Supervised (Ask)"),
        ("accept_edits", "Accept Edits"),
        ("auto", "Auto"),
        ("full_access", "Full Access"),
        ("plan", "Plan (Read-Only)"),
    ]
    .into_iter()
    .map(|(v, n)| ConfigOptionChoice {
        value: v.into(),
        name: n.into(),
        description: None,
        meta: None,
    })
    .collect();

    vec![
        ConfigOption {
            id: "model".into(),
            name: "Model".into(),
            description: Some("Active provider and model".into()),
            category: Some("model".into()),
            kind: "select".into(),
            current_value: current_model,
            options: model_choices,
        },
        ConfigOption {
            id: "effort".into(),
            name: "Thinking Effort".into(),
            description: Some("Reasoning depth".into()),
            category: Some("thought_level".into()),
            kind: "select".into(),
            current_value: cfg.default_effort.as_str().into(),
            options: effort_choices,
        },
        ConfigOption {
            id: "mode".into(),
            name: "Mode".into(),
            description: Some("Execution permission mode".into()),
            category: Some("mode".into()),
            kind: "select".into(),
            current_value: cfg.permission_mode.as_str().into(),
            options: mode_choices,
        },
    ]
}

async fn emit_available_commands(wire: &WireWriter, sid: &str, runtime: &AgentRuntime) {
    let mut cmds = vec![
        SlashCommandWire {
            name: "compact".into(),
            description: "Summarize older turns and free context tokens".into(),
            input: None,
        },
        SlashCommandWire {
            name: "undo".into(),
            description: "Revert last turn file edits via Git shadow snapshot".into(),
            input: None,
        },
        SlashCommandWire {
            name: "redo".into(),
            description: "Re-apply last undone turn".into(),
            input: None,
        },
        SlashCommandWire {
            name: "fork".into(),
            description: "Fork current session branch into a new thread".into(),
            input: Some(SlashCommandInputHint { hint: "[branch-name]".into() }),
        },
    ];
    for sk in runtime.skills().list() {
        cmds.push(SlashCommandWire {
            name: format!("skill:{}", sk.name),
            description: sk.description,
            input: Some(SlashCommandInputHint { hint: "[args]".into() }),
        });
    }
    wire.send_notification(
        "session/update",
        json!({
            "sessionId": sid,
            "update": {
                "sessionUpdate": "available_commands_update",
                "availableCommands": cmds
            }
        }),
    )
    .await;
}

fn extract_prompt_text(blocks: &[PromptContentBlock]) -> String {
    blocks
        .iter()
        .filter_map(|b| match b {
            PromptContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_llm::{LlmError, LlmRequest, ModelSpec, ProviderSpec, StreamEvent, TokenUsage, wire::EventStream};
    use tempfile::TempDir;
    use tokio::io::{BufReader, duplex};

    struct MockLlm {
        catalog: ModelCatalog,
    }

    #[async_trait]
    impl LlmBackend for MockLlm {
        fn resolve_model(&self, spec: &str) -> Option<(ProviderSpec, ModelSpec)> {
            self.catalog.resolve(spec)
        }

        async fn stream(
            &self,
            _req: LlmRequest,
            _on_retry: Option<emu_llm::RetryCallback>,
        ) -> Result<(ProviderSpec, ModelSpec, EventStream), LlmError> {
            let (p, m) = self.catalog.resolve("anthropic/claude-sonnet-4-5").unwrap();
            let evs = vec![
                Ok(StreamEvent::ThinkingDelta("Planning reply".into())),
                Ok(StreamEvent::TextDelta("Hello over ACP!".into())),
                Ok(StreamEvent::Usage(TokenUsage {
                    input_tokens: 120,
                    output_tokens: 18,
                    cache_read_tokens: 60,
                    ..Default::default()
                })),
                Ok(StreamEvent::Done(emu_llm::StopReason::EndTurn)),
            ];
            Ok((p, m, Box::pin(futures::stream::iter(evs))))
        }
    }

    #[tokio::test]
    async fn acp_v1_and_emu_extensions_conformance_over_pipes() {
        let dir = TempDir::new().unwrap();
        let store = Arc::new(SessionStore::open_path(dir.path().join("emu.db")).unwrap());
        let catalog = Arc::new(RwLock::new(ModelCatalog::load_offline().unwrap()));
        let auth = Arc::new(AuthManager::load_from_path(dir.path().join("auth.json")));
        let llm = Arc::new(MockLlm {
            catalog: ModelCatalog::load_offline().unwrap(),
        });

        let (mut client_w, server_r) = duplex(64 * 1024);
        let (server_w, client_r) = duplex(64 * 1024);

        let srv = tokio::spawn(async move {
            let _ = run_acp_server_io(
                BufReader::new(server_r),
                Box::new(server_w),
                llm,
                catalog,
                auth,
                store,
                AcpServerOptions::default(),
            )
            .await;
        });

        let mut reader = BufReader::new(client_r).lines();

        // 1. initialize negotiating `_meta.emu_protocol: 1`
        let init_req = json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": { "_meta": { "emu_protocol": 1 } },
                "clientInfo": { "name": "TermEmu", "version": "0.2.4" }
            }
        });
        client_w.write_all(format!("{init_req}\n").as_bytes()).await.unwrap();
        let init_line = reader.next_line().await.unwrap().unwrap();
        let init_resp: Value = serde_json::from_str(&init_line).unwrap();
        assert_eq!(init_resp["id"], 1);
        assert_eq!(init_resp["result"]["agentCapabilities"]["_meta"]["emu_protocol"], 1);

        // 2. Unknown method returns JSON-RPC -32601 cleanly
        let bad_req = json!({ "jsonrpc": "2.0", "id": 2, "method": "does/not_exist", "params": {} });
        client_w.write_all(format!("{bad_req}\n").as_bytes()).await.unwrap();
        let bad_line = reader.next_line().await.unwrap().unwrap();
        let bad_resp: Value = serde_json::from_str(&bad_line).unwrap();
        assert_eq!(bad_resp["error"]["code"], -32601);

        // 3. session/new returns sessionId + model configOptions with rich `_meta.contextWindow`
        let new_req = json!({
            "jsonrpc": "2.0", "id": 3, "method": "session/new",
            "params": { "cwd": dir.path().to_string_lossy(), "mcpServers": [] }
        });
        client_w.write_all(format!("{new_req}\n").as_bytes()).await.unwrap();
        let sid = loop {
            let line = reader.next_line().await.unwrap().unwrap();
            let v: Value = serde_json::from_str(&line).unwrap();
            if v.get("id") == Some(&json!(3)) {
                let opts = v["result"]["configOptions"].as_array().unwrap();
                assert!(opts[0]["options"][0]["_meta"]["contextWindow"].as_u64().unwrap() > 0);
                break v["result"]["sessionId"].as_str().unwrap().to_string();
            }
        };
        assert!(!sid.is_empty());

        // 4. session/prompt streams thought + text + usage_update + `_emu/usage`
        let prompt_req = json!({
            "jsonrpc": "2.0", "id": 4, "method": "session/prompt",
            "params": { "sessionId": sid, "prompt": [{ "type": "text", "text": "Hello" }] }
        });
        client_w.write_all(format!("{prompt_req}\n").as_bytes()).await.unwrap();
        let mut saw_text = false;
        let mut saw_emu_usage = false;
        loop {
            let line = reader.next_line().await.unwrap().unwrap();
            let v: Value = serde_json::from_str(&line).unwrap();
            if v.get("method") == Some(&json!("_emu/usage")) {
                saw_emu_usage = true;
            }
            if v.pointer("/params/update/sessionUpdate") == Some(&json!("agent_message_chunk")) {
                saw_text = true;
            }
            if v.get("id") == Some(&json!(4)) {
                assert_eq!(v["result"]["stopReason"], "end_turn");
                break;
            }
        }
        assert!(saw_text);
        assert!(saw_emu_usage);

        // 5. session/list returns our persisted session
        let list_req = json!({ "jsonrpc": "2.0", "id": 5, "method": "session/list", "params": {} });
        client_w.write_all(format!("{list_req}\n").as_bytes()).await.unwrap();
        loop {
            let line = reader.next_line().await.unwrap().unwrap();
            let v: Value = serde_json::from_str(&line).unwrap();
            if v.get("id") == Some(&json!(5)) {
                assert!(!v["result"]["sessions"].as_array().unwrap().is_empty());
                break;
            }
        }

        drop(client_w);
        let _ = srv.await;
    }
}

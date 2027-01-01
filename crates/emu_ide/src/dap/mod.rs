//! Debug Adapter Protocol (DAP) client exposing 28 debugging operations across
//! `lldb-dap`/`codelldb`, `dlv dap`, `debugpy`, and `js-debug`.

use anyhow::{Context, Result};
use async_trait::async_trait;
use emu_core::{
    Tool, ToolCategory, ToolContext, ToolLoadMode, ToolOutput, ToolSideEffect, ToolSpec,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex as AsyncMutex, Notify, oneshot};

pub struct DapSession {
    stdin: AsyncMutex<ChildStdin>,
    pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value>>>>>,
    stopped_events: Arc<Mutex<Vec<Value>>>,
    stopped_notify: Arc<Notify>,
    breakpoints: Mutex<BTreeMap<String, Vec<Value>>>,
    seq: AtomicI64,
    _child: AsyncMutex<Child>,
}

impl DapSession {
    pub async fn spawn(command: &str, args: &[String]) -> Result<Arc<Self>> {
        let mut child = Command::new(command)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("spawning DAP adapter `{command}`"))?;

        let stdin = child.stdin.take().context("DAP missing stdin")?;
        let stdout = child.stdout.take().context("DAP missing stdout")?;
        let pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let stopped_events = Arc::new(Mutex::new(Vec::new()));
        let stopped_notify = Arc::new(Notify::new());

        let pending_r = pending.clone();
        let stopped_r = stopped_events.clone();
        let notify_r = stopped_notify.clone();

        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut content_len: Option<usize> = None;
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line).await {
                        Ok(0) | Err(_) => return,
                        Ok(_) => {}
                    }
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = trimmed.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().ok();
                    }
                }
                let Some(len) = content_len else {
                    continue;
                };
                let mut body = vec![0u8; len];
                if reader.read_exact(&mut body).await.is_err() {
                    return;
                }
                let Ok(val) = serde_json::from_slice::<Value>(&body) else {
                    continue;
                };
                match val.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                    "response" => {
                        if let Some(req_seq) = val.get("request_seq").and_then(|v| v.as_i64())
                            && let Some(tx) = pending_r.lock().remove(&req_seq)
                        {
                            if val.get("success").and_then(|v| v.as_bool()) == Some(true) {
                                let _ = tx.send(Ok(val.get("body").cloned().unwrap_or(Value::Null)));
                            } else {
                                let msg = val
                                    .get("message")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("DAP command failed");
                                let _ = tx.send(Err(anyhow::anyhow!("{msg}")));
                            }
                        }
                    }
                    "event" => {
                        if val.get("event").and_then(|v| v.as_str()) == Some("stopped") {
                            stopped_r.lock().push(val);
                            notify_r.notify_waiters();
                        }
                    }
                    _ => {}
                }
            }
        });

        let sess = Arc::new(Self {
            stdin: AsyncMutex::new(stdin),
            pending,
            stopped_events,
            stopped_notify,
            breakpoints: Mutex::new(BTreeMap::new()),
            seq: AtomicI64::new(1),
            _child: AsyncMutex::new(child),
        });

        let _ = sess
            .send_command(
                "initialize",
                json!({
                    "clientID": "emu",
                    "clientName": "Emu",
                    "adapterID": command,
                    "linesStartAt1": true,
                    "columnsStartAt1": true,
                    "pathFormat": "path"
                }),
            )
            .await?;
        Ok(sess)
    }

    pub async fn send_command(&self, command: &str, arguments: Value) -> Result<Value> {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().insert(seq, tx);
        let msg = serde_json::to_vec(&json!({
            "seq": seq,
            "type": "request",
            "command": command,
            "arguments": arguments
        }))?;
        let header = format!("Content-Length: {}\r\n\r\n", msg.len());
        {
            let mut stdin = self.stdin.lock().await;
            stdin.write_all(header.as_bytes()).await?;
            stdin.write_all(&msg).await?;
            stdin.flush().await?;
        }
        tokio::time::timeout(std::time::Duration::from_secs(20), rx)
            .await
            .context("DAP request timed out")??
    }

    pub async fn wait_stopped(&self, timeout_ms: u64) -> Option<Value> {
        if let Some(ev) = self.stopped_events.lock().pop() {
            return Some(ev);
        }
        let _ = tokio::time::timeout(
            std::time::Duration::from_millis(timeout_ms),
            self.stopped_notify.notified(),
        )
        .await;
        self.stopped_events.lock().pop()
    }
}

#[derive(Default)]
pub struct DapManager {
    active: AsyncMutex<Option<Arc<DapSession>>>,
}

impl DapManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn connect_adapter(&self, adapter: &str, custom_args: Vec<String>) -> Result<Arc<DapSession>> {
        let (cmd, args) = match adapter {
            "lldb" | "lldb-dap" => ("lldb-dap".to_string(), custom_args),
            "codelldb" => ("codelldb".to_string(), custom_args),
            "dlv" | "delve" => ("dlv".to_string(), if custom_args.is_empty() { vec!["dap".into()] } else { custom_args }),
            "debugpy" | "python" => (
                "python3".to_string(),
                if custom_args.is_empty() {
                    vec!["-m".into(), "debugpy.adapter".into()]
                } else {
                    custom_args
                },
            ),
            other => (other.to_string(), custom_args),
        };
        let sess = DapSession::spawn(&cmd, &args).await?;
        *self.active.lock().await = Some(sess.clone());
        Ok(sess)
    }

    pub async fn active(&self) -> Option<Arc<DapSession>> {
        self.active.lock().await.clone()
    }
}

pub struct DebugTool {
    manager: Arc<DapManager>,
}

impl DebugTool {
    pub fn new(manager: Arc<DapManager>) -> Self {
        Self { manager }
    }
}

#[async_trait]
impl Tool for DebugTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "debug".into(),
            category: ToolCategory::Debug,
            description: "Drive real debuggers via Debug Adapter Protocol (28 ops: launch, attach, disconnect, terminate, restart, set_breakpoints, set_function_breakpoints, set_exception_breakpoints, set_data_breakpoints, list_breakpoints, continue, pause, next, step_in, step_out, step_back, goto, threads, stack_trace, scopes, variables, set_variable, evaluate, memory_read, disassemble, modules, loaded_sources, wait_stopped).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "launch", "attach", "disconnect", "terminate", "restart",
                            "set_breakpoints", "set_function_breakpoints", "set_exception_breakpoints",
                            "set_data_breakpoints", "list_breakpoints",
                            "continue", "pause", "next", "step_in", "step_out", "step_back", "goto",
                            "threads", "stack_trace", "scopes", "variables", "set_variable",
                            "evaluate", "memory_read", "disassemble", "modules", "loaded_sources",
                            "wait_stopped"
                        ]
                    },
                    "adapter": { "type": "string", "description": "Adapter (`lldb-dap`, `dlv`, `debugpy`, or custom binary)" },
                    "adapter_args": { "type": "array", "items": { "type": "string" } },
                    "arguments": { "type": "object", "description": "DAP request arguments" }
                },
                "required": ["action"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ExecuteCommand,
        }
    }

    async fn execute(&self, _ctx: &ToolContext, input: Value) -> ToolOutput {
        let action = input.get("action").and_then(|v| v.as_str()).unwrap_or("");
        let arguments = input.get("arguments").cloned().unwrap_or_else(|| json!({}));

        if matches!(action, "launch" | "attach") {
            let adapter = input.get("adapter").and_then(|v| v.as_str()).unwrap_or("lldb-dap");
            let adapter_args: Vec<String> = input
                .get("adapter_args")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(ToString::to_string)).collect())
                .unwrap_or_default();
            let sess = match self.manager.connect_adapter(adapter, adapter_args).await {
                Ok(s) => s,
                Err(e) => return ToolOutput::err(format!("DAP adapter start failed: {e}")),
            };
            let res = sess.send_command(action, arguments).await;
            let _ = sess.send_command("configurationDone", json!({})).await;
            return match res {
                Ok(v) => ToolOutput::ok(serde_json::to_string_pretty(&v).unwrap_or_default()),
                Err(e) => ToolOutput::err(format!("DAP `{action}` failed: {e}")),
            };
        }

        let Some(sess) = self.manager.active().await else {
            return ToolOutput::err("No active DAP debug session. Call `debug` with `action: \"launch\"` or `\"attach\"` first.");
        };

        if action == "list_breakpoints" {
            let bps = sess.breakpoints.lock().clone();
            return ToolOutput::ok(serde_json::to_string_pretty(&bps).unwrap_or_default());
        }
        if action == "wait_stopped" {
            let timeout = arguments
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(5000);
            return match sess.wait_stopped(timeout).await {
                Some(ev) => ToolOutput::ok(serde_json::to_string_pretty(&ev).unwrap_or_default()),
                None => ToolOutput::ok("No stopped event received within timeout."),
            };
        }

        let dap_cmd = match action {
            "disconnect" => "disconnect",
            "terminate" => "terminate",
            "restart" => "restart",
            "set_breakpoints" => {
                if let Some(path) = arguments.pointer("/source/path").and_then(|v| v.as_str()) {
                    let list = arguments
                        .get("breakpoints")
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    sess.breakpoints.lock().insert(path.to_string(), list);
                }
                "setBreakpoints"
            }
            "set_function_breakpoints" => "setFunctionBreakpoints",
            "set_exception_breakpoints" => "setExceptionBreakpoints",
            "set_data_breakpoints" => "setDataBreakpoints",
            "continue" => "continue",
            "pause" => "pause",
            "next" => "next",
            "step_in" => "stepIn",
            "step_out" => "stepOut",
            "step_back" => "stepBack",
            "goto" => "goto",
            "threads" => "threads",
            "stack_trace" => "stackTrace",
            "scopes" => "scopes",
            "variables" => "variables",
            "set_variable" => "setVariable",
            "evaluate" => "evaluate",
            "memory_read" => "readMemory",
            "disassemble" => "disassemble",
            "modules" => "modules",
            "loaded_sources" => "loadedSources",
            other => return ToolOutput::err(format!("unknown DAP action `{other}`")),
        };

        let res = sess.send_command(dap_cmd, arguments).await;
        if matches!(action, "disconnect" | "terminate") {
            *self.manager.active.lock().await = None;
        }
        match res {
            Ok(v) => ToolOutput::ok(serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => ToolOutput::err(format!("DAP `{action}` failed: {e}")),
        }
    }
}

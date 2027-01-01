//! Streaming `bash` execution tool with live output deltas, timeout enforcement,
//! background job registry (`bash_jobs`), and automatic secret redaction.

use async_trait::async_trait;
use emu_core::{
    Tool, ToolCategory, ToolContext, ToolLoadMode, ToolOutput, ToolSideEffect, ToolSpec,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct BackgroundJobState {
    pub id: String,
    pub command: String,
    pub running: bool,
    pub exit_code: Option<i32>,
    pub output: String,
}

#[derive(Default)]
pub struct BackgroundJobRegistry {
    jobs: Mutex<HashMap<String, BackgroundJobState>>,
}

impl BackgroundJobRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot_all(&self) -> Vec<BackgroundJobState> {
        self.jobs.lock().values().cloned().collect()
    }

    pub fn get(&self, id: &str) -> Option<BackgroundJobState> {
        self.jobs.lock().get(id).cloned()
    }
}

pub struct BashTool {
    jobs: Arc<BackgroundJobRegistry>,
}

impl BashTool {
    pub fn new(jobs: Arc<BackgroundJobRegistry>) -> Self {
        Self { jobs }
    }
}

#[async_trait]
impl Tool for BashTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "bash".into(),
            category: ToolCategory::Shell,
            description: "Execute a shell command in the workspace with live streaming output, timeout, and optional background execution.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to execute" },
                    "timeout_secs": { "type": "integer", "description": "Timeout in seconds (default 120)" },
                    "background": { "type": "boolean", "description": "Run detached in background and return a job_id" }
                },
                "required": ["command"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ExecuteCommand,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let Some(command) = input.get("command").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing `command`");
        };
        let timeout_secs = input
            .get("timeout_secs")
            .and_then(|v| v.as_u64())
            .unwrap_or(120)
            .clamp(1, 3600);
        let background = input
            .get("background")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
        let mut cmd = tokio::process::Command::new(&shell);
        cmd.arg("-c")
            .arg(command)
            .current_dir(&ctx.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return ToolOutput::err(format!("failed to spawn shell: {e}")),
        };

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        if background {
            let job_id = format!("job-{}", &Uuid::new_v4().to_string()[..8]);
            self.jobs.jobs.lock().insert(
                job_id.clone(),
                BackgroundJobState {
                    id: job_id.clone(),
                    command: command.to_string(),
                    running: true,
                    exit_code: None,
                    output: String::new(),
                },
            );
            let jobs = self.jobs.clone();
            let jid = job_id.clone();
            tokio::spawn(async move {
                let mut combined = String::new();
                if let Some(mut out) = stdout {
                    let mut buf = Vec::new();
                    let _ = out.read_to_end(&mut buf).await;
                    combined.push_str(&String::from_utf8_lossy(&buf));
                }
                if let Some(mut err) = stderr {
                    let mut buf = Vec::new();
                    let _ = err.read_to_end(&mut buf).await;
                    combined.push_str(&String::from_utf8_lossy(&buf));
                }
                let code = child.wait().await.ok().and_then(|s| s.code());
                if let Some(st) = jobs.jobs.lock().get_mut(&jid) {
                    st.running = false;
                    st.exit_code = code;
                    st.output = combined;
                }
            });
            return ToolOutput {
                content: format!("Started background job `{job_id}` for `{command}`."),
                is_error: false,
                meta: json!({ "jobId": job_id, "background": true }),
                ..Default::default()
            };
        }

        let collected = Arc::new(Mutex::new(String::new()));
        let mut readers = Vec::new();

        if let Some(mut out) = stdout {
            let ctx_c = ctx.clone();
            let col = collected.clone();
            readers.push(tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                while let Ok(n) = out.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let chunk = ctx_c.redact(&String::from_utf8_lossy(&buf[..n]));
                    ctx_c.emit_stream(chunk.clone());
                    col.lock().push_str(&chunk);
                }
            }));
        }
        if let Some(mut err) = stderr {
            let ctx_c = ctx.clone();
            let col = collected.clone();
            readers.push(tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                while let Ok(n) = err.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let chunk = ctx_c.redact(&String::from_utf8_lossy(&buf[..n]));
                    ctx_c.emit_stream(chunk.clone());
                    col.lock().push_str(&chunk);
                }
            }));
        }

        let status = tokio::select! {
            _ = ctx.cancel.cancelled() => {
                let _ = child.kill().await;
                return ToolOutput::err("Command cancelled");
            }
            res = tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait()) => {
                match res {
                    Ok(Ok(st)) => st,
                    Ok(Err(e)) => return ToolOutput::err(format!("wait failed: {e}")),
                    Err(_) => {
                        let _ = child.kill().await;
                        let partial = collected.lock().clone();
                        return ToolOutput {
                            content: format!("Command timed out after {timeout_secs}s.\n{partial}"),
                            is_error: true,
                            exit_code: Some(124),
                            ..Default::default()
                        };
                    }
                }
            }
        };

        for r in readers {
            let _ = r.await;
        }
        let code = status.code().unwrap_or(-1);
        let output = collected.lock().clone();
        ToolOutput {
            content: if output.is_empty() {
                format!("(exited with code {code})")
            } else {
                output
            },
            is_error: !status.success(),
            exit_code: Some(code),
            meta: json!({ "exitCode": code }),
            ..Default::default()
        }
    }
}

pub struct BashJobsTool {
    jobs: Arc<BackgroundJobRegistry>,
}

impl BashJobsTool {
    pub fn new(jobs: Arc<BackgroundJobRegistry>) -> Self {
        Self { jobs }
    }
}

#[async_trait]
impl Tool for BashJobsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "bash_jobs".into(),
            category: ToolCategory::Shell,
            description: "Inspect status and output of background shell jobs started by `bash`.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "job_id": { "type": "string", "description": "Optional specific job ID" }
                }
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ReadOnly,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        if let Some(jid) = input.get("job_id").and_then(|v| v.as_str()) {
            match self.jobs.get(jid) {
                Some(j) => ToolOutput::ok(format!(
                    "Job {} ({}): running={}, exit_code={:?}\n{}",
                    j.id,
                    j.command,
                    j.running,
                    j.exit_code,
                    ctx.redact(&j.output)
                )),
                None => ToolOutput::err(format!("Unknown job `{jid}`")),
            }
        } else {
            let all = self.jobs.snapshot_all();
            if all.is_empty() {
                return ToolOutput::ok("No background jobs.");
            }
            let lines: Vec<String> = all
                .into_iter()
                .map(|j| format!("{} | running={} | exit={:?} | {}", j.id, j.running, j.exit_code, j.command))
                .collect();
            ToolOutput::ok(lines.join("\n"))
        }
    }
}

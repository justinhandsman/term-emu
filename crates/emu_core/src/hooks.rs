//! Project & user lifecycle hook runner (`.emu/hooks.toml`, `~/.emu/hooks.toml`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookEvent {
    SessionStart,
    BeforePrompt,
    PreToolUse,
    PostToolUse,
    TurnEnd,
    SubagentStart,
    SubagentStop,
    Compaction,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookSpec {
    pub event: HookEvent,
    pub command: String,
    #[serde(default)]
    pub tool_matcher: Option<String>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_timeout_ms() -> u64 {
    10_000
}

#[derive(Debug, Clone, Default, Deserialize)]
struct HooksFile {
    #[serde(default)]
    hooks: Vec<HookSpec>,
}

#[derive(Debug, Clone, Default)]
pub struct HookOutcome {
    pub blocked: bool,
    pub message: Option<String>,
}

pub struct HookRunner {
    hooks: Vec<HookSpec>,
}

impl HookRunner {
    pub fn load_for_workspace(cwd: &Path) -> Self {
        let mut hooks = Vec::new();
        if let Some(home) = dirs::home_dir() {
            load_hooks_file(&home.join(".emu").join("hooks.toml"), &mut hooks);
        }
        load_hooks_file(&cwd.join(".emu").join("hooks.toml"), &mut hooks);
        Self { hooks }
    }

    pub fn empty() -> Self {
        Self { hooks: Vec::new() }
    }

    pub async fn run(
        &self,
        event: HookEvent,
        tool_name: Option<&str>,
        payload: &Value,
        cwd: &Path,
    ) -> HookOutcome {
        let matching: Vec<&HookSpec> = self
            .hooks
            .iter()
            .filter(|h| {
                h.event == event
                    && match (&h.tool_matcher, tool_name) {
                        (Some(m), Some(t)) => m == "*" || m == t,
                        (Some(_), None) => false,
                        (None, _) => true,
                    }
            })
            .collect();

        if matching.is_empty() {
            return HookOutcome::default();
        }

        let payload_bytes = serde_json::to_vec(payload).unwrap_or_default();
        for hook in matching {
            let mut cmd = tokio::process::Command::new("/bin/sh");
            cmd.arg("-c")
                .arg(&hook.command)
                .current_dir(cwd)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            let Ok(mut child) = cmd.spawn() else {
                continue;
            };
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(&payload_bytes).await;
                let _ = stdin.shutdown().await;
            }
            let wait = tokio::time::timeout(
                Duration::from_millis(hook.timeout_ms.max(500)),
                child.wait_with_output(),
            )
            .await;

            if let Ok(Ok(out)) = wait {
                if !out.status.success() {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    let msg = if !stderr.is_empty() { stderr } else { stdout };
                    return HookOutcome {
                        blocked: true,
                        message: Some(if msg.is_empty() {
                            format!("Hook `{}` exited with {}", hook.command, out.status)
                        } else {
                            msg
                        }),
                    };
                }
                if let Ok(val) = serde_json::from_slice::<Value>(&out.stdout)
                    && val.get("block").and_then(|v| v.as_bool()) == Some(true)
                {
                    return HookOutcome {
                        blocked: true,
                        message: val
                            .get("reason")
                            .or_else(|| val.get("message"))
                            .and_then(|v| v.as_str())
                            .map(ToString::to_string),
                    };
                }
            }
        }
        HookOutcome::default()
    }
}

fn load_hooks_file(path: &Path, out: &mut Vec<HookSpec>) {
    if let Ok(raw) = std::fs::read_to_string(path)
        && let Ok(parsed) = toml::from_str::<HooksFile>(&raw)
    {
        out.extend(parsed.hooks);
    }
}

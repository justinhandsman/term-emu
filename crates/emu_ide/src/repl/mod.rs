//! Persistent stateful Python 3 & JavaScript/Node/Bun evaluation REPL kernels
//! with workspace `emu_read` / `emu_glob` helpers so data processing stays out of context.

use anyhow::{Context, Result};
use async_trait::async_trait;
use emu_core::{
    Tool, ToolCategory, ToolContext, ToolLoadMode, ToolOutput, ToolSideEffect, ToolSpec,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex as AsyncMutex;

const PYTHON_WORKER_SRC: &str = r#"
import sys, json, io, os, glob, traceback, contextlib

_globals = {
    "__name__": "__emu_repl__",
    "emu_read": lambda p: open(p, "r", encoding="utf-8", errors="replace").read(),
    "emu_glob": lambda pat: sorted(glob.glob(pat, recursive=True)),
}

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    req = json.loads(line)
    code = req.get("code", "")
    buf_out, buf_err = io.StringIO(), io.StringIO()
    ok, err_str = True, None
    try:
        with contextlib.redirect_stdout(buf_out), contextlib.redirect_stderr(buf_err):
            try:
                val = eval(compile(code, "<emu-repl>", "eval"), _globals)
                if val is not None:
                    print(repr(val))
            except SyntaxError:
                exec(compile(code, "<emu-repl>", "exec"), _globals)
    except Exception:
        ok = False
        err_str = traceback.format_exc()
    sys.stdout.write(json.dumps({
        "ok": ok,
        "stdout": buf_out.getvalue(),
        "stderr": buf_err.getvalue(),
        "error": err_str
    }) + "\n")
    sys.stdout.flush()
"#;

const JS_WORKER_SRC: &str = r#"
const readline = require("readline");
const fs = require("fs");
const vm = require("vm");
const ctx = vm.createContext({
  console: { log: (...a) => _out.push(a.map(String).join(" ")), error: (...a) => _err.push(a.map(String).join(" ")) },
  emu_read: (p) => fs.readFileSync(p, "utf8"),
  require, process, Buffer, JSON, Math, Date, Array, Object, Map, Set, RegExp,
});
let _out = [], _err = [];
const rl = readline.createInterface({ input: process.stdin });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  _out = []; _err = [];
  let ok = true, error = null;
  try {
    const res = vm.runInContext(req.code || "", ctx);
    if (res !== undefined) _out.push(typeof res === "string" ? res : JSON.stringify(res, null, 2));
  } catch (e) {
    ok = false;
    error = e && e.stack ? e.stack : String(e);
  }
  process.stdout.write(JSON.stringify({ ok, stdout: _out.join("\n"), stderr: _err.join("\n"), error }) + "\n");
});
"#;

struct ReplKernel {
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    _child: Child,
}

impl ReplKernel {
    fn spawn(lang: &str, cwd: &PathBuf) -> Result<Self> {
        let mut cmd = match lang {
            "python" | "py" => {
                let mut c = Command::new("python3");
                c.args(["-u", "-c", PYTHON_WORKER_SRC]);
                c
            }
            "js" | "javascript" | "node" => {
                let mut c = Command::new("node");
                c.args(["-e", JS_WORKER_SRC]);
                c
            }
            other => anyhow::bail!("unsupported REPL language `{other}` (use `python` or `js`)"),
        };
        let mut child = cmd
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("spawning `{lang}` REPL worker"))?;
        let stdin = child.stdin.take().context("REPL missing stdin")?;
        let stdout = BufReader::new(child.stdout.take().context("REPL missing stdout")?);
        Ok(Self {
            stdin,
            stdout,
            _child: child,
        })
    }

    async fn eval(&mut self, code: &str, timeout_secs: u64) -> Result<Value> {
        let mut line = serde_json::to_string(&json!({ "code": code }))?;
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).await?;
        self.stdin.flush().await?;
        let mut resp = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(timeout_secs),
            self.stdout.read_line(&mut resp),
        )
        .await
        .context("REPL evaluation timed out")??;
        let val: Value = serde_json::from_str(resp.trim()).context("invalid REPL worker JSON")?;
        Ok(val)
    }
}

pub struct ReplManager {
    cwd: PathBuf,
    kernels: AsyncMutex<HashMap<String, ReplKernel>>,
}

impl ReplManager {
    pub fn new(cwd: PathBuf) -> Self {
        Self {
            cwd,
            kernels: AsyncMutex::new(HashMap::new()),
        }
    }

    pub async fn eval(&self, lang: &str, code: &str, reset: bool, timeout_secs: u64) -> Result<Value> {
        let key = match lang {
            "py" | "python" => "python",
            _ => "js",
        }
        .to_string();
        let mut map = self.kernels.lock().await;
        if reset {
            map.remove(&key);
        }
        if !map.contains_key(&key) {
            let k = ReplKernel::spawn(&key, &self.cwd)?;
            map.insert(key.clone(), k);
        }
        let kernel = map.get_mut(&key).unwrap();
        match kernel.eval(code, timeout_secs).await {
            Ok(v) => Ok(v),
            Err(e) => {
                // Drop dead/timed-out kernel so next call recovers cleanly (`make-operations-idempotent`)
                map.remove(&key);
                Err(e)
            }
        }
    }
}

pub struct EvalReplTool {
    manager: Arc<ReplManager>,
}

impl EvalReplTool {
    pub fn new(manager: Arc<ReplManager>) -> Self {
        Self { manager }
    }
}

#[async_trait]
impl Tool for EvalReplTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "eval_repl".into(),
            category: ToolCategory::Shell,
            description: "Execute code inside a persistent stateful Python 3 or JavaScript REPL kernel (variables persist across calls; `emu_read(path)` & `emu_glob(pat)` helpers built in).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "language": { "type": "string", "enum": ["python", "js"] },
                    "code": { "type": "string" },
                    "reset": { "type": "boolean", "description": "Reset kernel state before running" },
                    "timeout_secs": { "type": "integer" }
                },
                "required": ["language", "code"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ExecuteCommand,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let lang = input.get("language").and_then(|v| v.as_str()).unwrap_or("python");
        let code = input.get("code").and_then(|v| v.as_str()).unwrap_or("");
        let reset = input.get("reset").and_then(|v| v.as_bool()).unwrap_or(false);
        let timeout = input.get("timeout_secs").and_then(|v| v.as_u64()).unwrap_or(30).clamp(1, 300);

        match self.manager.eval(lang, code, reset, timeout).await {
            Ok(val) => {
                let ok = val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
                let stdout = val.get("stdout").and_then(|v| v.as_str()).unwrap_or("");
                let stderr = val.get("stderr").and_then(|v| v.as_str()).unwrap_or("");
                let err = val.get("error").and_then(|v| v.as_str()).unwrap_or("");
                let mut combined = String::new();
                if !stdout.is_empty() {
                    combined.push_str(stdout);
                }
                if !stderr.is_empty() {
                    if !combined.is_empty() {
                        combined.push('\n');
                    }
                    combined.push_str(stderr);
                }
                if !err.is_empty() {
                    if !combined.is_empty() {
                        combined.push('\n');
                    }
                    combined.push_str(err);
                }
                let redacted = ctx.redact(&combined);
                ToolOutput {
                    content: if redacted.is_empty() { "(no output)".into() } else { redacted },
                    is_error: !ok,
                    ..Default::default()
                }
            }
            Err(e) => ToolOutput::err(format!("REPL error: {e}")),
        }
    }
}

//! Native IDE Engine for `emu`:
//! - LSP Client (14 operations + `PostEditHook` automatic diagnostics)
//! - Tree-sitter Structural AST Engine (`ast_outline`, `ast_search`, `ast_rewrite`)
//! - DAP Debugger Client (28 operations across LLDB/Delve/debugpy/js-debug)
//! - Persistent Stateful Python 3 & JS Evaluation REPL Kernels

pub mod ast;
pub mod dap;
pub mod lsp;
pub mod repl;

use emu_core::ToolRegistry;
use std::path::PathBuf;
use std::sync::Arc;

pub struct IdeBundle {
    pub lsp: Arc<lsp::LspManager>,
    pub dap: Arc<dap::DapManager>,
    pub repl: Arc<repl::ReplManager>,
}

impl IdeBundle {
    pub fn new(workspace_root: PathBuf) -> Self {
        Self {
            lsp: Arc::new(lsp::LspManager::new(workspace_root.clone())),
            dap: Arc::new(dap::DapManager::new()),
            repl: Arc::new(repl::ReplManager::new(workspace_root)),
        }
    }

    pub fn register_tools(
        &self,
        registry: &ToolRegistry,
        lsp_enabled: bool,
        dap_enabled: bool,
        repl_enabled: bool,
    ) {
        registry.register(Arc::new(ast::AstOutlineTool));
        registry.register(Arc::new(ast::AstSearchTool));
        registry.register(Arc::new(ast::AstRewriteTool));
        if lsp_enabled {
            registry.register(Arc::new(lsp::LspTool::new(self.lsp.clone())));
        }
        if dap_enabled {
            registry.register(Arc::new(dap::DebugTool::new(self.dap.clone())));
        }
        if repl_enabled {
            registry.register(Arc::new(repl::EvalReplTool::new(self.repl.clone())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::{Tool, ToolContext};
    use serde_json::json;
    use tempfile::TempDir;
    use tokio_util::sync::CancellationToken;

    fn test_ctx(dir: &std::path::Path) -> ToolContext {
        ToolContext {
            session_id: "s1".into(),
            agent_id: "main".into(),
            tool_call_id: "tc1".into(),
            cwd: dir.to_path_buf(),
            cancel: CancellationToken::new(),
            output_tx: None,
            elicitation: None,
            client_fs: None,
            post_edit: None,
            secret_values: Arc::new(Vec::new()),
            redact_secrets: false,
        }
    }

    #[tokio::test]
    async fn tree_sitter_ast_outline_search_and_rewrite() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("sample.rs");
        std::fs::write(
            &file,
            "pub struct Foo { pub x: i32 }\npub fn greet() -> i32 { legacy_call() }\n",
        )
        .unwrap();
        let ctx = test_ctx(dir.path());

        let outline = ast::AstOutlineTool
            .execute(&ctx, json!({ "path": "sample.rs" }))
            .await;
        assert!(!outline.is_error);
        assert!(outline.content.contains("[struct_item] pub struct Foo"));
        assert!(outline.content.contains("[function_item] pub fn greet"));

        let search = ast::AstSearchTool
            .execute(&ctx, json!({ "node_kind": "call_expression", "contains": "legacy_call" }))
            .await;
        assert!(!search.is_error);
        assert!(search.content.contains("sample.rs:2:"));

        let rewrite = ast::AstRewriteTool
            .execute(
                &ctx,
                json!({
                    "path": "sample.rs",
                    "node_kind": "call_expression",
                    "match_text": "legacy_call()",
                    "replacement": "modern_call()"
                }),
            )
            .await;
        assert!(!rewrite.is_error);
        assert_eq!(rewrite.diffs.len(), 1);
        assert!(std::fs::read_to_string(&file).unwrap().contains("modern_call()"));
    }

    #[tokio::test]
    async fn persistent_python_repl_keeps_state_across_calls() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("data.txt"), "hello_repl").unwrap();
        let mgr = Arc::new(repl::ReplManager::new(dir.path().to_path_buf()));
        let tool = repl::EvalReplTool::new(mgr);
        let ctx = test_ctx(dir.path());

        let out1 = tool
            .execute(&ctx, json!({ "language": "python", "code": "x = 21\ntxt = emu_read('data.txt')" }))
            .await;
        assert!(!out1.is_error, "err: {}", out1.content);

        let out2 = tool
            .execute(&ctx, json!({ "language": "python", "code": "f'{txt}:{x * 2}'" }))
            .await;
        assert!(!out2.is_error);
        assert!(out2.content.contains("hello_repl:42"));
    }

    #[tokio::test]
    async fn lsp_and_dap_stdio_mock_protocol_round_trips() {
        let dir = TempDir::new().unwrap();
        let rs_file = dir.path().join("demo.rs");
        std::fs::write(&rs_file, "fn main() {}\n").unwrap();
        let ctx = test_ctx(dir.path());

        // Mock LSP server over Content-Length stdio
        let mock_lsp = r#"
import sys, json
def read_msg():
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line: return None
        s = line.decode().strip()
        if not s: break
        k, v = s.split(":", 1)
        headers[k.lower()] = v.strip()
    n = int(headers.get("content-length", "0"))
    return json.loads(sys.stdin.buffer.read(n).decode())
def send_msg(obj):
    b = json.dumps(obj).encode()
    sys.stdout.buffer.write(f"Content-Length: {len(b)}\r\n\r\n".encode() + b)
    sys.stdout.buffer.flush()
while True:
    m = read_msg()
    if not m: break
    if "id" not in m: continue
    meth = m.get("method", "")
    res = {"capabilities": {}} if meth == "initialize" else {"contents": "fn main()"}
    send_msg({"jsonrpc": "2.0", "id": m["id"], "result": res})
"#;
        let lsp_mgr = Arc::new(lsp::LspManager::new(dir.path().to_path_buf()));
        lsp_mgr.set_custom_server("rust", "python3", vec!["-u".into(), "-c".into(), mock_lsp.into()]);
        let lsp_tool = lsp::LspTool::new(lsp_mgr);
        let hover = lsp_tool
            .execute(&ctx, json!({ "action": "hover", "path": "demo.rs", "line": 1, "character": 3 }))
            .await;
        assert!(!hover.is_error, "hover failed: {}", hover.content);
        assert!(hover.content.contains("fn main()"));

        // Mock DAP adapter over Content-Length stdio
        let mock_dap = r#"
import sys, json
def read_msg():
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line: return None
        s = line.decode().strip()
        if not s: break
        k, v = s.split(":", 1)
        headers[k.lower()] = v.strip()
    n = int(headers.get("content-length", "0"))
    return json.loads(sys.stdin.buffer.read(n).decode())
def send_msg(obj):
    b = json.dumps(obj).encode()
    sys.stdout.buffer.write(f"Content-Length: {len(b)}\r\n\r\n".encode() + b)
    sys.stdout.buffer.flush()
seq = 1
while True:
    m = read_msg()
    if not m: break
    cmd = m.get("command", "")
    body = {"threads": [{"id": 1, "name": "main"}]} if cmd == "threads" else {}
    send_msg({"seq": seq, "type": "response", "request_seq": m["seq"], "success": True, "command": cmd, "body": body})
    seq += 1
"#;
        let dap_mgr = Arc::new(dap::DapManager::new());
        let dap_tool = dap::DebugTool::new(dap_mgr);
        let launched = dap_tool
            .execute(
                &ctx,
                json!({
                    "action": "launch",
                    "adapter": "python3",
                    "adapter_args": ["-u", "-c", mock_dap],
                    "arguments": { "program": "demo" }
                }),
            )
            .await;
        assert!(!launched.is_error, "dap launch failed: {}", launched.content);
        let threads = dap_tool.execute(&ctx, json!({ "action": "threads" })).await;
        assert!(!threads.is_error);
        assert!(threads.content.contains("main"));
    }
}

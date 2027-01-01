//! End-to-end integration test matrix for the standalone `emu` binary (Phase 16).
//! Tests CLI flags, schema/models/usage/session subcommands, cold-start latency, and
//! full child-process stdio ACP v1 + `_emu/*` JSON-RPC 2.0 protocol conformance.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::Instant;

fn emu_bin() -> &'static str {
    env!("CARGO_BIN_EXE_emu")
}

#[test]
fn cli_smoke_commands_and_cold_start_budget() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let t0 = Instant::now();
    let ver = Command::new(emu_bin())
        .arg("--version")
        .env("HOME", tmp.path())
        .output()
        .expect("run emu --version");
    let elapsed_ms = t0.elapsed().as_millis();
    assert!(ver.status.success(), "emu --version failed");
    let ver_str = String::from_utf8_lossy(&ver.stdout);
    assert!(ver_str.contains("emu "), "unexpected version output: {ver_str}");
    assert!(
        elapsed_ms < 2_000,
        "cold start exceeded generous debug ceiling: {elapsed_ms}ms"
    );

    // Config JSON Schema export
    let schema_out = Command::new(emu_bin())
        .args(["config", "schema", "--json"])
        .env("HOME", tmp.path())
        .output()
        .expect("run emu config schema --json");
    assert!(schema_out.status.success());
    let schema: Value =
        serde_json::from_slice(&schema_out.stdout).expect("valid config JSON schema");
    assert_eq!(schema["schema_version"], 1);
    assert!(
        schema["fields"]
            .as_array()
            .is_some_and(|f| f.len() >= 10),
        "expected >=10 schema fields"
    );

    // Offline bundled model catalog
    let models_out = Command::new(emu_bin())
        .args(["models", "--json"])
        .env("HOME", tmp.path())
        .output()
        .expect("run emu models --json");
    assert!(models_out.status.success());
    let models: Value = serde_json::from_slice(&models_out.stdout).expect("valid models json");
    let arr = models.as_array().expect("models array");
    assert!(arr.len() >= 30, "expected >=30 catalog models, got {}", arr.len());

    // Usage export (empty DB still produces valid JSON)
    let usage_out = Command::new(emu_bin())
        .args(["usage", "--json"])
        .env("HOME", tmp.path())
        .output()
        .expect("run emu usage --json");
    assert!(usage_out.status.success());
    let usage: Value = serde_json::from_slice(&usage_out.stdout).expect("valid usage json");
    assert!(usage.get("records").is_some());

    // Doctor check runs cleanly in fresh HOME
    let doc_out = Command::new(emu_bin())
        .arg("doctor")
        .env("HOME", tmp.path())
        .output()
        .expect("run emu doctor");
    assert!(doc_out.status.success());
}

#[test]
fn real_child_process_acp_v1_and_emu_extensions_handshake() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let mut child = Command::new(emu_bin())
        .args(["acp", "--cwd"])
        .arg(tmp.path())
        .env("HOME", tmp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn emu acp");

    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let mut reader = BufReader::new(stdout);

    let send_and_recv = |stdin: &mut std::process::ChildStdin,
                         reader: &mut BufReader<std::process::ChildStdout>,
                         req: Value|
     -> (Value, Vec<Value>) {
        let want_id = req["id"].clone();
        let line = serde_json::to_string(&req).unwrap();
        writeln!(stdin, "{line}").expect("write request");
        stdin.flush().expect("flush request");

        let mut notifications = Vec::new();
        loop {
            let mut buf = String::new();
            let n = reader.read_line(&mut buf).expect("read response line");
            assert!(n > 0, "emu acp closed stdout unexpectedly");
            let msg: Value = serde_json::from_str(buf.trim()).expect("valid JSON-RPC line");
            if msg.get("id") == Some(&want_id) {
                return (msg, notifications);
            }
            notifications.push(msg);
        }
    };

    // 1. ACP initialize with TermEmu `_meta.emu_protocol: 1`
    let (init_resp, _) = send_and_recv(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": false, "writeTextFile": false },
                    "terminal": false,
                    "_meta": { "emu_protocol": 1 }
                },
                "clientInfo": { "name": "TermEmu", "version": "0.2.4" }
            }
        }),
    );
    assert_eq!(init_resp["result"]["protocolVersion"], 1);
    assert_eq!(init_resp["result"]["agentInfo"]["name"], "emu");
    assert_eq!(
        init_resp["result"]["agentCapabilities"]["_meta"]["emu_protocol"],
        1
    );

    // 2. Unknown JSON-RPC method MUST reply with -32601 (never silently drop!)
    let (unk_resp, _) = send_and_recv(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "nonexistent/method",
            "params": {}
        }),
    );
    assert_eq!(unk_resp["error"]["code"], -32601);

    // 3. session/new returns sessionId + configOptions with `_meta.contextWindow`
    let (new_resp, notifs) = send_and_recv(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "session/new",
            "params": {
                "cwd": tmp.path().to_string_lossy(),
                "mcpServers": []
            }
        }),
    );
    let sid = new_resp["result"]["sessionId"]
        .as_str()
        .expect("sessionId")
        .to_string();
    assert!(!sid.is_empty());
    let cfg_opts = new_resp["result"]["configOptions"]
        .as_array()
        .expect("configOptions");
    let model_opt = cfg_opts
        .iter()
        .find(|o| o["id"] == "model")
        .expect("model option");
    let first_model_ctx = model_opt["options"][0]["_meta"]["contextWindow"]
        .as_u64()
        .expect("model choice _meta.contextWindow");
    assert!(first_model_ctx >= 32_000);
    assert!(
        notifs.iter().any(|n| n["method"] == "session/update"),
        "expected available_commands_update notification"
    );

    // 4. session/list returns the new session
    let (list_resp, _) = send_and_recv(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "session/list",
            "params": {}
        }),
    );
    let sessions = list_resp["result"]["sessions"].as_array().expect("sessions");
    assert!(sessions.iter().any(|s| s["sessionId"] == sid));

    // 5. session/set_config_option accepts both `thought_level` and `mode`
    let (eff_resp, _) = send_and_recv(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "session/set_config_option",
            "params": {
                "sessionId": sid,
                "configId": "thought_level",
                "value": "high"
            }
        }),
    );
    assert!(eff_resp.get("error").is_none());

    // 6. Hot-reload extensions (`_emu/policy/update`, `_emu/skills/reload`, `_emu/auth/update`, `_emu/models/list`)
    let (pol_resp, _) = send_and_recv(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "_emu/policy/update",
            "params": {
                "sessionId": sid,
                "permissionMode": "accept_edits",
                "sandboxMode": "workspace_write",
                "networkAccess": true
            }
        }),
    );
    assert!(pol_resp.get("error").is_none());

    let (models_resp, _) = send_and_recv(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "_emu/models/list",
            "params": {}
        }),
    );
    assert!(
        models_resp["result"]["models"]
            .as_array()
            .is_some_and(|a| a.len() >= 30)
    );

    let (auth_resp, _) = send_and_recv(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "_emu/auth/update",
            "params": { "providers": [] }
        }),
    );
    assert_eq!(auth_resp["result"]["reloaded"], true);

    // 7. session/delete cleans up cleanly
    let (del_resp, _) = send_and_recv(
        &mut stdin,
        &mut reader,
        json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "session/delete",
            "params": { "sessionId": sid }
        }),
    );
    assert_eq!(del_resp["result"]["deleted"], true);

    drop(stdin);
    let status = child.wait().expect("wait emu acp");
    assert!(status.success(), "emu acp should exit cleanly on stdin EOF");
}

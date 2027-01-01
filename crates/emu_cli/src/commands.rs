//! Headless `emu ask`, `login`/`logout`/`auth`, `models`, `usage`, `config`,
//! `session`, `mcp`, `skills`, `doctor`, and `install-cli` subcommand implementations.

use crate::bootstrap::{SessionOverrides, bootstrap_session};
use anyhow::{Context, Result};
use emu_core::{AgentEvent, AutoDenyInteractionHandler, EmuConfig, SessionStore, SkillRegistry};
use emu_llm::auth::oauth::{
    OAuthFlowKind, build_authorize_url, exchange_pkce_code, find_oauth_descriptor,
    generate_pkce_pair, generate_state, poll_device_code_token, start_device_code_flow,
    start_pkce_callback_listener,
};
use emu_llm::{AuthManager, ModelCatalog, discovery::populate_catalog_with_local_models};
use emu_tools::mcp::McpManager;
use emu_tools::termemu::TermEmuSocketConfig;
use serde_json::json;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskOutputFormat {
    Text,
    Json,
    StreamJson,
}

pub async fn run_ask(
    ov: SessionOverrides,
    prompt: String,
    format: AskOutputFormat,
    max_cost: Option<f64>,
    max_time_secs: Option<u64>,
) -> Result<()> {
    let allow_all = matches!(
        ov.permission_mode,
        Some(emu_protocol::config_schema::PermissionMode::FullAccess)
            | Some(emu_protocol::config_schema::PermissionMode::Auto)
    );
    let boot = bootstrap_session(ov, Arc::new(AutoDenyInteractionHandler { allow_all })).await?;

    let mut rx = boot.runtime.subscribe();
    let stream_task = if format == AskOutputFormat::StreamJson {
        Some(tokio::spawn(async move {
            while let Ok(ev) = rx.recv().await {
                let line = match ev {
                    AgentEvent::TextDelta { delta, .. } => {
                        Some(json!({ "type": "text_delta", "delta": delta }))
                    }
                    AgentEvent::ThinkingDelta { delta, .. } => {
                        Some(json!({ "type": "thinking_delta", "delta": delta }))
                    }
                    AgentEvent::ToolCallStarted {
                        call_id,
                        tool_name,
                        title,
                        ..
                    } => Some(json!({
                        "type": "tool_start",
                        "call_id": call_id,
                        "tool": tool_name,
                        "title": title
                    })),
                    AgentEvent::ToolCallCompleted {
                        call_id,
                        tool_name,
                        is_error,
                        duration_ms,
                        ..
                    } => Some(json!({
                        "type": "tool_end",
                        "call_id": call_id,
                        "tool": tool_name,
                        "is_error": is_error,
                        "duration_ms": duration_ms
                    })),
                    AgentEvent::UsageUpdated { cumulative, .. } => {
                        Some(json!({ "type": "usage", "usage": cumulative }))
                    }
                    _ => None,
                };
                if let Some(v) = line {
                    println!("{v}");
                }
            }
        }))
    } else {
        None
    };

    let fut = boot.runtime.run_turn_text(&prompt, Vec::new(), None);
    let out = if let Some(secs) = max_time_secs {
        match tokio::time::timeout(std::time::Duration::from_secs(secs), fut).await {
            Ok(r) => r?,
            Err(_) => {
                boot.runtime.cancel_active_turn();
                anyhow::bail!("emu ask timed out after {secs}s");
            }
        }
    } else {
        fut.await?
    };

    if let Some(t) = stream_task {
        t.abort();
    }

    if let Some(limit) = max_cost
        && out.usage.cost_usd > limit
    {
        eprintln!(
            "Warning: cost ${:.4} exceeded budget ${:.4}",
            out.usage.cost_usd, limit
        );
    }

    match format {
        AskOutputFormat::Text => println!("{}", out.final_text),
        AskOutputFormat::Json | AskOutputFormat::StreamJson => {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "session_id": boot.runtime.session_id(),
                    "stop_reason": format!("{:?}", out.stop_reason),
                    "text": out.final_text,
                    "usage": out.usage
                }))?
            );
        }
    }
    Ok(())
}

pub async fn run_login(provider: Option<String>, api_key: Option<String>) -> Result<()> {
    let cat = ModelCatalog::load_default()?;
    let auth = AuthManager::load_default();

    let pid = match provider {
        Some(p) => p,
        None => {
            println!("Available providers with OAuth or API keys:");
            for p in cat.providers.values() {
                let st = auth.status_for_provider(p);
                let mark = if st.connected { "✓" } else { "·" };
                println!("  {mark} {:18} {} ({})", p.id, p.name, st.source);
            }
            print!("\nProvider ID to configure: ");
            io::stdout().flush()?;
            let mut buf = String::new();
            io::stdin().read_line(&mut buf)?;
            buf.trim().to_string()
        }
    };

    let spec = cat
        .providers
        .get(&pid)
        .with_context(|| format!("unknown provider `{pid}`"))?;

    if let Some(key) = api_key {
        let env_var = spec.env_vars.first().map(String::as_str);
        auth.save_api_key(&pid, env_var, &key)?;
        println!("Saved API key for `{pid}` (synced to TermEmu Secrets Vault & ~/.emu/auth.json).");
        return Ok(());
    }

    if let Some(desc) = find_oauth_descriptor(&pid) {
        println!("Starting OAuth sign-in for {}...", desc.display_name);
        match desc.flow {
            OAuthFlowKind::PkceLoopback => {
                let (verifier, challenge) = generate_pkce_pair();
                let state = generate_state();
                let (redirect_uri, cb_handle) =
                    start_pkce_callback_listener(desc.redirect_path, state.clone()).await?;
                let auth_url = build_authorize_url(desc, &redirect_uri, &challenge, &state)?;
                println!("Open this URL to sign in:\n  {auth_url}");
                open_url_in_browser(&auth_url).await;
                let code = cb_handle.await??;
                let token = exchange_pkce_code(
                    desc.token_url,
                    desc.client_id,
                    &code,
                    &verifier,
                    &redirect_uri,
                    pid == "openrouter",
                )
                .await?;
                auth.save_oauth_token(&pid, token)?;
                println!("Signed in to `{pid}` via OAuth!");
                return Ok(());
            }
            OAuthFlowKind::DeviceCode => {
                let prompt = start_device_code_flow(desc).await?;
                println!(
                    "Visit {} and enter code: \x1b[1;33m{}\x1b[0m",
                    prompt.verification_uri, prompt.user_code
                );
                open_url_in_browser(&prompt.verification_uri).await;
                let token = poll_device_code_token(desc, &prompt).await?;
                auth.save_oauth_token(&pid, token)?;
                println!("Signed in to `{pid}` via Device Code!");
                return Ok(());
            }
        }
    }

    print!("Enter API key for {} ({}): ", spec.name, spec.env_vars.join("/"));
    io::stdout().flush()?;
    let mut key = String::new();
    io::stdin().read_line(&mut key)?;
    let trimmed = key.trim();
    if trimmed.is_empty() {
        anyhow::bail!("empty API key");
    }
    let env_var = spec.env_vars.first().map(String::as_str);
    auth.save_api_key(&pid, env_var, trimmed)?;
    println!("Saved API key for `{pid}`.");
    Ok(())
}

async fn open_url_in_browser(url: &str) {
    if let Some(sock) = TermEmuSocketConfig::detect()
        && sock
            .send_browser(json!({ "op": "open", "url": url, "mode": "pane" }))
            .await
            .is_ok()
    {
        return;
    }
    let _ = std::process::Command::new("open").arg(url).spawn();
}

pub async fn run_models(json_out: bool, refresh: bool, provider_filter: Option<String>) -> Result<()> {
    let mut cat = ModelCatalog::load_default()?;
    if refresh && let Some(cache_path) = ModelCatalog::default_cache_path() {
        let updated = cat.refresh_from_models_dev(&cache_path).await?;
        if !json_out {
            println!(
                "models.dev catalog: {}",
                if updated { "updated" } else { "already up-to-date" }
            );
        }
    }
    let _ = populate_catalog_with_local_models(&mut cat).await;
    let auth = AuthManager::load_default();

    let rows: Vec<serde_json::Value> = cat
        .all_models()
        .into_iter()
        .filter(|(p, _)| !cat.disabled_providers.contains(&p.id))
        .filter(|(p, _)| {
            provider_filter
                .as_deref()
                .map(|f| p.id.eq_ignore_ascii_case(f))
                .unwrap_or(true)
        })
        .map(|(p, m)| {
            let st = auth.status_for_provider(p);
            json!({
                "id": m.qualified_id(),
                "provider": p.id,
                "provider_name": p.name,
                "wire": ModelCatalog::effective_wire_family(p, m).as_str(),
                "connected": st.connected,
                "configured": cat.configured_providers.contains(&p.id),
                "auth_source": st.source,
                "name": m.name,
                "context_window": m.context_window,
                "max_output_tokens": m.max_output_tokens,
                "reasoning": m.supports_reasoning,
                "vision": m.modalities.image,
                "cost_input_per_m": m.cost.input_per_m,
                "cost_output_per_m": m.cost.output_per_m
            })
        })
        .collect();

    if json_out {
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{}", serde_json::to_string_pretty(&rows)?);
    } else {
        let mut out = io::stdout().lock();
        for r in rows {
            let mark = if r["connected"].as_bool() == Some(true) {
                "✓"
            } else {
                "·"
            };
            if writeln!(
                out,
                "{mark} {:46} {:>5}k ctx  ${:.2}/${:.2}  [{}]",
                r["id"].as_str().unwrap_or(""),
                r["context_window"].as_u64().unwrap_or(0) / 1000,
                r["cost_input_per_m"].as_f64().unwrap_or(0.0),
                r["cost_output_per_m"].as_f64().unwrap_or(0.0),
                r["wire"].as_str().unwrap_or(""),
            )
            .is_err()
            {
                break;
            }
        }
    }
    Ok(())
}

pub fn run_usage(json_out: bool) -> Result<()> {
    let store = SessionStore::open_default()?;
    let events = store.query_all_usage()?;
    let total_in: u64 = events.iter().map(|e| e.input_tokens).sum();
    let total_out: u64 = events.iter().map(|e| e.output_tokens).sum();
    let total_cache: u64 = events.iter().map(|e| e.cache_read_tokens).sum();
    let total_cost: f64 = events.iter().map(|e| e.cost_usd).sum();
    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "events": events.len(),
                "input_tokens": total_in,
                "output_tokens": total_out,
                "cache_read_tokens": total_cache,
                "cost_usd": total_cost,
                "records": events
            }))?
        );
    } else {
        println!(
            "Emu Usage ({} completions)\n  Input:      {}\n  Output:     {}\n  Cache Read: {}\n  Total Cost: ${:.4}",
            events.len(),
            total_in,
            total_out,
            total_cache,
            total_cost
        );
    }
    Ok(())
}

pub fn run_doctor(cwd: &PathBuf) -> Result<()> {
    let cat = ModelCatalog::load_default()?;
    let auth = AuthManager::load_default();
    let connected: Vec<String> = cat
        .providers
        .values()
        .filter(|p| !cat.disabled_providers.contains(&p.id))
        .filter_map(|p| {
            let st = auth.status_for_provider(p);
            st.connected.then(|| format!("{} ({})", p.id, st.source))
        })
        .collect();
    let cfg = EmuConfig::load_for_workspace(cwd);
    let store = SessionStore::open_default()?;
    let recovered = store.recover_interrupted_turns()?;
    let skills = SkillRegistry::discover(cwd.clone()).list();
    let mcps = McpManager::discover_config_servers(cwd);
    let termemu = TermEmuSocketConfig::detect();

    println!("Emu Doctor v{}", env!("CARGO_PKG_VERSION"));
    println!("  Default model:   {}/{} (effort: {})", cfg.default_provider, cfg.default_model, cfg.default_effort.as_str());
    println!("  Catalog:         {} providers ({} configured, {} disabled), {} models", cat.providers.len(), cat.configured_providers.len(), cat.disabled_providers.len(), cat.all_models().len());
    println!("  Connected auth:  {}", if connected.is_empty() { "(none — run `emu login`)".into() } else { connected.join(", ") });
    println!("  SQLite WAL DB:   {} (recovered {} interrupted)", store.db_path().display(), recovered);
    println!("  Config path:     {}", EmuConfig::global_config_path().display());
    println!("  Skills found:    {}", skills.len());
    println!("  MCP servers:     {}", mcps.len());
    println!("  TermEmu bridge:  {}", if termemu.is_some() { "connected" } else { "standalone (no sockets)" });
    Ok(())
}

pub fn run_install_cli(target: Option<PathBuf>) -> Result<()> {
    let exe = std::env::current_exe().context("resolving current emu binary")?;
    let dest = target.unwrap_or_else(|| {
        dirs::home_dir()
            .map(|h| h.join(".local").join("bin").join("emu"))
            .unwrap_or_else(|| PathBuf::from("/usr/local/bin/emu"))
    });
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if dest.exists() || dest.symlink_metadata().is_ok() {
        let _ = std::fs::remove_file(&dest);
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&exe, &dest)?;
    println!("Installed symlink {} -> {}", dest.display(), exe.display());
    Ok(())
}

pub fn read_stdin_if_piped() -> Option<String> {
    if atty_is_tty() {
        return None;
    }
    let mut s = String::new();
    if io::stdin().read_to_string(&mut s).is_ok() && !s.trim().is_empty() {
        Some(s)
    } else {
        None
    }
}

fn atty_is_tty() -> bool {
    use std::io::IsTerminal;
    io::stdin().is_terminal()
}

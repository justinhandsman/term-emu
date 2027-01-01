//! Shared runtime bootstrap for `emu` CLI, `--tui`, and headless `emu ask`.

use anyhow::Result;
use emu_core::{
    AgentRuntime, EmuConfig, InteractionHandler, SessionStore, SubagentManager, ToolRegistry,
};
use emu_ide::IdeBundle;
use emu_llm::{LlmClient, discovery::populate_catalog_with_local_models};
use emu_protocol::config_schema::{PermissionMode, SandboxMode, ThinkingEffort};
use emu_tools::mcp::McpManager;
use emu_tools::shell_tool::BackgroundJobRegistry;
use emu_tools::termemu::{TermEmuSocketConfig, register_termemu_tools};
use std::path::PathBuf;
use std::sync::Arc;

pub struct BootstrappedSession {
    pub runtime: AgentRuntime,
    pub store: Arc<SessionStore>,
    pub _llm: Arc<LlmClient>,
    pub _subagents: Arc<SubagentManager>,
    pub _mcp: Arc<McpManager>,
    pub _ide: IdeBundle,
}

#[derive(Debug, Clone, Default)]
pub struct SessionOverrides {
    pub cwd: PathBuf,
    pub session_id: Option<String>,
    pub continue_last: bool,
    pub model: Option<String>,
    pub effort: Option<ThinkingEffort>,
    pub permission_mode: Option<PermissionMode>,
    pub sandbox_mode: Option<SandboxMode>,
    pub no_tools: bool,
    pub no_session: bool,
}

pub async fn bootstrap_session(
    ov: SessionOverrides,
    interaction: Arc<dyn InteractionHandler>,
) -> Result<BootstrappedSession> {
    let llm = Arc::new(LlmClient::load_default()?);
    {
        let mut cat = llm.catalog.write();
        let _ = populate_catalog_with_local_models(&mut cat).await;
    }

    let store = if ov.no_session {
        Arc::new(SessionStore::open_path(
            std::env::temp_dir().join(format!("emu-ephemeral-{}.db", std::process::id())),
        )?)
    } else {
        let s = Arc::new(SessionStore::open_default()?);
        let _ = s.recover_interrupted_turns();
        s
    };

    let mut cfg = EmuConfig::load_for_workspace(&ov.cwd);
    if let Some(ref m) = ov.model {
        if let Some((prov, mid)) = m.split_once('/') {
            cfg.default_provider = prov.to_string();
            cfg.default_model = mid.to_string();
        } else if let Some((p, ms)) = llm.catalog.read().resolve(m) {
            cfg.default_provider = p.id;
            cfg.default_model = ms.id;
        } else {
            cfg.default_model = m.clone();
        }
    }
    if let Some(eff) = ov.effort {
        cfg.default_effort = eff;
    }
    if let Some(pm) = ov.permission_mode {
        cfg.permission_mode = pm;
    }
    if let Some(sm) = ov.sandbox_mode {
        cfg.sandbox_mode = sm;
    }

    let qualified_model = format!("{}/{}", cfg.default_provider, cfg.default_model);
    let cwd_str = ov.cwd.to_string_lossy().into_owned();

    let session_id = if let Some(ref sid) = ov.session_id {
        if store.get_session(sid)?.is_some() {
            sid.clone()
        } else {
            store
                .create_session(Some(sid.clone()), "Emu Session", &cwd_str, None, &qualified_model)?
                .id
        }
    } else if ov.continue_last {
        if let Some(last) = store.list_sessions(Some(&cwd_str), None, 1)?.into_iter().next() {
            last.session_id
        } else {
            store
                .create_session(None, "Emu Session", &cwd_str, None, &qualified_model)?
                .id
        }
    } else {
        store
            .create_session(None, "Emu Session", &cwd_str, None, &qualified_model)?
            .id
    };

    let tools = Arc::new(ToolRegistry::new());
    let termemu_sock = TermEmuSocketConfig::detect();
    let runtime = AgentRuntime::new(
        session_id.clone(),
        ov.cwd.clone(),
        cfg.clone(),
        llm.clone(),
        store.clone(),
        tools.clone(),
        interaction,
        termemu_sock.is_some(),
    );
    runtime.set_secret_values(llm.auth.collect_secret_values_for_redaction());

    let subagents = Arc::new(SubagentManager::new(
        session_id,
        ov.cwd.clone(),
        llm.clone(),
        store.clone(),
        tools.clone(),
        runtime.irc(),
        runtime.event_sender(),
        cfg.subagent_max_concurrency,
        cfg.subagent_cleanup_worktrees,
    ));

    let ide = IdeBundle::new(ov.cwd.clone());
    let mcp = Arc::new(McpManager::new(ov.cwd.clone()));

    if !ov.no_tools {
        let rt_cfg = runtime.clone();
        let jobs = Arc::new(BackgroundJobRegistry::new());
        emu_tools::register_core_tools(
            &tools,
            jobs,
            Some((subagents.clone(), Arc::new(move || rt_cfg.config_snapshot()))),
            Some(runtime.irc()),
        );
        ide.register_tools(&tools, cfg.lsp_enabled, cfg.dap_enabled, cfg.repl_enabled);
        if cfg.lsp_enabled && cfg.lsp_post_edit_diagnostics {
            runtime.set_post_edit_hook(Some(ide.lsp.clone()));
        }
        if let Some(sock_cfg) = termemu_sock {
            register_termemu_tools(&tools, Arc::new(sock_cfg));
        }
        let discovered_mcp = McpManager::discover_config_servers(&ov.cwd);
        if !discovered_mcp.is_empty() {
            let _ = mcp.reconcile(discovered_mcp, &tools).await;
        }
    }

    Ok(BootstrappedSession {
        runtime,
        store,
        _llm: llm,
        _subagents: subagents,
        _mcp: mcp,
        _ide: ide,
    })
}

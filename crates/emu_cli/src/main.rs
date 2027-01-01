//! `emu` — First-Party Rust Coding Agent Harness CLI (Scrollback default, `--tui`, `ask`, `acp`).

mod bootstrap;
mod commands;
mod scrollback;
mod tui;

use crate::bootstrap::SessionOverrides;
use crate::commands::AskOutputFormat;
use anyhow::Result;
use clap::{Parser, Subcommand};
use emu_acp::{AcpServerOptions, run_stdio_acp_server};
use emu_core::{EmuConfig, SessionStore, SkillRegistry};
use emu_llm::{AuthManager, ModelCatalog};
use emu_protocol::config_schema::{PermissionMode, SandboxMode, ThinkingEffort};
use emu_tools::mcp::McpManager;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "emu",
    version = env!("CARGO_PKG_VERSION"),
    about = "First-party Rust coding agent harness for TermEmu (CLI, --tui, and ACP v1)"
)]
struct Cli {
    /// Working directory (defaults to current directory)
    #[arg(short = 'C', long = "cwd", global = true)]
    cwd: Option<PathBuf>,

    /// Override model (`provider/model` or bare model ID)
    #[arg(short = 'm', long = "model", global = true)]
    model: Option<String>,

    /// Thinking effort (`off|minimal|low|medium|high|max`)
    #[arg(long = "effort", alias = "thinking", global = true)]
    effort: Option<String>,

    /// Permission mode (`supervised|accept_edits|auto|full_access|plan`)
    #[arg(long = "permission-mode", alias = "approval-mode", global = true)]
    permission_mode: Option<String>,

    /// Sandbox mode (`off|workspace_write|read_only`)
    #[arg(long = "sandbox-mode", global = true)]
    sandbox_mode: Option<String>,

    /// Resume a specific session ID
    #[arg(short = 'r', long = "session", alias = "resume", global = true)]
    session: Option<String>,

    /// Continue the most recent session in this workspace
    #[arg(short = 'c', long = "continue", global = true)]
    continue_last: bool,

    /// Launch full-screen differential TUI mode instead of scrollback-first CLI
    #[arg(long = "tui")]
    tui: bool,

    /// Non-interactive print prompt shorthand (`emu -p "..."`)
    #[arg(short = 'p', long = "print")]
    print_prompt: Option<String>,

    /// Disable tools (useful for pure text tasks like AI commit generation)
    #[arg(long = "no-tools")]
    no_tools: bool,

    /// Ephemeral run (do not persist to ~/.emu/emu.db)
    #[arg(long = "no-session")]
    no_session: bool,

    /// Optional initial prompt for interactive session
    prompt: Vec<String>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run as an Agent Client Protocol (ACP) v1 + `_emu/*` server over stdio
    Acp,
    /// Non-interactive single-shot query for scripts, CI, and TermEmu Automations
    Ask {
        /// Prompt text (also reads piped stdin)
        prompt: Vec<String>,
        /// Output format: `text`, `json`, or `stream-json`
        #[arg(long = "format", default_value = "text")]
        format: String,
        /// Shorthand for `--format json`
        #[arg(long = "json")]
        json: bool,
        /// Shorthand for `--format stream-json`
        #[arg(long = "stream-json")]
        stream_json: bool,
        /// Cognitive role (`default|plan|task|advisor|smol|vision|designer`)
        #[arg(long = "role")]
        role: Option<String>,
        /// Optional maximum USD cost guard
        #[arg(long = "max-cost")]
        max_cost: Option<f64>,
        /// Optional timeout in seconds
        #[arg(long = "max-time")]
        max_time: Option<u64>,
    },
    /// Authenticate a provider via OAuth PKCE/Device-Code or API key
    Login {
        provider: Option<String>,
        #[arg(long = "api-key")]
        api_key: Option<String>,
    },
    /// Remove stored credentials for a provider
    Logout { provider: String },
    /// Show provider authentication status
    Auth {
        #[arg(long = "json")]
        json: bool,
    },
    /// List available providers & models (optionally refreshing models.dev)
    Models {
        #[arg(long = "json")]
        json: bool,
        #[arg(long = "refresh")]
        refresh: bool,
        #[arg(long = "provider")]
        provider: Option<String>,
    },
    /// Show token usage & USD spend summary from SQLite WAL
    Usage {
        #[arg(long = "json")]
        json: bool,
    },
    /// Inspect or modify layered `~/.emu/config.toml`
    Config {
        #[command(subcommand)]
        action: ConfigSub,
    },
    /// Manage SQLite WAL tree sessions (list, fork, tree, export, import, recover, delete)
    Session {
        #[command(subcommand)]
        action: SessionSub,
    },
    /// List discovered MCP servers
    Mcp,
    /// List discovered workspace & global skills
    Skills,
    /// Run health diagnostics (auth, catalog, SQLite WAL, TermEmu bridge)
    Doctor,
    /// Install `emu` symlink into `~/.local/bin/emu` (or custom path)
    InstallCli {
        #[arg(long = "dest")]
        dest: Option<PathBuf>,
    },
}

#[derive(Subcommand, Debug)]
enum ConfigSub {
    List {
        #[arg(long = "json")]
        json: bool,
    },
    Schema {
        #[arg(long = "json")]
        json: bool,
    },
    Set { key: String, value: String },
    Reset { key: String },
    Path,
}

#[derive(Subcommand, Debug)]
enum SessionSub {
    List {
        #[arg(long = "json")]
        json: bool,
        #[arg(long = "limit", default_value_t = 30)]
        limit: usize,
    },
    Tree { session_id: String },
    Fork {
        session_id: String,
        #[arg(long = "branch")]
        branch: Option<String>,
    },
    Export { session_id: String },
    Import { file: PathBuf },
    Recover,
    Delete { session_id: String },
}

#[tokio::main]
async fn main() -> Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .try_init();

    let cli = Cli::parse();
    let cwd = cli
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let permission_mode = cli
        .permission_mode
        .as_deref()
        .and_then(PermissionMode::parse_loose);
    let sandbox_mode = cli.sandbox_mode.as_deref().and_then(|s| match s {
        "off" => Some(SandboxMode::Off),
        "read_only" | "readonly" => Some(SandboxMode::ReadOnly),
        "workspace_write" => Some(SandboxMode::WorkspaceWrite),
        _ => None,
    });
    let effort = cli.effort.as_deref().and_then(ThinkingEffort::parse_loose);

    let base_ov = SessionOverrides {
        cwd: cwd.clone(),
        session_id: cli.session.clone(),
        continue_last: cli.continue_last,
        model: cli.model.clone(),
        effort,
        permission_mode,
        sandbox_mode,
        no_tools: cli.no_tools,
        no_session: cli.no_session,
    };

    if let Some(p) = cli.print_prompt {
        return commands::run_ask(base_ov, p, AskOutputFormat::Text, None, None).await;
    }

    match cli.command {
        Some(Commands::Acp) => {
            run_stdio_acp_server(AcpServerOptions {
                default_permission_mode: permission_mode,
                default_sandbox_mode: sandbox_mode,
                default_cwd: Some(cwd),
            })
            .await
        }
        Some(Commands::Ask {
            prompt,
            format,
            json,
            stream_json,
            role,
            max_cost,
            max_time,
        }) => {
            let mut ov = base_ov;
            if let Some(ref r) = role {
                let cfg = EmuConfig::load_for_workspace(&cwd);
                let mr = match r.as_str() {
                    "plan" => emu_protocol::config_schema::ModelRole::Plan,
                    "task" => emu_protocol::config_schema::ModelRole::Task,
                    "advisor" => emu_protocol::config_schema::ModelRole::Advisor,
                    "smol" => emu_protocol::config_schema::ModelRole::Smol,
                    "vision" => emu_protocol::config_schema::ModelRole::Vision,
                    "designer" => emu_protocol::config_schema::ModelRole::Designer,
                    _ => emu_protocol::config_schema::ModelRole::Default,
                };
                let target = emu_core::RoleRouter::resolve(&cfg, mr);
                if ov.model.is_none() {
                    ov.model = Some(format!("{}/{}", target.provider_id, target.model_id));
                }
                if ov.effort.is_none() {
                    ov.effort = Some(target.effort);
                }
            }
            let fmt = if stream_json || format == "stream-json" {
                AskOutputFormat::StreamJson
            } else if json || format == "json" {
                AskOutputFormat::Json
            } else {
                AskOutputFormat::Text
            };
            let mut full_prompt = prompt.join(" ");
            if let Some(piped) = commands::read_stdin_if_piped() {
                if !full_prompt.is_empty() {
                    full_prompt.push_str("\n\n");
                }
                full_prompt.push_str(&piped);
            }
            if full_prompt.trim().is_empty() {
                anyhow::bail!("provide a prompt argument or pipe stdin to `emu ask`");
            }
            commands::run_ask(ov, full_prompt, fmt, max_cost, max_time).await
        }
        Some(Commands::Login { provider, api_key }) => commands::run_login(provider, api_key).await,
        Some(Commands::Logout { provider }) => {
            AuthManager::load_default().logout(&provider)?;
            println!("Logged out of `{provider}`.");
            Ok(())
        }
        Some(Commands::Auth { json }) => {
            let cat = ModelCatalog::load_default()?;
            let auth = AuthManager::load_default();
            let statuses: Vec<_> = cat
                .providers
                .values()
                .map(|p| auth.status_for_provider(p))
                .collect();
            if json {
                println!("{}", serde_json::to_string_pretty(&statuses)?);
            } else {
                for s in statuses {
                    let mark = if s.connected { "✓" } else { "·" };
                    println!("{mark} {:20} {}", s.provider_id, s.source);
                }
            }
            Ok(())
        }
        Some(Commands::Models {
            json,
            refresh,
            provider,
        }) => commands::run_models(json, refresh, provider).await,
        Some(Commands::Usage { json }) => commands::run_usage(json),
        Some(Commands::Config { action }) => {
            let mut cfg = EmuConfig::load_for_workspace(&cwd);
            match action {
                ConfigSub::List { json } | ConfigSub::Schema { json } => {
                    let snap = cfg.to_schema_snapshot(Some(&cwd));
                    if json {
                        println!("{}", serde_json::to_string_pretty(&snap)?);
                    } else {
                        for f in snap.fields {
                            let mark = if f.modified { "*" } else { " " };
                            println!("{mark} {:30} = {} ({})", f.key, f.current_value, f.category);
                        }
                    }
                }
                ConfigSub::Set { key, value } => {
                    let parsed: serde_json::Value = serde_json::from_str(&value)
                        .unwrap_or_else(|_| serde_json::Value::String(value.clone()));
                    cfg.set_key(&key, parsed)?;
                    cfg.save_to(&EmuConfig::global_config_path())?;
                    println!("Updated `{key}` in {}", EmuConfig::global_config_path().display());
                }
                ConfigSub::Reset { key } => {
                    cfg.reset_key(&key)?;
                    cfg.save_to(&EmuConfig::global_config_path())?;
                    println!("Reset `{key}` to default.");
                }
                ConfigSub::Path => println!("{}", EmuConfig::global_config_path().display()),
            }
            Ok(())
        }
        Some(Commands::Session { action }) => {
            let store = SessionStore::open_default()?;
            match action {
                SessionSub::List { json, limit } => {
                    let list = store.list_sessions(None, None, limit)?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&list)?);
                    } else {
                        for s in list {
                            println!(
                                "{} | {:32} | {} msgs | ${:.4} | {}",
                                &s.session_id[..8.min(s.session_id.len())],
                                s.title.chars().take(32).collect::<String>(),
                                s.message_count,
                                s.total_cost_usd,
                                s.cwd
                            );
                        }
                    }
                }
                SessionSub::Tree { session_id } => {
                    for n in store.tree_summary(&session_id)? {
                        let mark = if n.is_active { "●" } else { "○" };
                        println!("{mark} {} (parent={:?}) [t{} {}] {}", n.node_id, n.parent_id, n.turn_idx, n.kind, n.preview);
                    }
                }
                SessionSub::Fork { session_id, branch } => {
                    let forked = store.fork_session(&session_id, None, branch.as_deref())?;
                    println!("Forked session: {}", forked.id);
                }
                SessionSub::Export { session_id } => {
                    print!("{}", store.export_jsonl(&session_id)?);
                }
                SessionSub::Import { file } => {
                    let raw = std::fs::read_to_string(&file)?;
                    let rec = store.import_jsonl(&raw, &cwd.to_string_lossy())?;
                    println!("Imported session: {}", rec.id);
                }
                SessionSub::Recover => {
                    let n = store.recover_interrupted_turns()?;
                    println!("Recovered {n} interrupted turn/subagent record(s).");
                }
                SessionSub::Delete { session_id } => {
                    let ok = store.delete_session(&session_id)?;
                    println!("Deleted: {ok}");
                }
            }
            Ok(())
        }
        Some(Commands::Mcp) => {
            let servers = McpManager::discover_config_servers(&cwd);
            if servers.is_empty() {
                println!("No MCP servers configured in ~/.emu/mcp.json or .mcp.json.");
            } else {
                for s in servers {
                    println!("- {}", s.name());
                }
            }
            Ok(())
        }
        Some(Commands::Skills) => {
            let skills = SkillRegistry::discover(cwd).list();
            if skills.is_empty() {
                println!("No skills found.");
            } else {
                for s in skills {
                    println!("- {} ({}) — {}", s.name, s.path.display(), s.description);
                }
            }
            Ok(())
        }
        Some(Commands::Doctor) => commands::run_doctor(&cwd),
        Some(Commands::InstallCli { dest }) => commands::run_install_cli(dest),
        None => {
            let initial = if cli.prompt.is_empty() {
                None
            } else {
                Some(cli.prompt.join(" "))
            };
            if cli.tui {
                tui::run_fullscreen_tui(base_ov, initial).await
            } else {
                scrollback::run_scrollback_repl(base_ov, initial).await
            }
        }
    }
}

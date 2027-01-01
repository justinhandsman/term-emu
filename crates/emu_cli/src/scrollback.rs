//! `fx`-style scrollback-first interactive CLI (default `emu` experience).
//!
//! Renders streamed markdown, syntax-highlighted code blocks, colored tool cards,
//! thinking summaries, and inline approvals directly into native terminal scrollback
//! without hijacking the alternate screen.

use crate::bootstrap::{SessionOverrides, bootstrap_session};
use anyhow::Result;
use async_trait::async_trait;
use emu_core::{
    AgentEvent, InteractionHandler, PermissionPromptRequest, PermissionResolution,
};
use emu_protocol::config_schema::{PermissionMode, ThinkingEffort};
use pulldown_cmark::{Event as MdEvent, Parser as MdParser, Tag, TagEnd};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::sync::Arc;
use syntect::easy::HighlightLines;
use syntect::highlighting::ThemeSet;
use syntect::parsing::SyntaxSet;
use syntect::util::{LinesWithEndings, as_24_bit_terminal_escaped};

struct CliInteractionHandler;

#[async_trait]
impl InteractionHandler for CliInteractionHandler {
    async fn request_permission(&self, req: PermissionPromptRequest) -> PermissionResolution {
        tokio::task::spawn_blocking(move || {
            let mut stdout = io::stdout();
            let _ = writeln!(
                stdout,
                "\n\x1b[1;33m[Approve?]\x1b[0m \x1b[1m{}\x1b[0m — {} ({})",
                req.tool_name, req.title, req.reason
            );
            let _ = write!(stdout, "  [y] Allow once  [a] Allow session  [n] Deny > ");
            let _ = stdout.flush();
            let mut line = String::new();
            if io::stdin().lock().read_line(&mut line).is_ok() {
                match line.trim().to_ascii_lowercase().as_str() {
                    "y" | "yes" => PermissionResolution::AllowOnce,
                    "a" | "always" | "s" => PermissionResolution::AllowSession,
                    _ => PermissionResolution::Deny,
                }
            } else {
                PermissionResolution::Deny
            }
        })
        .await
        .unwrap_or(PermissionResolution::Deny)
    }

    async fn request_elicitation(
        &self,
        _session_id: &str,
        message: String,
        _schema: Value,
        meta: Option<Value>,
    ) -> Result<Value> {
        tokio::task::spawn_blocking(move || {
            let mut stdout = io::stdout();
            if let Some(plan) = meta
                .as_ref()
                .and_then(|m| m.get("planContent"))
                .and_then(|v| v.as_str())
            {
                let _ = writeln!(stdout, "\n\x1b[1;36m━━━ Plan Review ━━━\x1b[0m\n{plan}\n");
            }
            let _ = write!(stdout, "\x1b[1;36m[Question]\x1b[0m {message}\n  > ");
            let _ = stdout.flush();
            let mut line = String::new();
            let _ = io::stdin().lock().read_line(&mut line);
            let trimmed = line.trim();
            if trimmed.is_empty() {
                Ok(json!({ "action": "cancel" }))
            } else {
                Ok(json!({ "action": "accept", "content": { "answer": trimmed, "decision": trimmed } }))
            }
        })
        .await?
    }
}

/// Renders Markdown with `syntect` ANSI highlighting for scrollback display.
pub fn render_markdown_ansi(md: &str) -> String {
    let ss = SyntaxSet::load_defaults_newlines();
    let ts = ThemeSet::load_defaults();
    let theme = &ts.themes["base16-ocean.dark"];
    let mut out = String::new();
    let mut in_code_lang: Option<String> = None;
    let mut code_buf = String::new();

    for ev in MdParser::new(md) {
        match ev {
            MdEvent::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    pulldown_cmark::CodeBlockKind::Fenced(l) => l.to_string(),
                    pulldown_cmark::CodeBlockKind::Indented => String::new(),
                };
                in_code_lang = Some(lang);
                code_buf.clear();
            }
            MdEvent::End(TagEnd::CodeBlock) => {
                let lang = in_code_lang.take().unwrap_or_default();
                let syntax = ss
                    .find_syntax_by_token(&lang)
                    .unwrap_or_else(|| ss.find_syntax_plain_text());
                let mut h = HighlightLines::new(syntax, theme);
                out.push_str(&format!("\x1b[2m```{lang}\x1b[0m\n"));
                for line in LinesWithEndings::from(&code_buf) {
                    if let Ok(ranges) = h.highlight_line(line, &ss) {
                        out.push_str(&as_24_bit_terminal_escaped(&ranges[..], false));
                    } else {
                        out.push_str(line);
                    }
                }
                out.push_str("\x1b[0m\x1b[2m```\x1b[0m\n");
            }
            MdEvent::Text(t) => {
                if in_code_lang.is_some() {
                    code_buf.push_str(&t);
                } else {
                    out.push_str(&t);
                }
            }
            MdEvent::Code(c) => out.push_str(&format!("\x1b[36m`{c}`\x1b[0m")),
            MdEvent::SoftBreak | MdEvent::HardBreak => out.push('\n'),
            MdEvent::End(TagEnd::Paragraph) => out.push_str("\n\n"),
            MdEvent::Start(Tag::Heading { .. }) => out.push_str("\x1b[1;34m"),
            MdEvent::End(TagEnd::Heading(_)) => out.push_str("\x1b[0m\n"),
            MdEvent::Start(Tag::Item) => out.push_str("  • "),
            MdEvent::End(TagEnd::Item) => out.push('\n'),
            _ => {}
        }
    }
    out
}

pub async fn run_scrollback_repl(ov: SessionOverrides, initial_prompt: Option<String>) -> Result<()> {
    let boot = bootstrap_session(ov, Arc::new(CliInteractionHandler)).await?;
    let cfg = boot.runtime.config_snapshot();
    println!(
        "\x1b[1;35memu\x1b[0m v{} · \x1b[36m{}/{}\x1b[0m · mode=\x1b[33m{}\x1b[0m · session=\x1b[2m{}\x1b[0m",
        env!("CARGO_PKG_VERSION"),
        cfg.default_provider,
        cfg.default_model,
        cfg.permission_mode.as_str(),
        &boot.runtime.session_id()[..8.min(boot.runtime.session_id().len())]
    );
    println!("\x1b[2mCommands: /model /effort /mode /tree /fork /undo /redo /compact /visual !cmd /quit\x1b[0m\n");

    let mut rx = boot.runtime.subscribe();
    let printer = tokio::spawn(async move {
        let mut in_thinking = false;
        while let Ok(ev) = rx.recv().await {
            let mut out = io::stdout();
            match ev {
                AgentEvent::ThinkingDelta { delta, .. } => {
                    if !in_thinking {
                        in_thinking = true;
                        let _ = write!(out, "\x1b[2;3m[thinking] ");
                    }
                    let _ = write!(out, "{delta}");
                    let _ = out.flush();
                }
                AgentEvent::TextDelta { delta, .. } => {
                    if in_thinking {
                        in_thinking = false;
                        let _ = writeln!(out, "\x1b[0m\n");
                    }
                    let _ = write!(out, "{delta}");
                    let _ = out.flush();
                }
                AgentEvent::ToolCallStarted {
                    tool_name, title, ..
                } => {
                    if in_thinking {
                        in_thinking = false;
                        let _ = writeln!(out, "\x1b[0m");
                    }
                    let _ = writeln!(out, "\n\x1b[36m▸ {tool_name}\x1b[0m \x1b[2m{title}\x1b[0m");
                }
                AgentEvent::ToolCallCompleted {
                    tool_name,
                    is_error,
                    duration_ms,
                    diffs,
                    ..
                } => {
                    let badge = if is_error { "\x1b[31m✗" } else { "\x1b[32m✓" };
                    let diff_note = if diffs.is_empty() {
                        String::new()
                    } else {
                        format!(" ({} file diff)", diffs.len())
                    };
                    let _ = writeln!(
                        out,
                        "  {badge} {tool_name}\x1b[0m \x1b[2m({duration_ms}ms{diff_note})\x1b[0m"
                    );
                }
                AgentEvent::SubagentProgress(p) => {
                    let _ = writeln!(
                        out,
                        "  \x1b[35m[worker {}]\x1b[0m {} — {:?}",
                        p.subagent_id, p.title, p.status
                    );
                }
                AgentEvent::IrcMessage(pkt) => {
                    let _ = writeln!(
                        out,
                        "  \x1b[34m[irc {} -> {}]\x1b[0m {}",
                        pkt.from, pkt.to, pkt.body
                    );
                }
                AgentEvent::TurnFinished { usage, .. } => {
                    if in_thinking {
                        in_thinking = false;
                        let _ = writeln!(out, "\x1b[0m");
                    }
                    let _ = writeln!(
                        out,
                        "\n\x1b[2m── in:{} out:{} cache:{} cost:${:.4} ──\x1b[0m\n",
                        usage.input_tokens,
                        usage.output_tokens,
                        usage.cache_read_tokens,
                        usage.cost_usd
                    );
                }
                _ => {}
            }
        }
    });

    if let Some(p) = initial_prompt
        && !p.trim().is_empty()
    {
        if let Err(e) = boot.runtime.run_turn_text(&p, Vec::new(), None).await {
            eprintln!("\x1b[31mError:\x1b[0m {e}");
        }
    }

    loop {
        let prompt_line = tokio::task::spawn_blocking(|| {
            let mut out = io::stdout();
            let _ = write!(out, "\x1b[1;35m❯\x1b[0m ");
            let _ = out.flush();
            let mut buf = String::new();
            match io::stdin().lock().read_line(&mut buf) {
                Ok(0) => None,
                Ok(_) => Some(buf),
                Err(_) => None,
            }
        })
        .await?;

        let Some(raw) = prompt_line else {
            break;
        };
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if matches!(line, "/quit" | "/exit" | "exit") {
            break;
        }
        if let Some(cmd) = line.strip_prefix('!') {
            let status = std::process::Command::new("/bin/zsh")
                .args(["-c", cmd])
                .current_dir(boot.runtime.cwd())
                .status();
            if let Err(e) = status {
                eprintln!("\x1b[31mShell error:\x1b[0m {e}");
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix('/') {
            let mut parts = rest.splitn(2, ' ');
            let verb = parts.next().unwrap_or("");
            let arg = parts.next().unwrap_or("").trim();
            match verb {
                "model" if !arg.is_empty() => {
                    boot.runtime.set_model_and_effort(Some(arg), None);
                    println!("Switched model to `{arg}`.");
                    continue;
                }
                "effort" if !arg.is_empty() => {
                    if let Some(eff) = ThinkingEffort::parse_loose(arg) {
                        boot.runtime.set_model_and_effort(None, Some(eff));
                        println!("Thinking effort set to `{}`.", eff.as_str());
                    } else {
                        println!("Valid efforts: off, minimal, low, medium, high, max");
                    }
                    continue;
                }
                "mode" if !arg.is_empty() => {
                    if let Some(pm) = PermissionMode::parse_loose(arg) {
                        boot.runtime.update_policy(Some(pm), None, None);
                        println!("Permission mode set to `{}`.", pm.as_str());
                    } else {
                        println!("Valid modes: supervised, accept_edits, auto, full_access, plan");
                    }
                    continue;
                }
                "undo" => {
                    let res = boot.runtime.undo_last_turn();
                    println!("{}", res.message.unwrap_or_else(|| "Undo done.".into()));
                    continue;
                }
                "redo" => {
                    let res = boot.runtime.redo_last_turn();
                    println!("{}", res.message.unwrap_or_else(|| "Redo done.".into()));
                    continue;
                }
                "compact" => {
                    let res = boot.runtime.compact_now("manual").await?;
                    println!(
                        "Compacted {} -> {} estimated tokens.",
                        res.tokens_before, res.tokens_after
                    );
                    continue;
                }
                "tree" => {
                    for n in boot.store.tree_summary(boot.runtime.session_id())? {
                        let mark = if n.is_active { "●" } else { "○" };
                        println!("  {mark} {} [t{} {}] {}", &n.node_id[..8], n.turn_idx, n.kind, n.preview);
                    }
                    continue;
                }
                "fork" => {
                    let branch = (!arg.is_empty()).then_some(arg);
                    let forked = boot.store.fork_session(boot.runtime.session_id(), None, branch)?;
                    println!("Forked into session `{}`.", forked.id);
                    continue;
                }
                "visual" => {
                    // Seamless handoff from CLI back to TermEmu Visual AgentPane on exact same session!
                    if let Some(sock) = emu_tools::termemu::TermEmuSocketConfig::detect() {
                        let _ = sock
                            .send_workspace(json!({
                                "cmd": "create_tab",
                                "kind": "agent",
                                "agent": "emu",
                                "cwd": boot.runtime.cwd().to_string_lossy(),
                                "focus": true
                            }))
                            .await;
                        println!("Opened Emu Visual AgentPane in TermEmu (session `{}`).", boot.runtime.session_id());
                    } else {
                        println!("TermEmu is not running; cannot hand off to Visual mode.");
                    }
                    continue;
                }
                "help" => {
                    print!(
                        "{}",
                        render_markdown_ansi(
                            "### Emu Slash Commands\n\
                             - `/model <provider/model>` — switch model live\n\
                             - `/effort <off|low|medium|high|max>` — adjust thinking effort\n\
                             - `/mode <supervised|accept_edits|auto|full_access|plan>` — switch policy\n\
                             - `/tree` / `/fork [name]` — inspect or fork session tree\n\
                             - `/undo` / `/redo` — Git shadow snapshot rollback\n\
                             - `/compact` — summarize older turns\n\
                             - `/visual` — hand off to TermEmu Visual AgentPane\n\
                             - `!<cmd>` — run shell command directly\n"
                        )
                    );
                    continue;
                }
                _ => {}
            }
        }

        if let Err(e) = boot.runtime.run_turn_text(line, Vec::new(), None).await {
            eprintln!("\x1b[31mError:\x1b[0m {e}");
        }
    }

    printer.abort();
    Ok(())
}

//! Cache-stable, lean system prompt builder (`pi`-inspired token discipline).
//!
//! Splits the prompt into stable cache-breakpoint blocks (base identity + repo rules +
//! TermEmu rich visual capabilities) and lightweight dynamic blocks (mode + lazy skill index)
//! so Anthropic & OpenAI prompt caching achieve >90% prefix hit rates across multi-turn loops.

use emu_llm::SystemBlock;
use emu_protocol::config_schema::PermissionMode;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct SkillIndexItem {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Default)]
pub struct PromptContext {
    pub cwd: String,
    pub mode: PermissionMode,
    pub connected_to_termemu: bool,
    pub skills: Vec<SkillIndexItem>,
    pub discoverable_mcp_summary: Vec<String>,
    pub shared_memory_summary: Option<String>,
    pub custom_instructions: Option<String>,
}

const BASE_SYSTEM_PROMPT: &str = "\
You are Emu, a fast, first-party coding agent harness built into TermEmu.\n\
\n\
Core discipline:\n\
- Read before editing. `read` returns content-hashed anchors (`LINE:HASH| code`); pass exact anchors to `edit` so concurrent modifications never corrupt files.\n\
- Prefer targeted structural tools (`grep`, `glob`, `lsp`, `ast_outline`, `ast_search`) over dumping entire files.\n\
- Verify changes directly by running tests, type checks, or the real execution path before claiming completion.\n\
- Fix root causes rather than papering over symptoms; keep changes minimal and clean.\n\
- Never print secrets, API keys, or auth tokens.";

const TERMEMU_VISUAL_BLOCK: &str = "\
TermEmu native capabilities active:\n\
- You have direct native tools for TermEmu: `browser` (WKWebView open/navigate/snapshot/screenshot/click/type/press/select_option/scroll/wait_for_selector/eval/console/batch), `workspace` (tabs/groups/splits/layouts/PiP/open any pane), `editor` (open files at line, inspect live unsaved dirty buffers), `terminal_pane` (read scrollback/run commands), `diff_review`, `worktrees`, `automations`, `notify`, `memory`, and `marketplace`.\n\
- For rich inline rendering inside TermEmu chat, you may emit:\n\
  - Fenced ```chart JSON specs (`bar`, `horizontal-bar`, `line`, `area`, `pie`, `donut`, `radar`, `sankey`).\n\
  - Fenced ```mermaid blocks (`flowchart`, `sequenceDiagram`).\n\
  - Titled runnable script cards (e.g. ```python title=\"Analyze logs\").";

pub fn build_system_blocks(ctx: &PromptContext) -> Vec<SystemBlock> {
    let mut blocks = Vec::new();

    // Block 1 (stable cache breakpoint): Base prompt + TermEmu visual guidance + repo instructions
    let mut stable = String::from(BASE_SYSTEM_PROMPT);
    if ctx.connected_to_termemu {
        stable.push_str("\n\n");
        stable.push_str(TERMEMU_VISUAL_BLOCK);
    }

    let cwd_path = Path::new(&ctx.cwd);
    for doc_name in ["AGENTS.md", "CLAUDE.md", ".emu/INSTRUCTIONS.md"] {
        let p = cwd_path.join(doc_name);
        if let Ok(content) = std::fs::read_to_string(&p) {
            let trimmed = content.trim();
            if !trimmed.is_empty() {
                let capped: String = trimmed.chars().take(8000).collect();
                stable.push_str(&format!("\n\n## Project Instructions ({doc_name})\n{capped}"));
            }
        }
    }

    if let Some(ref extra) = ctx.custom_instructions
        && !extra.trim().is_empty()
    {
        stable.push_str("\n\n");
        stable.push_str(extra.trim());
    }

    blocks.push(SystemBlock {
        text: stable,
        cache_breakpoint: true,
    });

    // Block 2 (session environment + lazy indexes + memory)
    let mut env_block = format!(
        "Workspace: {}\nMode: {}",
        ctx.cwd,
        ctx.mode.as_str()
    );
    if ctx.mode == PermissionMode::Plan {
        env_block.push_str(
            "\nPLAN MODE ACTIVE: Explore read-only and draft a clear implementation plan using `plan`/`exit_plan_mode`. Do not modify repository files.",
        );
    }

    if !ctx.skills.is_empty() {
        env_block.push_str("\n\nAvailable skills (invoke with `/skill:<name>` or read their SKILL.md on demand):");
        for s in &ctx.skills {
            env_block.push_str(&format!("\n- {}: {}", s.name, s.description));
        }
    }

    if !ctx.discoverable_mcp_summary.is_empty() {
        env_block.push_str("\n\nDiscoverable MCP servers (activate/query via `mcp_search` / `mcp_call`):");
        for m in &ctx.discoverable_mcp_summary {
            env_block.push_str(&format!("\n- {m}"));
        }
    }

    if let Some(ref mem) = ctx.shared_memory_summary
        && !mem.trim().is_empty()
    {
        let capped: String = mem.trim().chars().take(2400).collect();
        env_block.push_str("\n\n## Workspace Memory\n");
        env_block.push_str(&capped);
    }

    blocks.push(SystemBlock {
        text: env_block,
        cache_breakpoint: false,
    });

    blocks
}

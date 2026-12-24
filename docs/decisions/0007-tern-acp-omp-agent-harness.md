# ADR-007: Tern-Grade OMP & Claude ACP Agent Harness, 15-View Bezel Consolidation & Visual Verification

## Status
Accepted

## Date
2026-12-07

## Context
Following ADR-006's migration of `term_app` to `bezel 0.2.35`, `term-emu` still faced three architectural gaps across its Coding Agent and workspace shell:
1. **Unstructured Coding Agent Protocol & Transcript**: The Coding Agent parsed generic JSONL tool rows without typed tool categories, inline edit diffs, incremental task/plan state, token/context accounting, or bidirectional JSON-RPC 2.0 permission gates for `omp` (`oh-my-pi`) and Claude Code ACP sessions. Long autonomous runs also flooded transcripts with dozens of sequential read/search/bash tool rows.
2. **Agent Harness Configuration & Discovery Scatter**: Binary resolution (`omp`, `claude`, `agy`, `codex`, `gemini`), protocol mode (`Auto`, `CliJsonl`, `AcpJsonRpc`), default effort/mode/model, thinking visibility, and project/global `.omp` / `.claude` / `AGENTS.md` / `CLAUDE.md` discovery were not unified behind a persisted, GPUI-free domain model or surfaced in Settings Studio.
3. **Residual Legacy Chrome & Syntax Highlighting Across All 15 Views**: While primary views adopted Bezel, several secondary panes (`surface_view.rs`, `code_editor_view.rs`, `diff_view.rs`, `text_area.rs`, `sidebar.rs`) still carried legacy `ThemeTokens` colors, Material-3-era radii, native scroll containers instead of `bezel::ui::scroll::Viewport`, regex-only code highlighting, or subtle layout/hit-test defects discovered during Light & Dark visual review.

## Decision
Elevate `term-emu`'s Coding Agent into a Tern-grade **OMP (`oh-my-pi`) & Claude ACP harness** backed by 100% GPUI-free `term_core` models, complete the **15-view Bezel 0.2.35 + offline `bezel-syntax` consolidation**, and harden shell ergonomics through a 3-pass Light & Dark visual review:
1. **Typed Agent Harness Domain in `crates/term_core`**:
   - Model tool executions with `ToolCategory` (Read, Write, Edit, Bash, Search, Web, Task, Mcp, Other) and `ToolInlineDiff` (`build_inline_diff`) for inline edit previews directly inside tool cards.
   - Track structured agent plans via `PlanStep` / `PlanStepStatus` supporting both full-list replacement (`TodoWrite` / ACP `plan`) and incremental `TaskCreate` / `TaskUpdate` merges without losing prior step state.
   - Track live context-window utilization and cost via `AgentTokenUsage` (`DEFAULT_CONTEXT_WINDOW`).
   - Support interactive JSON-RPC 2.0 stdin-piped approval gates via `AgentPermissionPrompt` on `AgentRunner` so `omp` and Claude ACP sessions can request Approve Once / Approve Session / Deny decisions inline without spawning a shell prompt.
   - Provide `discover_agent_configs` / `discover_agent_configs_with_home` for inspecting project & global OMP/Claude instruction files, settings, skills, and MCP definitions, and persist user preferences in `AgentHarnessSettings` (`AppSettings::agent_config`) with full backwards-compatible `#[serde(default)]` deserialization.
2. **Tern/Synara Agent Transcript & Orchestrator UX in `crates/term_app`**:
   - Implement `tern-acp-fold` (`⌃O`) to collapse consecutive completed tool runs into compact summary pills while preserving active, failed, or manually expanded tool cards, paired with inline edit diffs, collapsible Plan checklists, live Permission banners, a Context/Token HUD, `⇧Tab` mode cycling, and a dedicated **Agents (OMP & ACP)** category in Settings Studio.
   - Complete the Tern/Synara workspace shell: Space git/SSH sidebar with top-layer resize handle (`[w-1, w+4]` so it never overlaps the sidebar scrollbar thumb or gets occluded by the main canvas), scrollable close-on-hover tabs, Global Agent Attention pill, slim bottom status bar, `⌘⇧Enter` pane maximize, `⌘⇧[` / `⌘⇧]` tab cycling, and `⌃Tab` MRU tab switcher.
3. **15-View Bezel 0.2.35 + Offline Tree-Sitter Consolidation & 3-Pass Visual Review**:
   - Migrate all 15 pane surfaces — including TSP custom surfaces (`surface_view.rs`) — onto `BezelTheme` tokens (`bt.bg`, `bt.surface`, `bt.surface_card`, `bt.border`, `bt.border_faint`, `BezelTheme::panel_radius()` / `control_radius()`, `ui_font_sans` / `ui_font_mono`) and `bezel::ui::scroll::Viewport`.
   - Enable offline tree-sitter syntax highlighting via `bezel-syntax 0.2.35` (`features = ["rust", "typescript", "python"]`) across `bezel-markdown`, `CodeEditorView` / `TextArea`, and `DiffView`, with `TextArea` `fill_height` guarded by `last_layout_viewport_h` next-frame refresh (`window.on_next_frame`) so short files paint full-height gutter dividers without redraw loops.
   - Verify all views across 3 visual review passes in both Dark and Light appearance modes, enforcing zero `.unwrap()`/`.expect()` panics in production code and zero double-`.hover(...)` chains.

## Alternatives Considered
1. **Run `omp` / `claude` exclusively inside a PTY terminal pane**: Rejected; raw PTY output cannot render interactive JSON-RPC 2.0 permission cards, folded `tern-acp-fold` tool groups, inline edit diffs, structured Plan checklists, or structured Context/Token HUD telemetry.
2. **Embed GPUI state inside `term_core::agent` for direct UI rendering**: Rejected; keeping `ToolCategory`, `ToolInlineDiff`, `PlanStep`, `AgentTokenUsage`, `AgentPermissionPrompt`, `discover_agent_configs`, and `AgentHarnessSettings` 100% GPUI-free preserves fast headless unit/integration tests and clean crate boundaries (ADR-001).
3. **Bundle all tree-sitter languages or fetch grammars at runtime**: Rejected; `term-emu` requires strict offline Cargo builds (`--offline`) with zero network calls or `xcrun metal` dependencies. Shipping the curated `bezel-syntax` trio (`rust`, `typescript`, `python`) with fallback tokenization for other languages balances fidelity and binary footprint.

## Consequences
- `term_core` owns the complete, headlessly testable OMP & Claude ACP agent protocol state machine, config discovery, and settings persistence with zero `gpui`/`bezel` dependencies.
- All 15 workspace surfaces share uniform `BezelTheme` OKLCH surfaces, Geist typography, overlay `scroll::Viewport` scrollbars, and Light/Dark parity verified across 3 visual passes.
- `bezel-syntax` (`rust`, `typescript`, `python`) compiles fully offline alongside `bezel 0.2.35` and `bezel-gpui 0.3.34` (`runtime_shaders`); adding further tree-sitter grammars later requires only enabling their `bezel-syntax` features in the workspace `Cargo.toml`.

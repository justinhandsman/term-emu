# ADR-004: Multi-Agent Workflows, Sidebar Toggle Navigation & Native GPUI Visuals

## Status
Accepted

## Date
2026-12-05

## Context
As the workbench grew to 13 built-in extensions (Coding Agent, Meridian Browser, Code Editor, Project Search, Source Control, File Explorer, Git Diff, Git Worktrees, Task Kanban, Design Studio, Markdown Docs, Work Inbox, and Automations), four architectural tensions emerged:
1. Placing every extension icon in the top titlebar created horizontal crowding and caused repeated clicks to spawn duplicate panes or extra tabs instead of toggling existing workspace panels.
2. Coding agents emit structured metrics and architecture diagrams inside Markdown responses, but rendering them as plain code blocks wastes the native GPUI canvas; embedding a WebView or JS charting library would break offline single-binary builds.
3. Engineers need custom Material 3 dynamic palettes, process RSS/CPU visibility, direct Cmd+Click jump from terminal stack traces/URLs, and SSH remote spaces without adding external runtime dependencies.
4. Multi-pane persistence (session history transcripts and workspace automations) can lose metadata or clobber corrupt JSON files if concurrent writes share fixed `.tmp` paths or swallow parse failures.

## Decision
1. **Sidebar-First Toggle Navigation**: Keep the top titlebar minimal (Space/branch badge, generous drag/double-click maximize area, live `+add -del` SCM toggle pill, layout splits, appearance toggle, Settings, and Notifications). Move `Search ⌘K`, `Inbox`, `Notes`, `Automations`, and compact enabled tool pills into the left sidebar, backed by `toggle_or_open_extension_pane` so clicking an open tool focuses or toggles it off instead of spawning duplicate panes/tabs.
2. **Native GPUI Charts & Mermaid Renderer**: Parse fenced ```` ```chart ```` JSON specs (`VisualChartSpec`) and ```` ```mermaid ```` diagrams (`MermaidGraph`) in `term_core::visuals` and render them natively with GPUI M3 Expressive components inside `MarkdownView`, falling back to copyable `CodeBlock` when input is incomplete or invalid.
3. **Dynamic M3 Seed & Diagnostics**: Wire `AppSettings.m3_seed_hex` into `m3_color::dynamic::SeedScheme` (Expressive HCT variant) and sample process-tree RSS/CPU asynchronously via `term_core::diagnostics::collect_workspace_diagnostics` (using `ps` BFS traversal).
4. **Hardened Remote SSH & Terminal Links**: Validate SSH host arguments against flag injection in `build_ssh_remote_command` and extract URLs / `file:line` targets safely by Unicode character column on `⌘+Click`, reusing open Browser and Code Editor panes.
5. **Safe Persistence & Async Discovery**: Serialize session history writes behind `HISTORY_IO_LOCK` with `Uuid`-suffixed atomic temp files and disk-preserving `upsert_session_history`; distinguish `NotFound` from JSON parse errors in `try_load_automations`; cache MCP/Skills and Diagnostics discovery off the UI thread.

## Alternatives Considered
### Keeping All Extensions in the Titlebar with Unconditional Split Creation
- Pros: Zero changes to sidebar layout.
- Cons: Titlebar overflows with 20+ unlabeled icons and repeated clicks create cluttered duplicate panes/tabs.
- Rejected: Moving navigation to the sidebar with stateful toggle-or-focus matches Monocode Native ergonomics and keeps the titlebar usable for window dragging and double-click maximize.

### Embedding WKWebView / Mermaid.js for Charts & Diagrams
- Pros: Full Mermaid syntax coverage and interactive JS tooltips.
- Cons: Breaks zero-dependency offline compilation, adds high memory overhead per agent turn, and clashes with Material 3 surface tokens.
- Rejected: Pure-Rust parsers in `term_core::visuals` with native GPUI rendering are instantaneous, offline-safe, and theme-synchronized.

## Consequences
- Every built-in tool toggles cleanly in-place from the sidebar without spawning stray tabs or duplicate splits.
- Agent Markdown transcripts automatically upgrade ```` ```chart ```` and ```` ```mermaid ```` blocks into live M3 visuals.
- `term_core` stays 100% GPUI-free and offline-compilable across 43 automated tests.

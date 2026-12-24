# ADR-002: Extension-First Pane Architecture & Tern Surface Protocol (TSP)

## Status
Accepted

## Date
2026-12-05

## Context
Internal teams need to customize which surfaces appear in their workbench and add company-specific tools (deploy dashboards, incident triage, telemetry) without recompiling `term-emu`.

## Decision
1. Register every non-terminal surface (`Coding Agent`, `Meridian Browser`, `Code Editor`, `Project Search`, `Source Control`, `File Explorer`, `Git Diff`, `Git Worktrees`, `Task Kanban`, `Design Studio`, `Markdown Docs`, `Work Inbox`, and `Automations`) through a unified `ExtensionRegistry`.
2. Support external subprocess extensions discovered from `~/.config/term-emu/extensions/*/extension.json` and `<project>/.term-emu/extensions/*/extension.json` communicating over JSONL stdin/stdout via the Tern Surface Protocol (TSP).
3. Drive the Sidebar Workspace Nav & Tool Toggles, No-Pane Launchpad, Command Palette, and Settings Studio → Extensions toggles dynamically from `ExtensionRegistry` + `AppSettings.disabled_extensions` (see ADR-004 for the sidebar toggle-or-focus refinement).

## Alternatives Considered
### Hard-coded Pane Toolbar + Dynamic Shared Libraries (`.dylib`)
- Pros: Native Rust speed for external plugins.
- Cons: Rust ABI instability across compiler versions; crashes in plugins bring down the entire workbench.
- Rejected: Subprocess JSONL TSP plugins can be written in Python, Node, Go, or Rust, crash safely in isolation, and render with native M3 GPUI components.

## Consequences
- Users can disable unused panes to keep chrome minimal.
- Internal teams can commit custom plugins under `<project>/.term-emu/extensions/` for automatic team-wide discovery.

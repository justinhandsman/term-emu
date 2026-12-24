# ADR-006: Bezel UI Component System & `bezel-gpui` Migration

## Status
Accepted

## Date
2026-12-07

## Context
As `term-emu` expanded to 14 pane surfaces (Terminal, Coding Agent, Notion Notes, Code Editor, Git Diff/SCM, Worktrees, File Explorer, Ripgrep Search, Browser, Kanban, Inbox, Automations, Design Studio, and TSP extensions), maintaining bespoke UI chrome on raw `gpui 0.2.2` created five compounding problems:
1. **Fragmented Chrome & Typography**: Hand-rolled M3 containers, inconsistent hover/radius tokens, and scattered `.SystemUIFont` overrides made the shell look synthetic compared to native macOS utilities.
2. **Custom Block-Canvas Maintenance Burden**: The hand-built block Markdown editor lacked native rich-text selection, inline marks, undo/redo history, slash command menus, and live block-vs-source mode switching.
3. **Custom Markdown & Visual Renderers**: Rendering GFM tables, tree-sitter syntax-highlighted code fences, Mermaid diagrams, and Vega-Lite/key-value charts via ad-hoc custom parsers duplicated solved layout/rendering infrastructure.
4. **Agent UI Polish**: Coding Agent transcripts lacked deterministic agent avatars, animated thinking orbs, and consistent step/tool disclosure rows.
5. **Offline & `xcrun metal` Build Constraints**: Any UI upgrade had to preserve zero `xcrun metal` dependency (via `runtime_shaders`), offline Cargo builds, and 100% GPUI-free `crates/term_core`.

## Decision
Migrate `crates/term_app` from raw `gpui 0.2.2` and custom M3/block-canvas chrome to the **`bezel 0.2.35`** native macOS component system while keeping `crates/term_core` strictly GPUI-free:
1. **Runtime & Shader Pipeline**: Pin `gpui = { package = "bezel-gpui", version = "0.3.34" }` and `gpui_platform = { package = "bezel-gpui-platform", version = "0.3.34", features = ["font-kit", "runtime_shaders"] }` so macOS builds continue compiling offline with zero `xcrun metal` requirement.
2. **OKLCH Neutral Theme & Bundled Geist Typography**: Initialize `bezel::ui::init` (with `geist-sans`, `geist-mono`, and `platform` features) on startup, track bundled font registration explicitly, and synchronize `bezel::theme::Brand`, `AppearanceMode`, and custom `Palette` via `theme::sync_bezel_theme` so `"Geist"` / `"Geist Mono"` activate on frame 1 when registered and fall back cleanly to system fonts otherwise. Retain `crates/m3_color` for user-configurable M3 seed accents mapped into Bezel OKLCH `Brand` tints.
3. **Notion-Class Notes (`bezel-editor 0.2.35`)**: Replace the custom block-canvas editor in `MarkdownEditorView` with `bezel_editor::Editor` wrapped in a `bezel.gallery` Notion page shell (collapsible sidebar, cover banners, icons, tags, live Outline TOC, `Page | Source` toggle, custom Mermaid/Bar/Vega-Lite slash items, serialized FIFO async I/O queue, and synchronous `flush_sync` on `⌘Q` / window close). Capture `bezel_editor::keys::Dismiss` to step cleanly from popovers -> selection collapse -> editor blur -> ADR-005 Tier 1 Notes exit.
4. **Rich Markdown & Visuals (`bezel-markdown`, `bezel-blocks`, `bezel-syntax`)**: Back `components::MarkdownView` with `bezel_markdown::render` (plus `bezel-mermaid`, `bezel-blocks` `chart`/`vega-lite`, and tree-sitter `bezel-syntax` highlighting) scoped per `(pane_key, item_key)` via `window.with_id(...)` to prevent multi-message `ElementId`/`use_keyed_state` collisions, while preserving legacy JSON ```` ```chart ```` card rendering.
5. **Synara Agent Primitives (`bezel::agent`)**: Adopt deterministic `bezel::agent::avatar` (`Face`) and animated `bezel::agent::orbs::Orb` plus Bezel step/disclosure rows in `AgentView`, with on-demand elapsed-time ticking (zero idle CPU wakeups).

## Alternatives Considered
1. **Continue extending raw `gpui 0.2.2` + custom M3/block canvas**: Rejected due to high ongoing maintenance cost for rich-text editing, IME/selection edge cases, tree-sitter highlighting, and native macOS vibrancy/typography parity.
2. **Adopt `gpui-component` or upstream Zed `gpui` directly**: Rejected because upstream `gpui` lacks Bezel's integrated Notion block editor (`bezel-editor`), Mermaid/Vega-Lite markdown blocks (`bezel-markdown` / `bezel-blocks`), OKLCH macOS vibrancy theme system, and agent orb/avatar primitives in a single cohesive crate family.
3. **Move UI state into `term_core`**: Rejected; preserving `crates/term_core` with zero GPUI/Bezel dependencies keeps core terminal, PTY, Git, Kanban, Inbox, and Markdown persistence headlessly testable and fast to compile.

## Consequences
- Every workspace surface (`titlebar`, `sidebar`, `overlays`, `Settings Studio`, `AgentView`, `MarkdownEditorView`, `CodeEditorView`, `DiffView`, `ScmView`, `KanbanView`, `InboxView`, `AutomationsView`, `BrowserView`, `DesignView`, `FileExplorerView`, `SearchView`, `WorktreeView`) shares a cohesive macOS-native OKLCH palette, Lucide icon set, occluded modal backdrops, and bundled Geist typography.
- `crates/term_core` remains 100% GPUI-free and offline compilation with `runtime_shaders` is preserved.
- `Cargo.toml` aliases `gpui` and `gpui_platform` to `bezel-gpui` / `bezel-gpui-platform`; future upgrades to `bezel` must keep `bezel-*` and `bezel-gpui*` minor versions aligned.

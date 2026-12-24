# term-emu

A native macOS agentic developer workbench built in Rust on **`bezel 0.2.35`**, **`bezel-gpui 0.3.34`** (`font-kit` + `runtime_shaders`), and offline tree-sitter **`bezel-syntax`** (`rust`, `typescript`, `python`) across all 15 workspace views. Includes OKLCH vibrancy theming with Light & Dark mode parity and Material 3 seed accents, bundled Geist / Geist Mono typography, a Tern/Synara orchestrator shell, a Tern-grade **OMP (`oh-my-pi`) & Claude ACP** multi-CLI Coding Agent harness (`omp`, `claude`, `agy`, `codex`, `gemini`), `bezel-editor` Notion-class Markdown Notes (Mermaid, Bar & Vega-Lite blocks, live Outline TOC, `Page | Source` mode), native macOS `WKWebView` Browser with loopback Agent Control Bridge, FigCraft Design Studio, Unified Work Inbox, Automations, MCP & Skills discovery, Code Editor, Ripgrep Search, Git Source Control & Diff Review, Jira/Linear-synced Task Kanban, Remote SSH Spaces, and Tern Surface Protocol (TSP) custom extension surfaces.

## Quick Start

```bash
# Run all unit, integration, and doc tests offline
cargo test --workspace --offline

# Lint strictly with zero warnings
cargo clippy --workspace --all-targets --offline -- -D warnings

# Build and launch the release app
cargo build --release --workspace --offline
./target/release/term-emu
```

## Commands

| Command | Description |
| :--- | :--- |
| `cargo test --workspace --offline` | Run tests across `m3_color`, `term_core`, and `term_app` (270 tests) |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | Zero-warning lint check across all targets |
| `cargo build --release --workspace --offline` | Build optimized release binary (`target/release/term-emu`) |
| `git worktree list` | Inspect active isolated feature worktrees under `.worktrees/` |

## Highlights

- **Tern-Grade OMP & Claude ACP Agent Harness (`⌘⇧A`)**:
  - Typed tool cards (`ToolCategory`) with inline edit diffs (`ToolInlineDiff`), consecutive tool-run folding (`tern-acp-fold`, `⌃O`), collapsible Plan checklist (full-replace + incremental `TaskCreate`/`TaskUpdate` merge), JSON-RPC 2.0 stdin-piped inline Permission gates (`AgentPermissionPrompt`), live Context/Token HUD (`AgentTokenUsage`), deterministic avatars & animated orbs, `⇧Tab` mode cycling, searchable history overlay, turn checkpoints, scratchpad, `⌘F` transcript find, and `/` & `@` completions.
  - Press `⌘,` to search all settings. In an agent pane, use `/settings` or the gear to open **Emu Agent** in the same window.
- **Tern/Synara Orchestrator Shell**:
  - Far-left Slack-style **Vertical Icon Rail** (configurable show/hide per icon in **Settings → Navigation & Extensions**), calm Workspaces & Tabs sidebar with Git branch & Remote SSH badges, scrollable close-on-hover titlebar tabs, Global Agent Attention pill, slim bottom status bar, auto-balanced split panes with `⌘⇧Enter` maximize, `⌘⇧[` / `⌘⇧]` tab cycling, and `⌃Tab` MRU tab switching.
- **Native Bezel 0.2.35 Views**:
  - Terminal (PTY + `alacritty_terminal`), Coding Agent, `bezel-editor` Notion Notes, Code Editor (offline tree-sitter `rust`/`typescript`/`python`), Git Diff Review, Git, File Explorer, Ripgrep Project Search, Native `WKWebView` Browser, Task Kanban, Unified Work Inbox, Automations, FigCraft Design Studio, and TSP Custom Surfaces — all unified on `BezelTheme` tokens and `bezel::ui::scroll::Viewport`.

## Git

Open **Git** and select a worktree to inspect files, stage changes or commit. Your terminals stay in place. Double click a worktree to open its space.

On macOS, use **Checkouts** to give an agent a private copy of a local Git project on APFS. Start from the main repository, not a linked worktree. TermEmu skips projects with submodules, sparse checkouts or links outside the project.

The copy starts with your current edits and untracked files. It shares disk space until files change. A checkout isolates edits, but it does not sandbox an agent.

Choose **Review** to see changes since creation. The list covers commits and local edits. Refresh after the agent finishes. **Apply** asks for confirmation before it updates the original folder. Git leaves your staging area alone. If the checkout changed after review, refresh and review it again.

## Built-in Workspace Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `⌘K` / `⌘P` | Command Palette & Fuzzy Quick Open |
| `⌘T` / `⌘N` | New Tab / New Space (Local, Git Worktree, or Remote SSH) |
| `⌘D` / `⌘⇧D` / `⌘⇧Enter` | Split Pane Right / Split Pane Down / Toggle Maximize Pane |
| `⌘⇧[` / `⌘⇧]` / `⌃Tab` | Previous Tab / Next Tab / MRU Tab Switcher |
| `⌘⇧A` | Tern/Synara Coding Agent Pane (`⌃O` toggle `tern-acp-fold`, `⇧Tab` cycle mode, `⌘F` transcript find) |
| `⌘⇧C` / `⌘⇧F` | Native Code Editor / Ripgrep Project Search |
| `⌘⇧S` / `⌘⇧G` | Toggle the Git panel / Review changes in the selected worktree |
| `⌘⇧I` / `⌘⇧R` | Unified Work Inbox (GitHub PRs, Linear, Jira) / Automations |
| `⌘⇧O` / `⌘⇧T` | Browser (Agent Control Bridge) / Task Kanban (1-click Solve + Jira/Linear Sync) |
| `⌘⇧E` / `⌘⇧B` / `⌘⇧M` / `⌘⇧U` | File Explorer / Focus Git worktrees / `bezel-editor` Notion Notes / FigCraft Design Studio |
| `⌘+Click` (Terminal) | Open `http(s)://` URLs in Meridian Browser or `path:line` in Code Editor |
| `⌘,` / `⌘⇧N` | Settings (Workspace, Emu Agent, Apps, System) / Notifications |

## macOS updates

Install the Apple Silicon DMG from [GitHub Releases](https://github.com/justinhandsman/term-emu/releases/latest) and drag TermEmu to Applications. Install GitHub CLI with Homebrew (`brew install gh`) to enable in-app updates.

The bundled app checks at launch and once a day. Choose **Later** to keep working, or save your work and choose **Update and Restart**. Restarting stops running terminals and agents. Use **term-emu → Check for Updates…** to check manually or diagnose access problems. If you cannot write to Applications, update manually.

## Emu commands

**New chat** (`/new` or `/clear`) opens another tab without stopping the current turn. Open **History** (⌃R or `/history`) to return to a running chat, even in another workspace. Search by title, preview, folder or model. Tab switches between the current folder and all projects. Use ↑/↓ and Enter to open a result, or Esc to return to your draft. Selecting a model changes only that chat. New chats use the default from Settings.

Closing a tab or quitting ends its processes. History keeps partial output and marks interrupted work. Review unconfirmed messages before resending them.

In a stock Pi chat, use `/build <objective>` to start a task with a goal. Include the result you want and how Emu can check it. **Plan** mode does not start builds.

Use `/ask <question>` for a separate answer that does not change the task. Press Enter without `/ask` to steer the running agent. Use `/goal` to see progress. Use `/goal pause`, `/goal resume` or `/goal clear` to manage the goal. Use `/stop` to stop the current run.

Chat hides successful CodeMode calls by default. Choose **Verbose** to see them. **Latest** hides older rows again without deleting history.

Press Enter once per message. By default, Pi reads all pending messages in order at the next model step. Option+Enter saves a separate follow-up for the end of the run. To change this, open **Interaction** and choose **Steering Mode**.

Emu can select a skill for the task. To choose one yourself, start a message with a command:

| Command | Task |
| --- | --- |
| `/skill:emu-investigate` | Trace a failure without edits. |
| `/skill:emu-plan` | Compare options and define checks before edits. |
| `/skill:emu-review` | Check a diff for defects and scope changes. |
| `/skill:emu-qa` | Test the actual product and report what happened. |
| `/skill:emu-ship` | Check release readiness. Specify which delivery steps you authorize. |

## App preferences and controls

Use the title bar gear to open the active app’s preferences when available. **⌘,** opens Settings Studio without changing categories. Search for the behavior you want, such as “bookmarks bar” or “multiline paste”.

- **Emu Agent:** Search settings for “compaction”. Choose a percentage of each model’s context window or a fixed token count (for example, 272000). The model’s reserved space can trigger compaction earlier on smaller windows.
- **Kanban:** Choose **Save view as default** to remember board/list mode, grouping, sort order and density for this space. Reapply or reset it from the same menu. **⌘Z** recovers up to 20 local task deletions in the current view, not synced issues.
- **Files and Editor:** The dotfile toggle applies to the project. Quick Open ranks up to 10,000 paths before showing the best 24. It uses project ignore rules when ripgrep is available.
- **Project Search:** Load more reveals another 200 cached matches, up to 2,000. Bookmark the exclusion filter to reuse it in new searches for this project. Click the active bookmark to forget it.
- **Browser:** Choose Auto, Always or Never for the bookmarks bar. Auto shows it when a bookmark is pinned. Showing or hiding the bar directly saves that choice.
- **Source Control and Diff:** The untracked section remembers its state for each repository. Wide diffs remember file rail visibility. Narrow diffs start with the rail hidden; use **Files** to open it. Worktree filtering stays available as the list shrinks.
- **Notes, Design Studio and Whiteboard:** Enable wide notes, switch to manual design previews without disabling autosave, or set the default tool lock. Boards remember their own lock setting. Open settings from a board or repository and choose **Use default** to remove its override.
- **Terminal and Agent:** Terminal & Input can require confirmation before pasting line breaks outside bracketed paste mode. Agent shows the attached image count and explains skipped files.
- **API and DB clients:** Expand Pretty and Raw responses in batches of 1,200 lines. Drag the SQL divider or press **Ctrl+Alt+↑/↓**. Double-click or press **Ctrl+Alt+0** to reset. Editor height is saved per project.
- **Notifications:** The popover shows the entire retained list. **Clear all** includes the count. **Open Inbox** selects the Notifications filter.

## Inbox

Open Inbox (⌘⇧I). Use the gear or **Settings → Apps → Inbox → Start on Unread** to change the opening filter for new Inbox views.

- **Shift+M** marks only unread items matching the current tab and search as read. The button shows the count.
- **E** archives the selected item. Click **Undo** to reverse it, or open **Archived** (8) and press **E** to restore an item. Search there to restore a matching group.
- Archive choices stay on this device, by project. TermEmu stores IDs in `~/.config/term-emu/inbox_archived.json`, not copies of messages. Archived items appear only while their source still supplies them.

## Automations

Open Automations (⌘⇧R) and click the gear, or go to **Settings → Apps → Automations**. Turn off **Notify on successful launches** to keep successful launches out of the Inbox. Launch failures still appear there.

Run history records **dispatched** when TermEmu sends the prompt to an agent pane, not when the agent finishes its work. If the pane cannot open, history shows **failed**. Choose **Run Now** to retry before the next scheduled run.

## Browser engine on macOS

Emu uses WKWebView by default. To try [ABKit](https://github.com/stencil-hq/abkit), install it through Tern or follow the upstream installation instructions. Then run:

```sh
TERMEMU_BROWSER_ENGINE=abkit cargo run --offline -p term_app
```

Press `⌘⇧O` to open the Browser. ABKit keeps a separate Emu profile, so sign in again on sites you use. Emu looks for `~/.o2/lib/abkit/ABHost`. Set `TERMEMU_ABHOST` to another trusted executable if needed.

If Emu cannot attach ABKit, it logs a warning and tries WKWebView. Restart without `TERMEMU_BROWSER_ENGINE` to switch back. Design Studio always uses WKWebView.

## Design Studio

Open Studio with `⌘⇧U`. Select an element on the canvas or in **Layers** to edit it in **Inspect**.
Switch to **Preview** to try native controls. Studio blocks page scripts and remote assets. Use inline CSS and embedded images.
Open native `.figcraft` files in FigCraft.

In a TermEmu terminal, start with `"$TERMEMU_CLI_PATH" ctl design list`.
Use the returned IDs to inspect a saved artboard:

```sh
studio() { "$TERMEMU_CLI_PATH" ctl design "$@"; }
studio inspect --space-id "$space" --design-id "$design" --artboard-id "$board"
studio capture --space-id "$space" --design-id "$design" --artboard-id "$board" --revision "$revision" --viewport mobile
studio update --space-id "$space" --design-id "$design" --artboard-id "$board" --revision "$revision" --html-file draft.html
```

Use the revision from **inspect**. Capture leaves the saved screen size unchanged.
If Studio reports a conflict, save any local edits and inspect again before you merge your changes.
Use `studio create --title "Checkout" --html-file draft.html` for a new design.

## Workspace Layout

- `crates/m3_color` — Vendored Material 3 Expressive HCT color-role engine (20 official md3.io schemes + `SeedScheme` dynamic hex generation).
- `crates/term_core` — Zero-GPUI Rust services: PTY/`alacritty_terminal` engine, OMP & Claude ACP/JSONL agent harness (`ToolCategory`, `ToolInlineDiff`, `PlanStep`, `AgentTokenUsage`, `AgentPermissionPrompt`, `discover_agent_configs`, `AgentHarnessSettings`), session history persistence, automations engine, unified inbox, MCP & `SKILL.md` discovery, native chart/Mermaid/link parsers, `ps` process diagnostics & SSH command builder, Git diff/SCM/worktrees/checkpoints, Jira & Linear sync, macOS Keychain helpers, TSP extension registry & runner, Meridian browser + loopback Agent Control Bridge, code search/syntax tokenizer, Design Studio, and Block Markdown persistence.
- `crates/term_app` — Native macOS **`bezel 0.2.35`** / **`bezel-gpui 0.3.34`** (`font-kit` + `runtime_shaders`) shell across all 15 views, OKLCH vibrancy chrome (Light & Dark modes) with bundled Geist/Geist Mono fonts, 3-tier workspace navigation, offline tree-sitter `bezel-syntax` (`rust`, `typescript`, `python`), `bezel-editor` Notion Notes, `bezel-markdown` + `bezel-blocks` renderer, native `WKWebView` Browser, FigCraft Design Studio, TSP SurfaceView, and Tern/Synara Coding Agent views.
- `.agents/skills/` & `.cursor/plugins/pstack/` — Installed `pstack`, `using-git-worktrees`, and `documentation-and-adrs` workflow skills.
- `docs/decisions/` — Architecture Decision Records (ADRs).

## Architecture Decisions

- [ADR-001: Native GPUI + Zero-GPUI `term_core` Service Separation](docs/decisions/0001-native-gpui-and-core-separation.md)
- [ADR-002: Extension-First Pane Architecture & Tern Surface Protocol](docs/decisions/0002-extension-first-pane-architecture.md)
- [ADR-003: Loopback Agent Browser Control Bridge](docs/decisions/0003-agent-browser-control-bridge.md)
- [ADR-004: Multi-Agent Workflows, Sidebar Toggle Navigation & Native GPUI Visuals](docs/decisions/0004-multi-agent-workflows-and-native-visuals.md)
- [ADR-005: 3-Tier Workspace Navigation, Auto-Balanced Splits & Hardened Input Primitives](docs/decisions/0005-three-tier-workspace-navigation.md)
- [ADR-006: Bezel UI Component System & `bezel-gpui` Migration](docs/decisions/0006-bezel-ui-component-system.md)
- [ADR-007: Tern-Grade OMP & Claude ACP Agent Harness, 15-View Bezel Consolidation & Visual Verification](docs/decisions/0007-tern-acp-omp-agent-harness.md)
- [ADR-013: Studio artboard edits](docs/decisions/0013-studio-artboard-edits.md)
- [ADR-015: GitHub updates for macOS](docs/decisions/0015-macos-release-updates.md)
- [ADR-016: Session build goals](docs/decisions/0016-session-build-goals.md)

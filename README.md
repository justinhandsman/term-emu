# term-emu

A focused native macOS developer workbench built in Rust on **`bezel 0.2.35`**, **`bezel-gpui 0.3.34`**, and offline tree-sitter **`bezel-syntax`** (`rust`, `typescript`, `python`). Built around four core pillars for speed and daily usability:

1. **Terminal** — GPU-rendered PTY (`alacritty_terminal`) with splits, tabs, workspaces, Remote SSH workspaces, Saved Split Layouts, Quick Tasks, Tmux attach, native prompt & completions, and scrollback find (`⌘F`).
2. **File Explorer, Code Editor & Project Search** — Tree explorer (`⌘⇧E`), multi-tab syntax-highlighted Code Editor (`⌘⇧C`) with Quick Open (`⌘P`) and rich inline previews (Markdown split preview, CSV/TSV data grid & charts, JSON tree inspector, image zoom, PDF info, read-only SQLite schema preview), and ripgrep Project Search (`⌘⇧F`).
3. **Git** — Source Control & Worktrees panel (`⌘⇧S` / `⌘⇧B`), APFS local Checkouts on macOS, Unified & Split Git Diff viewer (`⌘⇧G`), and GitHub PR diff & inline review.
4. **Coding Agents (CLI + ACP)** — Native Coding Agent canvas (`⌘⇧A`) with **OMP** as the default runtime and **Emu (Pi)**, **Claude Code**, **Codex**, **Gemini CLI**, **Antigravity (`agy`)**, and **OpenCode** selectable per pane. Supports both **CLI** (headless JSON / Pi RPC) and true bidirectional **ACP** (JSON-RPC 2.0 stdio with `initialize`, `session/new` / `session/load`, `session/prompt`, `session/update`, `session/request_permission`, and `session/cancel`), plus 1-click **Open CLI in Terminal**, structured tool cards, inline edit diffs, permission prompts, searchable cross-workspace history (`⌃R`), turn checkpoints, MCP & Skills discovery, and a local loopback control bridge (`term-emu ctl`).

## Quick Start

```bash
# Run all unit and integration tests offline
cargo test --workspace --offline

# Zero-warning check across all targets
RUSTFLAGS="-D warnings" cargo check --workspace --all-targets --offline

# Build and launch the release app
cargo build --release --workspace --offline
./target/release/term-emu
```

## Commands

| Command | Description |
| :--- | :--- |
| `cargo test --workspace --offline` | Run unit and integration tests across `m3_color`, `term_core`, and `term_app` |
| `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets --offline` | Zero-warning check across all workspace targets |
| `cargo build --release --workspace --offline` | Build optimized release binary (`target/release/term-emu`) |
| `git worktree list` | Inspect active isolated feature worktrees |

## Built-in Workspace Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `⌘K` / `⌘P` | Command Palette & Fuzzy Quick Open |
| `⌘T` / `⌘N` | New Terminal Tab / New Workspace (Local, Git Worktree, or Remote SSH) |
| `⌘D` / `⌘⇧D` / `⌘⇧Enter` | Split Pane Right / Split Pane Down / Toggle Maximize Pane |
| `⌘W` / `⌘⇧W` | Close Pane / Close Tab |
| `⌘⇧[` / `⌘⇧]` / `⌃Tab` | Previous Tab / Next Tab / MRU Tab Switcher |
| `⌘1`–`⌘9` / `⌘⌥←` `⌘⌥→` | Jump to Tab 1–9 / Previous & Next Workspace |
| `⌘⌥↑↓←→` / `⌘⌥⇧↑↓←→` | Focus Directional Pane / Swap Pane Position |
| `⌘⇧A` | New Coding Agent Tab (OMP default; switch runtime & CLI/ACP in header, `⌃O` tool folding, `⇧Tab` mode, `⌃R` history, `⌘F` find) |
| `⌘⇧C` / `⌘⇧E` / `⌘⇧F` | Code Editor / Toggle File Explorer / Toggle Project Search |
| `⌘⇧S` / `⌘⇧B` / `⌘⇧G` | Toggle Git Panel / Focus Git Worktrees / Open Git Diff |
| `⌘+Click` (Terminal) | Open `http(s)://` URLs in your default browser or `path:line` in Code Editor |
| `⌘F` / `⌘B` | Find in Active Pane / Toggle Sidebar |
| `⌘,` / `⌘⇧N` | Settings Studio / Notifications |
| `⌘+` / `⌘-` / `⌘0` | Zoom In / Zoom Out / Reset Zoom |

## Git & APFS Checkouts

Open **Git** (`⌘⇧S`) and select a worktree to inspect files, stage changes, open files in Code Editor, review diffs, or commit. Your terminals stay in place. Double-click a worktree to open its workspace.

On macOS, use **Checkouts** to give an agent a private copy of a local Git project on APFS. Start from the main repository, not a linked worktree. TermEmu skips projects with submodules, sparse checkouts, or links outside the project.

The copy starts with your current edits and untracked files and shares disk blocks until files change. A checkout isolates edits, though it does not sandbox an agent. Choose **Review** to inspect changes since creation (commits and local edits) and **Apply** to copy verified changes back to the original folder without disturbing your Git staging area.

## Emu Commands

**New chat** (`/new` or `/clear`) opens another tab without stopping the current turn. Open **History** (`⌃R` or `/history`) to return to a running chat, even in another workspace. Search by title, preview, folder, or model; press `Tab` to switch between the current folder and all projects.

Closing a tab or quitting ends its processes. History preserves partial output and marks interrupted work.

In a stock Pi chat, use `/build <objective>` to start a task with a goal (not available in **Plan** mode). Use `/ask <question>` for a separate answer that does not change the task, or press `Enter` without `/ask` to steer the running agent. Use `/goal`, `/goal pause`, `/goal resume`, `/goal clear`, and `/stop` to control the run.

Press `Enter` once per message. By default, Pi reads pending messages in order at the next model step; `Option+Enter` queues a follow-up for the end of the run.

| Command | Task |
| :--- | :--- |
| `/skill:emu-investigate` | Trace a failure without edits. |
| `/skill:emu-plan` | Compare options and define checks before edits. |
| `/skill:emu-review` | Check a diff for defects and scope changes. |
| `/skill:emu-qa` | Test the actual product and report what happened. |
| `/skill:emu-ship` | Check release readiness. Specify which delivery steps you authorize. |

## Preferences & Controls

Use the titlebar gear to jump directly to the active pane's settings when available, or press `⌘,` to open Settings Studio where you left off. Search for any behavior such as "multiline paste", "compaction", or "hidden files".

- **Coding Agents:** Choose the default coding agent (OMP by default; Emu (Pi), Claude Code, Codex, Gemini CLI, Antigravity, or OpenCode), pick default transport (`Auto` / `ACP` / `CLI`), and configure model, thinking level, compaction threshold, tool prompts, MCP servers, and skills.
- **Files & Editor:** Dotfile visibility is saved per project. Quick Open ranks up to 10,000 paths using project ignore rules when `rg` is available. Opening a file from the standalone File Explorer automatically hides the Code Editor's embedded tree so you never see duplicate file trees.
- **Project Search:** Load more reveals batches of 200 cached matches (up to 2,000). Bookmark exclusion globs per project.
- **Git & Diff:** Untracked fold state is remembered per repository. Wide diffs remember file-rail visibility; narrow diffs start with the rail hidden.
- **Terminal:** Optionally confirm multiline pastes outside bracketed paste mode, toggle the IDE-style command composer, and customize native prompt segments.

## macOS Updates

Install the Apple Silicon DMG from [GitHub Releases](https://github.com/justinhandsman/term-emu/releases/latest) and drag TermEmu to Applications. Install GitHub CLI (`brew install gh`) to enable in-app updates via **term-emu → Check for Updates…**.

## Workspace Layout

- `crates/m3_color` — Vendored Material 3 Expressive HCT color-role engine (20 schemes + `SeedScheme` dynamic hex generation).
- `crates/term_core` — Zero-GPUI Rust core: PTY/`alacritty_terminal` engine, Emu Pi/OMP/ACP agent harness, session history persistence, MCP & `SKILL.md` discovery, `ps` process diagnostics & SSH command builder, Git diff/SCM/worktrees/APFS checkouts/GitHub PR review, ripgrep code search & file previews (CSV/JSON/Image/PDF/SQLite), Saved Layouts & Quick Tasks, and the local loopback control bridge (`term-emu ctl`).
- `crates/term_app` — Native macOS **`bezel 0.2.35`** / **`bezel-gpui 0.3.34`** workbench shell with OKLCH vibrancy theming (Light & Dark modes), bundled Geist/Geist Mono fonts, offline tree-sitter `bezel-syntax` (`rust`, `typescript`, `python`), `bezel-markdown` + `bezel-blocks` rendering, Terminal, File Explorer, Code Editor, Project Search, Git/Worktrees/Diff, and Emu views.
- `extensions/emu/` — Bundled Emu TypeScript extensions (code tools, goal/build loop, git/review helpers, web search, and `emu-app` workbench control).
- `docs/decisions/` — Architecture Decision Records (ADRs).

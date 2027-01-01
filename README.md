<p align="center">
  <img src="assets/icons/AppIcon.svg" width="84" alt="TermEmu Logo" />
</p>

<h1 align="center">TermEmu</h1>

<p align="center">
  A focused, fast, native macOS multi-pane terminal emulator built in Rust on <strong><code>gpui-kit 1.1.0</code></strong> (<code>alacritty_terminal</code> + <code>portable-pty</code>) with switchable workspace layouts, an always-docked File Explorer and live syntax-colored Code Editor, an animated Settings Studio, a Raycast-style <code>⌘K</code> Command Palette, and a first-party Rust coding agent harness (<code>emu</code>).
</p>

<p align="center">
  <a href="docs/media/showcase.mp4">
    <img src="docs/media/showcase.gif" alt="TermEmu Showcase — Layouts, File Explorer, Emu Coding Agent, and Design Studio" width="840" />
  </a>
  <br />
  <sub>Click the preview above to watch the full 1080p showcase (<a href="docs/media/showcase.mp4"><code>docs/media/showcase.mp4</code></a> · 47 s)</sub>
</p>

---

## Feature Tour

### Multi-Pane Terminal & 4 Switchable Layouts (`⌃⌘L`)

Split horizontally/vertically (`⌘D` / `⌘⇧D`), drag/swap panes, reorder tabs, rebalance splits (`⌃⌥⌘=`), maximize (`⌘⇧↵`), search scrollback (`⌘F`), and switch layouts live without losing state:

1. **Rail** — Translucent left sidebar for tabs, Files, Commands, and Settings. Compacts to a `52px` icon column when File Explorer opens.
2. **Float** — Centered floating top glass pill over a full-bleed canvas with horizontal inline `+` expansion.
3. **Studio** — Unified `38px` top tab bar with seamless hairline splits.
4. **Dock** — Full-width bottom glass taskbar with centered tabs, active underline pills, hover-revealed close buttons, and rising panels.

<p align="center">
  <img src="docs/media/layouts-multi-pane.png" alt="TermEmu multi-pane split terminal in Tokyo Night" width="840" />
</p>

---

### Docked File Explorer & Live Code Editor (`⌃⌘E`)

Always-docked VS Code-style Explorer sidebar with color-coded language icons and amber `M` git-modified badges across every layout. Clicking a file opens it full pane on an empty terminal or splits side-by-side using `gpui_kit::component::input::Editor` with live theme-synced syntax highlighting, undo/redo, `⌘F` find, `⌘S` save, dirty dot indicator, and read-only safety for large `>512 KB` files.

<p align="center">
  <img src="docs/media/files-and-editor.png" alt="Docked File Explorer and side-by-side syntax-highlighted Code Editor" width="840" />
</p>

---

### First-Party `emu` Coding Agent Harness (`⌘⇧A`)

Pure-Rust standalone CLI (`emu`), optional differential `--tui`, headless `emu ask [--json|--stream-json]`, and native ACP v1 + `_emu/*` server (`emu acp`) bundled inside `TermEmu.app/Contents/MacOS/emu`. Supports 100+ providers across 6 wire families (Anthropic, OpenAI Responses, OpenAI Chat, Google Gemini/Vertex, AWS Bedrock Converse SigV4, Azure OpenAI) and 6 auth strategies (TermEmu Vault/env keys, OAuth PKCE/Device-Code, AWS SigV4, Google ADC, Azure Entra, local auto-discovery), SQLite WAL branching sessions (`/tree`, `/fork`, `/btw`), Git shadow snapshots (`/undo`, `/redo`), Hashline content-anchored editing, LSP + Tree-sitter AST + DAP + persistent Python/JS REPL, MCP client (stdio/HTTP/SSE), worktree subagents + IRC, and direct Unix-socket integration with TermEmu's browser, workspace, editor, terminals, diff review, automations, and notifications (while keeping OMP, Claude Code, Antigravity, Codex, and Pi supported as secondary backends).

<p align="center">
  <img src="docs/media/emu-agent.png" alt="Built-in Emu coding agent pane with reasoning timeline, streaming response, and context meter" width="840" />
</p>

---

### Command Palette (`⌘K`) & Animated Settings Studio (`⌘,`)

- **Command Palette (`⌘K`)** — Animated glass modal with `Tab`-cycled filters (`All`, `Panes`, `History`, `Files`, `Commands`, `Layouts`, `Themes`), color-coded file icons, miniature theme swatches, and ranked multi-token search.
- **Settings Studio (`⌘,`)** — Animated side-by-side studio with 10 Design Schemas, 26 Color Schemes (dark & light), 6 live Color Adjustments, Liquid Glass / Clear / Solid materials, rounded panes, opacity, typography, Preview Peek, and instant live re-theming.

| Command Palette (`⌘K`) | Animated Settings Studio (`⌘,`) |
| :---: | :---: |
| <img src="docs/media/command-palette.png" alt="Raycast-style Command Palette with theme swatches" width="415" /> | <img src="docs/media/settings-studio.png" alt="Animated Settings Studio with 26 live color schemes" width="415" /> |

---

## Quick Start

```bash
RUSTFLAGS="-D warnings" cargo check --workspace --all-targets --offline
cargo test --workspace --offline
cargo build --release --workspace --offline
./target/release/term-emu
./target/release/emu --help
```

Settings are stored at `~/Library/Application Support/term-emu/settings.json`.
To package a macOS `.app` bundle (including `Contents/MacOS/emu`), run `./scripts/bundle-macos.sh`.

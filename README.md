# TermEmu

A focused, fast, native macOS multi-pane terminal emulator built in Rust on **`gpui-kit 1.1.0`** (`alacritty_terminal` + `portable-pty`) with four switchable layouts, an always-docked VS Code-style File Explorer sidebar, an editable syntax-colored code editor, top-level animated Settings, and a Raycast-style `⌘K` Command Palette.

## 4 Switchable Layouts (`⌃⌘L` or Settings `⌘,`)

1. **Rail** — Translucent left sidebar for tabs, Files, Commands, and Settings. Compacts to a `52px` icon column when File Explorer opens.
2. **Float** — Centered floating top glass pill over a full-bleed canvas with horizontal inline `+` expansion.
3. **Studio** — Unified `38px` top tab bar with seamless hairline splits.
4. **Dock** — Full-width Windows 11-style bottom taskbar with centered tabs, active underline pills, hover-revealed right-side `×` close button (when multiple workspaces are open), horizontal inline `+` expansion, and rising Search/Settings panels.

## Core Features

- **Multi-Pane Terminal** — Split horizontally/vertically (`⌘D` / `⌘⇧D`), drag/swap panes, reorder tabs, drag split dividers, directional focus (`⌘⌥Arrows`), swap (`⌃⌥⌘Arrows`), rebalance (`⌃⌥⌘=`), maximize (`⌘⇧↵`), scrollback find (`⌘F`), and smart TUI activity handling.
- **File Explorer & Code Editor (`⌃⌘E`)** — Docked left Explorer sidebar with color-coded language icons and amber `M` git-modified badges across all 4 layouts. Clicking a file on a single empty terminal opens it full pane; otherwise splits side-by-side. Uses `gpui_kit::component::input::Editor` with live theme-synced syntax highlighting, undo/redo, copy/paste, `⌘F` find, `⌘S` save, dirty dot indicator, and read-only safety for truncated `>512 KB` files.
- **Command Palette (`⌘K`)** — Animated modal with real `Input`, `Tab`-cycled filters (`All`, `Commands`, `Files`, `Layouts`, `Themes`), color-coded file icons, miniature theme swatches, ranked multi-token search, and keyboard footer.
- **Settings (`⌘,`)** — Animated top-level studio with 10 Design Schemas, 26 Color Schemes, 6 live Color Adjustments, Liquid Glass / Clear / Solid materials, Rounded panes toggle, opacity, typography, Preview Peek, and `⌘1–⌘5` section routing.

## Quick Start

```bash
RUSTFLAGS="-D warnings" cargo check --workspace --all-targets --offline
cargo test --workspace --offline
cargo build --release -p term_app --offline
./target/release/term-emu
```

Settings are stored at `~/Library/Application Support/term-emu/settings.json`.
To package a macOS `.app` bundle, run `./scripts/bundle-macos.sh`.

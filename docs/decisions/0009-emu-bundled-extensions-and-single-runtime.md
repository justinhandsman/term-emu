# ADR-009: Bundled Emu Extension Pack and Single-Runtime Collapse

## Status
Accepted

## Date
2026-12-09

## Context
Following [ADR-008](0008-emu-harness-omp-native-protocol.md), TermEmu uses `omp` (with fallback to `pi`) over `--mode rpc` as the native runtime for **Emu**. Two architectural gaps remained:

1. **First-party capabilities not built into `omp`:** `omp` natively provides `task` subagents, `wait` job snapshots, IRC peer messaging, `todo` phases, `--goal`, `/btw`, skills, and MCP, but does not provide direct tools for TermEmu's own surfaces (Kanban, Inbox, Notes, Whiteboard, Design Studio, Browser, Editor), structured multi-question user prompts (`emu_ask_user`), workspace-scoped Markdown memory, reusable Markdown workflows, or a configurable `tool_call` safety policy. Installing extensions into `~/.omp` would mutate user-owned global configuration and drift across app updates.
2. **Legacy multi-backend surface area:** `AgentBackend` still carried six enum variants (`Pi`, `Omp`, `ClaudeCode`, `Codex`, `GeminiCli`, `Antigravity`), legacy CLI command builders, a Codex stream parser, and a `custom_claude_binary` setting even though TermEmu's UI exposes Emu exclusively.

Testing against `omp` v19.4.9 also revealed two subtle RPC constraints:
- Passing `--no-ui` in `--mode rpc` sets `ctx.hasUI = false` and suppresses all `extension_ui_request` frames (`setStatus`, `confirm`, `select`, `input`), even though `--mode rpc` is already headless over stdin/stdout.
- Extension tools default to `loadMode: "discoverable"` in `omp`, hiding them from the initial tool list unless `loadMode: "essential"` is specified.

## Decision
1. **Bundle first-party TypeScript extensions inside `TermEmu.app`:**
   - Source files live in `extensions/emu/` (`emu-core.ts`, `emu-app.ts`, `emu-ask.ts`, `emu-permissions.ts`, `emu-memory.ts`, `emu-workflows.ts`, plus dependency-free `lib/emu.ts`) and are copied by `scripts/bundle-macos.sh` into `Contents/Resources/emu-extensions/`.
   - `term_core::emu_extensions` resolves extensions in order: `TERMEMU_EXTENSIONS_DIR` env override → bundle `Contents/Resources/emu-extensions` → in-repo `extensions/emu/`.
   - Enabled extensions are passed via `-e <path>` before user-configured `pi.extensions` so `~/.omp` is never modified and users can override or disable individual extensions via Settings Studio (`AgentHarnessSettings::emu_extensions_disabled`).
   - All registered tools declare `loadMode: "essential"` so Emu sees them on turn 1.
   - RPC spawns omit `--no-ui` and pass `TERMEMU_AGENT_MODE` so `emu-ask` and `emu-permissions` render native confirmation/selection cards and respect composer mode (`bypass`, `plan`, `accept_edits`, `auto`).
   - `parse_pi_rpc_value` routes `setStatus` frames with key `emu.ext.*` into `AgentStreamEvent::EmuExtensionAnnounced`, `emu.workflow` into a readable status label, `cancel` into `PiExtensionUiCancelled`, `extension_error` into a non-fatal `Notice`, and ignores widget/title frames (`setWidget`, `setTitle`) rather than coercing them into empty `Notify` banners.
2. **Collapse `AgentBackend` to a single canonical `Emu` variant:**
   - `AgentBackend` now has one variant: `AgentBackend::Emu` (serialized as `"emu"`), with a custom `Deserialize` implementation accepting legacy values (`omp`, `pi`, `claude_code`, `claude`, `codex`, `gemini_cli`, `gemini`, `antigravity`, `agy`) so existing `state.json`, `session.json`, `history.json`, and `automations.json` files load without migration.
   - Binary resolution (`resolve_agent_binary_with_config`) checks `custom_omp_binary`, then `custom_pi_binary`, then `omp` → `pi` on `$PATH` / standard directories, and `build_pi_or_omp_command` gates `omp`-specific flags strictly on `is_omp_binary(binary_path)`.
   - Removed legacy CLI command builders (`ClaudeCode`, `Codex`, `GeminiCli`, `Antigravity`), `parse_codex_json`, and the `custom_claude_binary` setting/UI input (legacy JSON keys are ignored on load).

## Alternatives Considered
- **Installing extensions into `~/.omp/agent/extensions`:** Rejected because it mutates user-global `omp` config, affects terminal `omp` runs outside TermEmu, and goes stale across app upgrades.
- **Vendoring/forking the `omp` TypeScript runtime:** Rejected because maintaining a forked Bun binary adds heavy upgrade/signing burden compared to loading plain dependency-free `.ts` extensions via `-e` against stock `omp` / `pi`.
- **Keeping multi-backend enum variants deprecated in code:** Rejected because dead match arms, legacy command builders, and unused settings rows add ongoing maintenance friction when custom serde deserialization preserves 100% file compatibility cleanly.

## Consequences
- Zero npm install or JS build step is required for offline Rust compilation (`omp`'s embedded Bun runtime executes the `.ts` extensions directly, and `bun test` tests them in milliseconds).
- Every Emu session gets native `termemu`, `emu_ask_user`, `memory_save`, `memory_search`, `workflow_list`, `workflow_run`, `workflow_save` tools and `/emu`, `/emu-policy`, `/workflow` commands without touching `~/.omp`.
- Existing user settings, sessions, history, and automation files from prior TermEmu versions load cleanly as `AgentBackend::Emu`.
- Shell interception (`parse_agent_shell_command`) now intercepts `emu`, `omp`, and `pi` while leaving `claude`, `codex`, `gemini`, and `agy` untouched for normal shell execution.

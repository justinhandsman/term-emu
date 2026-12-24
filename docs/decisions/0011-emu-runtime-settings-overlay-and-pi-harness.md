# ADR-011: Emu Runtime Settings Overlay, Stock `pi` Native Parity, and Honest Settings Surface

## Status
Accepted (extends [ADR-010](0010-stock-pi-primary-runtime-and-full-emu-pack.md))

## Date
2026-12-11

## Context
A full end-to-end audit of TermEmu's Emu Settings UI (`pi_settings_modal.rs`, Settings Studio, and the Agent Config Drawer) revealed three structural gaps after switching Emu's primary runtime from `omp` to stock `pi` (ADR-010):

1. **Unmapped stock `pi` keys & wiring bugs:** Stock `pi` v1.8.0 supports native settings keys (`retry.provider.{maxRetries,maxRetryDelayMs}`, `images.{autoResize,blockImages}`, `terminal.{showImages,showTerminalProgress,hyperlinks}`, `showHardwareCursor`, `markdown.mermaid`, `notices.cacheMisses`, `branchSummary.skipPrompt`, `enableSkillCommands`, `collapseChangelog`, `treeFilterMode`, `autocompleteMaxVisible`, `cacheWarming`, `httpIdleTimeoutMs`, `defaultTools`, and `transport: "websocket-cached"`) that were not synced to `~/.pi/agent/settings.json`. Several wiring bugs also existed: disabling packages wrote `"!pkg"` into `packages` (which stock `pi` does not parse), Settings Studio & Config Drawer toggles drifted from `AgentSurfaceConfig` and `PiSettings`, startup hydration could bypass `sync_to_pi_json == false` or custom binary overrides, and live `pi --mode rpc` panes were not sent RPC updates when model/thinking/queue/compaction/retry settings changed.
2. **High-value `omp`-style harness features missing on stock `pi`:** Roughly 70 high-value harness controls (sampling overrides, service tiers, magic keywords, tool-call loop guard, seen-line & auto-generated file guards, git guard, bash interceptor, secret redaction, output column capping & artifact spilling, stale-read superseding, handoff docs, per-tool approval policies & restricted folders, SQLite/Markdown memory backends & Auto-Learn, todo plan autosaving/reminders/auto-clear, ask timeout, `/btw` steering injection, and subagent concurrency/recursion/runtime/worktree controls) were exposed in the UI but unimplemented on stock `pi`.
3. **Unimplementable / fictional UI stubs:** Over 150 settings rows inherited from `omp` or speculative schemas had no runtime consumer on stock `pi` and misled users into thinking toggles changed behavior.

## Decision
1. **Dedicated Emu Runtime Settings Overlay (`~/.pi/agent/termemu-emu-settings.json`):**
   - `term_core::pi_runtime` writes a versioned JSON overlay (`termemu-emu-settings.json`) atomically alongside `termemu-emu-prompts.json` whenever Emu settings hydrate or mutate — **independently of `sync_to_pi_json`**, so TermEmu's own extension harness always sees live user preferences without mutating stock `pi`'s `settings.json` when sync is disabled.
   - `build_pi_or_omp_command` passes both `TERMEMU_EMU_PROMPTS_FILE` and `TERMEMU_EMU_SETTINGS_FILE` to both stock `pi` and `omp` processes.
   - `extensions/emu/lib/emu.ts` provides `loadEmuSettings(env)` (256 KiB cap, safe fallback to defaults) read per-hook across all 12 first-party extensions so settings changes apply immediately without restarting the active agent session.
2. **Complete Stock `pi` Native Sync + Live RPC Propagation:**
   - `read_pi_settings_json` and `write_pi_settings_json` map all stock `pi` v1.8.0 native keys, preserve unknown keys and custom `defaultTools` entries, and track disabled packages in a dedicated `disabledPackages` field (`PiSettings::disabled_packages`) with automatic migration of legacy `"!pkg"` entries during `sanitize()`.
   - `AgentRunner` exposes `send_pi_steering_mode`, `send_pi_follow_up_mode`, `send_pi_auto_compaction`, and `send_pi_auto_retry`; `AgentView::apply_external_pi_settings_sync` propagates live model, thinking, queue-mode, compaction, retry, and permission-mode updates to all running panes (including `primary_view_surfaces`).
   - `hydrate_runtime_agent_settings`, `sync_pi_settings_now`, `import_pi_settings_now`, and `build_provider_login_command` honor `custom_pi_binary` / `custom_omp_binary` via `*_with_config` helpers.
3. **Build High-Value `omp`-Inspired Capabilities Directly Into `extensions/emu/`:**
   - Implemented directly on stock `pi`'s ExtensionAPI (`before_agent_start`, `before_provider_request`, `context`, `session_compact`, `tool_call`, `tool_result`, `turn_end`) with zero external npm dependencies (optional dynamic `bun:sqlite` import for `"Local SQLite"` memory backend with Markdown fallback).
   - Sampling overrides guard Anthropic thinking requests (never setting `temperature`/`top_p` when Anthropic `thinking` is enabled).
   - Isolated subagents use real `git worktree add/remove` managed under `worktreeBaseDir` (default `.worktrees/emu-subagents`) and obey `worktreeOnExit`.
4. **Honest Settings Surface With 100% Schema Backwards Compatibility:**
   - Pruned ~150 dead/unimplementable UI controls from `pi_settings_modal.rs` and explicitly labeled genuine `omp`-only settings `[OMP only]`.
   - Retained every Rust struct field on `PiSettings` with `#[serde(default)]` so existing user `settings.json` files deserialize cleanly with zero breakage.

## Consequences
- Every visible control in the Emu Settings modal, Settings Studio, and Agent Config Drawer is now either genuinely wired (UI, stock `pi` settings/RPC, or `extensions/emu/` overlay) or explicitly marked `[OMP only]`.
- Custom `pi` harness behavior updates live mid-session without restarting the child `pi --mode rpc` process.
- `crates/term_core` remains completely GPUI-free and offline-testable; `extensions/emu/` remains zero-dependency TypeScript verified by `bun test`.

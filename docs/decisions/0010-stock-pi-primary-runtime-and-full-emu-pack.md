# ADR-010: Stock `pi` Primary Runtime and Full First-Party Emu Extension Pack

## Status
Accepted (supersedes the `omp`-primary runtime choice in [ADR-008](0008-emu-harness-omp-native-protocol.md) and [ADR-009](0009-emu-bundled-extensions-and-single-runtime.md))

## Date
2026-12-09

## Context
Although `omp` (`oh-my-pi`) provided built-in subagents, IRC messaging, phased todos, `/btw`, and `--goal`, the product goal for **Emu** is a customized harness running directly on **stock `pi`** (`@earendil-works/pi-coding-agent` v1.8.0+) where TermEmu owns the full behavior of todos, subagents/A2A, background jobs, permissions, memory, workflows, side questions, goals, and workspace-surface tools rather than depending on `omp`.

Inspecting upstream stock `pi` v1.8.0 (`docs/reference/pi/`) revealed critical contract differences from `omp`:
1. **No `pi.zod` injection:** Stock `pi` validates plain JSON Schema objects directly via `@earendil-works/pi-schema` (and virtual-aliases `typebox`), with zero `zod` runtime.
2. **`before_agent_start` `systemPrompt` is `string` (not `string[]`):** Extensions must append string sections rather than returning string arrays.
3. **Lifecycle enforcement:** Action methods like `pi.setLabel` throw if invoked during top-level extension factory loading and must run inside `session_start`.
4. **CLI flags:** Non-interactive session resume is `--session <id>` (`--resume` is a boolean interactive TUI picker); model probing uses `--no-mcp` (not `--no-rules`).
5. **Native built-in MCP:** Stock `pi` v1.8.0 includes a zero-dependency MCP runtime (`pi.registerMcpServer`), allowing `~/.omp/agent/mcp.json` and `<cwd>/.mcp.json` servers to be bridged automatically without third-party SDK dependencies.

## Decision
1. **Make stock `pi` the primary Emu runtime (`pi` → `omp` fallback):**
   - `AgentBackend::binary_name()` is `"pi"`. `resolve_agent_binary_with_config` checks `custom_pi_binary` → `custom_omp_binary` → `pi` → `omp` across `$PATH`, `~/.local/bin`, `~/.bun/bin`, `~/.cargo/bin`, `~/.npm-global/bin`, `/opt/homebrew/bin`, and `/usr/local/bin`.
   - When spawning stock `pi`, `build_pi_or_omp_command` passes `--session <id>` for resume, repeatable `--skill <path>` (including `~/.omp/agent/skills` if present so existing skills carry over automatically), and `TERMEMU_PI_BIN`.
   - `discover_pi_available_models` passes `--no-mcp` on stock `pi` and gates `--no-rules`/`--allow-home`/`--no-ui` strictly on `is_omp_binary`.
2. **Expand the bundled first-party `extensions/emu/` pack to 12 dependency-free TypeScript extensions:**
   - Cross-runtime (`stock_pi_only: false`): `emu-core`, `emu-app`, `emu-ask`, `emu-permissions`, `emu-memory`, `emu-workflows`.
   - Stock `pi` native (`stock_pi_only: true`, skipped cleanly if falling back to `omp` to avoid tool-name collisions): `emu-todo`, `emu-subagents`, `emu-background`, `emu-btw`, `emu-goal`, `emu-mcp`.
   - Every tool uses plain JSON Schema objects (zero `node_modules`, zero npm build step).
3. **Structured `emu.*` RPC status channel + atomic file-inbox steering:**
   - Extensions publish typed JSON through `ctx.ui.setStatus`: `emu.ext.*`, `emu.todo` → `PlanUpdated`, `emu.worker` → `SubagentUpdated` (`Subagent` vs `BackgroundJob`), `emu.a2a` → `IrcMessage`, `emu.goal` / `emu.btw` / `emu.workflow` → `PiStatusUpdated`.
   - Because stock `pi` does not implement a `steer_subagent` RPC verb, `AgentRunner` provisions a per-run `$TERMEMU_EMU_CONTROL_DIR/in/` directory and `send_steer_subagent` writes atomic `.json.tmp` → `.json` control messages that `emu-subagents` forwards directly to the target child `pi --mode rpc` stdin pipe mid-turn (even while the parent is blocked inside `wait`).

## Consequences
- Emu runs natively on stock `pi` v1.8.0 (installed as a standalone macOS arm64 binary at `~/.local/bin/pi`, keeping system Node untouched) while automatically bridging existing `~/.omp/agent/mcp.json` servers and `~/.omp/agent/skills`.
- All 12 bundled extensions ship inside `TermEmu.app/Contents/Resources/emu-extensions/`, remain individually toggleable in Settings Studio, and never mutate `~/.pi` or `~/.omp`.
- If a user explicitly runs on `omp` via fallback or `custom_omp_binary`, `stock_pi_only` extensions are skipped automatically so native `omp` tools continue working without conflicts.

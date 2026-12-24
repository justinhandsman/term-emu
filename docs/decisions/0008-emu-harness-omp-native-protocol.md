# ADR-008: Emu Harness — Use omp's Native RPC Protocol First, Extensions Second

## Status
Accepted (Phase 1 implemented)

## Date
2026-12-09

## Context
Emu is the only agent in TermEmu. Until now `term_core` inferred subagents, background jobs, todos and
agent-to-agent traffic by scraping tool-call output. That produced misclassified workers, stuck jobs,
missing todos (the omp tool is named `todo`, not `todo_write`) and no agent-to-agent messages.

Reading the upstream sources (`can1357/oh-my-pi`, `earendil-works/pi`, cloned read-only into the
gitignored `docs/reference/`) showed omp already exposes most of what we need over `--mode rpc`:
- `subagent_lifecycle` / `subagent_progress` / `subagent_event` frames, enabled with
  `set_subagent_subscription`, and `steer_subagent {subagentId, message}`.
- `irc_message` session events (IRC is `write` to `agent://<id>`), and `wait` results whose
  `details.jobs[]` are `JobSnapshot`s (`type: bash|task|eval|extension`).
- `todo` tool results carrying a full `details.phases[]` snapshot (statuses include `abandoned`).

Upstream pi has a smaller protocol (no subagent commands), so those features are omp-only.

## Decision
1. **Protocol first.** `term_core` parses the native frames above into `AgentStreamEvent`s and
   `TranscriptItem::IrcMessage`; the UI no longer guesses worker kind from tool names. Subagent steering
   uses `steer_subagent` instead of a prefixed prompt.
2. **Extensions fill gaps only**, shipped inside TermEmu.app and loaded with `-e` (no changes to
   `~/.omp`). Planned: `emu-core` (typed `setStatus` JSON channel), `emu-ask`, `emu-permissions`,
   `emu-background`, `emu-memory`, `emu-app`, `emu-goal`, `emu-btw`, `emu-workflows`. Third-party
   packages (`pi-subagents`, `rpiv-todo`, `pi-goal-x`, `pi-btw`, `pi-pretty`, ...) are loose references only.
3. **Optional omp-only commands fail quietly** when the runtime is plain pi.

## Consequences
- Subagent vs background-job classification, completion, cost, and `waiting on N of M jobs · K done`
  derive from structured data.
- `TranscriptItem` gained an `IrcMessage` variant; persisted history stays backward compatible.
- A runtime without these frames (plain pi) degrades to tool-output parsing.

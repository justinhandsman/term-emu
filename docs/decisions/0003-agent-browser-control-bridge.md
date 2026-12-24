# ADR-003: Loopback Agent Browser Control Bridge

## Status
Accepted

## Date
2026-12-05

## Context
Coding agents (`omp`, `claude`, `agy`, `codex`, `gemini`) need to inspect localhost dev servers, follow links, verify rendered text, and fill forms in the Meridian Browser pane while the developer watches live.

## Decision
1. Bind an ephemeral localhost-only `TcpListener` (`127.0.0.1:0`) inside `BrowserControlBridge` protected by a per-session random bearer token (`Uuid::new_v4()`).
2. Inject `TERM_EMU_BROWSER_URL` and `TERM_EMU_BROWSER_TOKEN` into every spawned coding agent turn.
3. Expose `GET /state`, `POST /navigate`, `POST /click`, `POST /type`, and `POST /new_tab` operating on shared `Arc<Mutex<BrowserSessionState>>` with a monotonic `revision` counter observed by `BrowserView`.
4. Redact secrets from browser action logs via `term_core::redact_secrets`.

## Alternatives Considered
### Embedding Chromium / CDP Process Lifecycle
- Pros: Full JavaScript execution and pixel-perfect browser screenshots.
- Cons: Heavy RAM footprint and dependency on an installed Chromium binary.
- Rejected as the baseline requirement: Our pure-Rust HTML DOM extractor + numbered interactive refs works everywhere with zero dependencies, while leaving room for optional Chromium screenshot hooks later.

## Consequences
- Any local coding agent CLI can immediately control the live browser pane using standard `curl` calls without custom MCP installation.
- Loopback-only binding + bearer token prevents unauthorized local cross-origin access.

# ADR-001: Native GPUI Shell with Zero-GPUI `term_core` Service Separation

## Status
Accepted

## Date
2026-12-05

## Context
We are building an internal macOS agentic developer workbench combining terminal emulation, multi-CLI coding agents, git tooling, code editing, project search, task boards, and browser automation. The macOS host uses Xcode Command Line Tools (without `xcrun metal`), requiring GPUI `0.2.2` with `runtime_shaders` and offline-reproducible Rust builds.

## Decision
1. Split the workspace into three crates: `m3_color` (Material 3 HCT color tokens), `term_core` (zero-GPUI domain services), and `term_app` (GPUI views and components).
2. Keep every non-UI capability—PTY handling, agent CLI streaming adapters, git diff/SCM/worktrees/checkpoints, Jira/Linear sync, TSP extension runner, browser HTTP bridge, search, and document stores—inside `term_core`.
3. Render all primary workbench panes natively in GPUI without embedding a WebView runtime.

## Alternatives Considered
### Tauri + WebView Frontend
- Pros: Rich web ecosystem and built-in DOM rendering.
- Cons: Higher memory footprint, slower terminal/diff frame pacing, and two-language IPC overhead.
- Rejected: Native GPUI gives consistent 120fps rendering and direct Rust data sharing.

### Depending on `gpui-kit` / `gpui-pre`
- Pros: Pre-built widgets out of the box.
- Cons: Depends on an incompatible GPUI fork/version (`gpui-pre`) and conflicts with `gpui 0.2.2` `runtime_shaders`.
- Rejected: Vendored `m3_color` cleanly (zero extra dependencies) and built a focused M3 Expressive GPUI component set in `crates/term_app/src/components/`.

## Consequences
- `term_core` tests run headlessly in milliseconds without needing a Metal GPU context.
- Every UI view remains thin and reactive over typed `term_core` models.
- Visual HTML previews (Design Studio) delegate live web rendering to the system browser or our Meridian Browser pane.

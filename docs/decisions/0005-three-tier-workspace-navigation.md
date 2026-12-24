# ADR-005: 3-Tier Workspace Navigation, Auto-Balanced Splits & Hardened Input Primitives

## Status
Accepted

## Date
2026-12-06

## Context
Usability auditing of all 14 pane types and the shell layout exposed three core architectural defects:
1. Clicking full-screen workspace surfaces (`Inbox`, `Notes`, `Automations`, `Kanban`, `Design Studio`) or utility tools (`Files`, `SCM`, `Search`, `Diff`, `Worktrees`) unconditionally invoked 50/50 horizontal binary splits (`split_active_pane_with`), collapsing panes exponentially (`50% / 25% / 12.5% / 6.25%`) instead of replacing the main view or auto-sizing cleanly.
2. Every pane mounted an `.absolute()` 28px top hover bar directly on top of `PaneHeader` (38px) and Terminal row 0, obstructing header buttons and exposing live `opacity(0.0)` close/delete hitboxes.
3. Shared `TextInput` leaked `⌘W`/`⌘D`/`⌘T` workspace actions through GPUI's keybinding phase, lacked multiline editing (`TextArea`), stateful horizontal scrolling, undo/redo, and secret masking.

## Decision
1. **3-Tier Workspace Navigation (`WorkspaceView::activate_extension`)**:
   - **Tier 1 — Full-Canvas Primary Views** (`Inbox`, `Notes`, `Automations`, `Kanban`, `Design Studio`): cached per `SpaceId` in `primary_view_surfaces`, replacing the main canvas at 100% width while preserving all live Terminal/Agent tabs underneath (1-click return via `"← Workspace"`, clicking the active view again, `Esc`, or clicking any Space/Tab; `⌥+Click` forces a split).
   - **Tier 2 — Single Swappable Right Inspector** (`Files`, `SCM`, `Search`, `Diff`, `Worktrees`): opens on the root right edge (`split_root_right_with(..., 0.65)`), swaps cleanly in-place via `replace_pane_descriptor` without piling up splits, and toggles closed in one click.
   - **Tier 3 — Auto-Rebalanced Workspace Splits** (`Terminal`, `Agent`, `Code Editor`, `Browser`, TSP extensions): `SplitNode::rebalance_axis` automatically normalizes consecutive same-axis ratios to equal `1/N` shares on split add, pane close, and divider double-click.
2. **Non-Overlapping Multi-Pane Chrome**: Replace the floating 28px overlay with a dedicated `24px` flex chrome strip above content only when `multi_pane || is_maximized`, housing pane identity, drag handle (with ghost preview), Maximize/Restore, and Close (`×`).
3. **Input Isolation & Multiline `TextArea`**: Scope destructive/navigation workspace keybindings (`⌘W`, `⌘⇧W`, `⌘D`, `⌘⇧D`, `⌘T`, `⌘1..9`) to `Workspace && !TextInput`; harden `TextInput` (stateful `scroll_x`, char-class word selection, 64-entry undo/redo, `.masked(bool)`), and add a reusable multiline `TextArea` primitive (`SubmitMode::{Enter, CmdEnter}`).

## Consequences
- Opening `Inbox`, `Notes`, `Automations`, `Kanban`, or `Design Studio` replaces the viewport cleanly at full width instead of slicing terminals into slivers.
- Multi-pane splits always auto-size equally (`50%`, `33%`, `25%`), and side inspectors never stack infinitely.
- Subsequent UI overhauls (Phases 2–4: Code Editor, Coding Agent, Browser, Productivity & Git panes) can adopt `TextArea`, dismissible `Banner`, masked `TextInput`, and responsive `PaneHeader` directly.

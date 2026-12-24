# ADR-012: EMU worker activity and tool identity

## Status
Accepted

## Date
2026-12-11

## Context
Parallel reads can have identical targets and finish out of order. EMU repeats recent steps and cumulative text in status frames. Matching by label or appending each frame can change the wrong row or repeat output. Rendering live cards in both the transcript and composer also changes the transcript height as workers start and finish.

## Decision
Carry the child RPC call ID through each worker snapshot and merge by ID within that worker. Generate a local sequence ID when the child omits one. Keep label matching for older frames and saved sessions. Mark cumulative text as snapshot output and carry the background flag through dispatch so a launcher finishing does not finish a detached worker.

Show a single collapsible dock above the composer. The live view includes completed siblings in an active batch. All workers remain inspectable through history. Keep running reads separate until they finish.

## Consequences
Older producers without call IDs still cannot disambiguate identical concurrent calls. The extension retains a bounded recent step list and throttles text previews to four per second. Tool transitions and final results publish immediately.

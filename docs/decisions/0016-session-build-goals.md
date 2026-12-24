# ADR 016: Keep build goals in the Pi session

## Status
Accepted

## Context

A workspace can contain several agent panes. A shared goal can cause one pane to continue work from another pane. Pi can also end a run after Emu sends a reminder.

## Decision

Emu saves each new goal in the current Pi session. Emu restores the goal from the current branch after compaction. It treats goal text as user input. A goal does not grant permission.

Before Pi ends a run, Emu can request another turn for unfinished work. Emu limits these requests and respects pauses, blockers and cancellation. A separate question does not change the goal.

## Consequences

Users can work in the same folder without sharing active goals. A new session does not automatically resume a goal from an old workspace file.

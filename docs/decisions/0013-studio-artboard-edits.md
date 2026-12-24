# ADR-013: Studio artboard edits

## Status
Accepted

## Date
2026-12-12

## Context
An agent can keep working after the user switches spaces. Titles can repeat. A queued write can arrive while someone edits the same artboard.

## Decision
Studio uses the requesting pane to find its space. The CLI binds a request without a pane to a specific space before it enters the queue. Agents inspect saved HTML and send the artboard IDs and revision with each update. Studio rejects stale revisions and local draft conflicts. The bridge reports the result of the write.

Studio keeps HTML as the source of truth. Canvas selection uses the same source elements as Layers. WebKit renders a restricted copy for preview and capture. Studio blocks page scripts and external navigation. The capture uses a separate view so it does not move the user's canvas.

## Consequences
Agents can compare saved designs at different screen sizes without changing the document viewport. They must inspect again after a conflict. An offline preview cannot reproduce a live site that needs scripts or remote assets. FigCraft still handles its native files.

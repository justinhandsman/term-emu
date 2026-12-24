# ADR-013: Optional ABKit browser on macOS

## Status
Accepted

## Date
2026-12-12

## Context
Emu needs to show the same page that agents control. Opening a separate viewer would move that page outside the workspace. Users also need to keep their existing WKWebView sessions.

## Decision
Keep WKWebView as the default. When users select ABKit, Emu starts the installed ABHost and assigns each browser tab a block. Emu displays the block in the browser pane through the macOS Mach channel. The existing agent bridge controls that same block.

## Consequences
Emu can build offline without bundling WebKit or managing engine updates. ABKit stores website data separately from WKWebView and Tern. Users must sign in again when they switch engines for the first time. Design Studio keeps its WKWebView previews.

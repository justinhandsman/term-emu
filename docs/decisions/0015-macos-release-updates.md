# ADR-015: Consent-based GitHub updates for macOS

## Status
Accepted

## Context
TermEmu ships as an ad-hoc signed Apple Silicon DMG on GitHub Releases. Users may have terminals and agents running when a release arrives.

## Decision
Check the latest stable release with GitHub CLI using the user's existing authentication. Prompt before downloading or restarting. Pin the asset ID and SHA-256 from GitHub, then verify the mounted and staged app's identity, version, architecture and signature. Stage beside the running bundle without elevation. A helper waits for normal exit, checks the destination identity, swaps the bundles and attempts rollback on launch failure.

## Consequences
No shared token ships in the app. Automatic updates require GitHub CLI, repository access and a writable installation directory. The release repository is the trust root: the checksum and ad-hoc signature cannot prove publisher identity independently of GitHub. Manual DMG installation remains available.

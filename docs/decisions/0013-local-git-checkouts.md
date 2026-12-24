# ADR-013: Local Git checkouts

## Status
Accepted

## Date
2026-12-12

## Context
A Git worktree starts at a commit and shares branch metadata. An agent often needs the current edits but should not change the original files or index.

## Decision
TermEmu offers both options in the Git panel. On macOS, the checkout engine uses APFS cloning to copy the project and its Git metadata. This avoids a filesystem server and a mount. TermEmu records the initial working files as a Git tree in the copy. Review compares that tree with the current files, even after commits. Apply checks that the files still match the review before it sends the patch to Git in the original folder.

## Consequences
The copy needs a volume that supports cloning. Creation takes time for each directory entry. The original and the copy use separate storage as their files change. The checkout does not restrict what an agent can access. Users must still trust the project and the agent. Git ignores build output during review unless it tracks those files.

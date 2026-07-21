# Project notes — reedline (helix-mode)

## Branches

Two helix lines, deliberately named:

- **`helix-mode`** (this branch) — the from-scratch, hand-written rewrite of
  helix mode as a pure state machine. The destination.
- **`helix-mode-wip`** — the cursor-backend line that actually ships today
  (nushell pins it by branch name; changing that name breaks the build until
  `nushell/Cargo.toml` + `Cargo.lock` and the nixos `flake.lock` follow).

Older branches were consolidated away but are all recoverable as pushed tags:
`git checkout -b <name> archive/<name>`.

## Branch hygiene

Before any branch-deletion sweep, **list open PRs and exclude their head
branches**. `selection-extent` (head of open PR nushell/reedline#1113) was
deleted and restored once already — a stale-looking branch may still back an
open PR.

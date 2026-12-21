# Keep Git observations tied to the selected checkout

**Status** · Verified on macOS ARM64 with Git 2.48.1

**Reviewed** · 2026-12-22

**Area and references** · Git adapter, R13, T02, [architecture](../ARCHITECTURE.md)

## Context and evidence

Linked worktrees share object storage and most refs but carry independent HEAD and index state. Reftable repositories use a different reference backend. Both cases are exercised by the [repository fixtures](../../crates/git/tests/repository.rs).

## Decision and rationale

Git CLI resolves the worktree and common directory and reads NUL-delimited index and worktree records. For the files ref backend, gitoxide reads HEAD and decodes the exact commit. A reftable observation uses Git CLI for HEAD and commit bytes by pinned ID. Storage errors from gitoxide propagate. Trying another backend after a failed read could hide a corrupt object or an inconsistent view.

Inspect re-observes the selected checkout and compares the facts around the read. The result is a drift-checked observation and carries no lock. A local branch mutation refreshes it, pins the intended commit and creates the destination ref only if it is still absent. An external mutation can occur between observations. Re-observe after every attempted mutation.

## Consequences and verification

Run `cargo test -p arlott-git --locked`. Verify detached, unborn, bare, linked, SHA-256 and reftable repositories, missing objects and Git, stale snapshots, nonzero exits, capped output and cancellation of descendant processes. The timeout regression leaves both pipes open until process-group cleanup so a producer cannot race cleanup by exiting after a broken pipe.

## Revisit when

Add authoritative preconditions for later operations that overwrite an existing ref. Re-evaluate the reftable path when gitoxide supports it and its parity fixtures pass. Preserve the separate [shallow-history gate](git-shallow-history.md) when adding range validation.
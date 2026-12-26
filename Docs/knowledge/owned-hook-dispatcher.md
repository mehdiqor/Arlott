# Own only the hook dispatcher Arlott installed

**Status** · Verified locally on Windows x64; T12 partial

**Reviewed** · 2026-12-26

**Area and references** · Git adapter, R10, T12, T13, L04, [hooks design](../HOOKS.md), [requirements](../REQUIREMENTS.md), [implementation backlog](../IMPLEMENTATION-PLAN.md)

## Context

Arlott must chain user and team hooks without deleting another tool's configuration. It also needs repeated installation to be safe and removal after an external edit to preserve the newer state. The legacy L04 failure removed a local `core.hooksPath` that Arlott never installed; see [the predecessor decision](hook-ownership.md).

## Evidence

The [hook fixtures](../../crates/git/tests/hooks.rs) isolate global Git configuration, use disposable repositories with spaces in their paths and invoke real Git. They verify:

- Installation over a custom local hooks directory and over the default hooks directory, including `pre-commit` and `commit-msg` chaining plus preservation of `.sample` and unrelated files.
- One existing hook invocation per Git action before and after installation, and a no-op identical reinstall that leaves the state bytes and hook output unchanged.
- Exact restoration of the prior local value or its absence on removal, including a follow-up uninstall that changes nothing.
- Preservation and `OwnershipConflict` reporting for an external `core.hooksPath` change, a modified wrapper, an extra dispatcher file, a worktree-scope override and a missing state file that still points at Arlott.
- No mutation when Git cannot be started, and pass-through of a blocking hook's stderr and nonzero exit status.

Run `cargo test -p arlott-git --test hooks --all-features --locked`. The implementation is in [the hook adapter](../../crates/git/src/hooks.rs) and exports in [the Git crate](../../crates/git/src/lib.rs).

## Decision and rationale

Keep ownership metadata under the repository's common Git directory at `arlott/hook-installation.json`, outside tracked files, and place dispatcher wrappers in `arlott/hooks`. The state records the dispatcher and chained directories, the previous local `core.hooksPath` value or absence, and a SHA-256 digest for every wrapper. The Git adapter uses `serde`, `serde_json` and `sha2` for this state and digest handling, and the [workspace architecture allowlist](../../scripts/check-architecture.mjs) records those approved registry dependencies.

Install repository-local configuration only. Resolve the currently effective hooks directory through Git so a global or system setting is chained rather than overwritten, record the local value separately, and set local `core.hooksPath` to the absolute dispatcher directory. Generate executable POSIX wrappers for the default hook events plus existing hook files. Each wrapper uses `exec` with the original arguments, inherits standard input and output, exits zero when the original is absent, and single-quotes the recorded path. Write temporary files, synchronize, set executable permissions on Unix and atomically rename. Roll back created files and configuration on a partial failure.

A repeat install verifies the state schema, exact local setting, effective dispatcher path and every recorded file digest before returning `changed: false`. A different local value, a worktree override, a missing or extra dispatcher file or modified wrapper returns `OwnershipConflict` without mutation. Uninstall performs the same verification before deleting anything, then restores only the recorded local value or absence; it never modifies the chained directory or global configuration. Without state, uninstall is a no-op unless the local value points at the Arlott dispatcher, which reports `MissingState` instead of guessing.

## Consequences and verification

Without recorded ownership and live verification, a later user change could be overwritten or an unrelated local hooks path removed. Without effective-path verification, a worktree-scope `core.hooksPath` would silently defeat the local setting. Without atomic writes and rollback, a failed install could leave a partial dispatcher that looks installed.

This is a local T12 foundation and T12 remains open. There is no CLI or workflow wiring, `doctor` diff/repair, existing-manager detection for Husky, Lefthook or pre-commit, or explicit consent flow for global installation. Per-worktree installation is not implemented; an existing worktree-scope override is refused instead. Hook task graphs, normalizing forwarded arguments, pre-push stdin spooling and recursion guards belong to T13. Verification is Windows x64 only, and crash injection between each write and configuration change plus Linux/macOS runs remain pending.

## Revisit when

T11 closes, T13 adds task execution and forwarded-event limits, worktree-scoped or global installation is implemented, or application/CLI integration requires a shared hook-installation service. Update the [hooks index](README.md) and the T12 backlog entry with that evidence.

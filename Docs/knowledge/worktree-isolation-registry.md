# Guard worktree creation and cleanup with a registry and path checks

**Status** · Verified on macOS ARM64, Linux and native Windows x64

**Reviewed** · 2026-12-26

**Area and references** · Git adapter and storage, R14, T14, T15, [workflow isolation](../WORKFLOWS.md), [state management](../STATE-MANAGEMENT.md), [testing](../TESTING.md)

## Context

Linked worktrees share a Git common directory and refs while keeping separate HEAD and index state. Starting an urgent fix from a checkout whose feature worktree is dirty must not move or restage that feature's work. Cleanup must refuse to delete a checkout that has local edits, untracked files, a lock, a different tip or a replaced directory, and a missing directory must not be confused with a removable registration.

## Evidence

The [Git worktree fixtures](../../crates/git/tests/worktree.rs) and [storage registry fixtures](../../crates/storage/tests/worktree.rs) run with disposable repositories and SQLite databases on Windows x64 with Git 2.45.1.windows.1. The Git fixture suite also passes on macOS ARM64 after canonicalizing the temporary fixture root. They cover:

- Read-only open preview validating the destination, branch, occupancy, frozen snapshot and destination free space without creating directories, refs or registrations.
- Preview and confirmed open probing the nearest existing destination ancestor; a `u64::MAX` minimum returns an insufficient-space error with the observed available bytes and leaves directories, refs and the repository snapshot unchanged.
- Opening a hotfix worktree while a sibling feature checkout has staged, unstaged and untracked changes; the feature index, working files and main checkout remain unchanged.
- Rejecting relative paths, paths outside the managed root, parent components, occupied destinations, case-insensitive collisions, Unix symlink components, branches already checked out, existing branches and stale snapshots. A nested destination is created inside a valid root.
- Cleanup preview and removal succeeding only for a clean checkout at its tracked tip. Dirty tracked edits, staged changes, untracked or ignored files, a locked worktree, a drifted HEAD and a replaced directory each return a specific blocker and preserve the directory.
- Deleting a worktree directory leaves a missing-directory blocker; pruning removes the stale registration without deleting any directory.
- Registering repositories idempotently, rejecting a changed identity or reused common directory, rejecting duplicate or misowned worktree records, validating object IDs, compare-and-swap HEAD observations and persistence across database reopen.

The CLI fixtures in [apps/cli/tests/worktree.rs](../../apps/cli/tests/worktree.rs) run the packaged executable against disposable repositories with isolated home and global Git configuration. They verify `worktree open` preview and confirmed creation through non-interactive redirected output, available and required byte reporting, forced `--minimum-free-bytes` rejection without mutation, path and branch validation errors, preservation of a dirty sibling index and files, text-mode path and preview output, `worktree list` JSON/text state, `worktree remove` preview blockers and pinned-head refusal, confirmed clean removal, drift refusal, invalid object ID rejection, `worktree prune` preview and metadata-only pruning with unrelated directory preservation, and JSON result envelopes.

## Decision and rationale

Keep path validation in the Git adapter before any mutation. Require an absolute destination under a real managed root, reject parent or non-normal components, reject symlink components and symlink roots, scan existing entries for case-insensitive collisions and refuse an occupied destination. On Windows, inspect the reparse-point attribute because directory junctions need to be rejected even when they resolve to a directory inside the managed root. The Windows fixture uses a real junction as both the managed root and a destination component and checks that preview and apply leave the target, branch and registrations untouched. Check branch ref syntax, occupancy in the observed worktree list and existing refs before rechecking the frozen snapshot. Create missing parent directories only after validation, run `git worktree add` with hooks disabled and the pinned expected commit, then verify the new checkout and return a refreshed snapshot. Exact caller-supplied root and branch checks stay explicit rather than relying on Git error text.

Probe disk availability before creating directories. Walk from the destination to its nearest existing directory, read available bytes with Unix `statvfs` through the approved `rustix` dependency or Windows `GetDiskFreeSpaceExW`, and compare against the required floor. The default floor is 64 MiB and the CLI exposes `--minimum-free-bytes` for explicit requirements. Preview and confirmed open report available and required bytes in JSON; an insufficient volume returns `worktree.insufficient_space` with exit 6 and both byte counts before any directory or ref exists. This is a headroom floor, not a checkout-size estimate, so a large tree can still exhaust a volume during checkout. The [architecture allowlist](../../scripts/check-architecture.mjs) records `rustix` for `arlott-git`.

Removal uses a separate preview classification computed from a re-inspected snapshot. A checkout is removable only when the registration matches the expected common directory, is not bare or locked, has the tracked HEAD, is clean according to `git status --porcelain=v1 -z --untracked-files=all --ignored=matching --ignore-submodules=none` and still resolves to the same repository. Removal rechecks the snapshot, calls `git worktree remove` without `--force`, then confirms that the directory and registration are gone. Pruning runs `git worktree prune --expire=now` separately so stale metadata can be cleaned without deleting files.

Expose the standalone CLI commands with preview-before-confirm semantics. `worktree open` calls the non-mutating preview first and creates only with `--confirm`; `worktree remove` requires the full expected HEAD object ID from the listing for both preview and confirmation, so a moved checkout is reported as drift rather than silently accepted, and returns exit 6 when blockers remain. `worktree prune` previews prunable registrations and only prunes metadata on confirmation. Text mode prints the opened checkout path for shell consumption.

Store repository and worktree identities in the existing v2 `repositories` and `worktrees` tables. Repository registration is idempotent only for the same clone ID, remote identity and common directory; a reused path under another clone ID fails. Worktree registration rejects duplicate IDs, misowned repositories and reused paths. `update_worktree_head` compare-and-swaps on the previously observed HEAD so a stale observer cannot silently overwrite newer evidence. Application-side ports and records live in [worktree.rs](../../crates/application/src/worktree.rs); the SQLite implementation is in [storage](../../crates/storage/src/lib.rs).

The workflow CLI combines the guarded branch-create and checkout steps into one linked worktree effect. Approval binds a fresh operation attempt to the action, policy, source commit, target branch, destination, managed root and free-space floor. Reusing the original approval reconciles that operation. A new preview can open the same path again after cleanup and branch deletion. The per-user SQLite journal opens only after a start approval. A repository common-directory OS file lock serializes Arlott worktree mutations across checkouts, and the execution coordinator also acquires generation-checked SQLite reservations for the affected repository, ref and worktree.

Git worktree creation installs a temporary Git lock carrying the prepared effect's ownership marker. If the process exits after Git succeeds, the rerun adopts only the same registered checkout at the pinned branch and tip, with the original lock marker and clean status. The SQLite transaction commits the registry row and applied step receipt together. Arlott then releases its own temporary lock. Cleanup uses the registry's pinned HEAD and removes the registry row in the same transaction as the applied receipt. When interrupted after Git removal, it records the effect only after confirming both checkout and Git registration are absent. An inconclusive write retains its prepared intent. Cancellation before a mutation stops it, and an in-flight Git mutation settles before the command exits.

## Consequences and verification

Run:

```text
cargo test -p arlott-git --test worktree --all-features --locked
cargo test -p arlott-storage --test worktree --all-features --locked
cargo test -p arlott --test worktree --all-features --locked
cargo check -p arlott-git --test worktree --all-features --locked --target x86_64-pc-windows-gnu
```

The macOS fixtures cover the standalone guards and the workflow receipt path. The workflow test opens a hotfix through digest approval while a sibling feature checkout is staged and untracked, verifies the registry and journal, and checks that cleanup blocks dirty and locked checkouts, and verifies that a fresh approval can reopen the same path after the former branch is deleted. On Unix, a disposable Git proxy ends the process before and after real worktree mutations. Repeating the approved command creates a single branch, adopts the created checkout, removes the temporary lock and reconciles cleanup without a duplicate write. The workspace formatting check passes after D05 repaired the baseline formatter drift. The [native Windows job](https://github.com/mehdiqor/Arlott/actions/runs/51979286866/job/160711775240) ran four CLI tests, four Git adapter tests and two storage tests successfully. They include insufficient-space rejection, junction rejection and a successful open and removal using a verbatim Windows path. The [Linux job](https://github.com/mehdiqor/Arlott/actions/runs/51979560872/job/160712628324) passed the workspace suite. The macOS workspace passed 109 tests, with two manual tests ignored.

Snapshot worktree paths keep the spelling Git reports. On Windows, a temporary directory inherited through an 8.3 short alias can differ from Git's long path spelling. On macOS, temporary paths under `/var` resolve to `/private/var`. Cleanup compares canonical paths.

On native Windows, Git for Windows rejected verbatim paths in the [preceding CI run](https://github.com/mehdiqor/Arlott/actions/runs/51978641031/job/160709743803). The adapter uses `dunce` to simplify compatible worktree arguments and Git's working directory while retaining the original path for native filesystem checks. The Windows junction fixture also opens and removes a valid checkout via Rust's verbatim path spelling. The workspace test command reports all suites so failures in a separate module do not hide worktree evidence. [D06](../ROADMAP.md#discoveries-and-scope-changes) tracks the hook follow-up.

## Revisit when

T15 now extends workflow execution to commit, sync, finish and conflict recovery using the same common-directory lock, scoped reservation keys and per-effect approval and recovery checks; see [local workflow effects](local-workflow-effects.md). Revisit target-checkout transitions if conflict recovery without a checked-out target is required. Provider identity and remote recovery remain covered by T10 and T11.

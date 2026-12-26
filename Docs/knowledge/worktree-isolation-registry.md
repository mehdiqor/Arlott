# Guard worktree creation and cleanup with a registry and path checks

**Status** · Verified locally on Windows x64 and Git fixtures on macOS ARM64; T14 partial

**Reviewed** · 2026-12-26

**Area and references** · Git adapter and storage, R14, T14, T15, [workflow isolation](../WORKFLOWS.md), [state management](../STATE-MANAGEMENT.md), [testing](../TESTING.md)

## Context

Linked worktrees share a Git common directory and refs while keeping separate HEAD and index state. Starting an urgent fix from a checkout whose feature worktree is dirty must not move or restage that feature's work. Cleanup must refuse to delete a checkout that has local edits, untracked files, a lock, a different tip or a replaced directory, and a missing directory must not be confused with a removable registration.

## Evidence

The [Git worktree fixtures](../../crates/git/tests/worktree.rs) and [storage registry fixtures](../../crates/storage/tests/worktree.rs) run with disposable repositories and SQLite databases on Windows x64 with Git 2.45.1.windows.1. The Git fixture suite also passes on macOS ARM64 after canonicalizing the temporary fixture root. They cover:

- Opening a hotfix worktree while a sibling feature checkout has staged, unstaged and untracked changes; the feature index, working files and main checkout remain unchanged.
- Rejecting relative paths, paths outside the managed root, parent components, occupied destinations, case-insensitive collisions, Unix symlink components, branches already checked out, existing branches and stale snapshots. A nested destination is created inside a valid root.
- Cleanup preview and removal succeeding only for a clean checkout at its tracked tip. Dirty tracked edits, staged changes, untracked or ignored files, a locked worktree, a drifted HEAD and a replaced directory each return a specific blocker and preserve the directory.
- Deleting a worktree directory leaves a missing-directory blocker; pruning removes the stale registration without deleting any directory.
- Registering repositories idempotently, rejecting a changed identity or reused common directory, rejecting duplicate or misowned worktree records, validating object IDs, compare-and-swap HEAD observations and persistence across database reopen.

## Decision and rationale

Keep path validation in the Git adapter before any mutation. Require an absolute destination under a real managed root, reject parent or non-normal components, reject symlink components and symlink roots, scan existing entries for case-insensitive collisions and refuse an occupied destination. Check branch ref syntax, occupancy in the observed worktree list and existing refs before rechecking the frozen snapshot. Create missing parent directories only after validation, run `git worktree add` with hooks disabled and the pinned expected commit, then verify the new checkout and return a refreshed snapshot. Exact caller-supplied root and branch checks stay explicit rather than relying on Git error text.

Removal uses a separate preview classification computed from a re-inspected snapshot. A checkout is removable only when the registration matches the expected common directory, is not bare or locked, has the tracked HEAD, is clean according to `git status --porcelain=v1 -z --untracked-files=all --ignored=matching --ignore-submodules=none` and still resolves to the same repository. Removal rechecks the snapshot, calls `git worktree remove` without `--force`, then confirms that the directory and registration are gone. Pruning runs `git worktree prune --expire=now` separately so stale metadata can be cleaned without deleting files.

Store repository and worktree identities in the existing v2 `repositories` and `worktrees` tables. Repository registration is idempotent only for the same clone ID, remote identity and common directory; a reused path under another clone ID fails. Worktree registration rejects duplicate IDs, misowned repositories and reused paths. `update_worktree_head` compare-and-swaps on the previously observed HEAD so a stale observer cannot silently overwrite newer evidence. Application-side ports and records live in [worktree.rs](../../crates/application/src/worktree.rs); the SQLite implementation is in [storage](../../crates/storage/src/lib.rs).

## Consequences and verification

Run:

```text
cargo test -p arlott-git --test worktree --all-features --locked
cargo test -p arlott-storage --test worktree --all-features --locked
```

Both suites pass locally on Windows x64. Without the snapshot recheck, a branch could be created from a stale revision. Without the dirty/untracked check, `git worktree remove --force` could delete user work, including ignored local files that unforced removal accepts. Without the common-directory and replacement check, removal could delete a directory that was replaced after registration. Without compare-and-swap observations, a delayed process could record stale HEAD evidence.

Snapshot worktree paths keep the spelling Git reports. On Windows, a `TEMP` inherited through an 8.3 short alias can make the fixtures' raw path assertions differ from Git's long path spelling; on macOS, temporary paths under `/var` resolve to `/private/var`. Production cleanup compares canonical paths, and the Git fixture canonicalizes its temporary root so raw path assertions match Git's canonical spelling.

This is a local foundation, so T14 remains partial. The CLI/workflow operation that opens a worktree and records it atomically with approval and shared execution reservations is not wired yet; disk availability checks and a Windows link/junction fixture are also pending. T14 completion waits for T11 closure plus that integration, and T15 remains blocked by T14.

## Revisit when

T11 closes and the first workflow command in T15 integrates open, cleanup and execution reservations. Recheck path validation for configured managed roots, OS links or junctions, disk-space reporting and atomic registry updates alongside Git mutation. Update the [knowledge index](README.md) and task evidence when those checks exist.

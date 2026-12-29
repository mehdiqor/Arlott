# Execute local workflow effects with pinned refs and recoverable conflicts

**Status** · Verified locally on Windows x64 with regression checks on macOS ARM64

**Reviewed** · 2026-12-29

**Area and references** · Git adapter, application and CLI, R02, R09, T11, T15, [workflow model](../WORKFLOWS.md), [state management](../STATE-MANAGEMENT.md), [testing](../TESTING.md)

## Context

A user who approved a local workflow preview needs real Git mutations without silently changing another ref, overwriting unrelated edits, adopting a different merge strategy or retrying a half-finished conflict. Commit, sync and finish span separate checkouts that share one Git common directory; the target branch of a finish or back-merge may itself be checked out in a sibling worktree. A crash or conflict can happen between observation, Git writes and the SQLite receipt.

## Evidence

The real-Git CLI fixtures in [apps/cli/tests/worktree.rs](../../apps/cli/tests/worktree.rs) run with disposable repositories, isolated home and global Git configuration on Windows x64 with Git 2.45.1.windows.1. They prove:

- `workflow commit` previews without creating the state database, preserves unstaged and untracked edits, commits only the staged index, rejects a stale approval with exit 6 and replays without a duplicate commit.
- `workflow sync` applies fast-forward-only, explicit merge-commit, squash and rebase to the current branch, rejects a divergent fast-forward, leaves the source branch and every other ref unchanged and records only the agreed ref change.
- `workflow finish` applies no-fast-forward, squash and rebase to the checked-out target worktree, preserves an untracked target file before refusing to merge, verifies the target commit parents and tree, preserves the source branch and records the operation state.
- Protected targets configured under `workflow.protected` exit 4 with `workflow.protected_target` for commit, sync and finish before any write, and unsupported route or strategy input exits 2 with no state.
- A custom finish route with `merge`, `verify-landing` and `back-merge` stops on a real conflict in a sibling target checkout with exit 6 and `workflow.worktree_conflict`. `MERGE_HEAD` names the prepared target commit, the conflicting checkout stays unresolved, refs do not move on another retry, and only staged manual resolution followed by the same approval produces the merge commit. Tags and worktree registrations remain unchanged.
- Sync conflicts for explicit merge-commit and rebase stop in the current checkout with exit 6, leave the pinned merge or rebase state in place, do not move any ref on an unresolved retry and resume only after staged manual resolution with the same approval. Only the current branch ref changes.

The execution fixtures in [crates/storage/tests/execution.rs](../../crates/storage/tests/execution.rs) prove that operation plans are immutable once stored and that a conflict step reopens once, clearing conflict evidence while keeping the other applied steps. `cargo test -p arlott --test worktree --all-features --locked` and `cargo test -p arlott-storage --test execution --all-features --locked` pass locally. Hosted Linux/macOS and full workspace runs are still pending for this change.

### Approval and checkout regressions

On macOS ARM64 the earlier CLI accepted a restaged replacement under the same approval, consumed an unrelated resolved cherry-pick, moved a same-tip sibling under `rebase.updateRefs=true` and overwrote an ignored file during sync. The [worktree regressions](../../apps/cli/tests/worktree.rs) exercise these cases with disposable repositories. Run `cargo test --locked -p arlott --test worktree` and expect all eleven cases to pass.

Bind the digest of the NUL-delimited index entries to the attempt before preview. This includes modes, stages, object IDs and paths without writing a tree during preview. Recheck at preparation and compare the tree again before committing. A saved receipt remains replayable. An older unprepared commit without an index digest needs a fresh preview.

Reject foreign sequencer state, disable automatic updates to other refs, tell Git merges to preserve ignored files and check upstream tree collisions before sync and rebase. Git status alone omits ignored paths. The checks cannot exclude an external process racing the final Git command.

## Decision and rationale

Implement the local adapters in [crates/git/src/workflow_effect.rs](../../crates/git/src/workflow_effect.rs) behind the existing `LocalEffects` port. Supported effects are `commit`, `sync`, `merge` (finish), `verify-landing` and `back-merge`. Tags, branch checkout, cherry-pick and remote effects stay unsupported and fail instead of pretending to succeed.

Compile `workflow.protected` into the domain graph and reject protected targets while planning commit, sync and local finish. A saved operation plan is revalidated on every approval replay against the current repository common directory, worktree, policy digest and protected graph, so moving after preview to another checkout, repository, policy or protected target fails before execution. Execution intents also bind the operation, step, effect key, strategy, message, protected flag and expected before/after revisions.

Each strategy maps to one Git operation:

- Commit runs `git commit --no-verify` with the saved message after observing the staged tree. Unstaged and untracked files are preserved. Existing active merge/rebase/index-conflict state blocks the step.
- Sync requires the current branch to be clean and not protected. Fast-forward uses `merge --ff-only` after an ancestry precheck; merge-commit/no-fast-forward use `merge --no-ff`; squash uses `merge --squash` then commit; rebase runs `git rebase` onto the pinned source. The source ref stays pinned.
- Finish and back-merge use the pinned target and post-finish source. Fast-forward and squash use pure `merge-tree`/`commit-tree` plus conditional `update-ref --no-deref`; when the target is checked out in another worktree, a crash-safe `read-tree -m -u` transition and conditional ref update are used and a pending half-transition is recovered only when the worktree and index exactly match the intended tree with no untracked files. Merge-commit and no-fast-forward run a real `git merge --no-ff` in the target checkout so a conflict leaves `MERGE_HEAD` and conflicted index entries for manual resolution. Rebase replays the source onto the pinned target tip and then updates the target.
- A back-merge targets the integration or configured follow-up branch using the post-finish target tip, never rebase; planning rejects a rebase strategy on a route that contains a back-merge step. Its `intended_after` is read from the repository after the merge step rather than from the pre-finish pins.

Observe before apply and recheck the intent every time. A merge or rebase completion is adopted only when its parents or rebased commit match the pinned revision and tree/message rules. An active rebase is continued only when `head-name`, `onto` and `orig-head` match the prepared branch and pins; an active merge is finalized or observed only when `MERGE_HEAD` names the pinned source, unresolved index entries are gone and the target checkout is otherwise clean. Sync resume applies the same `MERGE_HEAD` check before committing a merge. Unrelated active operations, dirty checkouts, untracked files and conflicting expected revisions stop with conflict rather than being overwritten.

Persist the serialized execution plan in schema version 3 table `operation_plans` so replay uses the exact approved plan instead of recomputing one from changed repository facts. A conflict step can be reopened to pending once its operation is still `ConflictDetected`; the same approval then observes whether the manual resolution is complete and applies only matching writes. Running the same approval after completion returns the original receipt. Preview never opens or writes the state database.

## Consequences and verification

Without pinned expected refs and post-write adoption, a rerun after a crash could create a second merge commit or overwrite a branch advanced by another checkout. Without the `MERGE_HEAD`/rebase state checks, a retry could finalize an unrelated user merge or continue the wrong rebase. Without the conditional ref update and read-tree recovery, a target checkout could be left with files from a transitioned ref while the branch still names the old tip. Without staged-only commit and dirty target guards, unrelated user edits could be committed or overwritten.

The local evidence is Windows x64 only. For merge-commit/no-fast-forward finish or back-merge, a target that is not checked out anywhere has no worktree for conflict files: a clean merge uses `merge-tree`/`commit-tree` and a conditional ref update, while a conflicting merge returns conflict without creating a resolvable `MERGE_HEAD`; check out the target branch in a worktree and repeat the same approval to run the real conflicted merge and resolve it there. Sync and rebase conflicts occur in the current checkout for the same reason and resume only after staged manual resolution. Remote tags, provider review effects, checkout/cherry-pick adapters and cross-platform CI evidence remain outside this task.

Run:

```text
cargo test -p arlott --test worktree --all-features --locked
cargo test -p arlott-storage --test execution --all-features --locked
cargo check --workspace --all-features --locked
cargo fmt --all -- --check
```

## Revisit when

T18/T19–T24 add remote review and landing effects, T23 adds remote checkpoints, or a later task adds tag, checkout or cherry-pick local adapters. Revisit the non-checked-out target conflict behavior if users need conflict recovery without checking out the target, and rerun the fixtures on Linux and macOS before release qualification. Update the [knowledge index](README.md) and the T11/T15 backlog entries when those checks exist.

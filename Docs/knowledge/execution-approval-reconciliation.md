# Bind consent and reconcile local effects after interruption

**Status** · Verified locally on Windows x64

**Reviewed** · 2026-12-26

**Area and references** · Application and storage, R09, T11, T10, T15, [state management](../STATE-MANAGEMENT.md), [architecture](../ARCHITECTURE.md), [security](../SECURITY.md)

## Context

A local write can be interrupted before the effect happens, after the effect happens but before its receipt is recorded, or after a user changes the same file. A resumed process must not duplicate an effect, overwrite user edits, or treat an unavailable observation as proof that nothing happened. Reviewers also need one preview that cannot create operation state, and consent must stop matching when the plan, policy, worktree or expected refs change.

## Evidence

The [execution fixtures](../../crates/storage/tests/execution.rs) use a disposable SQLite journal and filesystem effect adapter. They cover:

- A pure `preview` and an unchanged checkout before approval.
- Safe mode waiting once for plan consent; interactive mode pausing between steps; automated mode failing without a target-and-operation grant and running only with a matching grant.
- Stale or wrong-kind approval, missing automated authorization and a changed plan rejected before any write.
- Child-process exits before and after a local write. The rerun creates the file once, records `applied`, and leaves one line in the write log.
- A user edit made after interruption preserved as a conflict instead of overwritten.
- An unavailable observation recorded as `failed`, followed by a rerun that stops with `StepFailed` rather than retrying the write.
- Cancellation before the initial transition (no operation row is created) and between interactive steps (`aborted`).
- Resource reservations acquired in sorted order, released when a later lock fails, renewed by the same owner with a new generation, and taken over after lease expiry. Two concurrent connections produce exactly one lock winner.

Run `cargo test -p arlott-storage --test execution --locked`. The implementation is in [the execution coordinator](../../crates/application/src/execution.rs), [execution modes](../../crates/domain/src/execution.rs) and [the storage adapter](../../crates/storage/src/lib.rs).

## Decision and rationale

Keep preview as a pure projection of an immutable `ExecutionPlan`. Derive a plan digest from the action, target, worktree, policy, expected refs and ordered step metadata, then derive a binding digest that also includes the operation and repository IDs. Plan consent, per-step consent and automated grants are separate types; using the wrong kind is an error, while a missing or stale approval returns `NeedsApproval` without a write. The application core never prompts. A noninteractive caller must treat `NeedsApproval` as blocked, and automated mode returns `MissingAuthorization` without an external grant.

Persist a stable step row and its effect key before any write. `prepare_step` stores the intent and previous/desired content hashes in the same SQLite transaction as the `pending` to `prepared` transition. On every run, observe first. Adopt a matching desired state, treat the expected previous state as absent, and stop on any other state. Only apply after observing absence; record `applied`, `conflict` or `failed` with evidence. This makes a crash after the write recoverable by adoption and a crash before the write recoverable by a single retry.

Reserve affected refs, worktree and remote resources in sorted order through an immediate SQLite transaction. A live lease held by another owner fails with `Locked`; an expired lease may be taken over with an incremented generation, and release checks both owner and generation. Release partial acquisitions if a later resource is busy. Do not hold reservations while waiting for interactive approval.

## Consequences and verification

Without intent persistence before the write, a crash after `apply` would make the next run indistinguishable from a fresh step. Without observation-before-retry, a completed write could be duplicated. Without hash comparison, a user edit could be overwritten. Without generation-checked release, an expired worker could release a new owner's lock. Without a separate automated grant, an approval prompt or broad flag could authorize unattended changes.

This is a local foundation, so T11 remains partial. T15 added the local Git commit, sync, finish and back-merge adapters, immutable operation plans and conflict-step reopening covered in [local workflow effects](local-workflow-effects.md). Provider effect adapters, CLI `--dry-run`/`--mode` wiring, noninteractive exit mapping and remote reconciliation still need the remote identity/checkpoint contract blocked on T04 and T10. The current evidence is Windows x64 only.

[D04](../ROADMAP.md#discoveries-and-scope-changes) split the local T11 checkpoint from the completion gate. The verified approval, journal, reservation and recovery foundation allowed T14 to integrate worktree effects and T15 to deliver the local commit, sync, finish and back-merge routes with conflict recovery. T11 completion still requires T10's remote identity and checkpoint contract. The [worktree fixture](../../apps/cli/tests/worktree.rs) interrupts the process before and after real Git writes and replays the original approval while preserving dirty work in another checkout; the same fixture now covers local workflow effects and back-merge conflict resolution.

## Revisit when

T10 and T04 confirm remote identity and checkpoint claims, provider effects join the local adapters, or Linux and macOS qualification runs. Recheck whether a failed or conflict step needs a separate explicit reconciliation operation, whether reservations also need an OS-level lock across processes, and how long lease renewal and heartbeats should run during remote waits. Update the [knowledge index](README.md) and the T11 backlog entry when those checks exist.
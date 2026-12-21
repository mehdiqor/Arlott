# Architecture and ownership

A Rust modular monolith powers CLI, TUI, automation and a separately packaged Tauri Desktop. A separate plugin process isolates extension failures. No resident daemon is required.

```text
Desktop / CLI / TUI / CI / hook entry point
          ↓ input models
Application handlers → domain rules and workflow planner
          ↓ ports
gitoxide + Git CLI | provider clients | SQLite | config readers | plugin host | files
```

Arrows show runtime calls. At compile time the adapters depend inward on port definitions. Only the composition root selects implementations. Domain accepts immutable facts, never shell output, environment variables, clocks or provider DTOs.

## Contracts to prove first

| Owner | Contract | Response |
|---|---|---|
| Configuration | Resolve(location, trustedBaseline, overrides) | effective settings, source map, policy digest, diagnostics |
| Git | Inspect(repository, worktree, refs) | object IDs, symbolic head state, index state, worktrees, remote identity |
| Validation | Evaluate(facts, rules, context) | ordered findings with rule ID, severity, location, remedy |
| Workflow | Plan(intent, snapshot, policy) | ordered steps, dependencies, expected refs, write set, risks, compensation |
| Execution | Apply(planId, approvals, cancellation) | operation ID, completed effects, next action |
| Provider | GetReview(repository, reviewId, expectedHead) | normalized review, capabilities, required checks and unknowns |
| Persistence | Append(operationId, expectedRevision, event) | new revision or concurrency conflict |
| Recovery | Reconcile(journal, observedFacts) | completed, ready, blocked or ambiguous per step |

Every side effect has a stable operation and step ID. Read the expected state, authorize it, record intent, apply once, observe the result and checkpoint. Reconcile after an uncertain write. Never retry a merge or publish solely because a request timed out.

## Feature finish walkthrough

1. Resolve the current worktree, configured upstream and trusted policy. Detect detached HEAD, missing base, active conflict and insufficient history separately.
2. Resolve immutable base and head IDs. Validate the branch, outgoing commits and configured review target. Distinguish invalid from unavailable.
3. Render the same plan in each interface. Bind consent to the digest of the plan, policy, worktree and expected revisions.
4. Lock the affected resources in stable order. Re-read preconditions. On drift discard consent and replan. Hold no local lock while waiting for review.
5. Push only the intended ref, then create or find the matching review. Persist its identity and return a pending result. On resume follow [State management](STATE-MANAGEMENT.md).
6. Verify the merged revision before cleanup. A cleanup failure leaves a completed merge with a pending cleanup step.

## Git adapter

Use argument arrays, explicit working directory, validated refs and end-of-options delimiters where supported. Drain stdout and stderr asynchronously with cancellation, output limits and process-tree cleanup. Preserve raw message boundaries. Prefer porcelain and NUL-delimited paths, batch object reads and exact object IDs. Interpret exit codes per operation. Capture Git capability probes in doctor.

Keep discovery, refs, history, merge, worktree and transport behind focused ports. Use Git authentication helpers for Git transport. API credentials are separate. Avoid parsing translated progress text. Never assume origin, a fixed object ID length or a physical .git directory.

## Hybrid Git contract

Use [gitoxide via gix](https://docs.rs/gix/latest/gix/) for supported object, ancestry and ref reads. Compare results with Git CLI fixtures before enabling a read path. Unsupported capabilities use Git CLI with identical pinned revisions. A corrupt object, authorization failure or changed snapshot must surface as an error. Never hide a failed check by switching backends. Benchmark status, blame and diff before choosing their fast paths.

All mutations, signing, transport, LFS, submodules and worktree changes go through Git CLI. Invalidate affected snapshots after attempted mutations and external changes. Re-read authoritative refs before applying any plan. See [Desktop](DESKTOP.md) and [Graph](GIT-GRAPH.md).

## Domain constraints

Use private Rust fields and validated associated factory functions for entities. Keep invariants in domain types and request validation at application boundaries. Use typed results, stable error keys, centralized translations and notification templates. Keep entity projections in their owning modules. Async handlers await their work. Dispatch transient domain events through in-process channels. Durable execution history is independent of event delivery.
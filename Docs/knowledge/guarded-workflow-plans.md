# Pin a guarded plan to observed refs and roles

**Status** · Verified on macOS ARM64

**Reviewed** · 2026-12-22

**Area and references** · R02, T08, T11, [workflow model](../WORKFLOWS.md), [plan contract](../ARCHITECTURE.md)

## Context and evidence

The same action can target development under Classic and the primary branch under a single-branch profile. A priority conflict can also make one branch match multiple custom roles. [Executable fixtures](../../apps/cli/tests/read_only.rs) use real renamed branches and snapshot accepted and rejected routes.

## Decision and rationale

Compile defaults and custom roles into the same typed graph. An overlapping matcher needs distinct priority. Resolve the selected role from the highest-priority match. Refuse ambiguous destinations and multiple active release branches for a Classic hotfix. Read the local refs to pin the selected source, target and follow-up. Represent a new branch target with an absent expected ref.

A plan records future effect guards and dependencies, the intended write set and the current policy digest. Review approval belongs to the landing phase of a protected route. Verified landing belongs before a tag or follow-up integration. The plan remains a read-only observation. Execution must refresh the observed conditions and obtain authorization.

## Consequences and verification

Run `cargo test --workspace --all-features --locked`. Confirm the four built-in presets and a prioritized custom route, explicit trunk commit enablement, a distinct release target for a hotfix and byte-for-byte repository preservation while planning.

## Revisit when

T15 now consumes these plans for local commit, sync, finish and back-merge effects with protected-target checks, selected strategies and post-finish pins; see [local workflow effects](local-workflow-effects.md). Refresh guards and conditional compensation still need provider changes and user-edited targets after interrupts.
# Verify architecture boundaries with Cargo metadata

**Status** · Verified

**Reviewed** · 2026-12-21

**Area and references** · Workspace, R17, T01 · [Acceptance criteria](../REQUIREMENTS.md) · [Implementation plan](../IMPLEMENTATION-PLAN.md)

## Context

Cargo can compile a dependency that points out of its architectural layer. Optional and platform-specific dependencies can also be absent from an ordinary local build.

## Evidence

[Cargo metadata](https://doc.rust-lang.org/cargo/commands/cargo-metadata.html) exposes resolved dependency IDs and includes all platforms when no platform filter is supplied. The [regression test](../../scripts/architecture.test.mjs) creates a disposable workspace and checks that an aliased, optional Windows-only adapter dependency produces a diagnostic and exit code 1.

## Decision and rationale

[Workspace CI](../../.github/workflows/ci.yml) runs the [architecture check](../../scripts/check-architecture.mjs) against locked metadata with all features enabled. The allowlist identifies workspace packages by manifest path and approved crates.io packages by source and name. Domain uses the approved regular-expression library for pure message rules. Application depends on Domain types. Newly added workspace members require a policy entry. A normal build alone cannot enforce these boundaries.

## Consequences and verification

Run `node scripts/check-architecture.mjs` and `node --test scripts/architecture.test.mjs` from the repository root. The current workspace passes. The synthetic dependency is rejected by the same command that runs in CI. [Workspace CI](https://github.com/mehdiqor/Arlott/actions/runs/50813612915) passed both checks on Linux, Windows and macOS for `e7c27ed`.

## Revisit when

Review dependency rules as adapters or composition roots join the workspace. Add explicit checks that prevent CLI or TUI features from pulling in Desktop before landing those dependencies.
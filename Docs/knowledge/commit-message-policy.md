# Evaluate breaking syntax and required scope independently

**Status** · Verified on macOS ARM64

**Reviewed** · 2026-12-22

**Area and references** · R05, T06, L05, [commit policy](../CONFIGURATION.md), [workflow rules](../WORKFLOWS.md)

## Context and evidence

The predecessor coupled a mandatory scope and two breaking markers to a fixed vocabulary. [L05](../LEGACY-ANALYSIS.md) records the resulting constraints. The [domain fixtures](../../crates/domain/src/commit/mod.rs) exercise independent breaking forms, configurable scopes and issue references.

## Decision and rationale

Keep the header marker and breaking trailer as distinct parsed facts. Either marks a Conventional Commit as breaking by default. A project can require both forms for breaking commits independently of whether it requires a scope. Reuse the same domain checks for a file and for a template. Keep empty messages distinguishable for history traversal and preserve the order of trailer continuations.

Scope inference is optional. It uses only staged paths and yields a directory when all paths share the same top-level component. The preview has no Git mutation route. Angular-style and Gitmoji presets add their own checks while project vocabularies remain configurable.

## Consequences and verification

Run `cargo test --workspace --all-features --locked`. Confirm a marker-only message and a trailer-only message pass the default rules. Strict mode must reject a one-form breaking change. Verify that rendering an inferred scope preserves the fixture index and HEAD byte for byte. In a terminal, run `arlott commit --preview` and enter a type, scope and subject to exercise the wizard.

## Revisit when

Attach the same finding IDs to pinned revisions in T07 and reuse the parser for release classification. Add repository comment handling at the commit hook boundary and enforce content-based trust before any actual commit writing.
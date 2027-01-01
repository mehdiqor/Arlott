# Compute dependent bumps from pinned version files

**Status** · Verified on macOS ARM64 with Git 2.48.1

**Reviewed** · 2026-12-22

**Area and references** · R08, T26, T27, [monorepo planning](../RELEASE.md#monorepo-planning)

## Context and evidence

A working-tree version edit can disagree with the revision under review. The [monorepo fixtures](../../apps/cli/tests/read_only.rs) leave a modified version file in place while planning from tagged, pinned repository objects. They also reproduce a shared library's out-of-range dependents and a cycle across two projects.

## Decision and rationale

Read configured manifests from the pinned head and match reachable tags by each project's namespace. Validate the pinned manifest version against its baseline tag before computing changes. Map a changed file to its deepest configured root and report unmatched files. Both sides of a move appear in the changed path set.

Compute direct, shared-group and dependent bumps until no bump increases. Order publication by the dependency graph. Preserve range source locations and only suggest replacements for formats the adapter can interpret. The configured version file can seed a project with no prior tag.

## Verification and revisit

Run `cargo test --workspace --all-features --locked`. Independent, grouped and fixed modes must produce the fixture's expected versions and dependency order. A cyclic graph must report its project path. Compare the worktree bytes and refs before and after the preview. T27 applies guarded byte-preserving edits from these locations; see [transactional manifest edits](transactional-manifest-edits.md).
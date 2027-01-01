# Apply manifest edits as guarded byte patches

**Status** · Verified on macOS ARM64

**Reviewed** · 2027-01-01

**Area and references** · R08, T27, D14, D15, [monorepo planning](../RELEASE.md#monorepo-planning), [pinned dependencies](pinned-monorepo-dependencies.md)

## Context

A monorepo release plan can compute project version bumps and dependency range updates, but applying them must not rewrite whole files, overwrite user edits or leave a partial set of manifests behind. Lockfile tools cannot run until content-bound trust and explicit permission exist (T16), so dependency-range edits near an existing lockfile must be blocked rather than silently leaving it stale.

## Evidence

The manifests crate fixtures cover byte-preserving edits and golden diffs for Node, Cargo, Python, .NET project XML and generic JSON/TOML. Git fixtures cover atomic replacement, permission preservation, conflict refusal and selective rollback. Executable CLI fixtures cover preview, digest approval, replay, dirty manifests, lockfile blocking and rollback through the execution journal.

- `cargo test -p arlott-manifests --test edit --locked` passed 12 tests on macOS ARM64.
- `cargo test -p arlott-git --test manifest_effect --locked` passed 8 tests on macOS ARM64.
- `cargo test -p arlott --test release_edit --locked` passed 7 tests on macOS ARM64.
- `cargo test --workspace --all-features --locked --no-fail-fast`, strict Clippy, `cargo fmt --all -- --check` and `node scripts/check-architecture.mjs` passed on macOS ARM64.

## Decision and rationale

Read the approved manifest bytes from the pinned head and require the working-tree manifest to match them; dirty or changed manifests conflict before preview and again at write time. Locate exact spans per adapter: a duplicate-aware JSON scanner, immutable `toml_edit` documents for TOML, and `roxmltree` ranges for project XML. Replace only those byte spans so untouched bytes, whitespace, comments and line endings survive. Python dependency edits replace only the requirement inside the string and reject URLs and environment markers. Unsupported constraints, ambiguous keys, duplicate versions and unrepresentable entries reject the whole plan.

Render unified diffs with three context lines and a bounded LCS fallback so large manifests cannot allocate unbounded memory. Preserve the complete file diff, changelog and lockfile implications in preview output.

Bind one `release.edit` execution plan per preview with one `edit-manifest` step per path in sorted order. Guards pin the path and before/after hashes; the binding digest includes the repository, policy, pinned head, worktree, file hashes and random preview attempt. Applying an approval reuses the stored immutable operation plan when present, recomputes patches and guards from pinned bytes, and returns a completed operation receipt without rewriting files. A failed or conflicted operation requires a fresh preview.

Resolve lockfiles at the manifest directory and its nearest ancestors for Node, Cargo, Python and .NET. An existing lockfile affected by any dependency-range edit is `required` and blocks with `release.lockfile_required` because lockfile execution needs T16 trust; version-only edits do not require one. Apply rechecks lockfile presence so a lockfile created after preview still blocks.

Stage replacements in the manifest directory, sync and preserve existing file modes, verify the expected original hash before persisting, then reread and require the intended hash. Record applied steps in the execution journal. A later failure restores only files that still match the exact tool-written bytes; files with later user edits are preserved and reported. An unconfirmed post-write read pauses the operation for inspection.

Edit adapters currently match the four read families plus generic JSON/TOML with explicit `versionKey`. The remaining [edit contract](../RELEASE.md#edit-contract) adapters are proposed in [D15](../ROADMAP.md#discoveries-and-scope-changes).

## Consequences and verification

Skipping the lockfile check can publish a manifest whose lockfile still pins an excluded dependency. Decoding and re-encoding a manifest instead of replacing byte spans changes formatting and breaks R08. `toml_edit::DocumentMut` calls `despan()` and drops source ranges, so edit adapters must keep the immutable parsed document. Replaying a completed approval must not write files, and a rollback must never overwrite a user edit made after the tool write.

## Revisit when

T16 content trust enables lockfile tool execution, D15 adds remaining format adapters, or T28 coordinates release commits, tags and return merges over these manifest edits. Update the [knowledge index](README.md) and [roadmap](../ROADMAP.md).

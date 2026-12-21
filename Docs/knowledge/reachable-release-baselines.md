# Select a baseline from reachable tags by precedence

**Status** · Verified on macOS ARM64 with Git 2.48.1

**Reviewed** · 2026-12-22

**Area and references** · R07, T25, [release planning](../RELEASE.md)

## Context and evidence

A numerically larger tag may be on an unrelated branch or in a different project namespace. A newer annotated tag can also wrap a commit, which has a different object ID. The [release fixtures](../../apps/cli/tests/read_only.rs) build independent histories and compare the selected tag object and peeled commit.

## Decision and rationale

Pin the head before listing reachable tags. Filter by prefix, maintenance line and selected channel. Compare version precedence independently of tag creation dates and SemVer build metadata. Equal precedence in the selected baseline set requires disambiguation. Stable previews exclude prerelease baselines. A prerelease channel computes its core version against the stable baseline and continues the selected channel's numeric counter when the core is unchanged.

Read the exact commit range and apply the existing message policy. Preview a calendar counter or explicit manual version by verifying it increases over the selected baseline. Check proposed tag absence across the repository and re-observe the reachable tag evidence before returning the plan.

## Verification and revisit

Run `cargo test -p arlott --test read_only release_ --locked`. Verify the baseline object and commit IDs, channel order, maintenance lines, calendar counter, existing tag collision and unchanged refs. Recheck tag absence at execution and attach provider landing and signature evidence when T28 implements release writes.
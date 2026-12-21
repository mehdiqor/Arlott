# Require an explicit source branch on detached HEAD

**Status** · Verified

**Reviewed** · 2026-12-22

**Area and references** · CLI, R01, R12, T03, [L01 and L02](../LEGACY-ANALYSIS.md)

## Context

A CI runner may check out a commit directly or synthesize a merge commit. A checkout in this state has no authoritative current branch for a naming check. The legacy command could return success without evaluating a branch.

## Evidence and decision

[The executable fixtures](../../apps/cli/tests/read_only.rs) exercise the CLI with detached HEAD, no repository, Git absent from PATH and an explicit branch argument. A CI job selects its trusted source branch and passes it as `arlott validate branch NAME`. The application checks that name directly with a pure domain rule. Without an argument the command requires a branch from repository inspection. Missing context exits 2 with guidance and missing Git exits 3. A rule violation exits 1 and retains the finding in JSON.

## Verification and revisit

Run `cargo test -p arlott --test read_only --locked`. Check that text and JSON agree and that diagnostic failures yield no success result. Revisit on provider event translation or when the configured workflows supply branch naming policy.
# Verification plan for Arlott 1.0

Prove that a failed check cannot look successful, a cancelled operation preserves user work and a retry cannot duplicate a published result. This is a proposed test plan. Only the observations marked reproduced in [Legacy analysis](LEGACY-ANALYSIS.md) have been exercised against the predecessor.

## Regression contract

Run these scenarios through the packaged executable. Capture exit status, stdout, stderr and repository state. Use an isolated home, private Git configuration, temporary repository, synthetic identities and a local bare remote. Disable system configuration and inherited credentials. Run history checks with full object IDs.

| Evidence | Acceptance case | Required result |
|---|---|---|
| L01 | Run `arlott valdiate branch`, an unknown flag and explicit help separately. | Usage errors exit 2 with a correction. Help exits 0 without touching Git. |
| L02 | Run `arlott validate branch` outside Git, on detached HEAD and with a trusted CI source branch supplied. Remove Git from PATH in another run. | Missing context gives an actionable nonzero result. A supplied branch is actually evaluated. Missing Git exits 3. |
| L03 | Run `arlott validate history --base X --head Y` against an empty message alone, between valid messages and at either end. Repeat with CRLF, Unicode and multiline bodies. | With the message rule enabled each empty message produces exit 1 and a finding identifying its commit. A genuinely empty range has a distinct result. |
| L04 | Install twice with existing hooks, run a real commit and uninstall twice. Repeat after changing the path externally and with no installation ever made. | Existing hooks run exactly once when chained. Restore the original setting only while owned. Preserve unrelated paths, file contents, executable modes and global settings. |
| L05 | Run the same change under classic and single-branch profiles with renamed branches and remote. Vary scope and breaking rules independently. | Only configured branches are required. Diagnostics cite the selected rule. No hidden exemptions or implicit second integration branch. |
| L06 | Ignore branch naming locally and submit an invalid target and subject. Repeat in CI with a proposed policy change in the source branch. | Mandatory checks still fail. Trusted policy determines CI exceptions and the report identifies applied exceptions. |
| L07 | Repeat one push event on full and shallow clones with an invalid parent. Include zero, missing and unreachable previous revisions. | Complete the required range with permitted fetching or return an explicit incomplete result with recovery steps. No false pass. Offline mode makes no network call. |
| L08 | Use the divergent graph from the analysis, then a graph with a shared base only. Test an incoming-change restriction separately from target-only validation. | Flag prohibited reachable commits by ID. Shared ancestry alone never proves a violation. Ambiguous provenance is reported honestly. |

## Acceptance suites

Each suite maps to the [requirements](REQUIREMENTS.md). Keep expected results independent of implementation code. Compare Git refs and object IDs, index entries, working file hashes, untracked files, worktree registrations and relevant configuration before and after mutations.

| Suite | Scenarios and assertions |
|---|---|
| R01, R03, R13, R17 | Run pure checks without a repo, network or initialized database. Compare YAML and JSON plans, reject unknown keys with location, check schema completion. Enforce module dependencies at build time. Exercise backend cancellation, large output on both streams, paths with spaces and Unicode. |
| R02, R14 | Exercise a feature and urgent fix in every profile, including custom edges. Cover release and maintenance paths where defined. Test a dirty sibling checkout, branch already in use, untracked files, occupied destination and a conflict during back-merge. Verify intended refs, tags and cleanup boundaries. |
| R04, R15 | Replay sanitized provider fixtures on every change. In each provider sandbox create a review, request changes, replace the head, reject stale approval, observe checks, approve, merge and verify the actual result. Exercise fork permissions, pending checks, revoked access, rate limits and lost responses. Unknown mandatory checks block completion. |
| R05, R10, R11 | Build independent Rust WASM and native process plugins. Compare rule IDs across CLI, hook and CI. Exercise staged paths with spaces, filters, sequential dependencies, parallel failure, timeouts and cancellation. Change a trusted script or plugin and prove its sentinel file is never written. Run hooks independently of workflow setup. |
| R06 | Install, upgrade, execute and remove each [distribution](DISTRIBUTION.md) in a clean environment. Check Cargo installation and standalone executable resolution, native SQLite, independent plugins, checksums and a corrupted download. Standalone checks run without .NET installed. |
| R07, R08 | Use a shared library, two consumers and an unrelated package. Verify version calculations, constraints, tags, notes and byte-level diffs. Cover prereleases, cycles, ambiguous edits, partial publication and reruns. For previewed manifest edits compare golden unified diffs, untouched bytes and line endings across supported adapters, stale or dirty manifest conflicts, lockfile blocking and late-created lockfiles, completed replay and rollback after a later step fails. Compare registry contents with the planned package hashes. |
| R09, R12 | Replay the same feature through CLI, a pseudo-terminal and automation. Compare plans and resulting refs. Cancel before approval, pause between steps and redirect output. Assert no prompts in automation, no escape sequences in redirected output and machine-readable output free of progress text. |
| R16 | Interrupt a write after remote success and before the local checkpoint. Resume in a fresh clone with separate credentials. Reconcile remote evidence once. Verify local paths, private approvals, credentials and unpublished edits never migrate. Race two resumptions and require a single remote effect. |

Exercise every proposed process outcome with deterministic fixtures. Success returns 0, rule failure 1, usage or configuration error 2, dependency failure 3, blocked action 4, pending work 5, conflict 6, unexpected failure 7 and cancellation 130. Assert the machine-readable result agrees with the exit status. Check redaction on failure as well as success.

## Desktop and graph

R18 and R19 require the [Desktop journeys](DESKTOP.md) and [Graph fixtures](GIT-GRAPH.md). Run parity tests against Git CLI and gitoxide with both complete and shallow histories. Exercise forced Canvas rendering and context loss across native WebViews.

## Optional AI

R20 requires the [AI acceptance gates](AI.md) across all ten scenarios. Compare the same effective route in CLI, TUI and Desktop across two repositories. Enforce local-only rules even when global review defaults to cloud. Assert zero outbound traffic on denied routes. Keep real cloud requests out of ordinary pull-request jobs. Use synthetic data for authorized adapter qualification.

## CI matrix

| Trigger | Environments | Required evidence |
|---|---|---|
| Every pull request | Windows x64, Linux glibc x64 and macOS ARM64 with Rust, frontend tools and Git | Build, architecture, rule tests, L01–L08, real Git, local hooks, provider fixtures, CLI and terminal smoke tests. Untrusted jobs receive no publishing or provider credentials. |
| Scheduled and before release | Minimum supported and current tested Git versions, all three operating systems | Full workflow graphs, history depth, long paths, line endings, concurrent sessions, fault injection, fresh-clone recovery and plugin compatibility. Pin exact versions in results. |
| Trusted integration runs | Dedicated GitHub, GitLab, Azure DevOps and Bitbucket sandbox repositories | One complete review lifecycle per supported edition and merge strategy. Record required permissions, capabilities, resulting revision and cleanup. Use only disposable refs. |
| Release candidate | Windows, macOS and Linux glibc on x64 and ARM64, plus every channel on its advertised platforms | Execute actual artifacts on target systems, verify signatures and installation lifecycle, run recovery and hook trust smoke tests. Cross-compilation alone is insufficient. |

Before freezing contracts, demonstrate a clean-clone recovery and a changed script blocked before execution. Before release, attach a matrix keyed by requirement, artifact digest, OS, architecture, Git version, provider edition and result. Keep sanitized failure traces and fixture seeds. A skipped mandatory scenario, unavailable runner or missing permission stays unresolved until verified. A retry must retain the original failure record.
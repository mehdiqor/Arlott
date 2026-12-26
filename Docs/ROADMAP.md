# Arlott 1.0 · Live roadmap

[Implementation tasks](IMPLEMENTATION-PLAN.md) · [Acceptance criteria](REQUIREMENTS.md) · [Knowledge base](knowledge/README.md) · [Maintenance rules](../AGENTS.md)

## Current handoff

| Measure | Current state |
|---|---|
| Stage | M3 trust foundations and parallel release planning. |
| Implementation | **13 / 41** tasks verified · **0 / 20** features accepted |
| Active development | T04, T10, T11, T12 and T14 partial. T14 / R14 now has Windows junction guards and a cross-checked regression fixture. Windows Cargo preflight advanced in T04. Worktree opening, cleanup and registry passed local Git/storage tests and now expose standalone `worktree list/open/remove/prune` CLI commands with preview/confirm flows; open previews probe destination free space against a default 64 MiB floor or explicit `--minimum-free-bytes`. Owned hook dispatchers now cover repository-local, per-worktree and consent-gated global install, manager detection, status findings and repair, with CLI commands wired for all three scopes. Remote identity and workflow adapters remain pending T04/T15. |
| Next ready | Run the T14 Git and CLI worktree fixtures on native Windows and agree on the D04 execution gate split. T15 waits for T14 completion and T07; T36 waits for T15; T10 keeps its T04 dependency and T11 keeps its T10 dependency. |
| Blockers | T04 needs four authorized provider sandboxes with two identities each, registry name and publisher confirmation, and clean native staging runners with channel access. T10 and T18 keep their T04 dependency; T11 completion waits for T10's remote contract and real effect adapters from T15, which creates the D04 dependency conflict. T14 completion needs an agreed D04 prerequisite, workflow-integrated worktree operations that record registry state with approvals and shared execution reservations, and native Windows runtime evidence for the junction and free-space tests. T12 completion waits for T11 closure plus workflow/automation wiring, crash-injection and Linux evidence and T13 forwarding. T15 needs T14 before workflow commands can start; T36 needs T15 before desktop workflow integration can start. |
| Latest update | T14 rejects Windows reparse points at the managed root and within the destination. The junction fixture and free-space probe passed the Windows GNU target check and await native execution. The macOS workspace build, Clippy, tests and architecture checks passed. The baseline formatting drift is recorded in D05. [Worktree evidence](knowledge/worktree-isolation-registry.md). T14 worktree open now checks disk availability before mutation: preview and confirmation probe the nearest existing destination ancestor on Unix with `statvfs` and on Windows with `GetDiskFreeSpaceExW`, require a default 64 MiB free-space floor or explicit `--minimum-free-bytes`, report available and required bytes in JSON and text, and reject insufficient volumes with `worktree.insufficient_space` exit 6 without creating directories or refs; Git and CLI fixtures force the rejection with `u64::MAX` and verify no mutation, and the Unix probe passed the 3-test adapter and 3-test CLI suites on macOS ARM64. [Worktree evidence](knowledge/worktree-isolation-registry.md). T14 standalone worktree CLI commands are wired: `worktree list/open/remove/prune` passed three disposable-repository tests on macOS ARM64 covering read-only open preview and confirmation, path and branch validation, dirty-sibling preservation, text path output, pinned-head cleanup blockers, confirmed clean removal, stale registration pruning and JSON/text mapping; the Git adapter suite also verifies read-only open preview without mutation. [Worktree evidence](knowledge/worktree-isolation-registry.md). T12 per-worktree hook dispatchers are implemented alongside local and consent-gated global scope: `hooks install/uninstall --worktree` passed the 16-test real-Git adapter suite and seven disposable-repository CLI tests on macOS ARM64 covering extension gating, main and linked checkout isolation, chaining of prior effective hooks, restoration, manager consent, read-only findings, digest-bound repair and external-edit preservation. [Dispatcher evidence](knowledge/owned-hook-dispatcher.md). T12 local and global dispatchers passed the earlier local foundation on Windows x64 and chain prior hooks, make identical reinstall a no-op, restore recorded configuration, detect Husky/Lefthook/pre-commit managers, preserve unrelated repositories and external edits, and report or repair changed, missing or non-executable owned wrappers only from fresh plans. [Dispatcher evidence](knowledge/owned-hook-dispatcher.md). T14 local worktree foundation passed Git and storage tests on Windows x64 and the Git fixture suite passed on macOS ARM64 after canonicalizing temporary paths: guarded open/remove/prune with stale-snapshot, containment, symlink/case, dirty/untracked/ignored, lock and drift checks, plus a durable repository/worktree registry with compare-and-swap observations. [Worktree evidence](knowledge/worktree-isolation-registry.md). T04 verified all eight Windows x64 GNU Cargo packages, tested the locally installed CLI and queried exact package names in the public index. Both license texts are missing from every archive. [Preflight evidence](knowledge/packaging-provider-preflight.md#windows-x64-cargo-probe). T11 local execution foundation passed workspace tests: pure previews, digest-bound safe/interactive/automated consent, generation-checked resource leases, cancellation, crash adoption and user-edit preservation. [Execution evidence](knowledge/execution-approval-reconciliation.md). T10 local schema migrations with backup, event journal and compare-and-swap passed storage tests, including upgrade and crash recovery. [Journal evidence](knowledge/sqlite-journal-migrations.md). The T34 graph branches were reconciled around the T35 desktop interface with batched reftable history verified on macOS ARM64. [Graph evidence](knowledge/pinned-graph-history.md#consequences-and-verification). |

## Project preparation

- [x] Publish the [product brief](PRODUCT.md), [design](ARCHITECTURE.md) and acceptance backlog on GitHub.
- [x] Document the dual license and publish both [MIT](../LICENSE-MIT) and [Apache-2.0](../LICENSE-APACHE) texts.
- [x] Establish [agent instructions](../AGENTS.md), progress tracking and a searchable [knowledge index](knowledge/README.md).

## Milestone checklist

Complete each milestone after its tasks and demonstration pass. The parallel tracks overlap the main sequence. Use task prerequisites to choose the next item.

- [ ] **Milestone** (Tasks) · Demonstration
- [ ] **M1 · Foundation** (T01–T04) · Build a read-only path from the terminal to a real Git repository. Prove process failure cannot look like success.
- [x] **M2 · Policy and validation** (T05–T08) · Deliver an independently useful offline validator with an identical CI contract.
- [ ] **M3 · Execution and trust** (T09–T13) · Establish the safety boundary before any automatic writes.
- [ ] **M4 · Local workflows and extensions** (T14–T17) · Complete a feature and an urgent fix offline with real Git.
- [ ] **M5 · Review and remote recovery** (T18–T24) · Run protected review workflows across all four providers and two machines.
- [ ] **M6 · Releases** (T25–T28) · Publish a multi-project release and recover safely from partial completion.
- [ ] **M7 · Interface and release qualification** (T29–T32) · Certify the complete experience on supported platforms before making a public release.
- [ ] **Desktop** (T33–T37) · Complete the [desktop journeys](DESKTOP.md) and [graph checks](GIT-GRAPH.md).
- [ ] **AI** (T38–T41) · Pass the [provider and disabled-mode checks](AI.md).

## Feature and module checklist

Each R ID maps to an [acceptance scenario](REQUIREMENTS.md). Use the [backlog](IMPLEMENTATION-PLAN.md) for individual task checkboxes and evidence. Some tasks serve several features.

- [ ] R01 · Modular, offline Git checks · T03, T30
- [ ] R02 · Five workflow profiles and transition rules · T07, T08, T15 · [guarded plans](knowledge/guarded-workflow-plans.md)
- [ ] R03 · YAML, JSON, schema and migration · T05 · [policy resolution](knowledge/configuration-policy-resolution.md)
- [ ] R04 · GitHub, GitLab, Azure DevOps and Bitbucket adapters · T04, T18–T22, T24
- [ ] R05 · Commit rules, Rust SDK, WASM and external plugins, Marketplace · T06, T07, T16, T17, T37 · [message policy](knowledge/commit-message-policy.md)
- [ ] R06 · Native installers and package channels · T04, T31, T32
- [ ] R07 · Version planning, changelogs, release and back-merge · T25, T28 · [reachable baselines](knowledge/reachable-release-baselines.md)
- [ ] R08 · Monorepo dependency analysis and safe manifest edits · T26, T27 · [pinned monorepo dependencies](knowledge/pinned-monorepo-dependencies.md)
- [ ] R09 · Safe, interactive and automated execution with conflict recovery · T11, T15
- [ ] R10 · Independent hook manager and task runner · T12, T13 · [ownership](knowledge/hook-ownership.md)
- [ ] R11 · Trust grants, credentials and redaction · T09, T16, T38, T41 · [content-bound trust](knowledge/content-bound-trust.md)
- [ ] R12 · CLI, TUI and automation contracts · T03, T29
- [ ] R13 · Hybrid Git engine and snapshot correctness · T02, T34 · [snapshot and fallbacks](knowledge/git-snapshot-observation.md), [history pitfalls](knowledge/git-shallow-history.md)
- [ ] R14 · Worktree creation, isolation and cleanup · T14 · [worktree isolation](knowledge/worktree-isolation-registry.md)
- [ ] R15 · PR lifecycle, provider approvals and protected merges · T18–T24, T28
- [ ] R16 · SQLite journal and remote handoff · T04, T10, T23
- [ ] R17 · Rust workspace and dependency boundaries · T01, T30, T32
- [ ] R18 · Tauri desktop, staging, conflicts and workflow designer · T33, T36, T37, T30 · [window scopes](knowledge/window-scoped-desktop-sessions.md)
- [ ] R19 · Rust graph layout and Canvas/WebGL rendering · T34, T35, T37, T30
- [ ] R20 · Optional AI, model selection and consent · T38–T41, T30 · [routing](knowledge/ai-routing-privacy.md)

## Discoveries and scope changes

- [ ] D01 · Distribution · Proposed. All eight inspected Cargo archives omit both repository license texts. Include both texts and complete publish metadata in every first-party package. Verify clean archive contents before qualifying T31. Depends on T04 and the staging package layout. [Evidence](knowledge/packaging-provider-preflight.md).

- [x] D02 · Git graph · Reftable history uses one cancellable Git batch session. Verified parent parity, missing parent display, cancellation in flight and packed 100k history on macOS ARM64. Depends on T34. [Reader and fixture details](knowledge/pinned-graph-history.md).
- [ ] D03 · Graph viewport memory · Proposed. The 1M-row index used about 646 MiB peak process memory in the Windows fixture. Set a backend snapshot memory budget and verify simultaneous windows and refreshes stay within it without silently truncating history. Depends on T34 and the T35 viewport lifecycle. [Measurements](knowledge/pinned-graph-history.md#consequences-and-verification).

- [ ] D04 · Execution sequencing · Proposed. T11 completion calls for real effects from T15. T15 requires T14, which requires T11. Define a local execution prerequisite for T14 and a separate integration gate for real effect adapters. Verify that the revised order preserves every existing approval, replay and recovery check. Depends on agreeing on the execution boundary for T11, T14 and T15. [Evidence](knowledge/execution-approval-reconciliation.md#consequences-and-verification).

- [ ] D05 · Workspace CI · Proposed. The pinned rustfmt reports formatting drift in eight existing Git and application files on the T14 base and updated tree. Restore a passing workspace format check so CI reaches the native tests. Verify with `cargo fmt --all -- --check`. No feature prerequisites. [Verification](knowledge/worktree-isolation-registry.md#consequences-and-verification).

## Parallel desktop track

T33–T37 cover the Tauri desktop, hybrid Git graph, Canvas/WebGL views and complete Git workflows. T33 passed after T02 and T03. T34 passed after T02. T35 passed after T33 and T34. T36 also requires T15. T37 blocks T30 and T31. T32 remains the final review.

## Optional AI track

T38–T41 deliver [local and cloud assistance](AI.md). Start after the trust and execution boundaries exist. The module ships in the proposed 1.0 scope. Activation is optional. T41 gates T30 and T31 alongside T37. All workflows must pass with AI disabled.

## Sequencing

Begin with T01–T03. Run T04 early because unavailable permissions, runners and package names can change the design. T08 and T09 can proceed while commit validation evolves. Provider adapters share one contract and can proceed independently after T18. Start version computation after T07 and T08. Assemble the cross-provider release only once local edits and handoff are proven.

Internal previews may demonstrate partial functionality. All seven milestones belong to 1.0. Estimate dates after the provider and packaging probes have established dependencies and available contributors.

## Go or hold

Hold release for any false green, unapproved execution, lost change, leaked credential, duplicated remote effect, missing required provider evidence or untested advertised target. Channel approval can lag artifact readiness. Track each independently. Review [the backlog](IMPLEMENTATION-PLAN.md) for precise exit conditions.
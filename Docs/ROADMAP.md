# Arlott 1.0 · Live roadmap

[Implementation tasks](IMPLEMENTATION-PLAN.md) · [Acceptance criteria](REQUIREMENTS.md) · [Knowledge base](knowledge/README.md) · [Maintenance rules](../AGENTS.md)

## Current handoff

| Measure | Current state |
|---|---|
| Stage | M3 trust foundations, M4 local workflow delivery and parallel release planning. |
| Implementation | **17 / 41** tasks verified · **2 / 20** feature accepted |
| Active development | T36 verified on Windows, Linux and macOS. R18 remains open for T37 and T30. T04, T10, T11 and T12 partial. T13 verified with hook task graph execution, trust gating, filtering, serialization, timeouts and forwarding, and D12 closed. D11 closed with atomic byte-checked hook configuration replacement across local, worktree and global scopes. T14, T15, R14 and R02 accepted. Windows Cargo preflight advanced in T04. Hook dispatchers support repository-local, per-worktree and consent-gated global scope, with manager detection, missing-tool reporting and repair. Remote identity and provider workflow adapters depend on T04. |
| Next ready | Continue T11 local-to-remote closure pending the T10 remote contract. T12 retains the T11 closure gate; T18 and T29 keep their other dependencies. |
| Blockers | T04 needs four authorized provider sandboxes with two identities each, registry name and publisher confirmation, and clean native staging runners with channel access. T10 and T18 keep their T04 dependency; T11 completion waits for T10's remote contract. T12 completion waits for T11 closure. T37 awaits T17 and T28. |
| Latest update | D11 closed: hook configuration activation and restoration across local, worktree and global scopes now prepare Git-validated config content before acquiring Git's exclusive `<config>.lock`, compare exact target bytes under the lock, atomically replace the target or fail with `OwnershipConflict` preserving competing external writes, and preserve existing file modes or Git's umask default for new files. Proxy fixtures inject competing external writes during install and removal with the prior value present and absent in all three scopes; `cargo test -p arlott-git --test hooks --all-features --locked` passed 19 adapter tests and `cargo test -p arlott --test hooks --all-features --locked` passed 20 CLI tests on macOS ARM64. Hosted Windows and Linux reruns remain to be recorded. Release impact: patch under the zero-series policy for preserving concurrent external hook configuration writes. [Atomic configuration replacement](knowledge/owned-hook-dispatcher.md#atomic-git-configuration-replacement). T13 hook task graphs passed the 12-test Git task suite and 20-test CLI hook suite on macOS ARM64: configured tasks run with content-bound trust preflight and per-launch checks, path filters, bounded pre-push spooling, bounded read-only concurrency, writer serialization, declaration-order output, process-tree timeouts, cancellation, recursion guarding and wrapper forwarding. D12 is closed by separating T12 dispatcher ownership/recovery and the CLI/JSON automation contract (T12 still partial pending T11 closure) from T13 task execution and forwarding (verified against the dispatcher checkpoint). `cargo fmt --all -- --check`, strict Clippy on both Cargo workspaces, `node scripts/check-architecture.mjs` and `cargo test --workspace --all-features --locked --no-fail-fast` passed locally (154 tests passed; two opt-in graph fixtures ignored). Hosted Windows and Linux reruns for the new fixtures remain to be recorded. Release impact: minor under the zero-series policy for the new `hooks run` command and configured hook task execution. [Hook task execution](knowledge/hook-task-execution.md). [v0.1.0](https://github.com/mehdiqor/Arlott/releases/tag/v0.1.0) is published as the first zero-series CLI preview. The [release workflow](https://github.com/mehdiqor/Arlott/actions/runs/52735588840) passed all six targets. All public archive downloads match the checksum manifest. See the [preview protocol](knowledge/release-preview.md). The [versioning policy](VERSIONING.md) defines per-task release impact and [the stable 1.0 gate](VERSIONING.md#when-to-publish-100). T12 adds [interrupted install and repair recovery](knowledge/owned-hook-dispatcher.md#interrupted-install-and-repair). T12 adds [resumable uninstall](knowledge/owned-hook-dispatcher.md#interrupted-uninstall) across all three hook scopes. [Workspace CI](https://github.com/mehdiqor/Arlott/actions/runs/52663895792) and [Desktop CI](https://github.com/mehdiqor/Arlott/actions/runs/52663895815) passed on Windows, Linux and macOS at `eb77187`. D06 and D09 are closed. All 16 desktop tests passed locally with and without global CRLF conversion after isolating fixture line endings. [D08 approval regressions](knowledge/local-workflow-effects.md#approval-and-checkout-regressions) passed locally on macOS ARM64. The all-feature workspace suite passed 128 tests plus both opt-in 100k graph fixtures. Strict Clippy passed for both workspaces. [T36 desktop workflows](knowledge/desktop-workflow-approvals.md) passed 16 native and seven Chromium tests on macOS ARM64, including a real SSH-signed commit and a rename/delete conflict. T15 local Git effects passed the CLI worktree and SQLite execution suites on Windows x64 with Git 2.45.1.windows.1. `workflow commit`, `sync` and `finish` previews create no operation state and require digest approval; staged-only commits preserve unstaged and untracked edits, sync and finish execute only the selected fast-forward, merge-commit/no-fast-forward, squash or rebase strategy, protected targets exit 4, and only agreed refs change with tags and worktree registrations untouched. A back-merge conflict and sync merge-commit or rebase conflicts stop with exit 6 and resume only after staged manual resolution of the pinned operation, with idempotent replay. The subsequent [workspace matrix](https://github.com/mehdiqor/Arlott/actions/runs/52600286778) passed on all three platforms. [Local workflow evidence](knowledge/local-workflow-effects.md). T14 passed the CLI, Git and SQLite worktree suites on native Windows and the workspace suite on macOS and Linux. Digest-approved workflow start and cleanup preserve dirty siblings, bind shared execution reservations and commit registry receipts atomically. Unix interruption tests verify recovery before and after Git writes. The earlier D06 hook failures were resolved in the subsequent workspace run. [Worktree evidence](knowledge/worktree-isolation-registry.md), [Windows job](https://github.com/mehdiqor/Arlott/actions/runs/51979286866/job/160711775240), [Linux job](https://github.com/mehdiqor/Arlott/actions/runs/51979560872/job/160712628324). T12 per-worktree hook dispatchers are implemented alongside local and consent-gated global scope: `hooks install/uninstall --worktree` passed the 16-test real-Git adapter suite and seven disposable-repository CLI tests on macOS ARM64 covering extension gating, main and linked checkout isolation, chaining of prior effective hooks, restoration, manager consent, read-only findings, digest-bound repair and external-edit preservation. [Dispatcher evidence](knowledge/owned-hook-dispatcher.md). T12 local and global dispatchers passed the earlier local foundation on Windows x64 and chain prior hooks, make identical reinstall a no-op, restore recorded configuration, detect Husky/Lefthook/pre-commit managers, preserve unrelated repositories and external edits, and report or repair changed, missing or non-executable owned wrappers only from fresh plans. [Dispatcher evidence](knowledge/owned-hook-dispatcher.md). T04 verified all eight Windows x64 GNU Cargo packages, tested the locally installed CLI and queried exact package names in the public index. Both license texts are missing from every archive. [Preflight evidence](knowledge/packaging-provider-preflight.md#windows-x64-cargo-probe). T11 local execution foundation passed workspace tests: pure previews, digest-bound safe/interactive/automated consent, generation-checked resource leases, cancellation, crash adoption and user-edit preservation. [Execution evidence](knowledge/execution-approval-reconciliation.md). T10 local schema migrations with backup, event journal and compare-and-swap passed storage tests, including upgrade and crash recovery. [Journal evidence](knowledge/sqlite-journal-migrations.md). The T34 graph branches were reconciled around the T35 desktop interface with batched reftable history verified on macOS ARM64. [Graph evidence](knowledge/pinned-graph-history.md#consequences-and-verification). |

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
- [ ] **M7 · Interface and release qualification** (T29–T32) · Certify the complete experience on supported platforms before publishing the stable 1.0 release.
- [ ] **Desktop** (T33–T37) · Complete the [desktop journeys](DESKTOP.md) and [graph checks](GIT-GRAPH.md).
- [ ] **AI** (T38–T41) · Pass the [provider and disabled-mode checks](AI.md).

## Feature and module checklist

Each R ID maps to an [acceptance scenario](REQUIREMENTS.md). Use the [backlog](IMPLEMENTATION-PLAN.md) for individual task checkboxes and evidence. Some tasks serve several features.

- [ ] R01 · Modular, offline Git checks · T03, T30
- [x] R02 · Five workflow profiles and transition rules · T07, T08, T15 · [guarded plans](knowledge/guarded-workflow-plans.md)
- [ ] R03 · YAML, JSON, schema and migration · T05 · [policy resolution](knowledge/configuration-policy-resolution.md)
- [ ] R04 · GitHub, GitLab, Azure DevOps and Bitbucket adapters · T04, T18–T22, T24
- [ ] R05 · Commit rules, Rust SDK, WASM and external plugins, Marketplace · T06, T07, T16, T17, T37 · [message policy](knowledge/commit-message-policy.md)
- [ ] R06 · Native installers and package channels · T04, T31, T32
- [ ] R07 · Version planning, changelogs, release and back-merge · T25, T28 · [reachable baselines](knowledge/reachable-release-baselines.md)
- [ ] R08 · Monorepo dependency analysis and safe manifest edits · T26, T27 · [pinned monorepo dependencies](knowledge/pinned-monorepo-dependencies.md)
- [ ] R09 · Safe, interactive and automated execution with conflict recovery · T11, T15
- [ ] R10 · Independent hook manager and task runner · T12, T13 · [ownership](knowledge/hook-ownership.md), [task execution](knowledge/hook-task-execution.md)
- [ ] R11 · Trust grants, credentials and redaction · T09, T16, T38, T41 · [content-bound trust](knowledge/content-bound-trust.md)
- [ ] R12 · CLI, TUI and automation contracts · T03, T29
- [ ] R13 · Hybrid Git engine and snapshot correctness · T02, T34 · [snapshot and fallbacks](knowledge/git-snapshot-observation.md), [history pitfalls](knowledge/git-shallow-history.md)
- [x] R14 · Worktree creation, isolation and cleanup · T14 · [worktree isolation](knowledge/worktree-isolation-registry.md)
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

- [x] D04 · Execution sequencing · T14 requires the verified local T11 checkpoint. T15 now supplies the local real-effect integration gate, so T11 completion retains only the T10 remote contract. This removes the cycle without removing approval, replay or recovery checks. [Execution evidence](knowledge/execution-approval-reconciliation.md#consequences-and-verification).

- [x] D05 · Workspace CI · Restored the pinned formatter's expected output for the eight pre-existing Git and application diffs. `cargo fmt --all -- --check` passes with the updated implementation. [Verification](knowledge/worktree-isolation-registry.md#consequences-and-verification).

- [x] D06 · Windows Git path compatibility · Hooks (T12). The [Windows run](https://github.com/mehdiqor/Arlott/actions/runs/51978641031/job/160709743803) stopped in two CLI hook fixtures when Git for Windows received verbatim paths from Rust canonicalization. T14 simplifies compatible paths at the Git worktree boundary and now regression-tests an explicit verbatim path. The [native rerun](https://github.com/mehdiqor/Arlott/actions/runs/51979286866/job/160711775240) passed every worktree fixture and exposed the same two independent hook failures. CLI hook and desktop fixture paths now use compatible canonicalization. The [Windows workspace run](https://github.com/mehdiqor/Arlott/actions/runs/52600286778/job/162764117211) passed both hook suites. Desktop configuration now loads successfully, exposing D09. [Desktop evidence](knowledge/desktop-workflow-approvals.md).

- [x] D07 · Workflow worktree approvals · A fresh preview issues a new operation attempt even when its branch, source and destination match an earlier completed workflow. Replaying the original approval still returns its original receipt. The CLI worktree fixture verifies reopening a cleaned path after deleting the old branch. Depends on T14's operation journal. [Verification](knowledge/worktree-isolation-registry.md#consequences-and-verification).

- [x] D08 · T15 local Git safety · Bind staged entries to the approved plan, preserve unrelated sequencer state, ignored files and sibling refs. Depends on the T11 local checkpoint and T14. [Real Git regression checks](knowledge/local-workflow-effects.md#approval-and-checkout-regressions) passed on macOS ARM64.

- [x] D09 · Desktop Git fixtures · T36 tests mixed LF and CRLF when Git inherited automatic line-ending conversion. Pin the setting in disposable repositories and verify cherry-pick and rebase on Windows. Local [reproduction and regression checks](knowledge/desktop-workflow-approvals.md#fixture-line-endings) passed. All 14 [Windows desktop tests](https://github.com/mehdiqor/Arlott/actions/runs/52663895815/job/162978660030) passed, including both affected cases.

- [x] D10 · Hook removal (T12) · Restore the previous Git setting before deleting owned wrappers. Recover from interruption while preserving the previous hook and any later edits. [Recovery protocol and regression fixtures](knowledge/owned-hook-dispatcher.md#interrupted-uninstall).

- [x] D11 · Hook configuration (T12) · Resolved. Arlott's advisory locks still serialize its own mutations, and mutation now coordinates with Git's `<config>.lock` protocol. Before locking, Arlott prepares modified content with `git config --file` on a same-directory temporary file for the resolved local common `config`, worktree `<git_dir>/config.worktree` or global `GIT_CONFIG_GLOBAL`/`$HOME/.gitconfig`/XDG target. It acquires the target's exclusive `.lock`, re-reads the target, returns `OwnershipConflict` if the exact bytes differ from the snapshot, and otherwise atomically renames the prepared file into place while preserving existing permissions or Git's umask behavior for new files. Symlinked configuration resolves to the link target so the lock and replacement match Git. Unix crash fixtures cover process death during staging before activation and after activation; proxy fixtures inject competing external `git config` writes during install and removal with prior values present and absent in local, worktree and global scope and verify exit 6, preserved external values, durable pending state and intact wrappers. [Protocol and evidence](knowledge/owned-hook-dispatcher.md#atomic-git-configuration-replacement).

- [x] D12 · Hook sequencing (T12, T13) · Resolved. T12 owns dispatcher installation, status, doctor, repair, uninstall and recovery across local, worktree and global scopes plus the stable CLI/JSON automation contract. T13 owns task graph execution, trust gating, filtering, serialization, timeouts, bounded input, forwarding and shared R10 end-to-end acceptance. T13 uses the verified T12 dispatcher checkpoint as its prerequisite; T12 completion retains the T11 remote closure gate. No workflow-command coupling is introduced. [Task execution protocol](knowledge/hook-task-execution.md).

- [x] D13 · Hook installation and repair (T12) · Resume verified wrapper staging, adopt an already active dispatcher and replay only approved repairs. Depends on the T12 dispatcher state and scope locks. [Protocol and regression fixtures](knowledge/owned-hook-dispatcher.md#interrupted-install-and-repair).

## Parallel desktop track

T33–T37 cover the Tauri desktop, hybrid Git graph, Canvas/WebGL views and complete Git workflows. T33 passed after T02 and T03. T34 passed after T02. T35 passed after T33 and T34. T36 passed all three native CI jobs after T15 and T35. T37 blocks T30 and T31. T32 remains the final review.

## Optional AI track

T38–T41 deliver [local and cloud assistance](AI.md). Start after the trust and execution boundaries exist. The module ships in the proposed 1.0 scope. Activation is optional. T41 gates T30 and T31 alongside T37. All workflows must pass with AI disabled.

## Sequencing

Begin with T01–T03. Run T04 early because unavailable permissions, runners and package names can change the design. T08 and T09 can proceed while commit validation evolves. Provider adapters share one contract and can proceed independently after T18. Start version computation after T07 and T08. Assemble the cross-provider release only once local edits and handoff are proven.

Zero-series previews can publish qualified subsets with their scope listed in the release notes. All seven milestones belong to 1.0. Estimate dates after the provider and packaging probes have established dependencies and available contributors.

## Go or hold

Hold stable publication for any false green, unapproved execution, lost change, leaked credential, duplicated remote effect, missing required provider evidence or untested advertised target. Channel approval can lag artifact readiness. Track each independently. Review [the backlog](IMPLEMENTATION-PLAN.md) for precise exit conditions.
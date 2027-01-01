# Implementation backlog

Follow task prerequisites across milestones. R IDs link to [requirements](REQUIREMENTS.md) and L IDs to [legacy evidence](LEGACY-ANALYSIS.md). Each checkbox includes its acceptance condition. Keep the [live roadmap](ROADMAP.md) in sync with task status and record acceptance evidence beside each completed item. Consult the [knowledge base](knowledge/README.md) before changing an affected module.

## M1 · Foundation

Build a read-only path from the terminal to a real Git repository. Prove process failure cannot look like success.

- [x] **T01 · Pin Rust and frontend toolchains, establish the Cargo workspace and architecture tests.** R17.
  - A deliberately forbidden reference fails CI. Restore and build from a clean checkout.
  - [Workspace CI](https://github.com/mehdiqor/Arlott/actions/runs/50813612915) passed locked restore, formatting, build, Clippy, workspace tests and the forbidden-edge regression on clean Linux, Windows and macOS runners for `e7c27ed`. The [architecture verification note](knowledge/cargo-architecture-boundaries.md) records how to reproduce the rejection.
- [x] **T02 · Implement hybrid gitoxide reads, Git CLI fallback and writes, discovery, process cancellation and repository snapshot.** R13 · Requires T01.
  - Exercise missing Git, detached, unborn, bare and linked checkouts. Preserve stderr and terminate timed-out children.
  - `cargo test -p arlott-git --locked` passed on macOS ARM64 with Git 2.48.1. The fixtures also cover pinned commit parity, reftable, SHA-256, missing objects, ref creation with an existing destination and output limits. See the [snapshot note](knowledge/git-snapshot-observation.md). [Workspace CI](https://github.com/mehdiqor/Arlott/actions/runs/50906332692) passed on Linux and Windows. Its macOS job was queued at the T03 handoff.
- [x] **T03 · Ship the first internal slice with help, doctor, status and validate branch.** R01 R12 · Requires T02.
  - Run L01–L02 and compare JSON with text. No write to the checkout or global config.
  - `cargo test -p arlott --test read_only --locked` passed on macOS ARM64. The executable fixtures compare JSON and text exit conditions and Git facts, check help with Git absent, and compare fixture checkout and config bytes before and after command execution.
- [ ] **T04 · Prototype registry packaging and provider evidence retrieval in disposable environments.** R04 R06 R16 · Requires T01.
  - Document per-target blockers, PR identity, supported scopes and checkpoint permissions before locking interfaces.
  - Partial. [Preflight evidence](knowledge/packaging-provider-preflight.md) records macOS ARM64 and Windows x64 GNU workspace package verification and local CLI installation, Windows archive inspection, exact public index results, a local checkpoint race and provider permission candidates. Hosted sandbox permissions, registry name and publisher confirmation, and clean native staging remain open.
  - D01 closed the crate archive license and metadata gap: all eight archives now include both license texts and `README.md`, with description, readme, license and repository metadata. `node scripts/check-package-metadata.mjs` checks the workspace copies and runs in Workspace CI. [Archive verification](knowledge/packaging-provider-preflight.md#cargo-archive-license-and-metadata-verification).

## M2 · Policy and validation

Deliver an independently useful offline validator with an identical CI contract.

- [x] **T05 · Implement schema, readers, provenance and migration preview.** R03 · Requires T03.
  - Pass equivalent input and invalid-policy fixtures in CONFIGURATION. Show a field-specific migration diff.
  - `cargo test -p arlott --test read_only --locked` passed on macOS ARM64. Configuration fixtures verify identical YAML and JSON policy digests, field-level provenance and diagnostics, layered preferences, rejected policy relaxation, redaction and a read-only migration diff. See [policy resolution](knowledge/configuration-policy-resolution.md). [Workspace CI](https://github.com/mehdiqor/Arlott/actions/runs/50909422855) passed on all three targets.
- [x] **T06 · Add message parser, presets, scopes, issue rules and template wizard.** R05 · Requires T05.
  - Exercise both valid breaking syntaxes and optional stricter presets. Never alter staged content during preview.
  - `cargo test --workspace --all-features --locked` passed on macOS ARM64. Domain and CLI fixtures cover both forms, configurable rules, CRLF, Gitmoji, Angular-style checks, issue validation and byte-for-byte HEAD and index preservation during preview. The wizard also passed a disposable pseudo-terminal run. See the [message policy note](knowledge/commit-message-policy.md).
- [x] **T07 · Add history traversal, review text checks and explicit exception boundaries.** R02 R05 · Requires T06.
  - Pass L03 and L05–L08, including shallow, divergent and ignored-source cases.
  - `cargo test --workspace --all-features --locked` passed on macOS ARM64, covering exact ranges, mixed empty messages, reftable parity, shallow and missing revisions, divergent ancestry, renamed targets and trusted exception boundaries. [History evidence](knowledge/git-shallow-history.md) · [Review evidence](knowledge/review-exception-boundaries.md).
- [x] **T08 · Compile five profiles to guarded actions and render plans.** R02 · Requires T05.
  - Snapshot allowed and rejected routes per profile, including overlapping custom matchers.
  - `cargo test --workspace --all-features --locked` passed on macOS ARM64. Real checkout fixtures cover all five profiles, role conflicts, explicit trunk commits, ambiguous hotfix back-merges, ordered effects and unchanged repository bytes. See [guarded workflow plans](knowledge/guarded-workflow-plans.md). [Workspace CI](https://github.com/mehdiqor/Arlott/actions/runs/50913484059) passed on Linux, Windows and macOS.

## M3 · Execution and trust

Establish the safety boundary before any automatic writes.

- [x] **T09 · Implement content manifest, external grants, credential resolution and redaction.** R11 · Requires T05.
  - Changing script bytes or dependencies blocks execution. A canary credential never appears in output or storage.
  - Local acceptance checks passed. Linux CI failed because the fixture passed the debug Arlott binary, which exceeded the manifest file limit. The corrected fixture executable passed the [Linux rerun](https://github.com/mehdiqor/Arlott/actions/runs/50917477638/job/157177487048). A protected-store fixture checks expiry, revocation, cancelled grants, changed scripts and dependencies, symlink retargeting, repository replacement and credential canaries. The CLI integration fixture checks actual manifest output. Native broker round-trips remain part of supported-host qualification. [Trust evidence](knowledge/content-bound-trust.md).
- [ ] **T10 · Create SQLite migrations, journal and compare-and-swap updates.** R16 · Requires T04.
  - Upgrade a populated prior fixture. Crash during a transaction and recover one valid revision.
  - Partial. Local schema upgrades with a recoverable backup, event journal, state transitions and compare-and-swap appends pass `cargo test -p arlott-storage --locked` on Windows x64. Remote identity and checkpoint schema remain pending T04 provider evidence. [Journal evidence](knowledge/sqlite-journal-migrations.md).
- [ ] **T11 · Implement preview, approval modes, resource locks, cancellation and reconciliation.** R09 · Requires T08, T09, T10.
  - Kill before and after each local write. Rerun without duplicate effects. Preserve user edits.
  - Partial. `cargo test --workspace --all-features --locked` passed on Windows x64. Local previews, digest-bound safe/interactive/automated consent, generation-checked SQLite resource leases, cancellation, crash adoption, inconclusive-evidence stop and user-edit preservation pass the [execution fixtures](../crates/storage/tests/execution.rs). See [execution evidence](knowledge/execution-approval-reconciliation.md). T15 now supplies the local Git commit, sync, finish and back-merge adapters, immutable operation plans and conflict-step reopening used by the CLI. Provider/remote effect adapters, CLI `--dry-run`/`--mode` mapping and remote reconciliation remain pending T10/T04. T11 completion therefore still requires the remote contract. [D04](ROADMAP.md#discoveries-and-scope-changes).
- [ ] **T12 · Install owned dispatchers and recovery-aware removal.** R10 · Requires T09, T11.
  - Pass L04, coexistence, repeated install, external edits and missing tool tests.
  - Partial. `cargo test -p arlott-git --test hooks --all-features --locked` passed on Windows x64 for the local dispatcher foundation and on macOS ARM64 for the current 19-test suite. The repository-local dispatcher records its prior local `core.hooksPath` value or absence, chained directory and SHA-256 file digests outside tracked files; identical reinstall is a no-op, existing custom and default hooks run once, blocking exits pass through, partial installs preserve the prior hook path and resume, and removal preserves external or higher-scope configuration and dispatcher edits. It covers L04 restoration, coexistence, repeated install, external edits, missing state and unavailable Git. The current suite adds Husky, Lefthook and pre-commit detection with explicit chaining consent, consent-gated global installation that records and restores prior global hooks while leaving unrelated repositories inactive, per-worktree installation under `<git_dir>/arlott/worktree` that requires `extensions.worktreeConfig=true`, isolates main and linked checkouts, chains the prior effective hooks directory, restores the prior worktree setting or absence, and preserves external or disabled-extension conflicts, and unavailable recorded tool reporting without a repair plan. Read-only `doctor` findings and digest-bound repair plans cover changed, missing or non-executable owned wrappers across local, worktree and global scopes. The CLI exposes `hooks install/uninstall/status/doctor/repair` with `--worktree`, local and global scopes, manager and global consent flags, stable JSON findings and digest-bound repairs; `cargo test -p arlott --test hooks --all-features --locked` passed 20 disposable-repository tests on macOS ARM64 with real Git hook executions, including the T12 fixtures and the T13 task execution/forwarding fixtures. [Dispatcher evidence](knowledge/owned-hook-dispatcher.md). D10 adds resumable uninstall for local, worktree and global scope. Real Git fixtures exercise failed config restoration, partial cleanup and external edits. Unix fixtures kill the CLI before and after Git restores its setting. [Recovery protocol and evidence](knowledge/owned-hook-dispatcher.md#interrupted-uninstall). D13 adds resumable installation across all three scopes and repairs that resume with their original approved digest. The CLI fixtures cover real process termination during activation and repair. [Install and repair recovery](knowledge/owned-hook-dispatcher.md#interrupted-install-and-repair). D11 closes the external configuration race across local, worktree and global scopes: activation and restoration stage Git-validated content before acquiring the target `.lock`, verify exact target bytes under the lock, atomically replace or return `OwnershipConflict`, and preserve existing file modes. Real-Git proxy fixtures cover competing external writes during install and removal with prior values present and absent in every scope. [Atomic configuration replacement](knowledge/owned-hook-dispatcher.md#atomic-git-configuration-replacement). The stable CLI JSON envelope is the current automation contract; no separate TUI or automation binary exists. D12 assigns dispatcher ownership, recovery and the CLI/JSON automation contract to T12 and task graphs/forwarding to T13, whose verified implementation is recorded below. T12 completion retains the T11 closure gate (T11 waits on T10's remote contract, which waits on T04 provider evidence). [D12 and D11](ROADMAP.md#discoveries-and-scope-changes). [Hook task execution](knowledge/hook-task-execution.md).
- [x] **T13 · Run hook task graphs and forward Git events.** R10 · Requires the verified T12 dispatcher checkpoint ([D12](ROADMAP.md#discoveries-and-scope-changes)).
  - Verify multiple pre-push records, partial staging, writer serialization, timeout and parallel output order.
  - Verified locally on macOS ARM64. `crates/git/src/hook_tasks.rs` executes configured task graphs with `HookTaskAuthorizer` preflight and per-launch checks, built-in validation policy, path filters, bounded pre-push spooling, read-only concurrency capped at four, writer serialization, declaration-order output, process-tree timeouts, cancellation and recursion guarding; wrappers call `hooks run` before forwarding the original hook. `cargo test -p arlott-git --test hook_tasks --all-features --locked` passed 12 tests covering multiple pre-push records, partial staging filters, writer serialization, timeout/process-tree termination, parallel output order, trust denial/unavailability exit codes (4/3), built-in findings, forwarding and missing executable failure. `cargo test -p arlott --test hooks --all-features --locked` passed 20 disposable-repository tests covering the wrapper `pre-push` stdin/argument forwarding and blocking exit, configured `hooks run` built-in tasks, untrusted task denial without side effects, recursion skipping and commit-message editor serialization. `cargo fmt --all -- --check`, strict Clippy on both Cargo workspaces, `node scripts/check-architecture.mjs` and `cargo test --workspace --all-features --locked --no-fail-fast` (154 passed, two opt-in graph fixtures ignored) passed locally. Hosted Windows and Linux reruns for the new fixtures remain to be recorded. [Hook task execution](knowledge/hook-task-execution.md).

## M4 · Local workflows and extensions

Complete a feature and an urgent fix offline with real Git.

- [x] **T14 · Add worktree registry, path checks, open and cleanup.** R14 · Requires the verified local T11 checkpoint ([D04](ROADMAP.md#discoveries-and-scope-changes)).
  - Keep a dirty feature intact through a hotfix. Block removal of changed or locked worktrees.
  - Verified. The standalone Git and CLI worktree fixtures verify path, branch, space and cleanup guards. The workflow CLI uses the same guards behind a digest-approved start and cleanup, one common-directory OS lock, shared generation-checked execution reservations and a registry change committed with each applied step receipt. Real-Git CLI fixtures prove dirty-sibling preservation, cleanup blocking, deduplication and recovery after process exit before and after writes. Run `cargo test --workspace --all-features --locked --no-fail-fast`. The [native Windows worktree suites](https://github.com/mehdiqor/Arlott/actions/runs/51979286866/job/160711775240) passed all ten tests, including junction and insufficient-space rejection. The [Linux workspace suite](https://github.com/mehdiqor/Arlott/actions/runs/51979560872/job/160712628324) and 109 macOS workspace tests passed. See [worktree evidence](knowledge/worktree-isolation-registry.md).
- [x] **T15 · Execute start, commit, sync, finish and conflict recovery.** R02 R09 · Requires T07, T14.
  - Test fast-forward, explicit merge, squash, rebase and rejected protected target. Confirm only agreed refs changed.
  - [D08 regression checks](knowledge/local-workflow-effects.md#approval-and-checkout-regressions) passed all eleven CLI worktree tests on macOS ARM64. The execution suite rejects self-dependent steps.
  - Verified locally on Windows x64 with Git 2.45.1.windows.1. `crates/git/src/workflow_effect.rs` executes guarded commit, sync, finish, verify-landing and back-merge effects through the durable coordinator; the CLI exposes preview and digest approval for `workflow commit`, `workflow sync` and `workflow finish`, while `workflow start` and `workflow cleanup` use the shared real-Git fixture path from T14. `cargo test -p arlott --test worktree --all-features --locked` proves staged-only commit preservation, fast-forward, merge-commit/no-fast-forward, squash and rebase sync, explicit finish strategies on a checked-out target, protected target rejection with exit 4, preview creating no state, stale approval rejection, only agreed refs changing, unchanged tags and worktree registrations, a back-merge conflict that stops with exit 6, preserves the conflict state, resumes only after staged manual resolution and replays without duplicate writes, and sync merge-commit and rebase conflicts that reject unresolved retries or unrelated active Git operations and resume only after staged resolution. `cargo test -p arlott-storage --test execution --all-features --locked` proves immutable operation plans and single conflict-step reopening. Hosted Linux/macOS runs remain to be recorded. See [local workflow effects](knowledge/local-workflow-effects.md).
- [ ] **T16 · Build Rust SDK, WASM and external host protocols, registry and Marketplace.** R05 R11 · Requires T09, T11.
  - Run the external ticket-rule exercise including crash, version mismatch and digest changes.
- [ ] **T17 · Expose extension points and validate returned plans.** R05 · Requires T16.
  - Contract-test every extension type in PLUGIN-SDK with a good response and a rejected response.

## M5 · Review and remote recovery

Run protected review workflows across all four providers and two machines.

- [ ] **T18 · Implement capability discovery and shared lifecycle contract.** R04 R15 · Requires T04, T15.
  - Unknown checks block completion. Simulate create timeout and reconcile by exact review identity.
- [ ] **T19 · Implement GitHub adapter and CI event translation.** R04 R15 · Requires T18.
  - Run provider contract suite against fixtures and authorized sandbox. Record review, changed head, blocked merge and landed revision.
- [ ] **T20 · Implement GitLab adapter and CI event translation.** R04 R15 · Requires T18.
  - Run provider contract suite against fixtures and authorized sandbox. Record review, changed head, blocked merge and landed revision.
- [ ] **T21 · Implement Azure DevOps adapter and CI event translation.** R04 R15 · Requires T18.
  - Run provider contract suite against fixtures and authorized sandbox. Record review, changed head, blocked merge and landed revision.
- [ ] **T22 · Implement Bitbucket adapter and CI event translation.** R04 R15 · Requires T18.
  - Run provider contract suite against fixtures and authorized sandbox. Record review, changed head, blocked merge and landed revision.
- [ ] **T23 · Implement remote checkpoints, inference and handoff.** R16 R15 · Requires T10, T18.
  - Recover on a second clone, race two resumptions and reject forged or contradictory evidence.
- [ ] **T24 · Run protected feature finish across all providers.** R04 R15 · Requires T19, T20, T21, T22, T23.
  - Record four successful lifecycles and four negative tests for insufficient permissions.

## M6 · Releases

Publish a multi-project release and recover safely from partial completion.

- [x] **T25 · Resolve version baselines, channels, conventional bumps and changelogs.** R07 · Requires T07, T08.
  - Verify prerelease ordering, manual and calendar versions, separate maintenance lines and annotated tags.
  - `cargo test --workspace --all-features --locked` passed on macOS ARM64. Executable fixtures exercise reachable annotated baselines, independent tag namespaces, numeric prerelease ordering, calendar counters, monotonic manual versions, existing tag conflicts and identical read-only changelog output. [Release baseline evidence](knowledge/reachable-release-baselines.md).
- [x] **T26 · Build project discovery and dependency propagation.** R08 · Requires T25.
  - Pass fixed, grouped and independent examples. Explain every change and identify cycles.
  - `cargo test --workspace --all-features --locked` passed on macOS ARM64. Real Git fixtures plan all three strategies from pinned manifests, preserve dirty version files, explain propagated bumps and report a cycle path. Reader fixtures verify all four supported manifest families and reject ambiguous JSON, inherited versions and XML DTDs. [Monorepo evidence](knowledge/pinned-monorepo-dependencies.md).
- [x] **T27 · Implement manifest adapters and transactional edit plan.** R08 · Requires the verified local T11 checkpoint ([D14](ROADMAP.md#discoveries-and-scope-changes)), T26.
  - For each supported adapter compare golden diffs, untouched formatting, stale file protection and lockfile behavior.
  - `cargo test -p arlott-manifests --test edit --locked` (12 passed), `cargo test -p arlott-git --test manifest_effect --locked` (8 passed) and `cargo test -p arlott --test release_edit --locked` (7 passed) passed on macOS ARM64; the workspace all-feature suite, strict Clippy, `cargo fmt --all -- --check` and `node scripts/check-architecture.mjs` passed. Fixtures cover golden diffs and byte-preserving edits for Node, Cargo, Python, .NET and generic JSON/TOML, CRLF, stale and dirty manifest conflicts, affected and late-created lockfile blocking, unsupported constraints, completed approval replay, and rollback of unchanged tool writes. [Manifest edit evidence](knowledge/transactional-manifest-edits.md). Proposed [D15](ROADMAP.md#discoveries-and-scope-changes) covers remaining edit-catalog adapters.
- [ ] **T28 · Coordinate protected release, signed tags, notes and return reviews.** R07 R15 · Requires T24, T27.
  - Run the simultaneous hotfix case from WORKFLOWS, inject timeout after publishing and verify no duplicate tag or review.

## M7 · Interface and release qualification

Certify the complete experience on supported platforms before making a public release.

- [ ] **T29 · Complete dashboard, guided flows, completion scripts and machine output.** R12 · Requires T15, T17, T28.
  - Compare all interfaces for the same intent. Test narrow terminal, redirected I/O, cancellation and SARIF.
- [ ] **T30 · Execute full regression, compatibility and performance matrix.** R01 R17 R18 R19 R20 · Requires T13, T29, T37, T41.
  - Attach test results for each requirement and legacy case. Investigate regressions against recorded baselines.
  - The [2027-01-01 local checkpoint](knowledge/local-cross-interface-regression-audit.md) records 186 workspace tests, two opt-in graph fixtures, 18 desktop Rust tests, eight Chromium journeys, CLI PTY checks, a local archive smoke test and native macOS startup. The [D16–D20 regression fixes](knowledge/local-cross-interface-regression-audit.md#regression-fixes) passed locally. [Workspace CI](https://github.com/mehdiqor/Arlott/actions/runs/53177453323) and [Desktop CI](https://github.com/mehdiqor/Arlott/actions/runs/53177453276) passed on Windows, Linux and macOS at the released v0.2.0 commit. Unfinished T29/T37/T41, native WebView editing and the full compatibility and performance matrix keep T30 open.
- [ ] **T31 · Build signed release candidates and channel metadata.** R06 · Requires T04, T29, T37, T41.
  - Verify actual installs on six targets and each applicable channel, upgrade, checksum failure and removal.
- [ ] **T32 · Prepare public repository and release review.** R06 R17 · Requires T30, T31.
  - Verify the full product runs without an Arlott subscription or license server. Distinguish third-party fees from free product features in onboarding and release notes.
  - Verify `MIT OR Apache-2.0` across first-party manifests, README and contribution terms. Inspect both license texts and dependency notices in release artifacts.
  - Review source provenance, original branding, secrets scan, contributor guide, security policy, release notes, SDK docs and rollback procedure. Publish only after explicit authorization.

## Desktop track · run alongside M2–M7

Task IDs preserve the original milestones. Complete T37 before qualifying release candidates.

- [x] **T33 · Establish the Tauri shell and typed React bridge.** R18 · Requires T02, T03.
  - Native macOS smoke opened distinct repositories in two windows, refreshed and closed the second and verified the first retained its own branch. Run the desktop build and Rust tests in [the verification note](knowledge/window-scoped-desktop-sessions.md#consequences-and-verification). The Rust fixtures reject foreign, replaced and closed handles. Run `node scripts/check-architecture.mjs` to verify the CLI dependency graph.
- [x] **T34 · Implement Rust history indexing and layout.** R13 R19 · Requires T02.
  - Pass the topology and page boundary fixtures in [Git graph](GIT-GRAPH.md). Measure memory and first-page cost.
  - `cargo test --workspace --all-features --locked` passed on Windows x64 with Git 2.56.0.windows.4. The repository fixtures compare raw parent IDs in files, SHA-256 and reftable repositories and exercise shallow and missing parents, linked worktrees and ref movement. The layout fixtures cover stable 1-, 50- and 500-row paging. See the [commands and measurements](knowledge/pinned-graph-history.md#consequences-and-verification).
  - The merged reftable batch passed missing-object and cancellation regressions and the packed 100k fixture on macOS ARM64. [Measurements](knowledge/pinned-graph-history.md#consequences-and-verification).
  - D03 adds deterministic snapshot memory accounting and explicit rejection. Git walks fail during ingestion with `GraphMemoryLimit`, path queries stay within the remaining snapshot budget, and `GraphIndex::build_within` rejects before allocating topology or rows with `LayoutError::MemoryLimit`. `cargo test -p arlott-application --test graph --locked` (6 passed, one ignored) and `cargo test -p arlott-git --test repository --locked` (11 passed, one ignored) passed on macOS ARM64. The optimized synthetic 100k chain estimated 72.0 MiB peak and 54.4 MiB retained and was accepted; 1M estimated 720.9 MiB and was rejected before layout. [Snapshot memory budget](knowledge/pinned-graph-history.md#snapshot-memory-budget).
- [x] **T35 · Implement Canvas and WebGL views.** R19 · Requires T33, T34.
  - Test scrolling, filtering, comparison, accessibility and simulated context loss without losing the selected revision.
  - Four Windows native tests, a WebView2 smoke test and three Edge browser journeys passed. The browser tests exercised real context loss and restoration, keyboard parent navigation, stale paging, filtering and two-revision changed-file comparison. A disposable Git fixture verified literal path queries and comparison after HEAD moved. [Commands and scope](knowledge/window-scoped-graph-viewport.md#consequences-and-verification).
  - D03 adds desktop process-wide graph memory accounting with retained snapshots and in-flight build reservations. The current macOS ARM64 run passed 18 native Rust tests, the frontend build and 8 browser journeys, including an explicit `graphMemory` alert with retained selection for retry. [Viewport memory lifecycle](knowledge/window-scoped-graph-viewport.md#consequences-and-verification).
- [x] **T36 · Build the full Git client workflows.** R18 · Requires T15, T35.
  - [D09 line-ending checks](knowledge/desktop-workflow-approvals.md#fixture-line-endings) passed on macOS with automatic conversion enabled and disabled, then in [all three desktop CI jobs](https://github.com/mehdiqor/Arlott/actions/runs/52663895815).
  - [Local acceptance evidence](knowledge/desktop-workflow-approvals.md) covers history and rebase, line and hunk edits, signed commits, worktree switching, conflict resolution, LFS and submodules. Native OS qualification remains with T30.
- [ ] **T37 · Integrate workflow tools and administration.** R05 R18 R19 · Requires T17, T28, T36.
  - Verify visual policy edits, simulation, Marketplace, PR checks, release and recovery with CLI parity. Record graph performance across all target OS families.

## Optional AI track · local and cloud

- [ ] **T38 · Define provider ports, content selection and consent controls.** R11 R20 · Requires T09, T11.
  - Capture synthetic requests and prove rejected or changed content never leaves the machine.
- [ ] **T39 · Deliver OpenAI-compatible and Anthropic-compatible connection profiles with credential isolation.** R20 · Requires T38.
  - Test custom host, port, base path, API key, model entry and synthetic connection probes. Exercise Chat Completions, Responses and Messages, user-hosted offline service, cloud consent and cancellation. No bundled model runtime.
  - Resolve one connection and model per repository and operation. Explain inheritance offline. Block deleted profiles and denied destinations without fallback.
- [ ] **T40 · Integrate all ten AI journeys across terminal and desktop.** R20 · Requires T39, T29, T37.
  - Exercise [AI scenarios](AI.md) using deterministic fixtures. Reject stale, invented or unauthorized effects.
- [ ] **T41 · Qualify providers and disabled mode.** R11 R20 · Requires T40.
  - Run the AI acceptance gates, verify no sensitive logs and repeat core workflows with inference disabled.

## Definition of done

Each task includes a runnable positive and negative test, a documented failure path and updated user-facing examples. For mutations add dry-run, interruption, replay and permission tests. Attach evidence to the task, run dependency checks and verify output contains no credentials. Keep tasks open when required environments are unavailable. A release candidate requires the entire [test matrix](TESTING.md).
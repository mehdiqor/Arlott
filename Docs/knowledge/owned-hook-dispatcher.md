# Own only the hook dispatcher Arlott installed

**Status** · Verified locally on Windows x64 (local foundation) and macOS ARM64 (local, per-worktree and global suite/CLI); T12 partial

**Reviewed** · 2026-12-29

**Area and references** · Git adapter, R10, T12, T13, L04, [hooks design](../HOOKS.md), [requirements](../REQUIREMENTS.md), [implementation backlog](../IMPLEMENTATION-PLAN.md)

## Context

Arlott must chain user and team hooks without deleting another tool's configuration. It also needs repeated installation to be safe and removal after an external edit to preserve the newer state. The legacy L04 failure removed a local `core.hooksPath` that Arlott never installed; see [the predecessor decision](hook-ownership.md).

## Evidence

The [hook fixtures](../../crates/git/tests/hooks.rs) isolate global Git configuration, use disposable repositories with spaces in their paths and invoke real Git. They verify:

- Installation over a custom local hooks directory and over the default hooks directory, including `pre-commit` and `commit-msg` chaining plus preservation of `.sample` and unrelated files.
- One existing hook invocation per Git action before and after installation, and a no-op identical reinstall that leaves the state bytes and hook output unchanged.
- Exact restoration of the prior local value or its absence on removal, including a follow-up uninstall that changes nothing.
- Preservation and `OwnershipConflict` reporting for an external `core.hooksPath` change, a modified wrapper, an extra dispatcher file, a worktree-scope override and a missing state file that still points at Arlott.
- No mutation when Git cannot be started, and pass-through of a blocking hook's stderr and nonzero exit status.
- Detection of Husky from a `.husky` directory, an effective hooks path or hook markers, and of Lefthook and pre-commit from configuration files or generated hook markers. Installation lists every detected manager that lacks explicit `HookInstallOptions::chain` consent and still changes nothing; consent then chains the existing effective hooks directory.
- Explicit consent for global installation, recording and chaining a previous global hooks directory, leaving an unrelated repository on its default hooks, idempotent repeat installation, repair of a changed global wrapper, preservation of an external global configuration change, restoration of the prior global setting and removal.
- Per-worktree installation with `extensions.worktreeConfig=true` under `<git_dir>/arlott/worktree`, isolated between the main checkout and a linked worktree, chaining a custom worktree hooks path or the prior effective directory, idempotent repeated install, restoration of the prior worktree setting or absence, and independence from the repository-local setting. Worktree inspection and repair cover missing and modified wrappers while a disabled extension is reported as invalid state; manager detection requires explicit worktree chaining consent.
- Refusal and preservation for a missing or disabled `extensions.worktreeConfig` with existing state, a modified or missing worktree wrapper, an unexpected dispatcher file and an external worktree `core.hooksPath` change. Fresh digest-bound worktree repair restores owned files; uninstall refuses and leaves external configuration, state and files intact.
- Read-only `inspect_hooks` findings for healthy, missing, modified, non-executable, unexpected, ambiguous, missing-state, stale-version, broken-chain and disabled-worktree-extension states. `apply_hook_repair` restores missing directories and owned wrapper bytes or modes across local, worktree and global scopes only while the plan digest is fresh, rejects a stale plan without overwriting the newer edit, and leaves configuration conflicts for manual resolution.

The CLI integration fixtures in [apps/cli/tests/hooks.rs](../../apps/cli/tests/hooks.rs) run the packaged executable against disposable repositories with isolated home and global Git configuration. They verify read-only status and doctor output, local install idempotence with real Git hook chaining through a commit, double uninstall restoring the default hook, Husky conflict refusal followed by `--chain husky` consent, doctor findings and digest-bound repair with stale-digest rejection, refusal and restoration around global installation with prior global hooks path preservation, and per-worktree installation on a linked checkout with isolated status/doctor output, `--worktree`/`--global` conflict rejection, extension gating, repair, disabled-extension refusal and restoration.

Run:

```text
cargo test -p arlott-git --test hooks --all-features --locked
cargo test -p arlott --test hooks --all-features --locked
```

The implementation is in [the hook adapter](../../crates/git/src/hooks.rs), the CLI commands in [apps/cli/src/hooks.rs](../../apps/cli/src/hooks.rs) and exports in [the Git crate](../../crates/git/src/lib.rs).

## Decision and rationale

Keep local ownership metadata under the repository's common Git directory at `arlott/hook-installation.json`, outside tracked files, and place local dispatcher wrappers in `arlott/hooks`. Keep per-worktree ownership metadata under the checkout's Git directory at `arlott/worktree/hook-installation.json` and wrappers in `arlott/worktree/hooks`; this keeps worktree state distinct from repository-local state even in the main checkout where `git_dir` equals `common_dir`. Keep global ownership metadata in the user configuration directory at `arlott/hook-installation.json` and global wrappers beside it, resolving `XDG_CONFIG_HOME` first, `APPDATA` on Windows and `~/.config` otherwise. Each state records the dispatcher directory, the previous setting or its absence, the chained hooks location and a SHA-256 digest for every wrapper. The Git adapter uses `serde`, `serde_json` and `sha2` for this state and digest handling, and the [workspace architecture allowlist](../../scripts/check-architecture.mjs) records those approved registry dependencies.

Install repository-local configuration by default. Resolve the currently effective hooks directory through Git so a global or system setting is chained rather than overwritten, record the local value separately, and set local `core.hooksPath` to the absolute dispatcher directory. Per-worktree installation requires `extensions.worktreeConfig=true` rather than enabling it implicitly, reads `core.hooksPath` at worktree scope and writes the exact `config.worktree` file, records the prior worktree value or absence separately and chains the hooks directory effective before installation. Inspect and uninstall report or refuse disabled worktree configuration when ownership state exists. Generate executable POSIX wrappers for the default hook events plus existing hook files. Each wrapper uses `exec` with the original arguments, inherits standard input and output, exits zero when the original is absent, and single-quotes the recorded path. Write temporary files, synchronize, set executable permissions on Unix and atomically rename. Keep the earlier Git configuration active while wrappers are staged under a recorded installation intent.

Manager detection only inspects bounded regular files and known repository paths; it never runs a detected tool. Husky, Lefthook and pre-commit are reported with evidence paths and trigger a collision refusal unless the caller passes explicit chaining consent for each manager. Global installation requires a `GlobalHookConsent` proof token, changes only global configuration, and generates wrappers that resolve the previous global hooks path per repository: absolute paths directly, relative paths from the repository top level and absence from the repository's common hooks directory. Unrelated repositories therefore remain on their default hooks. Removing a global dispatcher restores only the recorded global value or absence and never touches local configuration.

A repeat install verifies the state schema, exact local, worktree or global setting, effective dispatcher path and every recorded file digest before returning `changed: false`. A different configured value, a worktree override of a local dispatcher, a missing or extra dispatcher file or modified wrapper returns `OwnershipConflict` without mutation. Doctor uses the same ownership checks to produce stable finding codes, managed file lists and diffed repair changes. Repair recomputes the current status, requires the previewed digest to match, restores only owned dispatcher files or directories, preserves committed progress on interruption and refuses stale plans, configuration conflicts and unexpected entries. Without installation, pending installation or removal state, uninstall is a no-op unless the scoped setting points at the Arlott dispatcher, which reports `MissingState`. Worktree uninstall requires `extensions.worktreeConfig` while state exists.

### Interrupted install and repair

Each install scope writes `hook-installing.json` before creating live wrappers. A retry regenerates the wrapper contents and validates them against the recorded fingerprints. With the previous scoped Git setting still active, it accepts only a subset of intact owned wrappers and fills missing files. If Git already points at the dispatcher, all wrappers and effective configuration must verify before the retry promotes the intent to `hook-installation.json`. Manager and global consent checks still apply. Doctor reports `hook.install_pending` and uninstall preserves the pending state.

The repair digest binds the scope, event, path fingerprint and expected replacement to the exact original bytes, permissions or absence. The displayed diff is for review. Repair saves the approved fingerprints in the initiating checkout's Git directory before replacing any files. On replay it checks the original digest under the same ordered scope locks, accepts exact existing results, and writes remaining files only when their original fingerprints match. The receipt contains fingerprints and metadata. Doctor exposes the original digest through `hook.repair_pending`. A changed configuration, unknown entry or newer wrapper edit blocks replay. A separately reviewed fresh digest can replace stale approval metadata. If there are no applicable file changes, the fresh plan only clears the stale receipt. Wrapper replacements are prepared outside the live hooks directory so a process exit during staging cannot poison its ownership check.

The [CLI fixtures](../../apps/cli/tests/hooks.rs) cover partial installs and external edits in all three scopes, exact-byte repair approval, and Unix process termination before and after Git activation and between repair writes across local and global scopes. The interrupted repair test checks both resuming the original approval and replacing it with a new preview after an external edit. Run `cargo test -p arlott -p arlott-git --test hooks --all-features --locked`. The two hook suites passed 32 tests on Linux x64 with Git 2.39.5. The CLI suite passed 13 tests on Windows x64 with Git 2.45.1.windows.1.

### Interrupted uninstall

Removing dispatcher files while Git still pointed at the dispatcher could bypass a previously installed blocking hook. Uninstall now verifies the active setting and all wrappers before renaming the ownership record to `hook-removal.json` in the same directory. It restores the scoped Git configuration before deleting wrappers. The receipt persists until cleanup completes. During retry, an active dispatcher must still be intact. When Git already names the recorded previous setting, missing owned wrappers are expected and all remaining entries must still match ownership. Doctor exposes `hook.removal_pending` and withholds repairs for that scope.

Arlott uses stable advisory lock files for install, repair and removal. A worktree lock is kept inside its Git directory, a local lock in the common Git directory and a global lock beside the Arlott configuration directory. The operating system releases these locks when a process exits. Git and other editors do not honor these locks. Arlott checks scoped configuration immediately before restoring it and after the write. Replacing an existing Git setting still has a race with external writers between that first check and the write. Worktree restoration names the exact worktree config file so a concurrent extension change cannot redirect it to local configuration.

See [the CLI fixtures](../../apps/cli/tests/hooks.rs) for Git configuration lock failure, interrupted cleanup, process termination before and after Git restores the setting on Unix, and external edit preservation.

## Consequences and verification

Without recorded ownership and live verification, a later user change could be overwritten or an unrelated local hooks path removed. Without effective-path verification, a worktree-scope `core.hooksPath` would silently defeat the local setting. Without atomic writes, repair rollback and plan freshness, a failed install or repair could leave a partial dispatcher or overwrite a newer edit.

This is a partial T12 implementation and T12 remains open. The CLI exposes `hooks install/uninstall/status/doctor/repair` for repository-local, per-worktree and user-global scope, requires explicit `--chain` manager consent, `--worktree` for checkout-local configuration and `--global --consent-global` for global installation, reports hook findings in the stable JSON envelope and applies repairs only for the previewed digest; workflow and automation wiring is still pending. An existing unowned worktree-scope override is refused by local installation, while owned worktree installation requires `extensions.worktreeConfig=true` and chains the prior effective hooks directory. Workflow integration and the shared R10 task-forwarding gate remain open. Hook task graphs, normalizing forwarded arguments, pre-push stdin spooling and recursion guards belong to T13. The local foundation passed native Windows x64 fixtures, the current 16-test adapter suite passed macOS ARM64 fixtures, and the seven-test CLI suite passed macOS ARM64 with real Git hook execution.

The [Windows CLI failures](https://github.com/mehdiqor/Arlott/actions/runs/51979286866/job/160711775240) involved verbatim paths passed to Git for global configuration and linked worktrees. Simplify representable paths at the Git boundary and in fixture configuration. Both hook suites passed locally on macOS. Both hook suites also passed in the [Windows workspace run](https://github.com/mehdiqor/Arlott/actions/runs/52600286778/job/162764117211), closing D06.

## Revisit when

T11 closes and workflow or automation wiring exposes hook commands beyond the CLI, additional fault injection is needed, or T13 adds task execution and forwarded-event limits. Update the [hooks index](README.md) and the T12 backlog entry with that evidence.

# Independent hook manager

Use the [Git hook contracts](https://git-scm.com/docs/githooks) for arguments, standard input and blocking behavior. Hook-only mode requires no branch profile or provider login.

## Install, repair and remove

1. Discover the effective hooks directory and origin of each setting, including global, repository and worktree configuration. Check existing scripts and Husky, Lefthook or pre-commit ownership.
2. Default to local installation. Present an integration snippet for an existing manager or an explicit chaining plan. Refuse collisions without a choice. Per-worktree installation is explicit, requires `extensions.worktreeConfig=true`, stays isolated to that checkout and chains the effective lower-scope hooks directory. Global installation needs separate consent and must leave unrelated repositories inactive.
3. Record previous value, scope, absence, dispatcher identity, wrapper checksums and the Arlott executable path outside tracked files. Prepare executable LF wrappers, verify the tool path and write atomically. Record installation intent before writing wrappers. Keep the prior Git hooks active until all owned wrappers verify. Reinstalling an identical version is a no-op.
4. Wrappers invoke `arlott hooks run EVENT --forward ORIGINAL -- "$@"` to run configured tasks before forwarding original arguments and input. For pre-push spool bounded data once and replay it to each consumer. Guard against recursion with `ARLOTT_HOOK_ACTIVE`. Serialize commit message editors. Preserve nonzero blocking exits.
5. Doctor reports broken paths, changed scripts, stale versions and unavailable tools. Repair shows a diff. On uninstall verify live ownership, record removal intent, restore the previous Git setting atomically while the target configuration still matches the verified bytes, and then remove matching owned wrappers. Preserve external edits, including competing writes during replacement, and report ownership conflicts.

Use `arlott hooks status`, `hooks doctor`, `hooks repair --digest DIGEST`, `hooks install [--chain MANAGER]` and `hooks uninstall` for repository scope. Pass `--worktree` to `install` or `uninstall` for checkout-local configuration; installation requires `extensions.worktreeConfig=true` and otherwise exits 6. Pass `--global` to `install` or `uninstall` for user-global configuration; global installation also requires explicit `--consent-global`.

If an install was interrupted, `hooks doctor` reports `hook.install_pending`. Rerun the original `hooks install` command with the same scope and required consent flags. Arlott resumes verified staging or finalizes an already active dispatcher.

If a repair was interrupted, doctor reports `hook.repair_pending` and shows the original approval digest and remaining changes. Rerun `hooks repair --digest DIGEST` from the checkout that approved it. Arlott accepts wrappers that still match the approved input or have already reached the approved result. If a newer edit blocks the retry, doctor reports `hook.repair_stale` and offers a fresh plan. Review the current diff and approve its new digest, or restore the original inputs to resume the old approval.

If an uninstall was interrupted, `hooks doctor` reports `hook.removal_pending`. Rerun `hooks uninstall` with the original scope. A pending removal prevents reinstall and repair in that scope. If the setting or wrapper contents changed externally, or a wrapper is no longer executable, resolve the reported ownership conflict before retrying.

Run `arlott hooks run EVENT [--forward PATH] -- ARGS...` to execute the configured `hooks.EVENT` task graph. Built-in tasks reuse repository validation policy; executable tasks require a content-bound trust grant before launch. Read-only tasks run concurrently up to four, writer tasks are serialized, and the default 300-second timeout terminates the process tree. Output and findings are reported in declaration order. Pre-push input is limited to 1 MiB and replayed to every task and the forwarded hook once. `commit-msg` and `prepare-commit-msg` runs share a per-checkout editor lock. Exit 3 reports unavailable trust infrastructure, 4 a denied trust check, 1 a failed or timed-out task, 130 cancellation, otherwise the forwarded hook exit code passes through.

| Event | Default contract |
|---|---|
| pre-commit | inspect staged objects and branch, protect partial staging |
| prepare-commit-msg | optional template and issue suggestion, preserve merge and amend inputs |
| commit-msg | validate the provided message file with repository comment rules |
| pre-push | validate every ref update, including creation, deletion and protected pushes |
| pre-rebase, pre-merge-commit | evaluate history and merge restrictions where Git invokes these hooks |
| post-checkout, post-merge, post-commit, post-rewrite | report status or refresh derived data. Failure cannot undo the prior Git action. |

## Task graph fragment

```yaml
hooks:
  pre-commit:
    - id: branch
      builtin: validate-branch
    - id: styling
      executable: cargo
      args: [fmt, --check]
      include: ["**/*.rs"]
      after: [branch]
      timeoutSeconds: 30
```

Apply [trust checks](SECURITY.md) before launching commands. File filters select whether tasks run. Clearly label tasks that read the full working tree. Independent read-only tasks may execute concurrently up to a bounded limit. Serialize writers. On blocking failure cancel dependents, drain output and report in declaration order. Terminate timed-out process trees. Never silently stage modified files.

Verify through real Git invocations with paths containing spaces, CRLF, multiple ref updates, untrusted script changes, a missing binary and external edits between install and uninstall. Re-run mandatory policies in CI because local hooks can be bypassed.
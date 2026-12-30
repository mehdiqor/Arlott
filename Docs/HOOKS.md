# Independent hook manager

Use the [Git hook contracts](https://git-scm.com/docs/githooks) for arguments, standard input and blocking behavior. Hook-only mode requires no branch profile or provider login.

## Install, repair and remove

1. Discover the effective hooks directory and origin of each setting, including global, repository and worktree configuration. Check existing scripts and Husky, Lefthook or pre-commit ownership.
2. Default to local installation. Present an integration snippet for an existing manager or an explicit chaining plan. Refuse collisions without a choice. Per-worktree installation is explicit, requires `extensions.worktreeConfig=true`, stays isolated to that checkout and chains the effective lower-scope hooks directory. Global installation needs separate consent and must leave unrelated repositories inactive.
3. Record previous value, scope, absence, dispatcher identity and checksums outside tracked files. Prepare executable LF wrappers, verify the tool path and write atomically. Roll back owned writes on failure. Reinstalling an identical version is a no-op.
4. Forward original arguments and input. For pre-push spool bounded data once and replay it to each consumer. Guard against recursion. Serialize commit message editors. Preserve nonzero blocking exits.
5. Doctor reports broken paths, changed scripts, stale versions and unavailable tools. Repair shows a diff. On uninstall verify live ownership, record removal intent, restore the previous Git setting, and then remove matching owned wrappers. Preserve external edits and report ownership conflicts.

Use `arlott hooks status`, `hooks doctor`, `hooks repair --digest DIGEST`, `hooks install [--chain MANAGER]` and `hooks uninstall` for repository scope. Pass `--worktree` to `install` or `uninstall` for checkout-local configuration; installation requires `extensions.worktreeConfig=true` and otherwise exits 6. Pass `--global` to `install` or `uninstall` for user-global configuration; global installation also requires explicit `--consent-global`.

If an uninstall was interrupted, `hooks doctor` reports `hook.removal_pending`. Rerun `hooks uninstall` with the original scope. A pending removal prevents reinstall and repair in that scope. If the setting or wrapper contents changed externally, or a wrapper is no longer executable, resolve the reported ownership conflict before retrying.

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
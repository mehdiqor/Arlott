# Command and terminal contract

All invocations start with `arlott`. With no arguments open the dashboard only on an interactive terminal. Show help on redirected input. Never prompt in a hook or CI. Unknown commands return usage errors with suggestions.

| Group | Proposed syntax | Effect |
|---|---|---|
| Setup | `init --profile gitflow`, `doctor`, `status`, `config validate/show/migrate` | preview config, inspect dependencies, explain sources and migration diff |
| Checks | `validate branch [name]`, `validate commit --file PATH`, `validate history --base X --head Y`, `validate pr ID` | deterministic findings, no repository edits |
| Work | `feature start NAME [--worktree]`, `feature finish`, `hotfix start VERSION`, `hotfix finish`, `sync` | plan typed transitions, refuse implicit rebases |
| Custom | `workflow list`, `workflow plan ACTION`, `workflow run ACTION` | preview or run an allowed transition |
| Commit | `commit [--type T --scope S --subject TEXT --issue ID]` | wizard or flags, validate proposed message, commit staged files only |
| Review | `pr create/list/status/checkout/review/merge/close/reopen/ready/update` | resolve PR/MR by ID or exact head and base, reject ambiguity |
| Release | `release preview/start/finish [VERSION] [--project NAME]`, `changelog generate` | preview impacts, cut release, verify and tag |
| Checkout | `worktree list/add/open/remove/prune` | inspect registered paths, print path for open, confirm cleanup |
| Hooks | `hooks install/uninstall/status/doctor/repair/list/run/enable/disable` | repository scope unless explicit global flag |
| Extensions | `plugin list/install/verify/remove`, `trust inspect/status/grant/revoke` | separate installation from permission |
| Recovery | `operations list/status/inspect/history/resume/abort/recover` | require an ID for changes, preview recovery effects |
| Shell | `completion bash/pwsh/zsh/fish`, `--help`, `--version` | emit script or text without modifying shell profiles |

Slash-separated verbs denote alternatives. Use `--repo PATH`, `--remote NAME`, `--dry-run`, `--mode safe|interactive|automated`, `--non-interactive`, `--no-color`, `--json` or `--format sarif` for findings. Honor NO_COLOR. Safe mode asks once for a reviewed plan, Interactive confirms steps, Automated needs an external policy grant. Noninteractive alone never authorizes changes.

## Implemented internal commands

`arlott --help` and `arlott --version` work without Git. The internal slice shows help when invoked without a command. `doctor` checks Git availability. `status` reports HEAD, worktree, index and conflict entry counts, registered worktrees, configured remote names, upstream ref and shallow history. Unstaged and untracked file scans are deferred.

`validate branch` checks the current branch, including an unborn branch. On a detached HEAD, pass the branch explicitly with `arlott validate branch NAME`. A CI job can supply a branch from trusted event metadata as that argument. Explicit validation works offline and outside a checkout. The current built-in check verifies ref syntax and requires lowercase ASCII letters, digits, hyphens and dots in slash-separated components. Each component begins and ends with a letter or digit.

Use `--json` to emit the versioned result for doctor, status, branch validation, [configuration commands](CONFIGURATION.md) and command errors. Help and version use their text output. The internal commands run non-interactively and read repository state without writing it.

## Stable output v1

```json
{"schemaVersion":1,"command":"validate branch","status":"failed","exitCode":1,"operationId":null,"findings":[{"ruleId":"branch.name","severity":"error","actual":"Payment","suggestion":"payment"}]}
```

Write one JSON document to stdout. Send diagnostics to stderr. Keep stable IDs independent of language. Include the commit ID and project when relevant. Add fields compatibly and version breaking changes.

| Exit | Meaning |
|---|---|
| 0 | success, including valid preview and explicit help |
| 1 | rule violation |
| 2 | invalid invocation or configuration |
| 3 | Git, provider, plugin or dependency unavailable |
| 4 | blocked by trust, permission or missing authorization |
| 5 | waiting for external action, report operation ID |
| 6 | conflicting state or ambiguous recovery |
| 7 | unexpected internal error |
| 130 | user cancellation |

A required CI gate accepts only zero. Pollers may schedule a later status query on 5. Prioritize operational failures over incomplete validation results.

## TUI flow

Dashboard shows repository, worktree, active profile, branch, planned version and paused operations. Select a task, inspect affected objects and file diffs, confirm, then display completed and pending steps. Esc before confirmation cancels without writes. During execution request cancellation at a safe boundary. On restart offer resume with the last observed remote state. Provide keyboard-only navigation, plain-text alternatives, narrow-terminal fallback and no color-only statuses. Test resizing during a diff and interruption during remote waits.
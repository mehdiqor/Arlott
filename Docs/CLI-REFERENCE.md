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
| Hooks | `hooks install/uninstall/status/doctor/repair/run`; proposed `hooks list/enable/disable` | repository scope unless explicit worktree or global flag |
| Extensions | `plugin list/install/verify/remove`, `trust inspect/status/grant/revoke` | separate installation from permission |
| Recovery | `operations list/status/inspect/history/resume/abort/recover` | require an ID for changes, preview recovery effects |
| Shell | `completion bash/pwsh/zsh/fish`, `--help`, `--version` | emit script or text without modifying shell profiles |

Slash-separated verbs denote alternatives. Use `--repo PATH`, `--remote NAME`, `--dry-run`, `--mode safe|interactive|automated`, `--non-interactive`, `--no-color`, `--json` or `--format sarif` for findings. Honor NO_COLOR. Safe mode asks once for a reviewed plan, Interactive confirms steps, Automated needs an external policy grant. Noninteractive alone never authorizes changes.

## Implemented internal commands

`arlott --help` and `arlott --version` work without Git. The internal slice shows help when invoked without a command. `doctor` checks Git availability. `status` reports HEAD, worktree, index and conflict entry counts, registered worktrees, configured remote names, upstream ref and shallow history. Unstaged and untracked file scans are deferred.

`validate branch` checks the current branch, including an unborn branch. On a detached HEAD, pass the branch explicitly with `arlott validate branch NAME`. A CI job can supply a branch from trusted event metadata as that argument. Explicit validation works offline and outside a checkout. The current built-in check verifies ref syntax and requires lowercase ASCII letters, digits, hyphens and dots in slash-separated components. Each component begins and ends with a letter or digit.

Use `--json` to emit the versioned result for doctor, status, branch validation, [configuration commands](CONFIGURATION.md) and command errors. Help and version use their text output. The internal commands run non-interactively and read repository state without writing it.

## Commit messages and templates

Run `arlott validate commit --file MESSAGE` for the same offline message rules used by the template preview. A worktree configuration supplies its commit policy when present. Use `--config PATH` to select a policy explicitly and `--trusted PATH` to enforce an independently supplied baseline. Standalone files work with the built-in policy and no Git installation.

Run `arlott commit --preview --type feat --scope cli --subject "validate commit messages"` to render and check a template. In a terminal, omitting the type or subject opens the wizard. Supply both flags for JSON or non-interactive runs. Optional flags include `--body`, `--issue` and `--breaking DESCRIPTION`. The preview displays the proposed message and preserves HEAD, the index and working files.

The Conventional and custom presets accept a header marker or a breaking trailer. A stricter project can require both forms for a breaking commit. The Angular-style preset adds type, body and summary checks. The Gitmoji preset takes a Unicode intention or shortcode and uses breaking trailers. [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/), [Angular guidelines](https://github.com/angular/angular/blob/main/contributing-docs/commit-message-guidelines.md), [Gitmoji specification](https://gitmoji.dev/specification)

## History and review checks

`arlott validate history --base BASE --head HEAD --json` resolves both revisions to full object IDs and checks the commits reachable from HEAD outside BASE. Use `--require-ancestor` when BASE is the previous revision of a push. Use `--forbid-from REF` to add a separate incoming-ancestry check against a pinned revision. JSON reports an empty range independently of rule failures and identifies the commit for each finding.

Current history validation requires a complete local checkout. Shallow history, unavailable or ambiguous revisions and unreachable previous revisions return blocked status. The command uses local objects and the caller can supply a complete authorized clone.

Validate supplied review metadata offline with `arlott validate pr --source feature/api --target develop --title "feat: add API checks"`. Set the expected target under `merge.feature.target` or pass `--expected-target` from trusted policy. Use `--action` to select a different route and `--body-file` to include the review body. The source rule, target rule and message rules are evaluated independently.

Pass `--trusted POLICY.yaml` from a protected source to enforce its mandatory settings and apply its narrowly scoped exceptions. The result lists applied exceptions and any remaining findings.

## Workflow plans

`arlott workflow list` shows guarded routes and `arlott workflow plan ACTION --json` previews a route against the selected checkout. Use `--config PATH` to choose another policy, `--target BRANCH` to resolve a branch role and `--remote NAME` when review routing is ambiguous. See [workflow plans](WORKFLOWS.md#read-only-route-plans) for profile and guard details.

## Trust inspection

Use `arlott trust inspect` to preview a content manifest and `trust grant` to save the reviewed digest in the operating system credential store. `trust status` checks the current manifest and `trust revoke` removes its grant. See [trust commands](SECURITY.md#installed-trust-commands) for required manifest inputs.

## Worktree management

Use `arlott worktree list` to inspect registered worktrees with their path, HEAD, branch, locked, bare and prunable state. `arlott worktree open --root PATH --path PATH --branch NAME` (alias `worktree add`) validates path containment, symlinks, Windows reparse points, case collisions, branch occupancy, existing refs and free space on the destination filesystem without changing refs or files; pass `--confirm` to create the linked checkout and print its path in text mode. `--minimum-free-bytes BYTES` sets the required free-space floor (default 67108864), JSON reports `space.availableBytes` and `space.requiredBytes`, and an insufficient volume exits 6 with `worktree.insufficient_space` before any directory or ref is created. `arlott worktree remove PATH --head OBJECT_ID` previews cleanup blockers against the expected HEAD shown by `worktree list`; pass `--confirm` to remove only a clean, unlocked checkout at that exact tip. `arlott worktree prune` previews stale registrations and `--confirm` prunes registration metadata without deleting any directory. `worktree remove` exits 6 when blockers remain; JSON reports stable blocker IDs and the open/remove/prune preview state. Workflow start and cleanup share these Git guards.

Use `arlott workflow start ACTION --target BRANCH --root PATH --path PATH --json` to preview a local start route such as `hotfix.start`. Repeat it with `--approve DIGEST` using the returned `bindingDigest` to open a linked checkout and record its `worktreeId`. Use `arlott workflow cleanup WORKTREE_ID --json` from another checkout of the same repository to preview removal at the recorded HEAD, then pass the cleanup preview's digest with `--approve`. Cleanup keeps the branch. It refuses to delete a locked, changed, or untracked checkout. After an interruption, repeat the approved command to reconcile its journal. The per-user state directory can be selected with `ARLOTT_STATE_DIR`.

`arlott workflow commit [--message TEXT] --json` previews committing only the staged index on the current branch, preserving unstaged and untracked changes. `arlott workflow sync [--source BRANCH] [--strategy NAME] --json` previews integrating the source branch (defaulting to the integration branch or production fallback) into the clean current branch. Supported strategies are `fast-forward-only` (the sync default), `merge-commit`, `no-fast-forward`, `squash` and `rebase`. `arlott workflow finish ACTION [--target BRANCH] [--strategy NAME] [--message TEXT] --json` previews a local finish route whose steps are `merge`, `verify-landing` and optionally `back-merge`; for example a custom route can add `back-merge` with `followUp: integration`. Finish defaults to the configured route policy and applies the strategy only when the plan is a local merge route. A `rebase` strategy is rejected when the route includes a `back-merge` step.

Repeat any of these commands with `--approve DIGEST` to execute the exact previewed plan. Preview creates no operation or journal state, and a wrong or changed approval exits 6. Protected branches configured under `workflow.protected` are rejected before mutation with exit 4 and `workflow.protected_target`. Commit, merge and back-merge fail with exit 6 without changing refs when the target checkout is dirty or has untracked files, or when a merge would overwrite local work. A sync conflict, or a finish/back-merge conflict in a checked-out target worktree, stops with exit 6 and leaves the active Git merge or rebase state in place; resolve the files, stage them and repeat the same approval to continue or finalize only that pinned operation. Replaying a completed approval returns its original receipt without a duplicate write.

## Hook management

Use `arlott hooks status` and `arlott hooks doctor` to inspect repository-local, per-worktree and user-global dispatchers, detected Husky, Lefthook and pre-commit managers, existing hooks and repair findings without changing configuration or files. `hooks doctor` exits 1 when an error finding exists and prints a repair digest and diff. `hooks repair --digest DIGEST` applies only that previewed plan and rejects a stale digest with exit 6.

`arlott hooks install` installs or verifies the owned repository-local dispatcher. Pass `--worktree` to install or verify a dispatcher isolated to the current checkout; this requires `extensions.worktreeConfig=true` and otherwise exits 6 with `hooks.worktree_config_required`. Each scope chains the hooks directory effective before installation, records its prior value or absence, and restores only that setting on uninstall. Detected third-party managers require explicit `--chain husky`, `--chain lefthook` or `--chain pre-commit` consent. `hooks install --global --consent-global` requires separate consent for global Git configuration, and `hooks uninstall --global` restores the recorded prior value. `hooks uninstall` removes only owned files and configuration while leaving externally changed state intact. Installation records the running Arlott executable; wrappers invoke `hooks run` to execute configured tasks and forward the original hook. `hooks doctor` reports `hook.tool_unavailable` if that executable disappears or loses its executable bit. Use `--json` for the stable result envelope with hook findings; text mode prints paths, states and repair diffs.

`arlott hooks run EVENT [--forward PATH] -- ARGS...` runs the configured task graph for one event through the shared trust, filtering, serialization and forwarding rules. Built-in tasks reuse repository validation policy and executable tasks require a matching content-bound trust grant. Read-only tasks run concurrently up to a bound, writers are serialized, timeouts terminate process trees and output reports in declaration order. The wrapper passes `--forward` to replay the original hook after tasks succeed. See [hook execution](HOOKS.md#task-graph-fragment) and [hook task execution](knowledge/hook-task-execution.md).

## Release previews

Use `arlott release preview` to calculate a version and tag from a pinned local revision. `arlott changelog generate` renders the changelog for the same inputs. See [release previews](RELEASE.md#read-only-release-previews) for maintenance lines, channels and version schemes. In configured [monorepos](RELEASE.md#monorepo-planning), repeat `--project NAME` to select projects whose changes seed the plan.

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
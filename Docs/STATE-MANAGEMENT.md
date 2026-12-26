# Operation state and recovery

Arlott uses SQLite for durable local progress and reconstructs shared milestones from Git and [provider evidence](PROVIDERS.md). No server process is required. A command or CI invocation runs until it finishes or reaches a checkpoint. To continue after the terminal closes, invoke `arlott operations resume <id>` on a machine with access to the repository. No polling continues after exit.

## Authority and identity

| Fact | Authoritative source | Recovery boundary |
| --- | --- | --- |
| Local changes, index, active merge, worktree paths | Current checkout and Git common directory | Resume a conflict only where its actual files and index exist. |
| Intended steps and observed outcomes | Local journal with ordered events | Recheck every external effect after interruption. |
| Remote branch tips, tags and target reachability | Newly fetched remote refs and Git objects | A shallow boundary or missing object requires more evidence. |
| PR identity, reviews, checks and landing | Authenticated provider API | Closed without merge ends the attempt. A stale CI success is insufficient. |
| Allowed actions | Current trusted policy, local consent and host restrictions | Remote metadata cannot grant trust, supply commands or override local restrictions. |

Generate an opaque operation ID once. Scope remote identity by provider origin and immutable repository ID. Use a sanitized canonical remote identity for plain Git and require confirmation when aliases cannot be resolved. Locally map each clone to a random ID bound to its resolved Git common directory. Give worktrees separate IDs. Retain the source repository ID for forks. A changed remote or reused path requires identity checks before recovery.

## SQLite model

Use a per-user database under the OS application state directory, outside the checkout. Restrict access to the user. Store credentials in the OS credential store. Make caches disposable and manage trust separately from operation data.

| Record | Keys and essential fields |
| --- | --- |
| Repository and worktree | Clone ID, remote identity, common directory, worktree ID, local path, last HEAD |
| Operation | Repository ID and operation ID, kind, schema version, plan digest, policy digest, state, generation, timestamps |
| Step | Operation ID and stable step ID, dependencies, action, expected refs, effect key, status, attempt, evidence |
| Event | Operation ID and monotonic sequence, prior and next state, step ID, reason code, redacted outcome, UTC timestamp |
| Reservation | Resource key, owner, generation, lease expiry, heartbeat |
| Observation cache | Remote identity, principal, object and revision, result, expiry |

Apply ordered schema upgrades in a transaction with a recoverable backup. A newer unsupported schema opens for diagnostics only. Test upgrades from every supported version with paused operations. Keep transactions short, bound busy retries and never hold a transaction across a network call or user prompt. See [SQLite transaction semantics](https://www.sqlite.org/lang_transaction.html), the [current journal implementation](knowledge/sqlite-journal-migrations.md) and the [local execution foundation](knowledge/execution-approval-reconciliation.md).

## State transitions

- **Created → Validating → Running.** Resolve inputs and permissions. Freeze the reviewed plan including selected refs, strategy, project versions and hashes. A preview has no operation side effects.
- **Running → WaitingForApproval, WaitingForCI, WaitingForMerge, ConflictDetected or Paused.** Record the exact blocker and next action before exit. On resume always enter Validating. A changed plan requires renewed consent or an explicit automated policy.
- **Running → Completed.** Every required postcondition is observed. A merged release with an outstanding back-merge stays pending.
- **Failed** records a specific failure and any effects already applied. Permit recovery through revalidation only for explicitly recoverable failures. **Aborted** ends scheduling after recording remaining effects and cleanup. Completed and aborted operations are immutable. Link a separate operation for compensation.

## Execute one effect

1. Reserve resources in stable order across the Git common directory, worktree, affected refs and release version. Use an OS lock for local mutation and a conditional generation update in SQLite. Independent worktrees may proceed when resources are disjoint. Release live locks during long waits and recheck all conditions upon return.
2. Persist an intent and unique effect key derived from repository, action, target, version and expected revision. Record the previous values and content hashes of files Arlott may change. Keep any necessary private backup local.
3. Re-read conditions immediately before writing. Use conditional remote updates and provider-side guards when available. Run one action and inspect its actual effect. Persist evidence and the next step atomically in SQLite.
4. If interrupted between action and receipt, reconcile first. Adopt a matching effect. Retry only after proving absence and safety. Stop on conflicting or inconclusive evidence. A timeout does not establish absence. There is no global transaction across Git, SQLite and an HTTP API.

## Cross-machine handoff

The proposed durable handoff is an opt-in team setting. Use the same repository access boundary as the release, with a restricted fast-forward-only branch `arlott-state/<id>` per shared operation. Before enabling, verify writer restrictions, namespace availability, CI filters and exclusion from release and branch discovery. Show the metadata destination during planning. If those controls are unavailable, use evidence-only recovery below. Never create tracking branches on a fork implicitly.

- The first checkpoint has independent root history. Each subsequent commit has the observed checkpoint as its single parent. Store one bounded versioned JSON document with operation ID, repository ID, workflow kind, generation, plan digest, expected refs and OIDs, PR IDs, tags, completed milestone names and pending intent. Use a dedicated automation identity where available. Disclose that commit author metadata is visible to repository readers.
- Validate fetched objects without checking them out. Reject unknown schema, unexpected paths, excessive size, inconsistent identity or rewritten ancestry. Never include local files, command strings, raw logs, access tokens, approval grants or trust settings.
- Publish a claim before a shared mutation using a normal [fast-forward Git push](https://git-scm.com/docs/git-push). Competing children of the same checkpoint cannot both advance that branch. On rejection fetch again and reconcile. An outstanding claim blocks takeover until the old worker is confirmed stopped and its effect reconciled. A clock timeout alone cannot fence a delayed provider request. Never force-push state.
- Serialize competing operations targeting the same release through the team's shared CI concurrency control or a single designated writer. Separate operation branches provide no mutual exclusion across different IDs. If exclusive execution cannot be established, require supervised handoff for nonconditional writes.
- **Evidence-only recovery** uses the operation marker on the PR, exact source and target identities, release refs and tags. On a fresh machine, request the PR URL if discovery is incomplete. Reconstruct only steps justified by the trusted workflow and confirmed facts. Refuse ambiguous candidates. An unpublished local commit, missing journal and absent shared evidence cannot be reconstructed remotely.
- Retain active checkpoints. For completed work archive the outcome under team policy and offer explicit cleanup of owned tracking refs after verifying their tips. Local history cleanup must preserve unresolved intents.

## Protected release example

A release PR lands as commit M while the original machine is offline. CI resumes with the operation ID, authenticates independently and verifies M against the merged PR and target history. If the branch advanced to N, the release tag still points to M. Adopt an existing tag only when its peeled target, annotation and required signature agree. Use an integration branch pinned to M for the back-merge if later main commits must be excluded. Resume from another workstation and verify the second PR before marking completion.

## Failure tests

| Injected fault | Required result |
| --- | --- |
| Process dies after pushing the tag | Resume adopts the validated tag. A different target stops with no rewrite. |
| Provider accepts creation but loses response | Exactly one matching PR is adopted. Multiple matches require inspection. |
| Two agents resume from the same generation | One claim wins. The losing worker performs no mutation. |
| SQLite is missing or corrupt | Preserve the damaged file, rebuild verified shared state and block local-only steps. |
| Policy, identity or plugin digest changes | Revalidate permissions and require local trust before executing anything new. |
| User edits a file after failure | Abort preserves the edits and offers a manual recovery diff. |
| Abort follows a public release | Report tags, PRs and releases that remain. Never silently remove public history. |
| CI starts without remote access | Local inspection remains available. Required remote checks report unavailable and block progress. |
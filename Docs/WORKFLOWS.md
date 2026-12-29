# Workflow engine

Compile profiles into one graph of branch roles and guarded transitions. A role has a matcher, a base resolver and permitted targets. Each action has prerequisites, strategy, ordered effects and completion evidence. Custom profiles use the same schema and validation as built-ins. Allow repeated work cycles across actions. Reject cyclic dependencies inside a single operation.

| Profile | Start and finish | Release / incident |
|---|---|---|
| [Classic](https://nvie.com/posts/a-successful-git-branching-model/) | feature from develop back to develop | release from develop to main, tag landed revision and return fixes to develop. Hotfix from production to main and active release, otherwise develop. |
| [GitHub Flow](https://docs.github.com/en/get-started/using-github/github-flow) | short change from default branch via review to that branch | fix via the same path. Release from an approved landed revision. |
| GitLab Flow preset | feature into default branch via MR | promote through configured environments or use version branches with explicit backports. Stop if promotion order is missing. |
| [Trunk-based](https://trunkbaseddevelopment.com/) | very short branch or explicitly allowed direct trunk commit | cut from trunk or a configured maintenance ref. Apply age warnings and verify backports. |
| Custom | resolve named source and target roles | route fixes and tags using explicit rules. No hidden develop dependency. |

### Custom example fragment

```yaml
workflow:
  profile: custom
  roles:
    stable: {name: main}
    topic: {prefix: "work/"}
  transitions:
    - action: submit
      source: topic
      destination: stable
      guards: [valid-history, clean-index]
      steps: [push, open-review, verify-merge]
```

Resolve every role to exactly one candidate or ask for an explicit value. Reject same-ref merges. A branch name cannot prove origin. Evaluate forbidden ancestry using the full graph and pinned IDs. On ambiguity or shallow history, identify missing evidence, request authorized fetch or block the gate.

## Read-only route plans

Use `arlott workflow list` to see the routes in the selected configuration. Run `arlott workflow plan feature.start --target feature/payments --json` from the matching branch to preview a start. Finish plans use the configured destination role and merge target. Use `--remote NAME` if multiple configured remotes qualify for a review route.

Plans include the observed worktree, policy digest, pinned refs, ordered effects and dependencies. A start pins the source and records that the target ref must be absent. The plan records provider review approval as a condition for merge, and verified landing as a condition for tagging and back-merge. Plans report prospective writes, risks and conditional local compensation.

Classic finish routes use the configured development branch. Classic hotfix finish selects one active release branch for back-merge or uses development when none exists. GitHub Flow and GitLab Flow use the configured production branch for feature reviews. GitLab promotion and backport routes require an explicit `environment` or `maintenance` role respectively. Trunk workflows support `allowDirectTrunk: true` for a staged commit plan and an explicit maintenance role for a maintenance release or backport.

Custom transitions reference named roles. Give overlapping matchers distinct `priority` values. The role with the highest matching priority wins. An action with multiple matching destination branches requires `--target`. A custom merge step requires a merge policy for its action. Supported steps are the built-in effect names returned by the preset route listings, including `create-branch`, `checkout-branch`, `push`, `open-review`, `verify-review`, `merge`, `verify-landing`, `tag`, `back-merge`, `cherry-pick` and `commit`.

## Rule evaluation

- Validate Git ref syntax first. Then apply lowercase templates, ticket pattern, reserved refs and protected actions. An exception names a rule, context, reason and expiry. It cannot waive unrelated review checks.
- Support [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/) with optional scope and breaking marker or footer. Stricter scope and combined marker/footer requirements are explicit choices. Include Angular, Gitmoji and custom presets. Keep type lists, multiple scopes, path inference, subject limits, body and trailer checks configurable.
- Parse issue IDs independently of online verification for Jira, GitHub Issues, GitLab Issues and Azure Boards. Treat unresolved mandatory lookups as unavailable. Handle merge, revert, fixup, squash and bot commits with named policies. Validate final squash text separately.
- Enumerate commit IDs in the exact outgoing range, then read each message preserving empty records. Distinguish no changes, empty message and failed history read. For a first push require an explicit base policy. For deletion apply protected-ref rules. For force updates inspect the new range and require authorization.
- Support local, pull-request, auto-merge and manual modes. Explicitly map fast-forward-only, merge commit, no-fast-forward, squash and rebase to provider capabilities. Do not silently substitute strategies. Verify squash and rebase via the landed revision and review evidence.

## Protected release example

For release/2.0.0 open review to main. Wait for approvals and CI. If hotfix/1.9.1 lands first, tag its actual production revision, route it into the active release and refresh required checks. Pause if multiple releases qualify. Finish 2.0.0 from the reviewed head, tag its landed commit and open the return review to develop. Keep the operation pending until this review lands. Confirm the fix reached develop before offering cleanup.

## Worktree isolation

Use [Git worktree](https://git-scm.com/docs/git-worktree) discovery and resolve the common repository directory separately from each index. Check branch occupancy, path containment, symlinks, Windows reparse points, disk availability and case collisions. Never move dirty changes implicitly. Track the created checkout and its expected tip. Refuse removal after drift, lock, untracked files or local edits. Distinguish stale registration pruning from deleting a directory. Show a cleanup preview. Allow unrelated worktrees to progress while serializing shared ref updates.

The standalone CLI exposes `worktree list/open/remove/prune` with preview-before-confirm output; removal pins the expected HEAD and open previews check destination disk availability against a configurable minimum before mutation. Use `workflow start` and `workflow cleanup` for operations that bind these guards to preview approval, a durable worktree ID and shared execution reservations. An approved hotfix opens a sibling checkout from the pinned production revision. Cleanup removes only the tracked checkout and keeps its branch.

The standalone CLI also executes local `workflow commit`, `workflow sync` and `workflow finish` plans from digest-approved previews. Commit writes only the staged index. Sync and finish map the selected strategy explicitly to Git operations without substituting another strategy; protected branches are rejected before mutation. A rebase strategy is not accepted for a route with a back-merge step. A dirty or untracked target checkout blocks merge and back-merge, and a conflict leaves the pinned Git merge or rebase state for manual resolution before repeating the same approval. Preview records no operation state, and replaying a completed approval does not duplicate writes. See [local workflow effects](knowledge/local-workflow-effects.md).
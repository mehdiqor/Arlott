# Arlott knowledge base

Start with the affected module or a task ID. Consult the linked evidence before changing behavior. [Roadmap](../ROADMAP.md) tracks work. These notes explain why decisions were made and when to revisit them.

| Area | Note | Status | Related work |
|---|---|---|---|
| Git and CI | [Why incomplete history must block a required check](git-shallow-history.md) | Verified | R13, T02, T07, L03, L07 |
| Git backend | [Keep Git observations tied to the selected checkout](git-snapshot-observation.md) | Verified | R13, T02 |
| CLI and CI | [Require an explicit source branch on detached HEAD](cli-branch-context.md) | Verified | R01, R12, T03, L01, L02 |
| Distribution and providers | [Packaging and provider preflight](packaging-provider-preflight.md) | Partial verification; package archives verified locally on macOS | R04, R06, R16, T04, D01 |
| Configuration | [Resolve both formats through one policy schema](configuration-policy-resolution.md) | Verified | R03, T05 |
| Commit validation | [Evaluate breaking syntax and required scope independently](commit-message-policy.md) | Verified | R05, T06, L05 |
| Review checks | [Bind exceptions to one rule and exact subject](review-exception-boundaries.md) | Verified | R02, R05, T07, L05, L06 |
| Workflow | [Pin a guarded plan to observed refs and roles](guarded-workflow-plans.md) | Verified | R02, T08, T11 |
| Trust and credentials | [Bind a grant to current executable and dependency bytes](content-bound-trust.md) | Verified | R11, T09, T11, T16, T38 |
| Releases | [Preview tags and qualified promotion](release-preview.md) | Release policy and workflow | R06, T31, T32 |
| Releases | [Select a baseline from reachable tags by precedence](reachable-release-baselines.md) | Verified | R07, T25, T26, T28 |
| Monorepo | [Compute dependent bumps from pinned version files](pinned-monorepo-dependencies.md) | Verified | R08, T26, T27 |
| Monorepo | [Apply manifest edits as guarded byte patches](transactional-manifest-edits.md) | Verified on macOS ARM64 | R08, T27, D14, D15 |
| Desktop | [Bind repository handles to their native window](window-scoped-desktop-sessions.md) | Verified | R18, T33 |
| Git graph | [Build graph pages from pinned Git history](pinned-graph-history.md) | Verified on Windows and macOS; snapshot memory limits on macOS | R13, R19, T34, D03 |
| Desktop | [Bind desktop approvals to checkout state](desktop-workflow-approvals.md) | Verified on macOS, Windows and Linux | R18, T36 |
| Desktop graph | [Keep commit selection independent of the graph renderer](window-scoped-graph-viewport.md) | Verified on Windows and macOS; memory ledger on macOS | R19, T35, D03 |
| Storage | [Make operation revisions atomic in SQLite](sqlite-journal-migrations.md) | Verified locally on Windows | R16, T10, T11, T23 |
| Execution | [Bind consent and reconcile local effects after interruption](execution-approval-reconciliation.md) | Verified locally on Windows; T11 partial | R09, T11, T15 |
| Workflow execution | [Execute local workflow effects with pinned refs and recoverable conflicts](local-workflow-effects.md) | Verified locally on Windows | R02, R09, T11, T15 |
| Worktrees | [Guard worktree creation and cleanup with a registry and path checks](worktree-isolation-registry.md) | Verified on macOS, Linux and native Windows | R14, T14, T15 |
| Hooks | [Preserving hooks owned by other tools](hook-ownership.md) | Legacy finding and design decision | R10, T12, T13, L04 |
| Hooks | [Own only the hook dispatcher Arlott installed](owned-hook-dispatcher.md) | Verified locally; CLI, manager detection, per-worktree scope, global consent and install, atomic configuration replacement, repair and uninstall recovery; T12 partial | R10, T12, T13, L04, D11 |
| Hooks | [Run hook task graphs with trust, bounded concurrency and forwarding](hook-task-execution.md) | Verified locally on macOS ARM64 | R10, T12, T13, D12 |
| AI | [Why model routing stops on a denied destination](ai-routing-privacy.md) | Design decision | R20, T38–T41 |
| Workspace | [Verify architecture boundaries with Cargo metadata](cargo-architecture-boundaries.md) | Verified | R17, T01 |
| QA | [Cross-interface regression audit](local-cross-interface-regression-audit.md) | Five defects fixed and verified locally. Outstanding native and release checks. | R09, R12, R18, R19, T29, T30, D16–D20 |

## Maintaining the index

Copy the [note template](TEMPLATE.md) to a descriptive file name for each new topic. Add a row linking the note, mark its status and connect it to the relevant work. Record an actual observation only when evidence exists. Use **Proposed**, **Design decision**, **Verified** or **Superseded** as appropriate. For a replacement, keep the old link and point readers to the current decision.

Use [the repository instructions](../../AGENTS.md) for the full maintenance process.
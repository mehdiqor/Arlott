# Legacy behavior and risks

Arlott should preserve the convenience of quick local feedback and repeatable CI checks. The largest risks are a successful check that never evaluated a rule, an incomplete set of commits and accidental changes to another tool's hooks.

## Evidence

These observations describe a private predecessor. The source locations identify the reviewed snapshot for maintainers. The examples below use synthetic data. They can serve as independent regression fixtures without access to the original repository.

The probes ran on Windows with Git 2.45.1.windows.1 and .NET SDK 10.0.400. An isolated copy of the CLI was built and run against disposable repositories with isolated Git configuration and a local bare remote. A result of zero means the process reported success. These probes establish legacy behavior only. [Acceptance tests](TESTING.md) define the proposed checks for Arlott.

| ID | Evidence and impact | Source location |
| --- | --- | --- |
| L01 | **Reproduced.** A misspelled command, `check-mrr`, printed help and returned zero. A typo in a pipeline can silently disable the job's check. | Program.cs 46, 221–237 |
| L02 | **Reproduced.** Running `check-branch` outside a repository and on a detached HEAD returned zero in both cases. The CLI discards the Git exit code and treats empty output as success. | Program.cs 49–57 |
| L03 | **Reproduced.** A range containing one empty commit message failed as if the range were empty. Appending a valid commit made that same invalid commit disappear from the result. Splitting on NUL with trimming and empty entry removal loses records. | GitFlowRules.cs 224–250 |
| L04 | **Reproduced removal.** Set local `core.hooksPath` to `.custom` in a fresh repository. Running `uninstall --local` removed the setting despite no prior installation. **Inspection** also shows installation replaces the selected path without saving its previous value and writes into a shared directory. Global scope is the default. | HookInstaller.cs 7–30, Program.cs 9, 35–44 |
| L05 | **Inspection.** Fixed integration branches, branch exemptions, mandatory scopes, vocabulary checks and a coupled breaking marker and footer encode one team's conventions. Release routing assumes a second integration branch and fetching requires both branches. A project with different branch names cannot configure these rules. | GitFlowRules.cs 7–42, 120–165, 175–208 |
| L06 | **Reproduced.** After locally ignoring the source branch, a merge request with both an invalid target and an invalid title passed. This affects runners that inherit the setting. The existing tests explicitly expect this broad exception. | GitFlowRules.cs 167–175, GitFlowRulesTests.cs 349–377 |
| L07 | **Reproduced.** With an all-zero previous revision, validation of a tip with an invalid parent failed in a full repository and passed in a depth-one clone of that tip. The same event can yield opposite decisions depending on available history. | Program.cs 104–130, GitFlowRules.cs 229–250 |
| L08 | **Reproduced.** A feature merging both divergent integration tips passed a check intended to exclude changes from the other line. A one-way ancestor comparison cannot distinguish divergence from a valid history. | GitFlowRules.cs 253–297 |

## Fixtures worth retaining

**Mixed messages, L03.** Start from a known base. Use `git commit --allow-empty --allow-empty-message -m ""`, then add a commit with the subject `fix(cli): handle errors`. Keep the original base fixed. Compare the selected IDs to `git rev-list <base>..<tip>` before inspecting messages. Empty file changes and empty messages are independent.

**Shallow checkout, L07.** Use an invalid parent and a valid tip. Clone through Git transport with `--depth=1 --no-local` and verify the shallow flag. Run the same event against both copies. An all-zero boundary needs a documented event-specific rule. A job that requires complete history cannot silently validate just the tip.

**Divergence, L08.** Start two lines from A. Add D to the intended line and S to the other. Branch from D and merge S into it at M. Give every commit a valid subject.

```text
A --- D --- M   feature
 \         /
  ---- S --
```

The merge bases of M with each line are D and S. Neither is an ancestor of the other. If policy forbids incoming changes unique to the other line, check reachability of those changes. If policy only constrains the target, this graph can be valid. A graph alone cannot establish the branch name used at creation.

## Coverage gap

The reviewed tests exercise message and branch rules, mocked history, ignored branches and generated hook files. They leave the executable's exit behavior, real record boundaries, incomplete graphs and hook ownership exposed. Keep fast rule tests and add process-level checks against disposable repositories. Reimplement the behavior independently using public examples and synthetic fixtures.
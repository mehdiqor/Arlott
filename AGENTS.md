# Working on Arlott

Arlott is a public, dual-licensed Git client and workflow manager. The design describes intended behavior. Verify current capabilities against the checkout and tests before claiming they exist.

## Before each task

1. Read [the live roadmap](Docs/ROADMAP.md), [knowledge index](Docs/knowledge/README.md) and any instructions closer to the files being changed. Check the current branch and working tree. Preserve unrelated work.
2. Identify the relevant milestone, requirement and task IDs. Read the matching [acceptance criteria](Docs/REQUIREMENTS.md), [backlog](Docs/IMPLEMENTATION-PLAN.md), design pages and knowledge notes. Search `Docs/knowledge/` by module, symptom and ID even if the index looks incomplete.
3. Check dependencies and conflicting decisions. Surface unresolved conflicts instead of silently adopting stale advice. Keep planning and implementation separate when the user requests documentation only.

## Keep the roadmap current on every task

Update `Docs/ROADMAP.md` in the same change as the work, including documentation, maintenance and research. Record the outcome, evidence and next step. For work with no delivery impact, update the handoff without inflating feature progress.

- The roadmap owns the current focus, milestone and feature checklists, blockers, newly discovered scope and handoff. `Docs/IMPLEMENTATION-PLAN.md` owns task completion, dependencies and detailed acceptance evidence. Keep both consistent. Count only checked T tasks in the implementation total.
- Start by marking the active work and its IDs. Keep unfinished items unchecked. For a blocker record the cause, impact and the exact action that unblocks progress. Mark partially delivered work explicitly.
- Add newly discovered modules, missing edge cases, defects, dependencies and follow-ups immediately. Give each a stable unused ID, affected module, reason, acceptance condition and dependencies. Mark unapproved additions as proposed. When accepted, add the requirement and task as needed and link them in both directions. Never renumber existing IDs.
- Check off a task only after its acceptance tests pass. Include a reproducible check or evidence link. Reopen failed items. Complete a milestone or feature only when all related checks pass. Recalculate totals, update the next ready task and explain any scope changes or deferrals.
- Before handoff, compare the actual diff with the roadmap. Check links and IDs and include the tracker updates in the same commit when committing is authorized.

## Preserve knowledge as work happens

When a decision, design rationale, non-obvious constraint, gotcha, failure, workaround or recurring consideration could affect future work, create a focused Markdown note under `Docs/knowledge/` before finishing. Use [the template](Docs/knowledge/TEMPLATE.md) and a stable lowercase kebab-case name such as `git-shallow-history.md`.

- Record the context, evidence, decision, alternatives, consequences, verification and when to revisit. Distinguish proposals from tested facts. Link the relevant tasks, code, tests or public sources.
- Add the note to [the knowledge index](Docs/knowledge/README.md) and link it from the related roadmap entry or design document. If an existing note covers the same subject, update it. When a decision changes, preserve the reason and link both the superseded and replacement notes.
- Consult these notes again when debugging, changing an affected module or reviewing a pull request. Correct outdated guidance as part of the change. Use synthetic examples only. Keep credentials, private paths, internal project names, customer content and raw logs out of the repository.

## Release impact

- For each task and commit, classify the release impact as none, patch, minor or major against the published contract and record it in the handoff or pull request.
- Use the highest impact since the last published tag when preparing a release. Apply the zero-series policy before 1.0. Update version metadata and lockfiles for an authorized release and keep published versions immutable. Follow the [versioning and 1.0 policy](Docs/VERSIONING.md).

## Engineering boundaries

- Follow [architecture](Docs/ARCHITECTURE.md) and [workspace boundaries](Docs/SOLUTION-STRUCTURE.md). Keep Rust domain rules independent of the UI, storage and providers. Share handlers across CLI, TUI, Desktop and automation.
- Use gitoxide for verified read paths and Git CLI for mutations. Recheck the intended worktree and revisions before writes. Preserve user edits. Treat external code and model output as untrusted. Follow [security](Docs/SECURITY.md) and [AI consent](Docs/AI.md).
- Write repository documentation in English. Use relative Markdown links. Avoid unrelated formatting changes, generated archives and trailing newlines in edited files.
- Follow [the test plan](Docs/TESTING.md). Use disposable repositories for Git tests. Run applicable formatting, build, lint and focused regression checks when their toolchains exist. For documentation verify relative links, task dependencies, totals and staged whitespace. Report missing checks honestly.
- Keep commits focused and use `type(scope): description`. Commit or push only when requested. Never force-push shared history. Report what changed, verification, blockers and the next step.

## Context Management

- Delegate extensive repository analysis to @analyzer.
- Avoid loading large files directly into the primary context.
- Request concise findings with file and line references.
- Use analyzer results for implementation decisions.
- Keep implementation and final decisions in the primary agent.
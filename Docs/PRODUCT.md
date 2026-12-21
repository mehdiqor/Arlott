# Arlott | Git workflow manager

**Revised Rust and Desktop implementation brief for 1.0 · proposed design for review.** Arlott is a Rust Git client and workflow manager with a standalone Tauri desktop application, CLI, TUI and automation. Arlott helps a developer finish a change, helps reviewers enforce repository rules and lets a release manager resume a publication from another machine. A repository can enable just hooks or validation. No Arlott server is required.

## Try the design on one change

A developer runs `arlott feature start payment --worktree`. Arlott shows the selected base commit, new path and proposed branch. With approval it creates an isolated checkout. The original checkout retains its staged and unstaged work.

After `arlott commit`, `arlott feature finish` validates the outgoing range and proposes a pull request. The terminal can close after creation. CI reads trusted policy, evaluates the same rules and reports findings against the exact head. After review, `arlott operations resume <id>` checks the actual merge result. Cleanup is offered only for the matching clean worktree.

During release, the owner sees which packages changed, why each version moved, and which dependency references will change. A new clone can recover published progress. Local edits and private approvals stay on their original machine.

## Reading order

| Decision | Planning documents |
|---|---|
| Scope, milestones and completion | [Requirements](REQUIREMENTS.md) · [Roadmap](ROADMAP.md) · [Implementation backlog](IMPLEMENTATION-PLAN.md) |
| Module ownership and dependency rules | [Architecture](ARCHITECTURE.md) · [Solution structure](SOLUTION-STRUCTURE.md) |
| Optional local and cloud assistance | [AI scenarios, consent and tests](AI.md) |
| Desktop client | [Desktop](DESKTOP.md) · [Graph engine](GIT-GRAPH.md) |
| What users see | [Commands and TUI](CLI-REFERENCE.md) · [Configuration](CONFIGURATION.md) |
| Branches, releases and packages | [Workflows](WORKFLOWS.md) · [Release and monorepo](RELEASE.md) |
| Review and handoff | [Providers](PROVIDERS.md) · [State management](STATE-MANAGEMENT.md) |
| Running third-party code | [Trust](SECURITY.md) · [Hooks](HOOKS.md) · [Plugin SDK](PLUGIN-SDK.md) |
| Evidence and shipping | [Legacy findings](LEGACY-ANALYSIS.md) · [Testing](TESTING.md) · [Distribution](DISTRIBUTION.md) |

## Open-source product and optional services

**Agreed direction.** Release Arlott as free, open-source software for individuals and organizations. The full planned 1.0 product includes Desktop, CLI, TUI, automation, workflow and release management, the plugin SDK and AI integrations. Using these features requires no paid Arlott subscription. Users remain responsible for any third-party API, compute or hosting fees they choose to incur.

Future revenue may come from optional managed hosting, support contracts, training or enterprise integration services. These are future possibilities, outside the 1.0 backlog. Preserve an independent path for users who supply their own infrastructure. No Arlott billing system or hosted account is needed for local workflows.

**Source license.** Arlott's original code is planned for dual licensing under `MIT OR Apache-2.0`. Recipients choose either the [MIT License](https://opensource.org/license/mit) or the [Apache License 2.0](https://www.apache.org/licenses/LICENSE-2.0). Document this choice in the README and contribution guide. Confirm rights for both options before accepting contributions. Third-party dependencies and separately licensed assets retain their own terms. See [release checks](DISTRIBUTION.md).

## Decision status

The product name, capabilities and architectural choices in the requirements table are agreed. File names, syntax, storage details, numerical targets, unconfirmed library choices and sequencing are engineering proposals for validation. Commands illustrate planned behavior. This package contains planning documents only.

Publish from a new public repository. Use independently authored code, examples and artwork. Keep internal defaults, package feeds, credentials, repository paths and private test fixtures out of public artifacts. Review rights, package names, brand clearance, license and disclosure of the legacy analysis before publication. No registry reservation or publishing permission is implied.

## Review gates

Before freezing contracts, prove one clean-clone recovery and one blocked untrusted hook. Before release, provide a provider and platform evidence matrix. If a capability depends on account tier, report the exact limitation and safe manual path. Missing mandated checks must block completion. No silent reduction of the 1.0 scope.
# Acceptance requirements for 1.0

All rows belong to 1.0. Milestones establish build order. The examples below are minimum acceptance scenarios for the [backlog](IMPLEMENTATION-PLAN.md).

| ID | Agreed capability | Observable acceptance |
|---|---|---|
| R01 | Arlott, modular Git management | Start with validation only in a source-only repo. No hooks, network, branch edits or database setup required for a pure message check. |
| R02 | Classic Git Flow, GitHub Flow, GitLab Flow, trunk-based and custom | Run one feature and one urgent fix per profile. Reject undefined edges with the permitted targets. |
| R03 | YAML and JSON with schema | Equivalent files yield identical plans. Editor completion works. Unknown keys include file, location and remedy. |
| R04 | GitHub, GitLab, Azure DevOps and Bitbucket | On each service create a review, observe required checks, record a review decision, merge and verify the resulting revision. |
| R05 | Built-in and custom rules, commit creation and Rust SDK for WASM and external plugins with Marketplace | Same invalid subject yields the same rule ID in hook, CLI and CI. A separately built extension adds a rule without rebuilding Arlott. |
| R06 | Native archives, Cargo, desktop installers and package managers | Verify install, upgrade, run and removal for each channel in [Distribution](DISTRIBUTION.md). |
| R07 | Complete release management and monorepos | Preview a shared-library change, release selected packages with correct tags and notes, rerun with no duplicate publication. |
| R08 | Intelligent version and dependency edits | Show old/new constraints, affected dependents and file diffs. Refuse ambiguous edits. Approved changes preserve unrelated formatting. |
| R09 | Safe default, Interactive and Automated | Cancel the initial plan with no changes. Pause between interactive steps. A noninteractive run with missing authorization fails without prompting. |
| R10 | Independent hook manager | Install twice alongside an existing manager, run filtered parallel and sequential tasks, enforce timeouts and restore prior behavior on removal. |
| R11 | Content-based trust | Modify a referenced script after approval. Execution stops before the changed code runs, even on a previously trusted branch. |
| R12 | CLI, full TUI and automation | Complete a feature through each interface with equivalent plan steps. Redirected output contains no terminal control codes. |
| R13 | Hybrid gitoxide reads and Git CLI writes | Domain tests run without Git. Real backend covers spaces, Unicode, missing executable, cancellation and nonzero statuses. |
| R14 | Standalone and workflow-integrated worktrees | Open a hotfix while another checkout is dirty. Preserve its index. Refuse to remove a checkout with untracked files. |
| R15 | Full PR/MR lifecycle | Wait for CI, process review changes, merge, back-merge and clean up across sessions. A new head invalidates stale decisions. |
| R16 | Local SQLite and remote recovery | A second authorized machine resumes from remote evidence without copying secrets, local paths or prior machine trust. |
| R17 | Modular monolith and Clean Architecture | CI rejects a dependency from Domain to a provider, database or terminal library. CLI, TUI and Desktop share application handlers. |
| R18 | Full desktop client with Rust, Tauri, React and TypeScript | Complete the [desktop scenarios](DESKTOP.md) including partial staging, history editing, review and release on all target operating systems. |
| R19 | Custom Rust graph engine and Canvas/WebGL | Validate [graph fixtures](GIT-GRAPH.md), stable paging, selection, context loss and rendering budgets. |
| R20 | Optional [local and cloud AI](AI.md) via user-configured OpenAI-compatible and Anthropic-compatible endpoints | Verify host, port, API key, multiple connections, global defaults, per-repository and per-operation model selection, manual model entry, no bundled runtime, all ten assistance scenarios, offline fallback to manual work, explicit outbound authorization and independent approval of effects. |

## Operating limits to make visible

Local Git actions work offline when required objects and approved extensions are available. Remote actions report unavailable services and preserve progress. Git cannot reconstruct unpublished working files on a fresh machine. A hook is local feedback. Required remote checks and protected refs enforce team policy.

The supported surface is explicit. Document tested Git versions, provider editions, authentication scopes, terminal types and release adapters. Never interpret an unknown protection rule as permission.
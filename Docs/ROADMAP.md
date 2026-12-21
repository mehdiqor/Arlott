# Arlott 1.0 · Live roadmap

[Implementation tasks](IMPLEMENTATION-PLAN.md) · [Acceptance criteria](REQUIREMENTS.md) · [Knowledge base](knowledge/README.md) · [Maintenance rules](../AGENTS.md)

## Current handoff

| Measure | Current state |
|---|---|
| Stage | M1 foundation implementation started. |
| Implementation | **0 / 41** tasks verified · **0 / 20** features accepted |
| Active development | T01 · R17 · Workspace and dependency checks implemented and verified locally. Hosted CI verification remains. |
| Next ready | T02 and T04 after T01 acceptance |
| Blockers | T01 acceptance awaits the first hosted Linux, Windows and macOS matrix run. A pushed branch or pull request will trigger it. Provider and signing access remain unverified for later tasks. |
| Latest update | Pinned Rust and Node.js, established the Domain and Application workspace, and verified a clean Windows build and the forbidden-edge regression. See [verification](knowledge/cargo-architecture-boundaries.md). |

## Project preparation

- [x] Publish the [product brief](PRODUCT.md), [design](ARCHITECTURE.md) and acceptance backlog on GitHub.
- [x] Document the dual license and publish both [MIT](../LICENSE-MIT) and [Apache-2.0](../LICENSE-APACHE) texts.
- [x] Establish [agent instructions](../AGENTS.md), progress tracking and a searchable [knowledge index](knowledge/README.md).

## Milestone checklist

Complete each milestone after its tasks and demonstration pass. The parallel tracks overlap the main sequence. Use task prerequisites to choose the next item.

- [ ] **Milestone** (Tasks) · Demonstration
- [ ] **M1 · Foundation** (T01–T04) · Build a read-only path from the terminal to a real Git repository. Prove process failure cannot look like success.
- [ ] **M2 · Policy and validation** (T05–T08) · Deliver an independently useful offline validator with an identical CI contract.
- [ ] **M3 · Execution and trust** (T09–T13) · Establish the safety boundary before any automatic writes.
- [ ] **M4 · Local workflows and extensions** (T14–T17) · Complete a feature and an urgent fix offline with real Git.
- [ ] **M5 · Review and remote recovery** (T18–T24) · Run protected review workflows across all four providers and two machines.
- [ ] **M6 · Releases** (T25–T28) · Publish a multi-project release and recover safely from partial completion.
- [ ] **M7 · Interface and release qualification** (T29–T32) · Certify the complete experience on supported platforms before making a public release.
- [ ] **Desktop** (T33–T37) · Complete the [desktop journeys](DESKTOP.md) and [graph checks](GIT-GRAPH.md).
- [ ] **AI** (T38–T41) · Pass the [provider and disabled-mode checks](AI.md).

## Feature and module checklist

Each R ID maps to an [acceptance scenario](REQUIREMENTS.md). Use the [backlog](IMPLEMENTATION-PLAN.md) for individual task checkboxes and evidence. Some tasks serve several features.

- [ ] R01 · Modular, offline Git checks · T03, T30
- [ ] R02 · Five workflow profiles and transition rules · T07, T08, T15
- [ ] R03 · YAML, JSON, schema and migration · T05
- [ ] R04 · GitHub, GitLab, Azure DevOps and Bitbucket adapters · T04, T18–T22, T24
- [ ] R05 · Commit rules, Rust SDK, WASM and external plugins, Marketplace · T06, T07, T16, T17, T37
- [ ] R06 · Native installers and package channels · T04, T31, T32
- [ ] R07 · Version planning, changelogs, release and back-merge · T25, T28
- [ ] R08 · Monorepo dependency analysis and safe manifest edits · T26, T27
- [ ] R09 · Safe, interactive and automated execution with conflict recovery · T11, T15
- [ ] R10 · Independent hook manager and task runner · T12, T13 · [ownership](knowledge/hook-ownership.md)
- [ ] R11 · Trust grants, credentials and redaction · T09, T16, T38, T41
- [ ] R12 · CLI, TUI and automation contracts · T03, T29
- [ ] R13 · Hybrid Git engine and snapshot correctness · T02, T34 · [history pitfalls](knowledge/git-shallow-history.md)
- [ ] R14 · Worktree creation, isolation and cleanup · T14
- [ ] R15 · PR lifecycle, provider approvals and protected merges · T18–T24, T28
- [ ] R16 · SQLite journal and remote handoff · T04, T10, T23
- [ ] R17 · Rust workspace and dependency boundaries · T01, T30, T32
- [ ] R18 · Tauri desktop, staging, conflicts and workflow designer · T33, T36, T37, T30
- [ ] R19 · Rust graph layout and Canvas/WebGL rendering · T34, T35, T37, T30
- [ ] R20 · Optional AI, model selection and consent · T38–T41, T30 · [routing](knowledge/ai-routing-privacy.md)

## Discoveries and scope changes

No untriaged items. Replace this line with an unchecked entry when work is found. Include a stable ID, module, status, reason, dependencies, expected result and evidence or next action. Preserve deferred and completed decisions with their rationale. Keep proposals outside delivery totals until accepted.

## Parallel desktop track

T33–T37 cover the Tauri desktop, hybrid Git graph, Canvas/WebGL views and complete Git workflows. Begin T34 after T02 and T33 after T03. Both converge at T35. T37 blocks T30 and T31. T32 remains the final review.

## Optional AI track

T38–T41 deliver [local and cloud assistance](AI.md). Start after the trust and execution boundaries exist. The module ships in the proposed 1.0 scope. Activation is optional. T41 gates T30 and T31 alongside T37. All workflows must pass with AI disabled.

## Sequencing

Begin with T01–T03. Run T04 early because unavailable permissions, runners and package names can change the design. T08 and T09 can proceed while commit validation evolves. Provider adapters share one contract and can proceed independently after T18. Start version computation after T07 and T08. Assemble the cross-provider release only once local edits and handoff are proven.

Internal previews may demonstrate partial functionality. All seven milestones belong to 1.0. Estimate dates after the provider and packaging probes have established dependencies and available contributors.

## Go or hold

Hold release for any false green, unapproved execution, lost change, leaked credential, duplicated remote effect, missing required provider evidence or untested advertised target. Channel approval can lag artifact readiness. Track each independently. Review [the backlog](IMPLEMENTATION-PLAN.md) for precise exit conditions.
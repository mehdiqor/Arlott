# Roadmap to Arlott 1.0

| Milestone | Tasks | Demonstration |
|---|---|---|
| M1 · Foundation | T01–T04 | Build a read-only path from the terminal to a real Git repository. Prove process failure cannot look like success. |
| M2 · Policy and validation | T05–T08 | Deliver an independently useful offline validator with an identical CI contract. |
| M3 · Execution and trust | T09–T13 | Establish the safety boundary before any automatic writes. |
| M4 · Local workflows and extensions | T14–T17 | Complete a feature and an urgent fix offline with real Git. |
| M5 · Review and remote recovery | T18–T24 | Run protected review workflows across all four providers and two machines. |
| M6 · Releases | T25–T28 | Publish a multi-project release and recover safely from partial completion. |
| M7 · Interface and release qualification | T29–T32 | Certify the complete experience on supported platforms before making a public release. |

## Parallel desktop track

T33–T37 cover the Tauri desktop, hybrid Git graph, Canvas/WebGL views and complete Git workflows. Begin T34 after T02 and T33 after T03. Both converge at T35. T37 blocks T30 and T31. T32 remains the final review.

## Optional AI track

T38–T41 deliver [local and cloud assistance](AI.md). Start after the trust and execution boundaries exist. The module ships in the proposed 1.0 scope. Activation is optional. T41 gates T30 and T31 alongside T37. All workflows must pass with AI disabled.

## Sequencing

Begin with T01–T03. Run T04 early because unavailable permissions, runners and package names can change the design. T08 and T09 can proceed while commit validation evolves. Provider adapters share one contract and can proceed independently after T18. Start version computation after T07 and T08. Assemble the cross-provider release only once local edits and handoff are proven.

Internal previews may demonstrate partial functionality. All seven milestones belong to 1.0. Estimate dates after the provider and packaging probes have established dependencies and available contributors.

## Go or hold

Hold release for any false green, unapproved execution, lost change, leaked credential, duplicated remote effect, missing required provider evidence or untested advertised target. Channel approval can lag artifact readiness. Track each independently. Review [the backlog](IMPLEMENTATION-PLAN.md) for precise exit conditions.
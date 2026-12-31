# Arlott

**A cross-platform Git client and workflow manager in early development.**

Arlott aims to make the same Git workflow available from a desktop app, a terminal and CI. The workspace uses Rust, Tauri, React and TypeScript.

[Product overview](Docs/PRODUCT.md) · [Roadmap](Docs/ROADMAP.md) · [Implementation checklist](Docs/IMPLEMENTATION-PLAN.md) · [Acceptance criteria](Docs/REQUIREMENTS.md)

## Download the CLI preview

Choose your operating system and CPU on [GitHub Releases](https://github.com/mehdiqor/Arlott/releases). Preview archives include both license texts and a SHA-256 manifest is available for each release. Extract the archive and run `arlott --version`. Install Git to use repository commands. See the [distribution guide](Docs/DISTRIBUTION.md#github-cli-previews) and [versioning policy](Docs/VERSIONING.md).

## Build the workspace

Install [rustup](https://rustup.rs/) and the platform's native linker. On Windows, the default MSVC toolchain uses the Visual Studio C++ Build Tools. The [Rust toolchain file](rust-toolchain.toml) selects Rust, rustfmt and Clippy. Use [Node.js 24.23.0](https://nodejs.org/en/download/archive/v24.23.0) with its bundled npm 11.21.3 for the architecture checks and future frontend work.

```sh
cargo fetch --locked
cargo build --workspace --locked
node scripts/check-architecture.mjs
node scripts/check-package-metadata.mjs
node --test scripts/architecture.test.mjs
```

## A workflow to design for

A developer needs to fix production while a feature is half finished. Arlott should open an isolated worktree, check the proposed fix against the team's rules and start a pull request. After review, a teammate should be able to resume the release from a second machine and verify that the fix reached the active development line.

## Explore the plan

| Area | Design documents |
|---|---|
| Interfaces | [Desktop](Docs/DESKTOP.md) · [Git graph](Docs/GIT-GRAPH.md) · [CLI and TUI](Docs/CLI-REFERENCE.md) |
| Team workflows | [Branching models](Docs/WORKFLOWS.md) · [Configuration](Docs/CONFIGURATION.md) · [Hooks](Docs/HOOKS.md) |
| Collaboration | [Hosting providers](Docs/PROVIDERS.md) · [Recovery](Docs/STATE-MANAGEMENT.md) · [Releases and monorepos](Docs/RELEASE.md) |
| Engineering | [Architecture](Docs/ARCHITECTURE.md) · [Rust workspace](Docs/SOLUTION-STRUCTURE.md) · [Distribution](Docs/DISTRIBUTION.md) |
| Extensions | [Plugin SDK](Docs/PLUGIN-SDK.md) · [Optional AI connections](Docs/AI.md) · [Trust and security](Docs/SECURITY.md) |
| Quality | [Regression cases](Docs/LEGACY-ANALYSIS.md) · [Test strategy](Docs/TESTING.md) |

## Contributing

Start with the [live roadmap](Docs/ROADMAP.md), [repository instructions](AGENTS.md) and [knowledge base](Docs/knowledge/README.md).

Open an issue with the workflow you want to improve, the relevant requirement or task ID and an example of the expected result. Use synthetic data and remove credentials and private repository details. Commands throughout the documentation illustrate planned behavior.

## License

Available under the [MIT License](LICENSE-MIT) or [Apache License 2.0](LICENSE-APACHE), at your option.
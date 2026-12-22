# Rust workspace

Use a [Cargo workspace](https://doc.rust-lang.org/cargo/reference/workspaces.html) with central dependency versions, pinned toolchains and committed lockfiles. Build the React and TypeScript frontend separately.

```text
Cargo.toml · Cargo.lock · rust-toolchain.toml
apps/
  cli/                 command dispatch and automation
  tui/                 terminal views
  desktop/
    src/               React and TypeScript
    src-tauri/         Rust composition root and typed IPC
crates/
  domain/              workflow and operation invariants
  application/         handlers, planner, validation, ports and projections
  git/                 gitoxide reader and Git CLI adapter
  graph/               topology, lane layout and viewport queries
  storage/             SQLite and cache adapters
  config/              YAML, JSON and schema
  manifests/           pinned project discovery and dependency ranges
  security/            trust and credentials
  plugins/             WASM and external host adapters
providers/             github, gitlab, azure-devops, bitbucket
sdk/                   Rust plugin API, SDK and contract tests
packages/              graph renderer, UI, generated wire types
tests/ · benchmarks/ · schemas/ · packaging/ · Docs/
```

## Allowed references

Domain has no dependency on Git, SQLite, Tauri or provider clients. Application owns ports. Adapters implement them. Graph consumes normalized immutable facts. CLI, TUI and Desktop use the same handlers. Only composition roots wire concrete services. SDK types are versioned independently. Fail CI on forbidden Cargo edges, including feature combinations that pull Desktop into CLI builds. The [native desktop Cargo workspace](../apps/desktop/src-tauri/Cargo.toml) owns the Tauri dependency graph and imports application and Git crates from the root workspace.

Start with the smallest buildable workspace. Split modules into crates when independent testing, packaging or a dependency boundary justifies it. Keep provider adapters independent of each other. Hook and automation paths must work without initializing the terminal UI. Third-party plugins depend only on public contracts and must not import domain or storage internals.

## Candidate libraries

Trial clap, Ratatui, Tokio, Serde, rusqlite, reqwest and tracing. Evaluate Wasmtime for the guest runtime. Test terminal restoration, SQLite migrations, cancellation and clean builds on six targets. Validate React keyboard accessibility and large graph rendering in the actual system WebViews. Check licenses and binary sizes before freezing dependency choices. Product builds, official plugins and published packages require no .NET runtime or SDK.
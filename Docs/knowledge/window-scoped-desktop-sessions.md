# Bind repository handles to their native window

**Status** · Verified

**Reviewed** · 2026-12-22

**Area and references** · Desktop, R18, [T33](../IMPLEMENTATION-PLAN.md#desktop-track--run-alongside-m2m7)

## Context

Two desktop windows can show unrelated checkouts or different linked worktrees of one repository. A global current repository would let opening one checkout change the target of an in-flight read in another window.

## Evidence

The [repository registry and fixtures](../../apps/desktop/src-tauri/src/repositories.rs) exercise independent window bindings, invalid cross-window refreshes and handles from replaced or closed bindings. A native WebView smoke test on macOS opened two disposable checkouts with distinct branch names. Refreshing and closing the second window left the first showing its original checkout and branch.

## Decision and rationale

Use the calling native window label and an opaque handle from the Rust registry. A successful folder selection binds the observed repository and worktree to that window. A newer selection supersedes an older selection. A failed read during selection preserves the previous binding. Refresh checks the binding before and after the shared read, and closing a native window invalidates its binding. The [capability](../../apps/desktop/src-tauri/capabilities/workspace.json) exposes the three workspace commands to local workspace windows.

An independent [native Cargo workspace](../../apps/desktop/src-tauri/Cargo.toml) shares the application and Git crates. The root workspace and CLI retain their terminal dependency graph.

## Consequences and verification

From the repository root:

```sh
npm --prefix apps/desktop ci
npm --prefix apps/desktop run build
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml --locked --features custom-protocol
node scripts/check-architecture.mjs
```

The [desktop CI matrix](../../.github/workflows/desktop.yml) runs the frontend build and native Rust checks on Linux, Windows and macOS. Live window interactions were verified on macOS.

## Revisit when

Recheck these boundaries when the bridge gains repository writes, asynchronous subscriptions or persisted window state. Keep the [knowledge index](README.md) current.
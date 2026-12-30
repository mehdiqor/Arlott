# Bind desktop operations to a checkout and its observed state

**Status** · Verified on macOS ARM64, Windows and Linux

**Reviewed** · 2026-12-30

**Area and references** · R18, T36, [desktop journeys](../DESKTOP.md), [window bindings](window-scoped-desktop-sessions.md)

## Context

Two branches can point to the same commit. A path such as `*.txt` can be a literal filename. Resolving a conflict by writing through a symbolic link can modify a file outside the selected checkout.

## Evidence

The [native fixtures](../../apps/desktop/src-tauri/src/workflows.rs) exercise a branch switch between preview and undo, a literal wildcard, a symlink ancestor, stale partial patches, a real SSH signature using a disposable key, rename history and rename/delete resolution. The [React tests](../../apps/desktop/tests/workflows.spec.ts) use a simulated Tauri bridge.

## Decision and rationale

Pin symbolic HEAD in approvals and undo history. Use literal path arguments and reject symbolic links before direct file access. Require the current window handle and a registered worktree with the same common directory before switching. Bind submodule approvals to configuration, index and module state because even a nonrecursive initialization may fetch.

## Consequences and verification

Run `cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml --locked --features custom-protocol` and run `npm run build` and `npm test` from the desktop directory. All 16 native and seven browser tests passed locally. Browser fixtures cannot qualify the OS WebView matrix or a live network.

The [first Windows run](https://github.com/mehdiqor/Arlott/actions/runs/52599443926/job/162761231640) failed when Git initialized fixture configuration. Use compatible paths for the global configuration and checkout, as in [D06](../ROADMAP.md#discoveries-and-scope-changes). The LFS view now uses filter attributes or a bounded pointer with an object ID and size. A version header alone is insufficient. Test fixtures also use the native submodule state `revision-mismatch`.

### Fixture line endings

The [Windows rerun](https://github.com/mehdiqor/Arlott/actions/runs/52600286936/job/162764117883) reached all fixtures but checked out CRLF after cherry-pick and reported three modified files after rebase. The [Git process adapter](../../crates/git/src/process.rs) removes inherited Git environment overrides. Fixture commands bypassed global configuration while the adapter still saw the host default.

Run the compiled native test executable with a disposable HOME containing a Git configuration with `core.autocrlf=true`. Both failures reproduced on macOS ARM64. Setting `core.autocrlf=false` locally in each temporary repository let all 16 tests pass in both environments without weakening byte comparisons or changing user settings.

The [Windows confirmation](https://github.com/mehdiqor/Arlott/actions/runs/52663895815/job/162978660030) passed all 14 applicable tests including both previous failures. Two Unix-only fixtures exercise literal wildcard filenames and SSH signing with rename history. The [Linux job](https://github.com/mehdiqor/Arlott/actions/runs/52663895815/job/162978659890) also passed.

## Revisit when

Recheck these guards for T37 and repeat native qualification on all T30 targets. File metadata checks alone cannot exclude concurrent path replacement by another process.
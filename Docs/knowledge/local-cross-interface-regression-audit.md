# Cross-interface regression audit

**Status** · Reproduced defects fixed and rechecked locally. Full interface qualification remains open.

**Reviewed** · 2027-01-01

**Area and references** · CLI, terminal, desktop and Git graph. [R01–R20](../REQUIREMENTS.md), [T29–T37](../IMPLEMENTATION-PLAN.md#m7--interface-and-release-qualification), [L01–L08](../TESTING.md#regression-contract), [D16–D20](../ROADMAP.md#discoveries-and-scope-changes).

## Context

Audited the working checkout of `69c6b92` on macOS 26.5.1 ARM64 with Git 2.48.1, Rust 1.100.1 and Node.js 22.23.1. The checkout already contained formatting edits to the desktop graph source. The audit preserved those edits. Test repositories, Git settings, and CLI state were disposable. The audit documents findings without changing application behavior. Release impact is **none**.

## Evidence

| Area | Result | Covered behavior and limits |
|---|---|---|
| CLI and shared Rust, R01–R03, R05, R07–R14, R16–R17 | 186 passed, 2 opt-in graph tests run separately | Help, doctor and dependency exit codes, repository status, policy resolution and migration, commit, branch, history and offline PR checks, all five workflow profile plans, approved local worktree and workflow effects, conflict recovery, hook lifecycle and task graphs, trust inspection and redaction, SQLite journaling, release/changelog previews, monorepo dependency planning and transactional manifest edits. Platform credential-store interaction and every permutation of every command were not exercised. The [CLI fixtures](../../apps/cli/tests) and [Git fixtures](../../crates/git/tests) cover synthetic L01–L08 cases, including shallow history refusal and preservation of existing hooks. See D18 and D19. |
| TUI and automation, R09, R12 | Partial | The extracted CLI archive completed its commit wizard in a 32-column PTY with exit 0. Ctrl-C during the wizard returned 130. HEAD, the index tree and worktree status were unchanged in both cases. Redirected input produced no prompts. Valid JSON preview returned 0, an invalid branch returned 1, missing preview inputs and a mistyped command returned 2, and doctor with Git absent from PATH returned 3. Each JSON envelope agreed with its process status. The executable prints help with no command. The full dashboard, guided workflow flows, completion and SARIF are pending T29. |
| Desktop GUI, R18–R19, T33–T37 | 18 native Rust tests and 8 Chromium journeys passed. Native startup rendered. | The Rust suite exercised disposable Git repositories for window isolation, partial staging, signing, undo/redo, rebase, conflict resolution, tags, remotes, worktrees, LFS and submodules. Chromium exercised the frontend with simulated Tauri IPC, including graph navigation, comparison, fallback on WebGL context loss and stale updates. Built Tauri rendered the opening screen in macOS WKWebView. This runner lacked macOS input automation permission, so the native repository picker and end-to-end native editing were unverified in this run. See D16, D17 and D20. |
| Graph scale, R19 | Local backend checks passed | The packed 100k fixture took 276.2 ms and 276.5 ms for ingestion, layout and first-page generation across two reads. A synthetic 100k chain estimated 75,489,828 peak bytes and 57,089,636 retained bytes. The 1M chain was rejected at an estimated 755,889,829 bytes against a 134,217,728-byte budget. These checks measure the backend. Native UI frame time, IPC volume, process RSS and 30-second scroll performance remain open. |
| Distribution, R06 | Local preview archive smoke passed | The packaging script built and extracted the macOS ARM64 CLI archive, verified both license texts byte-for-byte, and ran version, help and JSON branch validation in a disposable checkout. Signed desktop installers, package managers, upgrades and other targets require their own native checks. |
| Providers, protected releases and remote recovery, R04, R07, R15–R16 | Pending | Offline PR checks, release previews and the local journal were exercised. Live review and merge, protected publication and fresh-clone recovery remain gated by T04 and T18–T24/T28. |
| Plugins, desktop workflow administration and AI, R05, R11, R18, R20 | Pending | WASM/native plugin hosting, Marketplace, desktop workflow administration and configured AI providers remain gated by T16–T17, T37 and T38–T41. |

Formatting, both strict Clippy runs, the desktop TypeScript/Vite build, architecture boundaries, the architecture negative fixture and publish metadata for all eight workspace crates passed.

## Reproduced defects

### D16 · Desktop Refresh leaves Changes stale

1. Open a clean disposable Git repository. Select **Changes**.
2. Create `external.txt` outside Arlott, then verify `git status --short` reports `?? external.txt`.
3. Click the toolbar **Refresh** while Changes is selected.

Expected: the file list reloads and shows `external.txt`. Actual: the app requests `refresh_repository` but never requests `workspace_changes`. The file appears after switching to Overview and back. Reproduced in the built frontend with Chromium and a real Git fixture supplying the simulated IPC responses. The present view reloads on changes to the repository handle or mutation counter. Toolbar refresh updates the repository summary with the same handle. A regression test should hold the Changes tab open across an external edit and verify that refresh reloads it. Review the corresponding reload behavior for Conflicts, History operations and Advanced Git. [Toolbar refresh](../../apps/desktop/src/main.tsx) · [Changes query](../../apps/desktop/src/ChangesView.tsx)

### D17 · Desktop File Inspection changes valid filenames

1. Commit a file whose name is ` notes.txt `, including both spaces.
2. In **History operations**, enter that exact name in **File Inspection**. Run **Show blame** and **Show file history**.
3. Compare with `git blame -- ' notes.txt '` and `git log --oneline -- ' notes.txt '`.

Expected: both calls use the exact tracked path and show its data. Actual: in Chromium, both Tauri requests sent `notes.txt`; both direct Git commands succeeded with the original name. This can select a different tracked file if the trimmed name also exists. Preserve the literal path in both requests and test with distinct padded and unpadded filenames. Review the separate graph path filter, which also trims its input. [File Inspection](../../apps/desktop/src/HistoryOpsView.tsx) · [Graph filters](../../apps/desktop/src/HistoryGraph.tsx)

### D18 · Redirected CLI preview contains a raw control byte

Run the synthetic probe in a clean fixture:

```sh
arlott --no-color commit --preview --type feat --subject 'check output' \
  --body "$(printf 'audit marker \033')" >preview.txt
od -An -tx1 preview.txt
```

Expected: redirected text contains no terminal control bytes, as required by [the test plan](../TESTING.md#acceptance-suites). Actual: the CLI exits 0 and the file contains the raw ESC byte `1b`. The equivalent `--json` run escapes it inside the JSON string. Add a regression check for redirected preview output and review other plain-text writers that emit supplied content. Preserve the actual message in JSON, including Unicode and ordinary line breaks. [Commit preview](../../apps/cli/src/commit.rs) · [Text output](../../apps/cli/src/output.rs)

### D19 · Hook test fixtures inherit a Git global config override

Run the Git hook suite with `GIT_CONFIG_GLOBAL` set to a shared path inside a new temporary directory. Use no personal Git settings.

```sh
fixture="$(mktemp -d)"
GIT_CONFIG_GLOBAL="$fixture/gitconfig" GIT_CONFIG_NOSYSTEM=1 \
  cargo test -p arlott-git --test hooks --all-features --locked
env -u GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM=1 \
  cargo test --workspace --all-features --locked --no-fail-fast
```

Expected: each fixture sees only its own global configuration. Actual: the first workspace run had 5 failed hook adapter tests. Examples were an ownership conflict during global installation, a missing forwarded default hook call and a failed concurrent-write check. The fixtures isolate HOME and XDG_CONFIG_HOME, while an inherited Git override takes precedence and points fixtures at the same file. The workspace rerun without the override passed all 19 hook adapter cases and 186 tests overall. This is a test-isolation defect. The failure run does not establish a product failure for a legitimate global override. Isolate and restore this variable per fixture, then run the hook suite both ways. [Fixture setup](../../crates/git/tests/hooks.rs)

### D20 · Desktop partial staging can stage a line the user never saw

1. Open the diff for a tracked file and select an added line displaying `original selection`.
2. Before clicking **Preview stage selected lines**, use an external editor to replace that text with `replacement line` at the same location.
3. Preview and approve the selected lines. Inspect `git diff --cached -- file.txt`.

Expected: the obsolete selection is rejected, the index stays unchanged and the frontend asks the user to reload and reselect. Actual: a focused native Rust probe invoked the production staging builder, preview and approval against a disposable Git checkout. The preview accepted the old line indexes and staged `replacement line`. The preview summary reports the path, selection counts and resulting blob ID. The frontend sends hunk and line positions without the displayed diff identity. The backend reads and binds a fresh patch at preview time. Add a regression for an edit between diff display and preview, alongside the existing post-preview edit check. Verify that unrelated staged changes survive both rejection paths. [Selection request](../../apps/desktop/src/ChangesView.tsx) · [Native approval builder](../../apps/desktop/src-tauri/src/workflows.rs)

## Reproduce the baseline

Run these in the repository root. Install the locked desktop dependencies and Playwright Chromium if they are absent.

```sh
env -u GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM=1 \
  cargo test --workspace --all-features --locked --no-fail-fast
npm --prefix apps/desktop run build
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml --locked --features custom-protocol
npm --prefix apps/desktop test -- --reporter=line
cargo test -p arlott-application --test graph --locked --release large_graph_cost -- --ignored --nocapture
ARLOTT_GRAPH_FIXTURE_ROWS=1000000 \
  cargo test -p arlott-application --test graph --locked --release large_graph_cost -- --ignored --nocapture
cargo test -p arlott-git --test repository --locked --release packed_graph_first_page_cost -- --ignored --nocapture
python3 scripts/package-preview.py v0.1.0 aarch64-apple-darwin --output "$(mktemp -d)"
```

## Regression fixes

- D16 shares one refresh counter across the repository panels. The Chromium journey keeps Changes open during an external edit and checks that the toolbar refresh reloads the file list.
- D17 sends exact paths from File Inspection and the graph path filter. The browser asserts both File Inspection commands receive leading and trailing spaces unchanged.
- D18 escapes terminal control characters in plain-text reports. The CLI fixture verifies that spaces, tabs, line breaks and Persian text survive and that the JSON message round-trips the original control characters.
- D19 temporarily clears the inherited global config override under the Hook fixtures' existing environment lock and restores it during teardown. The 19 Hook adapter cases pass with a disposable external override and preserve that external file byte-for-byte.
- D20 carries the displayed patch digest through preview and approval. The real Git fixture preserves a separately staged file and refuses an obsolete line selection before preview. It also keeps the existing rejection for a change after preview. The browser verifies that the same displayed identity reaches both calls and that refresh permits a fresh selection.

The local rerun passed 187 workspace tests, 18 desktop Rust tests, nine Chromium journeys, both strict Clippy runs, formatting, build and architecture checks. The fixes have patch impact. The historical reproductions above describe the earlier audited checkout.

## Revisit when

 On a GUI-enabled macOS runner, grant input automation and rerun the repository picker, worktree switching and real edits in WKWebView. Run the Windows and Linux native jobs against the same revision and record native WebView journeys and measurements. Complete T29, T37 and T41 before full T30 qualification. T30 remains open. See [release gates](../VERSIONING.md#when-to-publish-100).
# Keep commit selection independent of the graph renderer

**Status** · Verified with Windows native tests and Microsoft Edge browser journeys; memory-budget checks verified on macOS ARM64

**Reviewed** · 2026-12-31

**Area and references** · Desktop graph, R19, T35, [graph design](../GIT-GRAPH.md)

## Context

A graph page can arrive after the user scrolls, switches filters or replaces a repository. A WebGL context can also disappear while a selected commit is on screen.

## Evidence

The [browser fixtures](../../apps/desktop/tests/history.spec.ts) exercise scrolling across page boundaries, keyboard navigation, revision comparison and real context loss and restoration through the browser extension. They also check late responses, HTML-like commit subjects, reselection after a refresh and explicit `graphMemory` presentation that retains the selected commit for retry. The [native commands and tests](../../apps/desktop/src-tauri/src/graph.rs) validate the bound repository handle, snapshot and request generation, and process-wide graph memory reservations for retained snapshots, refresh credit, in-flight builds, stale publishes and failed reservations. The [Git fixture](../../crates/git/tests/repository.rs) checks literal paths, exact messages and comparison after moving HEAD.

## Decision and rationale

Keep topology, filters and page boundaries in Rust. Each window binding owns one active index. A new request cancels the previous build. Filters use a ref's stable byte name and the currently pinned tip, or match author, UTC committer date and literal repository path. Subject and object-ID searches use the same paged result as filters. Refresh resolves the selected object in the new snapshot and preserves its viewport offset when it remains visible. Commit messages and changed file paths load separately. Comparison lists paths changed between two pinned commit trees.

Use independent canvas elements for Canvas 2D and WebGL because each canvas acquires a single context type. Both render one triangle stream and use the same hit-test coordinates. The virtual list owns scroll, focus and selection. A lost WebGL context reveals the Canvas layer, and restoration builds a new shader program and vertex buffer from current geometry. Canvas 2D is the default until renderer performance is qualified. See the [WebGL restoration behavior](https://developer.mozilla.org/en-US/docs/Web/API/HTMLCanvasElement/webglcontextrestored_event).

Rust limits each page to 80 rows and rejects projections estimated above 2 MiB. The frontend keeps the initial page and up to seven additional pages under a 16 MiB estimate for decoded page objects. It requests only nearby pages and caps requests in flight. The scrollbar compresses tall histories to stay within the WebView's element-height limit.

The desktop process owns one graph memory ledger covering retained window snapshots and in-flight build reservations. A reservation is taken before `GraphSlot::begin` mutates request state, so an over-budget request returns `GraphMemory` without cancelling the currently displayed snapshot. A sole owned old snapshot contributes its retained bytes as credit for a refresh; an index still referenced by an active page read is not credited. Reservations and retained handles release through `Drop` on rejection, cancellation, close, supersede and failed publish. Per-snapshot estimation and Git read-time enforcement are described in [the snapshot memory budget](pinned-graph-history.md#snapshot-memory-budget).

## Consequences and verification

From `apps/desktop`, run `npm ci`, `npm run build` and `npm test`. Install Playwright Chromium with `npx playwright install chromium`, or set `ARLOTT_BROWSER_CHANNEL=msedge` to use installed Microsoft Edge. Run `cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml --features custom-protocol --locked` for native command and window-state tests, and `cargo test -p arlott-git --locked graph_queries_use_pinned_objects_and_literal_paths` for the real Git query fixture.

On Windows, the frontend build, three browser journeys, four native Rust tests, the real Git query fixture and the root dependency-boundary checks passed. The custom-protocol app opened a disposable three-commit checkout in WebView2, displayed lanes in Canvas 2D, retained the graph after choosing WebGL and loaded the selected commit message and changed file through native IPC.

On macOS ARM64, the frontend build and four native Rust tests passed after reconciling the two graph branches. All three browser journeys passed in an isolated checkout of the frontend files using cached Playwright 1.61.1 and Chromium. The pinned Playwright 1.66.1 packages were unavailable in the local cache.

The D03 memory run on macOS ARM64 passed the desktop Rust suite (18 tests, including four graph memory lifecycle tests), the frontend build and all 8 Playwright journeys, including the explicit graph memory budget journey. Synthetic 100k and 1M acceptance and rejection are recorded in [the snapshot memory budget](pinned-graph-history.md#snapshot-memory-budget).

## Revisit when

T36 adds working-tree editing and the wider Git history workflows. T37 and T30 qualify dense graph performance, native WebView behavior and cross-platform memory measurements. [D03](../ROADMAP.md#discoveries-and-scope-changes) is closed; revisit the ledger constants with measured resident memory across platforms.
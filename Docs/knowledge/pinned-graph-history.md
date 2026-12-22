# Build graph pages from pinned Git history

**Status** · Verified on Windows x64 with Git 2.56.0.windows.4. See [T34](../IMPLEMENTATION-PLAN.md) for acceptance evidence.

**Reviewed** · 2026-12-22

**Area and references** · R13, R19, T34, [graph design](../GIT-GRAPH.md)

## Context

Two linked worktrees can share branch tips and object storage while pointing to different commits. A commit date can also be later than its child's date. Opening a graph needs to capture the checkout and respect topology before choosing the first row.

## Evidence

The [Git repository fixtures](../../crates/git/tests/repository.rs) compare raw parent IDs with Git CLI, exercise files and reftable refs, and move a ref between snapshots. The [layout fixtures](../../crates/application/tests/graph.rs) cover timestamp skew, octopus merges, criss-cross ancestry, disconnected roots, filtered parents and stale cursors.

## Decision and rationale

Capture the selected checkout, its HEAD, local and remote branch refs, tags and the shallow boundary before reading objects. Disable replacement refs on each backend and reject legacy grafts. Read pinned objects through gitoxide for files refs and Git CLI for reftable. Compare the observations after the walk and reject detectable drift. A shallow edge retains its parent ID even if the parent is accessible through another tip. An unavailable parent becomes a partial-history edge. Decode failures surface separately.

The application index counts children, then chooses among ready commits by newest committer timestamp and ascending object ID. It allocates lanes in one pass and keeps crossing lanes and parent destinations on each row. These rows reconstruct the frontier at any page boundary, so jumps and sequential scrolling use the same coordinates. Filtered parents stop at a typed gap that carries the original parent ID. A fresh index carries a new cursor generation and supports reselection by object ID after a ref moves. Lookup reports a filtered commit separately from an ID outside the indexed history.

## Consequences and verification

Run `cargo test -p arlott-application --test graph --locked` and `cargo test -p arlott-git --test repository --locked graph_history`. To measure synthetic indexing, set `ARLOTT_GRAPH_FIXTURE_ROWS` to 1000, 100000 or 1000000 and run `cargo test --release -p arlott-application --test graph --locked large_graph_cost -- --ignored --nocapture`. Windows x64 on an Intel Core i7-13620H with Rust 1.100.1 produced these optimized single-process measurements using the same fixture.

| Rows | Fixture plus index | First 100 rows | Peak process working set |
|---:|---:|---:|---:|
| 1,000 | 1.7 ms | 0.4 µs | about 3 MiB |
| 100,000 | 197 ms | 1.8 µs | 67 MiB |
| 1,000,000 | 2.55 s | 2.1 µs | 646 MiB |

The working set includes fixture allocations and temporary build structures. For packed Git ingestion and first-page timing, run `cargo test -p arlott-git --test repository --locked packed_graph_first_page_cost -- --ignored --nocapture`. The packed 100k-commit Windows run used the unoptimized test profile. The first pass took 4.74 s to read Git, 539 ms to lay out the graph and 20 µs to return 100 rows. The second pass took 4.65 s, 524 ms and 6 µs respectively. The proposed optimized 1 s end-to-end target still needs release-profile measurement.

The Windows workspace suite and Clippy passed. A separate WSL attempt passed the pure layout tests. Three process-runner tests failed in that session and WSL subsequently failed to start, so Linux runtime verification remains open. The [desktop acceptance matrix](../IMPLEMENTATION-PLAN.md) covers cross-platform runtime, WebView, IPC and rendering.

## Revisit when

The [desktop viewport](window-scoped-graph-viewport.md) binds index lifetimes to native windows and integrates a working-tree summary and filters. Measure dense histories and compare backend cost across operating systems before tuning index or page storage. Reftable currently uses one bounded Git command per commit. Profile it against representative deep histories before setting reftable performance expectations.
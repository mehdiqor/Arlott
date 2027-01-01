# Build graph pages from pinned Git history

**Status** · Verified on Windows x64 with Git 2.56.0.windows.4 and macOS ARM64 with Git 2.48.1; snapshot memory limits verified on macOS ARM64. See [T34](../IMPLEMENTATION-PLAN.md) for acceptance evidence.

**Reviewed** · 2026-12-31

**Area and references** · R13, R19, T34, [graph design](../GIT-GRAPH.md)

## Context

Two linked worktrees can share branch tips and object storage while pointing to different commits. A commit date can also be later than its child's date. Opening a graph needs to capture the checkout and respect topology before choosing the first row.

## Evidence

The [Git repository fixtures](../../crates/git/tests/repository.rs) compare raw parent IDs with Git CLI, exercise files and reftable refs, and move a ref between snapshots. The [layout fixtures](../../crates/application/tests/graph.rs) cover timestamp skew, octopus merges, criss-cross ancestry, disconnected roots, filtered parents and stale cursors.

## Decision and rationale

Capture the selected checkout, its HEAD, local and remote branch refs, tags and the shallow boundary before reading objects. Disable replacement refs on each backend and reject legacy grafts. Read pinned objects through gitoxide for files refs and a single Git CLI batch session for reftable. The batch shares the Git runner’s process-group cleanup, cancellation and timeout. It validates each response against the requested object ID and bounds the header and commit body. Keep stdout open through process-group cleanup so exiting producers cannot mask an output-limit failure. Compare the observations after the walk and reject detectable drift. A shallow edge retains its parent ID even if the parent is accessible through another tip. An unavailable parent becomes a partial-history edge. Decode failures surface separately.

The application index counts children, then chooses among ready commits by newest committer timestamp and ascending object ID. It allocates lanes in one pass and keeps crossing lanes and parent destinations on each row. These rows reconstruct the frontier at any page boundary, so jumps and sequential scrolling use the same coordinates. Filtered parents stop at a typed gap that carries the original parent ID. A fresh index carries a new cursor generation and supports reselection by object ID after a ref moves. Lookup reports a filtered commit separately from an ID outside the indexed history.

## Snapshot memory budget

A 1M-row synthetic index used about 646 MiB peak process working set on Windows, so dense histories need an explicit bound instead of relying on output count limits. The budget is a deterministic estimate of heap allocations, not a measurement of resident memory or allocator overhead. The desktop's graph estimate excludes the WebView, frontend page cache, IPC payloads and non-graph application state.

`arlott-application::graph` accounts for pinned metadata, decoded commits and their owned strings/parent IDs, shallow and label sets, positions, filter selections and topology temporaries, rows, parent edges, labels and cumulative lane-continuation allocations. `SNAPSHOT_MEMORY_BUDGET` is 128 MiB of estimated peak memory per snapshot. `GraphIndex::build` applies it by default; `build_within` accepts an explicit limit and caller-owned external bytes. It rejects with `LayoutError::MemoryLimit` before allocating topology or rows, and during row construction if cumulative continuation storage would cross the limit. `GraphIndex::estimated_bytes` reports the retained snapshot estimate for process accounting.

Git enforces the same budget while walking history in both the files walk and the reftable batch session. `Walk::record` charges each decoded commit and newly discovered parent against the limit before pushing them and returns `GitError::GraphMemoryLimit`. `graph_path_matches_within` bounds path-query output plus the parsed object set within the remaining snapshot budget. The desktop maps this to `BridgeError::GraphMemory` and the frontend message `graphMemory`, which explains that the history exceeds the graph budget and suggests closing another graph window or using a smaller history. The graph is never silently truncated to fit.

`Repositories` owns one `GraphMemory` ledger for the desktop process. Its limit is three times the snapshot budget (384 MiB estimated peak for retained indexes plus in-flight build reservations). Each window's `GraphSlot` reserves one snapshot budget before mutating its request state. If reservation fails, the request returns `GraphMemory` without cancelling or clearing the current slot. A sole owned index contributes its retained bytes as credit before a refresh reserves, so a refresh replaces its own snapshot instead of needing a second full snapshot budget. Handles held by an active page read are not credited, keeping overlap accounted. Reservations and retained handles release through `Drop` on rejection, cancellation, close, supersede and failed publish; successful publish converts the reservation into the index's retained estimate. A failed reservation does not decrement or alter the existing snapshot.

## Consequences and verification

Run `cargo test -p arlott-application --test graph --locked` and `cargo test -p arlott-git --test repository --locked graph_history`. The layout suite passes 6 tests with the opt-in benchmark ignored, including over-budget rejection without a partial index, exact peak-limit acceptance and a 100k-chain acceptance. The repository suite passes 11 tests with the opt-in packed benchmark ignored, including files and reftable walk rejection, cancellation and path-query budget rejection.

On macOS ARM64 with Rust 1.100.1, the optimized synthetic benchmark reported 100,000 commits at 75,489,828 bytes (72.0 MiB) estimated peak and 57,089,636 bytes (54.4 MiB) retained, with a 28.9 ms fixture-plus-build time and 917 ns first page. The 1,000,000-commit fixture estimated 755,889,829 bytes (720.9 MiB) and was rejected by the 128 MiB snapshot budget before layout. The older Windows table below remains the reference for observed working-set measurements and baseline fixture timing. To measure synthetic indexing, set `ARLOTT_GRAPH_FIXTURE_ROWS` to 1000, 100000 or 1000000 and run `cargo test --release -p arlott-application --test graph --locked large_graph_cost -- --ignored --nocapture`. Windows x64 on an Intel Core i7-13620H with Rust 1.100.1 produced these optimized single-process measurements using the same fixture.

| Rows | Fixture plus index | First 100 rows | Peak process working set |
|---:|---:|---:|---:|
| 1,000 | 1.7 ms | 0.4 µs | about 3 MiB |
| 100,000 | 197 ms | 1.8 µs | 67 MiB |
| 1,000,000 | 2.55 s | 2.1 µs | 646 MiB |

The working set includes fixture allocations and temporary build structures. For packed Git ingestion and first-page timing, run `cargo test -p arlott-git --test repository --locked packed_graph_first_page_cost -- --ignored --nocapture`. The packed 100k-commit Windows run used the unoptimized test profile. The first pass took 4.74 s to read Git, 539 ms to lay out the graph and 20 µs to return 100 rows. The second pass took 4.65 s, 524 ms and 6 µs respectively. The optimized 100k fixture on Apple M4 with Rust 1.100.1 and Git 2.48.1 returned the first 100 rows in 366 ms on the first files-backed read and 295 ms on repeat. With `ARLOTT_GRAPH_REFTABLE=1`, the same packed fixture took 1.23 s on the first read and 1.15 s on repeat, including 1.12 s for the repeat Git walk. The reftable result is above the proposed 1 s target. The regular repository tests also verify missing parents and cancellation while the batch child is running.

The Windows workspace suite and Clippy passed. A separate WSL attempt passed the pure layout tests. Three process-runner tests failed in that session and WSL subsequently failed to start, so Linux runtime verification remains open. The [desktop acceptance matrix](../IMPLEMENTATION-PLAN.md) covers cross-platform runtime, WebView, IPC and rendering.

## Revisit when

The [desktop viewport](window-scoped-graph-viewport.md) binds index lifetimes to native windows and tracks retained snapshots plus in-flight builds in the process-wide graph ledger. [D03](../ROADMAP.md#discoveries-and-scope-changes) closes the backend snapshot memory budget. Revisit the estimator constants or row representation if a new field increases snapshot retention, or if Windows and Linux measurements under T30/T37 diverge materially from the deterministic estimate. Measure dense histories and compare backend cost across operating systems before tuning index or page storage. Re-evaluate batch round-trip cost if reftable misses the viewport budget on representative histories.

### Reftable cancellation fixture on Linux

The [Linux Workspace run](https://github.com/mehdiqor/Arlott/actions/runs/53145146737/job/164571562133) reached the test's batch-start deadline without a marker. The test now reports a Git result that arrives before the marker, gives setup twenty seconds, and measures cancellation against a separate five-second deadline. The wrapper signals batch entry with a shell builtin before blocking. Run `cargo test -p arlott-git --test repository cancellation_interrupts_a_running_reftable_batch --locked`. The [native Linux rerun](https://github.com/mehdiqor/Arlott/actions/runs/53177453323/job/164673229988) passed. The fixture adjustment has no release impact.
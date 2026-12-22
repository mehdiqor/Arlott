# Keep graph windows tied to one indexed history

**Status** · Verified on macOS ARM64 with Git 2.48.1

**Reviewed** · 2026-12-22

**Area and references** · R13, R19, T34, T35, [graph design](../GIT-GRAPH.md), [implementation plan](../IMPLEMENTATION-PLAN.md)

## Context

Git can advertise multiple refs at one commit. A linked checkout can add a detached tip that belongs only to its history view. Git's revision walk suppresses parent links at a shallow boundary even though the original commit object retains them. Sorting raw commits by timestamps can place parents before children when clocks differ.

## Evidence

The [Git fixtures](../../crates/graph/tests/git_history.rs) compare raw parent order with Git CLI across SHA-1, SHA-256 and reftable. They cover an eight-parent merge, nested tags, ignored replace refs, shallow and missing parents, corruption, linked worktrees and a ref move during a read. The [layout fixtures](../../crates/graph/tests/layout.rs) verify disconnected roots, timestamp ties and skew, criss-cross merges, filtered gaps, stale cursors and jumps at page sizes 1, 50 and 500.

## Decision and rationale

Pin the ref targets, peeled commit IDs, selected HEAD, repository location and shallow markers before reading raw commits. Re-observe after reading. Use gitoxide for files-backed objects and one bounded, cancellable Git CLI batch session for reftable. Disable replacements on both paths. Preserve raw parent IDs and distinguish shallow edges, missing parent objects and parents excluded by the current filter. An object read error stops the snapshot. The graph's partial-history result is for display. Required workflow history checks retain their [stricter policy](git-shallow-history.md).

The layout emits the most recent topologically ready commit, then the lowest object ID for a tie. A visible first parent takes over the current track when it has no pending track. Represent pending tracks as non-overlapping spans per lane. At each page boundary, look up the span for each lane to recover the pending parent, lane position and color key. This avoids copying the full frontier for every row or replaying from HEAD when jumping. Filters terminate edges to hidden parents explicitly and preserve the visible subsequence of the original topological order.

Use a new in-process snapshot ID for each successful rebuild. An old cursor cannot be used against a new graph. The view can locate a previous selection by object ID. The initial implementation rebuilds the full index after ref changes. Suffix reuse would require a matching complete frontier and tail topology.

## Consequences and verification

Run `cargo test --workspace --all-features --locked` and `node scripts/check-architecture.mjs`. For profiling, build with `cargo test --release --locked -p arlott-graph --test git_history --no-run`, then run the test executable printed by Cargo with `--ignored --nocapture profile_graph_first_page`. Set `ARLOTT_GRAPH_PROFILE_COUNT` to a single size and use `/usr/bin/time -l` on macOS to record peak resident memory per fixture process.

Optimized Rust 1.100.1, Git 2.48.1 and Apple M4 with 16 GiB on macOS 26.5.1. The fixture creates a packed linear history with deterministic subjects and timestamps. The first read follows fixture creation. The repeat rebuilds in the same process, with the OS disk cache available.

| Commits | First 100 rows, first run | First 100 rows, repeat | Repeat read / index / page | Peak RSS |
|---:|---:|---:|---|---:|
| 1,000 | 68 ms | 60 ms | 60 ms / 0.26 ms / 1.6 µs | 8.5 MiB |
| 100,000 | 327 ms | 321 ms | 280 ms / 41 ms / 7.5 µs | 85.2 MiB |
| 1,000,000 | 3.50 s | 3.68 s | 2.87 s / 805 ms / 16 µs | 694.6 MiB |

Peak RSS is for the fixture process. It includes index construction and transient allocations. Renderer frame times, IPC payloads and frontend cache size are measured separately in later desktop tasks.

When extending batch Git reads, keep stdout open through process-group cleanup. Dropping the pipe as soon as the output limit was reached let the producer exit before cleanup and could mask an output-limit error. The existing `bounds_output` test covers this behavior.

## Revisit when

T35 connects the native viewport, working-tree row and renderer. Measure wide and retained snapshots alongside linear history as part of the [D02 memory proposal](../ROADMAP.md#discoveries-and-scope-changes). T37 and T30 qualify IPC and frame timing on the supported operating systems.
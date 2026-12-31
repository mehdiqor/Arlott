# Interactive Git graph

**Decision.** Rust computes topology and layout. The Tauri desktop draws visible lanes and edges using Canvas/WebGL. Backend snapshot memory limits are enforced; the rendering targets and recovery rules below remain proposals until qualified.

```text
Pinned Git refs → normalized commits → Rust lane planner → paged geometry
                                                             ↓
Accessible commit list ← selection by object ID ← React viewport + renderer
```

## History and layout

See the [T34 implementation and benchmark notes](knowledge/pinned-graph-history.md) for the current Rust reader and viewport index.

1. Capture the common repository ID, worktree HEAD, ref tips, filters, replace-ref policy and history boundary in a snapshot ID. Read supported objects through gitoxide. Use the same revisions when falling back to Git CLI.
2. Walk children before parents. Break ties deterministically by commit time and object ID. Store all parent IDs, including octopus merges. Show shallow and missing parents explicitly. A filtered gap is distinct from a direct parent edge.
3. Keep the first parent on the active lane where possible. Assign additional parents to existing pending lanes or free slots. Store a frontier containing pending parent IDs, lane order and color keys at page boundaries. Restore the frontier for jumps. Pages must match a single continuous traversal.
4. Distinguish shared branch tips from lane identity. Place multiple labels on the same row. Never use color alone. Render the working tree as a separate status row.
5. On fetch, ref movement or rewrite, rebuild the affected region. Reuse a suffix only after its full frontier and remaining topology match. Fall back to a fresh snapshot on ambiguity. Preserve the selected object and pixel offset if visible. Explain a removed selection.

## Viewport protocol

| Request | Required output |
|---|---|
| Open(repository, worktree, filter, order) | snapshot ID, initial page and continuation token, partial-history flag |
| Window(snapshot, cursor, count, requestId) | rows with object IDs, subject previews, refs, lane segments, continuation edges and next cursor |
| Locate(snapshot, objectId) | row anchor or reason for absence |
| Details(snapshot, objectId) | full message and lazy changed-file list |
| Search(snapshot, query, cursor) | stable matches with scope and completion status |

Use bounded, cancellable [Tauri requests](https://v2.tauri.app/develop/calling-rust/). Drop responses from older snapshots and stale scroll requests. Virtualize text rows and overscan a small number of pages. Cap cached bytes per repository. Keep raw diffs and blobs out of graph payloads. Treat commit text as plain untrusted strings.

## Rendering and actions

See [the desktop viewport implementation and tests](knowledge/window-scoped-graph-viewport.md) for the current read-only history, filters, comparison and renderer behavior.

Start with Canvas 2D as the reference renderer. Share one geometry stream and hit-test index with WebGL. Use WebGL for dense views when measurements justify it. On [WebGL context loss](https://developer.mozilla.org/en-US/docs/Web/API/HTMLCanvasElement/webglcontextlost_event), switch to Canvas 2D, retaining scroll, selection and zoom. Recreate GPU resources from retained geometry. Keep an accessible DOM list with keyboard selection, parent navigation and screen-reader labels.

Compare two revisions, filter by path, author, date, tag or branch and jump to a ref. Show workflow violations on the affected IDs. Dragging a commit onto another branch opens a cherry-pick preview. Dragging a branch opens a merge preview. No drop executes Git directly. Revalidate source and destination on confirmation.

## Performance experiment and acceptance

Use deterministic 1k, 100k and 1M-commit histories. Include disconnected roots, timestamp skew, dense crossings, duplicate labels, criss-cross and eight-parent merges, force updates and linked worktrees. Compare parent sets to Git CLI, assert child-before-parent order and compare coordinates across page sizes 1, 50 and 500. Interrupt requests and disable GPU acceleration during a jump.

The Rust snapshot builder enforces a deterministic 128 MiB estimated peak budget per snapshot, and the desktop reserves retained snapshots plus in-flight builds against a 384 MiB process-wide ledger. Over-budget requests reject with an explicit `graphMemory` error instead of returning a truncated history; these are allocation estimates, not RSS measurements. See [the snapshot memory budget](knowledge/pinned-graph-history.md#snapshot-memory-budget).

Proposed targets for a local 100k fixture on declared reference hardware are a first usable 100-row window within 1 second warm, p95 scroll frame time under 20 ms over 30 seconds and a bounded 64 MiB frontend page cache. Report cold and warm runs, total process memory, backend index size, IPC bytes, layout time and frame timing separately across Windows, macOS and Linux. These are engineering targets pending measurement. Never truncate history silently to meet them.
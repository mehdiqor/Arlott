# Arlott Desktop

Build a full cross-platform Git client in Tauri, React and TypeScript. Maintain a standalone Rust core shared with terminal tools. Each window binds to an explicit repository and worktree. A second window cannot silently retarget a pending action.

## Main workspace

```text
Repository tabs       | Active worktree and branch    | Sync / search / palette
Branches and tags     | Graph lanes and commit list   | Selected commit / checks
Remotes and stashes   | Working tree and staged diff  | Changes / conflict actions
Worktrees and PRs     | Workflow and release views    | Plan / trust / approvals
Background operations | Pending reviews and conflicts | Resume / inspect
```

The Rust side owns repository handles and validates all mutations. Use typed commands scoped to a window and capability. Never pass arbitrary shell commands from the WebView. Keep credentials outside the frontend. Preview changes in the same execution engine as CLI and enforce identical approvals and journaling.

## Run the desktop shell

Install the native [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for the host, then run from the repository root:

```sh
cd apps/desktop
npm ci
npm run tauri dev
```

Use **Open repository** to select a checkout in the native picker, **New window** to open a separate workspace and **Refresh** to read the current checkout again. The toolbar also exposes keyboard shortcuts. History opens the [paged commit graph](GIT-GRAPH.md) with Canvas 2D, an optional WebGL renderer, search, filters and changed-file comparison. Overview shows the selected worktree, HEAD, index summary, remotes and registered worktrees. The standalone [native Cargo workspace](SOLUTION-STRUCTURE.md) uses the shared read handler. See [window scopes and verification](knowledge/window-scoped-desktop-sessions.md).

## Acceptance journeys

| Area | Demonstration |
|---|---|
| Workspace | Switch among repositories, tabs, windows and linked worktrees during background fetch. Show status and stale data independently. |
| History | Use the [graph](GIT-GRAPH.md), search, blame, rename-aware file history, two-revision compare, tag and remote management. |
| Editing | Stage and unstage selected lines and hunks. Preserve unrelated staged changes. Reject stale patch context. Handle binary files and large diffs explicitly. Compose and sign a commit. |
| History operations | Preview interactive rebase with reorder, squash, fixup and drop. Exercise cherry-pick, revert and stash apply. Show undo or redo only for verified reversible effects. |
| Conflict editor | Inspect base, current and incoming changes. Resolve individual hunks and rename/delete cases. Pause for binary decisions. Recheck unresolved entries before continuing. |
| Advanced Git | Detect missing LFS, distinguish pointers from content, inspect submodule revisions and require approval for recursive network activity. |
| Team operations | Review a PR, inspect CI, finish a protected release, follow back-merge and resume from another machine. Show the monorepo dependency impact. |
| Workflow tools | Edit roles and allowed transitions visually, show the configuration diff, round-trip YAML and JSON and block lossy saves. Simulate plans without writes. Diagnose missed back-merges, stale branches and incomplete releases. |
| Administration | Inspect hooks, trust grants, plugins, Marketplace permissions, operation history and policy sources. Never run newly discovered commands on open. |

## Interaction and release checks

Support keyboard-only navigation, shortcuts, command palette, light and dark themes, adjustable panels, high DPI and accessible non-color cues. Test localization and RTL layouts. Make notifications and signed updates configurable. Use isolated preview tests for React plus native smoke tests in each supported WebView. Test external changes while editing, cancellation during a merge and restart with pending operations. Treat UI details and performance budgets as proposals until validated.
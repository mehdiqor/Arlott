# Restore only hook configuration Arlott still owns

**Status** · Legacy finding and design decision for R10, T12 and T13

## Context and evidence

The predecessor removed an unrelated local `core.hooksPath` even when it had never installed hooks. See [L04](../LEGACY-ANALYSIS.md). An unconditional unset can disable the team's existing checks.

## Decision and rationale

Record the prior value, scope, absence and dispatcher fingerprint at install time. Compare them with live state before removal. If another tool changed the path or file, preserve it and explain the mismatch. Blind restoration can overwrite a legitimate later change.

## Verification and revisit

In a disposable repository install twice over a known custom path. Remove once and verify exact restoration. Repeat with an external path change between installation and removal. The newer setting must survive. Revisit when changing [hook chaining](../HOOKS.md), global installation or linked worktree support.

The [dispatcher implementation note](owned-hook-dispatcher.md) records the verified local, per-worktree and global installations, manager detection, higher-scope conflict handling, repair plans and remaining T12 work. [Hook task execution](hook-task-execution.md) records the T13 task graph and forwarding verification.
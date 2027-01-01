import { expect, test, type Page } from "@playwright/test";

interface WorkflowOptions {
  conflicted?: string[];
  operation?: string;
}

async function openWorkflows(page: Page, options: WorkflowOptions = {}) {
  await page.addInitScript((options) => {
    const id = (n: number) => n.toString(16).padStart(40, "0");
    const calls: { command: string; args: Record<string, unknown> }[] = [];
    const testWindow = window as typeof window & {
      __TAURI_INTERNALS__: { invoke: (command: string, args: Record<string, unknown>) => Promise<unknown> };
      workflowCalls: typeof calls;
      externalChange: () => void;
    };
    testWindow.workflowCalls = calls;

    const state = {
      staged: [{ path: "staged.txt", status: "modified" }],
      unstaged: [
        { path: "src/app.ts", status: "modified" },
        { path: "binary.bin", status: "modified" },
        { path: "large.txt", status: "modified" },
      ],
      untracked: ["new.txt"],
      conflicted: [...(options.conflicted ?? [])],
      operation: options.operation ?? "none",
      head: id(10),
      clean: false,
      undoLabel: null as string | null,
      redoLabel: null as string | null,
      lastUndoLabel: null as string | null,
      tags: [{ name: "v0", target: id(10), kind: "commit" }],
      remotes: [{ name: "origin", url: "https://example.com/origin.git" }],
      stashes: [{ oid: id(30), selector: "stash@{0}", message: "WIP saved" }],
      recent: [
        { id: id(10), author: "Fixture", time: 1700000000, subject: "Latest" },
        { id: id(11), author: "Fixture", time: 1699990000, subject: "Earlier" },
      ],
    };
    const repo = {
      handle: "fixture", name: "Workflow fixture", worktree: "/fixture", gitDirectory: "/fixture/.git",
      head: { kind: "branch", name: "main", commit: id(10) }, indexEntries: 4,
      unmergedEntries: state.conflicted.length,
      worktrees: [
        { path: "/fixture", branch: "main", active: true, locked: false, prunable: false },
        { path: "/fixture/linked", branch: "linked-branch", active: false, locked: false, prunable: false },
      ],
      remotes: ["origin"], upstream: null, shallow: false,
    };
    const linkedRepo = {
      ...repo, handle: "linked-handle", name: "linked", worktree: "/fixture/linked",
      head: { kind: "branch", name: "linked-branch", commit: id(12) },
      worktrees: [
        { ...repo.worktrees[0], active: false },
        { ...repo.worktrees[1], active: true },
      ],
    };
    let digestCounter = 0;
    const nextDigest = () => `digest-${++digestCounter}`;

    function changes() {
      state.clean = state.staged.length === 0 && state.unstaged.length === 0
        && state.untracked.length === 0 && state.conflicted.length === 0;
      return {
        working: {
          staged: state.staged, unstaged: state.unstaged, untracked: state.untracked,
          conflicted: state.conflicted, operation: state.operation,
        },
        operation: state.operation,
        head: state.head,
        clean: state.clean,
        undoLabel: state.undoLabel,
        redoLabel: state.redoLabel,
      };
    }
    function previewOrApply(args: Record<string, unknown>, action: string, target: string, summary: unknown, apply: () => string) {
      if (typeof args.approval !== "string") {
        return {
          preview: true, applied: false, paused: false, operationId: "op", bindingDigest: nextDigest(),
          action, target, summary, operation: "",
        };
      }
      const operation = apply();
      return {
        preview: false, applied: true, paused: false, operationId: "op", bindingDigest: args.approval,
        action, target, summary, operation,
      };
    }
    function removeFrom(list: { path: string; status: string }[], path: string) {
      return list.filter((entry) => entry.path !== path);
    }

    const conflictViews: Record<string, unknown> = {
      "src/app.ts": {
        path: "src/app.ts", kind: "both-modified", binary: false,
        stages: {
          "1": { oid: id(1), mode: 33188, text: "base line\n", size: 10 },
          "2": { oid: id(2), mode: 33188, text: "current line\n", size: 13 },
          "3": { oid: id(3), mode: 33188, text: "incoming line\n", size: 14 },
        },
        markers: [{ index: 0, ours: "current line\n", theirs: "incoming line\n", oursLabel: "HEAD", theirsLabel: "feature" }],
        fileDigest: "digest-conflict",
      },
      "binary.bin": {
        path: "binary.bin", kind: "both-modified", binary: true,
        stages: {
          "2": { oid: id(4), mode: 33188, text: null, size: 4 },
          "3": { oid: id(5), mode: 33188, text: null, size: 4 },
        },
        markers: [], fileDigest: "digest-binary",
      },
      "old.txt": {
        path: "old.txt", kind: "deleted-by-incoming", binary: false,
        stages: { "2": { oid: id(6), mode: 33188, text: "legacy\n", size: 7 } },
        markers: [], fileDigest: "digest-deleted",
      },
    };

    let diffDigest = "initial-diff";
    testWindow.externalChange = () => {
      state.untracked.push("external.txt");
      diffDigest = "replacement-diff";
    };
    const diffViews: Record<string, unknown> = {
      "src/app.ts": {
        path: "src/app.ts", staged: false, binary: false, large: false,
        hunks: [{
          oldStart: 1, oldLines: 1, newStart: 1, newLines: 2, section: "function app",
          lines: [
            { kind: "added", text: "// selected line", oldLine: null, newLine: 1 },
            { kind: "context", text: "return 1;", oldLine: 1, newLine: 2 },
          ],
        }],
        indexOid: id(7), baseOid: id(8), mode: 33188,
      },
      "staged.txt": {
        path: "staged.txt", staged: true, binary: false, large: false,
        hunks: [{
          oldStart: 1, oldLines: 1, newStart: 1, newLines: 1, section: "staged",
          lines: [{ kind: "removed", text: "old staged line", oldLine: 1, newLine: null }],
        }],
        indexOid: id(9), baseOid: id(10), mode: 33188,
      },
      "binary.bin": {
        path: "binary.bin", staged: false, binary: true, large: false, hunks: [],
        indexOid: null, baseOid: null, mode: null,
      },
      "large.txt": {
        path: "large.txt", staged: false, binary: false, large: true, hunks: [],
        indexOid: null, baseOid: null, mode: null,
      },
      "new.txt": {
        path: "new.txt", staged: false, binary: false, large: false,
        hunks: [{
          oldStart: 0, oldLines: 0, newStart: 1, newLines: 1, section: "",
          lines: [{ kind: "added", text: "hello", oldLine: null, newLine: 1 }],
        }],
        indexOid: null, baseOid: null, mode: null,
      },
    };

    const emptyGraph = {
      snapshot: "1", total: 0, partial: false, refs: [],
      page: { snapshot: "1", request: 0, start: 0, next: null, incoming: [], outgoing: [], rows: [] },
    };

    testWindow.__TAURI_INTERNALS__ = {
      async invoke(command, args) {
        calls.push({ command, args });
        switch (command) {
          case "choose_repository":
          case "refresh_repository":
            return { ...repo, unmergedEntries: state.conflicted.length };
          case "workspace_bind_path":
            return linkedRepo;
          case "graph_open":
            return emptyGraph;
          case "graph_cancel":
            return undefined;
          case "graph_window":
            return emptyGraph.page;
          case "graph_locate":
            return { kind: "absent" };
          case "graph_details":
            return { message: null, paths: null };
          case "workspace_changes":
            return changes();
          case "workspace_diff": {
            const view = diffViews[String(args.path)];
            if (!view) throw { code: "readFailed" };
            return { ...(view as object), staged: args.staged, digest: diffDigest };
          }
          case "workspace_stage_selection": {
            const selection = args.selection as { diffDigest: string; lines: Record<string, number[]> };
            if (selection.diffDigest !== diffDigest) throw { code: "staleDiff" };
            return previewOrApply(args, "desktop.stage-selection", String(args.path),
              { path: args.path, unstage: args.unstage, hunks: Object.keys(selection.lines).length },
              () => {
                const path = String(args.path);
                if (args.unstage) {
                  state.staged = removeFrom(state.staged, path);
                  if (!state.unstaged.some((entry) => entry.path === path)) {
                    state.unstaged = [...state.unstaged, { path, status: "modified" }];
                  }
                } else {
                  state.unstaged = removeFrom(state.unstaged, path);
                  if (!state.staged.some((entry) => entry.path === path)) {
                    state.staged = [...state.staged, { path, status: "modified" }];
                  }
                }
                return state.operation;
              });
          }
          case "workspace_stage_file":
            return previewOrApply(args, args.staged ? "desktop.unstage-file" : "desktop.stage-file", String(args.path),
              { path: args.path, staged: args.staged },
              () => {
                const path = String(args.path);
                if (args.staged) {
                  state.staged = removeFrom(state.staged, path);
                } else {
                  state.unstaged = removeFrom(state.unstaged, path);
                  state.untracked = state.untracked.filter((entry) => entry !== path);
                  if (!state.staged.some((entry) => entry.path === path)) {
                    state.staged = [...state.staged, { path, status: "added" }];
                  }
                }
                return state.operation;
              });
          case "workspace_commit":
            return previewOrApply(args, "desktop.commit", "HEAD",
              { message: args.message, sign: args.sign },
              () => {
                state.staged = [];
                state.clean = true;
                state.undoLabel = "Commit staged changes";
                state.lastUndoLabel = "Commit staged changes";
                state.redoLabel = null;
                state.head = id(20);
                repo.head = { kind: "branch", name: "main", commit: id(20) };
                return state.operation;
              });
          case "workspace_history_move":
            return previewOrApply(args, args.direction === "undo" ? "desktop.undo" : "desktop.redo", "HEAD",
              { direction: args.direction },
              () => {
                if (args.direction === "undo") {
                  state.undoLabel = null;
                  state.redoLabel = state.lastUndoLabel ?? "Commit staged changes";
                } else {
                  state.redoLabel = null;
                  state.undoLabel = state.lastUndoLabel ?? "Commit staged changes";
                }
                return state.operation;
              });
          case "workspace_conflict": {
            const view = conflictViews[String(args.path)];
            if (!view) throw { code: "readFailed" };
            return view;
          }
          case "workspace_resolve_conflict":
            if (args.path === "binary.bin" && !args.confirmBinary) {
              throw { code: "confirmationRequired" };
            }
            return previewOrApply(args, "desktop.resolve-conflict", String(args.path),
              { path: args.path, binary: args.path === "binary.bin", whole: args.whole, resolvedPreview: "resolved\n" },
              () => {
                state.conflicted = state.conflicted.filter((entry) => entry !== String(args.path));
                return state.operation;
              });
          case "workspace_operation":
            if (args.action === "continue" && state.conflicted.length > 0) {
              throw { code: "unresolvedConflicts" };
            }
            return previewOrApply(args, args.action === "continue" ? "desktop.continue" : "desktop.abort",
              String(state.operation), { action: args.action, operation: state.operation },
              () => {
                state.operation = "none";
                return "none";
              });
          case "workspace_history":
            return {
              refs: { tags: state.tags, remotes: state.remotes },
              stashes: state.stashes,
              recent: state.recent,
            };
          case "workspace_blame":
            return {
              path: args.path,
              lines: [
                { commit: id(10), author: "Fixture", time: 1700000000, summary: "Latest", line: 1, content: "const value = 1;" },
              ],
            };
          case "workspace_file_history":
            return [{
              commit: id(11), author: "Fixture", time: 1699990000, subject: "Rename file",
              path: String(args.path), fromPath: "old.ts", status: "R100",
            }];
          case "workspace_cherry_pick":
            return previewOrApply(args, "desktop.cherry-pick", String(args.commit), { commit: args.commit }, () => state.operation);
          case "workspace_revert":
            return previewOrApply(args, "desktop.revert", String(args.commit), { commit: args.commit }, () => state.operation);
          case "workspace_stash_apply":
            return previewOrApply(args, "desktop.stash-apply", String(args.selector), { selector: args.selector }, () => state.operation);
          case "workspace_tag":
            return previewOrApply(args, `desktop.tag-${String(args.action)}`, String(args.name),
              { action: args.action, name: args.name, target: args.target, message: args.message },
              () => {
                const name = String(args.name);
                if (args.action === "create") {
                  state.tags = [...state.tags, {
                    name, target: String(args.target ?? id(10)), kind: args.message ? "tag" : "commit",
                  }];
                } else {
                  state.tags = state.tags.filter((tag) => tag.name !== name);
                }
                return state.operation;
              });
          case "workspace_remote":
            return previewOrApply(args, `desktop.remote-${String(args.action)}`, String(args.name),
              { action: args.action, name: args.name, url: "https://example.com/repo.git" },
              () => {
                const name = String(args.name);
                if (args.action === "add") {
                  state.remotes = [...state.remotes, { name, url: String(args.url) }];
                } else {
                  state.remotes = state.remotes.filter((remote) => remote.name !== name);
                }
                return state.operation;
              });
          case "workspace_rebase_commits":
            return {
              base: id(11),
              commits: [
                { id: id(12), subject: "Feature C" },
                { id: id(13), subject: "Feature D" },
                { id: id(14), subject: "Feature E" },
              ],
            };
          case "workspace_rebase_simulate": {
            const steps = args.steps as { id: string; action: string; message?: string | null }[];
            const subjects: Record<string, string> = {
              [id(12)]: "Feature C", [id(13)]: "Feature D", [id(14)]: "Feature E",
            };
            const commits: { sourceIds: string[]; message: string }[] = [];
            const dropped: string[] = [];
            for (const step of steps) {
              if (step.action === "drop") { dropped.push(step.id); continue; }
              if (step.action === "pick") { commits.push({ sourceIds: [step.id], message: subjects[step.id] ?? "" }); continue; }
              if (step.action === "reword") {
                commits.push({ sourceIds: [step.id], message: step.message ?? subjects[step.id] ?? "" });
                continue;
              }
              const previous = commits[commits.length - 1];
              if (!previous) throw { code: "invalidInput" };
              previous.sourceIds.push(step.id);
              if (step.action === "squash") previous.message += `\n\n${subjects[step.id] ?? ""}`;
            }
            return { commits, dropped };
          }
          case "workspace_rebase":
            return previewOrApply(args, "desktop.rebase", String(args.base), {
              base: args.base, steps: (args.steps as unknown[]).length,
            }, () => state.operation);
          case "workspace_advanced":
            return {
              lfs: {
                available: false,
                files: [
                  { path: "assets/model.bin", kind: "pointer", oid: "sha256:abcdef", size: 2048 },
                  { path: "assets/raw.bin", kind: "content", oid: null, size: 4096 },
                ],
              },
              submodules: [{
                path: "modules/lib", recorded: id(40), checkedOut: id(41), state: "revision-mismatch", dirty: true,
              }],
              signing: { configured: true, signCommit: true, format: "ssh", key: "ssh-ed25519 AAAA" },
            };
          case "workspace_submodule_update":
            return previewOrApply(args, "desktop.submodule-update", "submodules",
              { recursive: args.recursive, requiresNetworkApproval: true },
              () => state.operation);
          default:
            throw new Error(command);
        }
      },
    };
  }, options);
  await page.goto("/");
  await page.getByRole("button", { name: "Open repository" }).click();
  await expect(page.getByRole("complementary").getByText("Workflow fixture")).toBeVisible();
}

async function callsFor(page: Page, command: string) {
  return page.evaluate((name) => (window as typeof window & {
    workflowCalls: { command: string; args: Record<string, unknown> }[];
  }).workflowCalls.filter((entry) => entry.command === name), command);
}

async function approve(page: Page) {
  await page.getByRole("button", { name: "Approve and apply" }).click();
}

test("refresh reloads external edits in Changes and rejects selection from the previous diff", async ({ page }) => {
  await openWorkflows(page);
  await page.getByRole("button", { name: "Changes" }).click();
  await page.getByRole("button", { name: /^src\/app\.ts/ }).click();
  await page.getByLabel("Add line 1 of hunk 1").check();
  await page.evaluate(() => (window as typeof window & { externalChange: () => void }).externalChange());
  await page.getByRole("button", { name: "Stage selection (1)" }).click();
  await expect(page.getByRole("alert")).toContainText("Refresh and select the lines again");
  await expect(page.getByRole("button", { name: "Approve and apply" })).toHaveCount(0);

  await page.getByRole("button", { name: "Refresh", exact: true }).click();
  await expect(page.getByText("external.txt")).toBeVisible();
  await expect(page.getByLabel("Add line 1 of hunk 1")).not.toBeChecked();
  await page.getByLabel("Add line 1 of hunk 1").check();
  await page.getByRole("button", { name: "Stage selection (1)" }).click();
  await approve(page);
  const calls = await callsFor(page, "workspace_stage_selection");
  expect(calls.map(({ args }) => args.selection)).toEqual([
    { lines: { "0": [0] }, diffDigest: "initial-diff" },
    { lines: { "0": [0] }, diffDigest: "replacement-diff" },
    { lines: { "0": [0] }, diffDigest: "replacement-diff" },
  ]);
});

test("editing journey stages lines, handles binary and large files, signs commits and verifies undo/redo", async ({ page }) => {
  await openWorkflows(page);
  await page.getByRole("button", { name: "Changes" }).click();

  await expect(page.getByRole("heading", { name: "Changes" })).toBeVisible();
  await expect(page.getByText("staged.txt")).toBeVisible();
  await expect(page.getByText("src/app.ts")).toBeVisible();
  await expect(page.getByText("new.txt")).toBeVisible();

  // Stage selected lines from an unstaged file.
  await page.getByRole("button", { name: /^src\/app\.ts/ }).click();
  await expect(page.getByText("function app")).toBeVisible();
  await page.getByLabel("Add line 1 of hunk 1").check();
  await page.getByRole("button", { name: "Stage selection (1)" }).click();
  await expect(page.getByRole("heading", { name: "Preview: Stage selected lines in src/app.ts" })).toBeVisible();
  await approve(page);
  await expect(page.getByRole("status").filter({ hasText: "Change applied." })).toBeVisible();
  const stageCalls = await callsFor(page, "workspace_stage_selection");
  expect(stageCalls).toHaveLength(2);
  expect(stageCalls[0]?.args.selection).toEqual({ lines: { "0": [0] }, diffDigest: "initial-diff" });
  expect(stageCalls[1]?.args.selection).toEqual(stageCalls[0]?.args.selection);
  expect(typeof stageCalls[1]?.args.approval).toBe("string");
  await expect(page.getByRole("region", { name: "Staged changes", exact: true })).toContainText("src/app.ts");

  // Unstage a selected line from a staged file.
  await page.getByRole("button", { name: /^staged\.txt/ }).click();
  await page.getByLabel("Remove line 1 of hunk 1").check();
  await page.getByRole("button", { name: "Unstage selection (1)" }).click();
  await approve(page);

  // Binary and large files reject line staging explicitly.
  await page.getByRole("button", { name: /^binary\.bin/ }).click();
  await expect(page.getByText("Binary file — line staging is unavailable")).toBeVisible();
  await page.getByRole("button", { name: "Stage binary.bin" }).click();
  await expect(page.getByRole("heading", { name: "Preview: Stage binary.bin" })).toBeVisible();
  await approve(page);
  await page.getByRole("button", { name: /^large\.txt/ }).click();
  await expect(page.getByText("Large diff — line staging is unavailable")).toBeVisible();

  // Commit with signing.
  const message = page.getByLabel("Commit message");
  await message.fill("Signed feature");
  await page.getByLabel("Sign commit").check();
  await page.getByRole("button", { name: "Commit", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Preview: Commit signed changes" })).toBeVisible();
  await expect(page.locator(".action-summary")).toContainText("Signed feature");
  await approve(page);
  const commitCalls = await callsFor(page, "workspace_commit");
  expect(commitCalls).toHaveLength(2);
  expect(commitCalls[0]?.args.sign).toBe(true);
  expect(commitCalls[1]?.args.sign).toBe(true);

  // Undo then redo uses verified labels and binding digests.
  await expect(page.getByRole("button", { name: "Undo Commit staged changes" })).toBeVisible();
  await page.getByRole("button", { name: "Undo Commit staged changes" }).click();
  await expect(page.getByRole("heading", { name: "Preview: Undo Commit staged changes" })).toBeVisible();
  await approve(page);
  await expect(page.getByRole("button", { name: "Redo Commit staged changes" })).toBeVisible();
  await page.getByRole("button", { name: "Redo Commit staged changes" }).click();
  await expect(page.getByRole("heading", { name: "Preview: Redo Commit staged changes" })).toBeVisible();
  await approve(page);
  const moveCalls = await callsFor(page, "workspace_history_move");
  expect(moveCalls.map((call) => call.args.direction)).toEqual(["undo", "undo", "redo", "redo"]);
  expect(moveCalls.every((call, index) => index % 2 === 1 ? typeof call.args.approval === "string" : call.args.approval === null)).toBe(true);
});

test("conflict journey resolves hunks, binary and delete cases before continuing", async ({ page }) => {
  await openWorkflows(page, { conflicted: ["src/app.ts", "binary.bin", "old.txt"], operation: "merge" });
  await page.getByRole("button", { name: "Conflicts" }).click();
  await expect(page.getByRole("heading", { name: "Conflicts" })).toBeVisible();
  await expect(page.getByText("3 unresolved conflicts")).toBeVisible();
  await expect(page.getByText("Continuing is blocked until every conflict has been resolved.")).toBeVisible();

  // Continue is rechecked and blocked while conflicts remain.
  await page.getByRole("button", { name: "Continue operation" }).click();
  await expect(page.getByText("Resolve all conflicts before continuing.")).toBeVisible();
  expect(await callsFor(page, "workspace_operation")).toHaveLength(0);

  // Marker resolution for a text conflict.
  await expect(page.getByRole("heading", { name: /^src\/app\.ts/ })).toBeVisible();
  await expect(page.locator(".conflict-stages")).toContainText("base line");
  await expect(page.locator(".conflict-stages")).toContainText("current line");
  await expect(page.locator(".conflict-stages")).toContainText("incoming line");
  await expect(page.getByRole("button", { name: "Preview resolution" })).toBeDisabled();
  await page.getByRole("button", { name: "Take incoming" }).click();
  await page.getByRole("button", { name: "Preview resolution" }).click();
  await expect(page.getByRole("heading", { name: "Preview: Resolve src/app.ts" })).toBeVisible();
  await expect(page.locator(".action-summary")).toContainText("resolved\n");
  await approve(page);
  const resolveCalls = await callsFor(page, "workspace_resolve_conflict");
  expect(resolveCalls[0]?.args.hunks).toEqual({ "0": "incoming" });
  expect(resolveCalls[0]?.args.whole).toBeNull();

  // Binary conflict requires explicit confirmation and a whole-file choice.
  await expect(page.getByRole("heading", { name: /^binary\.bin/ })).toBeVisible();
  await expect(page.getByText("I understand this is a binary conflict")).toBeVisible();
  await page.getByLabel("Whole-file choice").selectOption("current");
  await expect(page.getByRole("button", { name: "Preview resolution" })).toBeDisabled();
  await page.getByLabel(/I understand this is a binary conflict/).check();
  await expect(page.getByRole("button", { name: "Preview resolution" })).toBeEnabled();
  await page.getByRole("button", { name: "Preview resolution" }).click();
  await expect(page.getByRole("heading", { name: "Preview: Resolve binary.bin" })).toBeVisible();
  await approve(page);
  const binaryCalls = await callsFor(page, "workspace_resolve_conflict");
  expect(binaryCalls.at(-1)?.args.confirmBinary).toBe(true);
  expect(binaryCalls.at(-1)?.args.whole).toBe("current");

  // Rename/delete conflict resolves with the whole-file delete choice.
  await expect(page.getByRole("heading", { name: /old\.txt/ })).toBeVisible();
  await expect(page.getByText("Incoming deleted this file")).toBeVisible();
  await page.getByLabel("Whole-file choice").selectOption("delete");
  await page.getByRole("button", { name: "Preview resolution" }).click();
  await approve(page);
  await expect(page.getByText("No unresolved conflicts")).toBeVisible();

  // Continue succeeds after the recheck and approval.
  await page.getByRole("button", { name: "Continue operation" }).click();
  await expect(page.getByRole("heading", { name: "Preview: Continue operation" })).toBeVisible();
  await approve(page);
  const operationCalls = await callsFor(page, "workspace_operation");
  expect(operationCalls.map((call) => call.args.action)).toEqual(["continue", "continue"]);
  expect(typeof operationCalls[1]?.args.approval).toBe("string");
  await expect(page.getByText("No unresolved conflicts")).toBeVisible();
});

test("history operations cover blame, renames, pick/revert, stashes, tags, remotes and interactive rebase", async ({ page }) => {
  await openWorkflows(page);
  await page.getByRole("button", { name: "History operations" }).click();
  await expect(page.getByRole("heading", { name: "History operations" })).toBeVisible();

  // Blame and rename-aware file history.
  await page.getByLabel("File path for blame and history").fill(" src/app.ts ");
  await page.getByRole("button", { name: "Show blame" }).click();
  await expect(page.getByRole("region", { name: "Blame result" })).toContainText("const value = 1;");
  await page.getByRole("button", { name: "Show file history" }).click();
  await expect(page.getByRole("region", { name: "File history result" })).toContainText("Rename file");
  await expect(page.getByRole("region", { name: "File history result" })).toContainText("renamed from old.ts");
  expect((await callsFor(page, "workspace_blame"))[0]?.args.path).toBe(" src/app.ts ");
  expect((await callsFor(page, "workspace_file_history"))[0]?.args.path).toBe(" src/app.ts ");

  // Cherry-pick and revert previews.
  await page.getByLabel("Commit to cherry-pick or revert").selectOption({ index: 1 });
  await page.getByRole("button", { name: "Preview cherry-pick" }).click();
  await approve(page);
  await page.getByRole("button", { name: "Preview revert" }).click();
  await expect(page.getByRole("heading", { name: /Preview: Revert/ })).toBeVisible();
  await page.getByRole("button", { name: "Cancel" }).click();
  const pickCalls = await callsFor(page, "workspace_cherry_pick");
  expect(pickCalls).toHaveLength(2);
  expect(typeof pickCalls[1]?.args.approval).toBe("string");
  expect(await callsFor(page, "workspace_revert")).toHaveLength(1);

  // Stash apply.
  await page.getByRole("button", { name: "Apply stash" }).click();
  await expect(page.getByRole("heading", { name: "Preview: Apply stash stash@{0}" })).toBeVisible();
  await approve(page);
  expect((await callsFor(page, "workspace_stash_apply"))[1]?.args.selector).toBe("stash@{0}");

  // Tags create and delete.
  await page.getByLabel("Tag name").fill("v1.0.0");
  await page.getByLabel("Annotation (optional)").fill("Release 1");
  await page.getByRole("button", { name: "Preview tag" }).click();
  await expect(page.getByRole("heading", { name: "Preview: Create tag v1.0.0" })).toBeVisible();
  await approve(page);
  await expect(page.getByRole("button", { name: "Delete v1.0.0" })).toBeVisible();
  await page.getByRole("button", { name: "Delete v1.0.0" }).click();
  await expect(page.getByRole("heading", { name: "Preview: Delete tag v1.0.0" })).toBeVisible();
  await approve(page);
  await expect(page.getByRole("button", { name: "Delete v1.0.0" })).toHaveCount(0);

  // Remotes add and delete.
  await page.getByLabel("Remote name").fill("upstream");
  await page.getByLabel("Remote URL").fill("https://example.com/repo.git");
  await page.getByRole("button", { name: "Preview remote" }).click();
  await expect(page.getByRole("heading", { name: "Preview: Add remote upstream" })).toBeVisible();
  await approve(page);
  await expect(page.getByRole("button", { name: "Delete upstream" })).toBeVisible();
  await page.getByRole("button", { name: "Delete upstream" }).click();
  await expect(page.getByRole("heading", { name: "Preview: Remove remote upstream" })).toBeVisible();
  await approve(page);
  await expect(page.getByRole("button", { name: "Delete upstream" })).toHaveCount(0);

  // Interactive rebase: reorder, reword, drop and simulate before executing.
  await page.getByLabel("Rebase base commit").fill("babbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
  await page.getByRole("button", { name: "Load commits to rebase" }).click();
  const steps = page.getByRole("list", { name: "Rebase steps" });
  await expect(steps.getByRole("listitem")).toHaveCount(3);
  await page.getByRole("button", { name: "Move Feature D up" }).click();
  await page.getByLabel("Action for Feature D").selectOption("reword");
  await page.getByLabel("Reword message for Feature D").fill("Reworded D");
  await page.getByLabel("Action for Feature E").selectOption("drop");
  await page.getByRole("button", { name: "Simulate rebase" }).click();
  const simulation = page.getByRole("region", { name: "Rebase simulation" });
  await expect(simulation).toContainText("Reworded D");
  await expect(simulation).toContainText("Feature C");
  await expect(simulation).toContainText("Dropped");
  await page.getByRole("button", { name: "Preview rebase" }).click();
  await expect(page.getByRole("heading", { name: "Preview: Rebase onto 00000000" })).toBeVisible();
  await approve(page);
  const rebaseCalls = await callsFor(page, "workspace_rebase");
  expect(rebaseCalls[1]?.args.steps).toEqual([
    { id: "000000000000000000000000000000000000000d", action: "reword", message: "Reworded D" },
    { id: "000000000000000000000000000000000000000c", action: "pick", message: null },
    { id: "000000000000000000000000000000000000000e", action: "drop", message: null },
  ]);
});

test("advanced Git surfaces LFS, submodules with network approval, signing and worktree switching", async ({ page }) => {
  await openWorkflows(page);
  await page.getByRole("button", { name: "Advanced Git" }).click();

  // LFS availability and pointer/content distinction.
  await expect(page.getByText("Git LFS is not available")).toBeVisible();
  const lfs = page.getByRole("region", { name: "Git LFS" });
  await expect(lfs).toContainText("assets/model.bin");
  await expect(lfs).toContainText("pointer");
  await expect(lfs).toContainText("assets/raw.bin");
  await expect(lfs).toContainText("content");

  // Submodule revisions, state and recursive network approval.
  const submodules = page.getByRole("region", { name: "Submodules" });
  await expect(submodules).toContainText("modules/lib");
  await expect(submodules).toContainText("Checked out revision differs from recorded");
  await expect(submodules).toContainText("dirty");
  await page.getByRole("button", { name: "Preview submodule update" }).click();
  await expect(page.getByRole("heading", { name: "Preview: Update submodules" })).toBeVisible();
  await expect(page.locator(".action-summary")).toContainText(/Requires Network Approval\s*true/);
  await page.getByRole("button", { name: "Cancel" }).click();
  await page.getByLabel(/Update recursively/).check();
  await expect(page.getByText(/may contact remote servers/)).toBeVisible();
  await page.getByRole("button", { name: "Preview submodule update" }).click();
  await expect(page.getByRole("heading", { name: "Preview: Update submodules recursively (network)" })).toBeVisible();
  await expect(page.locator(".action-summary")).toContainText(/Requires Network Approval\s*true/);
  await approve(page);
  const submoduleCalls = await callsFor(page, "workspace_submodule_update");
  expect(submoduleCalls.map((call) => call.args.recursive)).toEqual([false, true, true]);
  expect(typeof submoduleCalls[2]?.args.approval).toBe("string");

  // Signing configuration is surfaced.
  const signing = page.getByRole("region", { name: "Commit signing" });
  await expect(signing).toContainText("ssh");
  await expect(signing).toContainText("ssh-ed25519 AAAA");

  // Switch to a linked worktree through workspace_bind_path.
  await page.getByRole("button", { name: "Overview" }).click();
  const worktrees = page.getByRole("region", { name: "Registered worktrees" });
  await expect(worktrees).toContainText("linked");
  await page.getByRole("button", { name: "Switch to linked" }).click();
  await expect(page.getByRole("complementary").getByText("linked", { exact: true })).toBeVisible();
  await expect(page.locator(".context-details")).toContainText("linked-branch");
  const bindCalls = await callsFor(page, "workspace_bind_path");
  expect(bindCalls).toHaveLength(1);
  expect(bindCalls[0]?.args.path).toBe("/fixture/linked");
});

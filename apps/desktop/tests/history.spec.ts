import { expect, test, type Page } from "@playwright/test";
import type { GraphRow } from "../src/graphBridge";

async function openFixture(page: Page, unavailable = false, windowDelay = 75) {
  await page.addInitScript(({ unavailable, windowDelay }) => {
    const id = (n: number) => (192 - n).toString(16).padStart(40, "0");
    const lane = { column: 0, color: 0 };
    const rows: GraphRow[] = Array.from({ length: 192 }, (_, n) => ({
      id: id(n), subject: n === 92 ? "Find <img src=x onerror=alert(1)>" : `Commit ${n}`,
      author: "Fixture", time: 1700000000, lane, through: [],
      labels: n === 0 ? ["refs/heads/main", "refs/tags/v1"] : n === 100 ? ["refs/heads/topic"] : [],
      parents: n < 191 ? [{ id: id(n + 1), kind: "parent", lane }] : [],
    }));
    const refs = [{ key: "main", name: "refs/heads/main", id: id(0) }, { key: "topic", name: "refs/heads/topic", id: id(100) }];
    let snapshot = 0;
    let selected = rows;
    let omitTopic = false;
    const testWindow = window as typeof window & {
      __TAURI_INTERNALS__: { invoke: (command: string, args: { filter: { query: string }; start: number; request: number; id: string; files: boolean; compareTo: string | null }) => Promise<unknown> };
      omitTopic: () => void;
      graphWindowStarted: boolean;
      graphWindowFinished: boolean;
    };
    testWindow.omitTopic = () => { omitTopic = true; };
    if (unavailable) {
      const real = HTMLCanvasElement.prototype.getContext;
      HTMLCanvasElement.prototype.getContext = function (this: HTMLCanvasElement, type: string, ...args: unknown[]) {
        if (type === "webgl") return null;
        return Reflect.apply(real, this, [type, ...args]);
      } as typeof real;
    }

    function windowPage(start: number, request: number, generation = snapshot, matching = selected) {
      const end = Math.min(start + 80, matching.length);
      return { snapshot: String(generation), start, request, next: end < matching.length ? end : null,
        rows: matching.slice(start, end), incoming: start ? [lane] : [], outgoing: end < matching.length ? [lane] : [] };
    }
    const repository = { handle: "fixture", name: "Graph fixture", worktree: "/fixture", gitDirectory: "/fixture/.git",
      head: { kind: "branch", name: "main", commit: id(0) }, indexEntries: 1, unmergedEntries: 0,
      worktrees: [], remotes: [], upstream: null, shallow: false };
    testWindow.__TAURI_INTERNALS__ = {
      async invoke(command, args) {
        if (command === "choose_repository" || command === "refresh_repository") return { ...repository };
        if (command === "graph_cancel") return;
        if (command === "graph_open") {
          snapshot++;
          selected = rows.filter((row, i) => (!omitTopic || i !== 100) && (!args.filter.query || row.subject.includes(args.filter.query)));
          const filtered = !!args.filter.query;
          if (filtered) selected = selected.map((row) => ({ ...row, parents: row.parents.map((parent) => ({ ...parent, kind: "filtered", lane: null })) }));
          return { snapshot: String(snapshot), total: selected.length, partial: false, refs, page: windowPage(0, 0) };
        }
        if (command === "graph_window") {
          testWindow.graphWindowStarted = true;
          const response = windowPage(args.start, args.request);
          await new Promise((resolve) => setTimeout(resolve, windowDelay));
          testWindow.graphWindowFinished = true;
          return response;
        }
        if (command === "graph_locate") {
          const index = selected.findIndex((row) => row.id === args.id);
          return index >= 0 ? { kind: "found", row: index } : { kind: omitTopic ? "absent" : "filtered" };
        }
        if (command === "graph_details") {
          return args.files || args.compareTo ? { message: null, paths: [args.compareTo ? "comparison.txt" : "tracked.txt"] } :
            { message: rows.find((row) => row.id === args.id)?.subject, paths: null };
        }
        throw new Error(command);
      },
    };
  }, { unavailable, windowDelay });
  await page.goto("/");
  await page.getByRole("button", { name: "Open repository" }).click();
  await expect(page.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^Commit 0/ })).toBeVisible();
}

test("virtualizes history and keeps selection, zoom and scroll through a real WebGL loss and restoration", async ({ page }) => {
  await openFixture(page);
  const list = page.getByRole("listbox", { name: "Commits" });
  const surface = page.locator(".graph-surface");
  await expect(surface).toHaveAttribute("data-renderer", "canvas");
  expect(await list.getByRole("option").count()).toBeLessThan(30);
  await page.getByLabel("Jump to ref").selectOption({ label: "refs/heads/topic" });
  await expect(list.getByRole("option", { selected: true })).toContainText("Commit 100");
  await expect(list.getByRole("option", { selected: true })).toHaveAttribute("aria-posinset", "101");
  await page.getByLabel("Zoom").selectOption("1.25");
  await expect(list.getByRole("option", { selected: true })).toContainText("Commit 100");
  await list.focus();
  await list.press("ArrowRight");
  await expect(list.getByRole("option", { selected: true })).toContainText("Commit 101");
  await page.getByLabel("Renderer").selectOption("webgl");
  await expect(surface).toHaveAttribute("data-renderer", "webgl");
  const scroll = await list.evaluate((element) => element.scrollTop);
  await surface.locator("canvas").nth(1).evaluate((element: HTMLCanvasElement) => {
    const extension = element.getContext("webgl")?.getExtension("WEBGL_lose_context");
    if (!extension) throw new Error("WEBGL_lose_context unavailable");
    (element as HTMLCanvasElement & { restoreGraphContext: () => void }).restoreGraphContext = () => extension.restoreContext();
    extension.loseContext();
  });
  await expect(surface).toHaveAttribute("data-renderer", "canvas");
  await expect(list.getByRole("option", { selected: true })).toContainText("Commit 101");
  expect(await list.evaluate((element) => element.scrollTop)).toBe(scroll);
  await surface.locator("canvas").nth(1).evaluate((element: HTMLCanvasElement) => {
    (element as HTMLCanvasElement & { restoreGraphContext: () => void }).restoreGraphContext();
  });
  await expect(surface).toHaveAttribute("data-renderer", "webgl");
  await expect(list.getByRole("option", { selected: true })).toContainText("Commit 101");
  await expect(page.getByLabel("Zoom")).toHaveValue("1.25");
});

test("filters untrusted text and compares two snapshots through the accessible list", async ({ page }) => {
  await openFixture(page, true);
  const list = page.getByRole("listbox", { name: "Commits" });
  await page.getByLabel("Renderer").selectOption("webgl");
  await expect(page.locator(".graph-surface")).toHaveAttribute("data-renderer", "canvas");
  await list.getByRole("option", { name: /^Commit 0/ }).click();
  await page.getByRole("button", { name: "Set comparison base" }).click();
  await list.press("ArrowDown");
  await page.getByRole("button", { name: /^Compare with/ }).click();
  await expect(page.getByText("comparison.txt")).toBeVisible();
  await page.getByRole("button", { name: "Changed files" }).click();
  await expect(page.getByText("tracked.txt")).toBeVisible();
  await page.getByRole("textbox", { name: "Search commits" }).fill("Find");
  await page.getByRole("button", { name: "Apply" }).click();
  await expect(list.getByRole("option")).toHaveCount(1);
  await expect(list.getByRole("option")).toContainText("<img src=x onerror=alert(1)>");
  await expect(list.getByRole("option").locator("img")).toHaveCount(0);
  await expect(page.getByText("The selected commit is hidden by this filter.")).toBeVisible();
  await page.getByRole("button", { name: "Clear", exact: true }).click();
  await page.getByLabel("Jump to ref").selectOption({ label: "refs/heads/topic" });
  await expect(list.getByRole("option", { selected: true })).toContainText("Commit 100");
  await page.getByRole("button", { name: "Refresh" }).click();
  await expect(list.getByRole("option", { selected: true })).toContainText("Commit 100");
  await page.evaluate(() => (window as typeof window & { omitTopic: () => void }).omitTopic());
  await page.getByRole("button", { name: "Refresh" }).click();
  await expect(page.getByText("The selected commit left this history.")).toBeVisible();
  await expect(list.getByRole("option", { selected: true })).toHaveCount(0);
});

test("a slow page from an obsolete snapshot cannot replace search results", async ({ page }) => {
  await openFixture(page, false, 900);
  const list = page.getByRole("listbox", { name: "Commits" });
  await list.evaluate((element) => { element.scrollTop = 100 * 34; });
  await expect.poll(() => page.evaluate(() => (window as typeof window & { graphWindowStarted: boolean }).graphWindowStarted)).toBe(true);
  await page.getByRole("textbox", { name: "Search commits" }).fill("Find");
  await page.getByRole("button", { name: "Apply" }).click();
  await expect(list.getByRole("option")).toHaveCount(1);
  await expect(list.getByRole("option")).toContainText("Find");
  await expect(page.getByRole("status").filter({ hasText: "1 commit" })).toBeVisible();
  await expect.poll(() => page.evaluate(() => (window as typeof window & { graphWindowFinished: boolean }).graphWindowFinished)).toBe(true);
  await page.waitForFunction(() => document.querySelectorAll('[role="option"][aria-setsize="1"]').length === 1);
});

test("surfaces the graph memory budget explicitly and keeps the selected commit for retry", async ({ page }) => {
  await openFixture(page);
  const list = page.getByRole("listbox", { name: "Commits" });
  await list.getByRole("option", { name: /^Commit 0/ }).click();
  await expect(list.getByRole("option", { selected: true })).toContainText("Commit 0");
  await page.evaluate(() => {
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (command: string, args: never) => Promise<unknown>; __realInvoke?: (command: string, args: never) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    internals.__realInvoke = internals.invoke;
    internals.invoke = async (command, args) => {
      if (command === "graph_open") throw { code: "graphMemory" };
      return internals.__realInvoke!(command, args);
    };
  });
  await page.getByRole("button", { name: "Refresh" }).click();
  await expect(page.getByRole("alert")).toContainText("graph memory budget");
  await expect(list.getByRole("option")).toHaveCount(0);
  await page.evaluate(() => {
    const internals = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (command: string, args: never) => Promise<unknown>; __realInvoke?: (command: string, args: never) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    internals.invoke = internals.__realInvoke!;
  });
  await page.getByRole("button", { name: "Refresh" }).click();
  await expect(list.getByRole("option", { selected: true })).toContainText("Commit 0");
});

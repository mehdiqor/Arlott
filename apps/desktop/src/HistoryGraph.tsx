import {
  useCallback, useEffect, useLayoutEffect, useRef, useState, type FormEvent, type KeyboardEvent,
} from "react";
import { describeError, type RepositoryView } from "./bridge";
import { graphBridge, type GraphFilter, type GraphRow, type OpenedGraph } from "./graphBridge";
import { GraphSurface, type Renderer } from "./GraphSurface";
import type { PositionedRow } from "./graphGeometry";
import { nextRequest, scrollMetrics, useGraphPages } from "./graphPages";
import "./history.css";

const EMPTY: GraphFilter = { query: "", author: "", path: "", since: null, until: null, tip: null };
const parentLabels = { parent: "Parent", shallow: "Shallow parent", missing: "Missing parent", filtered: "Filtered parent" };

interface Selection { id: string; row: number }
interface Jump { row: number; offset: number; id?: string }

function day(value: FormDataEntryValue | null, end: boolean) {
  if (!value) return null;
  const seconds = Date.parse(`${value}T00:00:00Z`) / 1000;
  return Number.isFinite(seconds) ? seconds + (end ? 86400 : 0) : null;
}

function shortRef(ref: string) {
  return ref.replace(/^refs\/(heads|remotes|tags)\//, "");
}

function commitDate(seconds: number) {
  const date = new Date(seconds * 1000);
  return Number.isNaN(date.getTime()) ? "" : date.toLocaleDateString();
}

function DetailPanel({ handle, snapshot, row, base, setBase, jump }: {
  handle: string; snapshot: string; row: GraphRow; base: string | null;
  setBase: (id: string | null) => void; jump: (id: string) => void;
}) {
  const [message, setMessage] = useState<string | null>(null);
  const [paths, setPaths] = useState<string[] | null>(null);
  const [mode, setMode] = useState<"message" | "files" | "compare">("message");
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let current = true;
    setError(null);
    setPaths(null);
    const compareTo = mode === "compare" ? base : null;
    if (mode === "compare" && !compareTo) return;
    void graphBridge.details(handle, snapshot, row.id, mode === "files", compareTo).then((details) => {
      if (!current) return;
      if (details.message !== null) setMessage(details.message);
      if (details.paths !== null) setPaths(details.paths);
    }).catch((failure: unknown) => {
      if (current) setError(describeError(failure));
    });
    return () => { current = false; };
  }, [handle, snapshot, row.id, mode, base]);

  return (
    <section className="graph-details" aria-label="Selected commit">
      <div className="graph-detail-heading">
        <h3>{row.subject || "(No subject)"}</h3>
        <code>{row.id.slice(0, 12)}</code>
        <span>{row.author} {commitDate(row.time)}</span>
      </div>
      <div className="graph-actions">
        <button type="button" aria-pressed={mode === "message"} onClick={() => setMode("message")}>Message</button>
        <button type="button" aria-pressed={mode === "files"} onClick={() => setMode("files")}>Changed files</button>
        <button type="button" onClick={() => { setBase(row.id === base ? null : row.id); setMode("message"); }}>
          {row.id === base ? "Clear comparison base" : "Set comparison base"}
        </button>
        {base && base !== row.id && <button type="button" aria-pressed={mode === "compare"} onClick={() => setMode("compare")}>
          Compare with {base.slice(0, 8)}
        </button>}
      </div>
      {!!row.parents.length && <ul className="graph-parents" aria-label="Commit parents">
        {row.parents.map((parent, index) => <li key={`${parent.id}-${index}`}>
          {parent.kind === "parent" ? <button type="button" onClick={() => jump(parent.id)}>
            Parent {parent.id.slice(0, 8)}
          </button> : <span>{parentLabels[parent.kind]} {parent.id.slice(0, 8)}</span>}
        </li>)}
      </ul>}
      {error && <p className="error" role="alert">{error}</p>}
      {!error && (mode === "message" ? (
        message === null ? <p role="status">Loading commit message…</p> : <pre>{message || "No commit message."}</pre>
      ) : paths === null ? <p role="status">Loading changed files…</p> :
        paths.length === 0 ? <p>No changed files.</p> : <ul className="graph-files">
          {paths.map((path, index) => <li key={index}>{path}</li>)}
        </ul>)}
    </section>
  );
}

export function HistoryGraph({ repository }: { repository: RepositoryView }) {
  const [filter, setFilter] = useState<GraphFilter>(EMPTY);
  const [graph, setGraph] = useState<OpenedGraph | null>(null);
  const [busy, setBusy] = useState(true);
  const [problem, setProblem] = useState<string | null>(null);
  const [notice, setNotice] = useState("");
  const [selection, setSelection] = useState<Selection>();
  const [selectedCommit, setSelectedCommit] = useState<GraphRow>();
  const [base, setBase] = useState<string | null>(null);
  const [renderer, setRenderer] = useState<Renderer>("canvas");
  const [zoom, setZoom] = useState(1);
  const [pan, setPan] = useState(0);
  const [scroll, setScroll] = useState(0);
  const [size, setSize] = useState({ width: 600, height: 320 });
  const viewport = useRef<HTMLDivElement>(null);
  const selected = useRef<Selection>(undefined);
  const pending = useRef<Jump>(undefined);
  const restore = useRef<Jump>(undefined);
  const currentSnapshot = useRef<string>(null);
  const viewportMetrics = useRef({ ratio: 1, rowHeight: 34 });
  const jumpEpoch = useRef(0);
  const rowHeight = Math.round(34 * zoom);
  const spacing = 16 * zoom;
  const graphWidth = Math.min(240, Math.round(size.width * 0.34));
  const metrics = scrollMetrics(graph?.total ?? 0, rowHeight, size.height);
  const logicalScroll = scroll * metrics.ratio;
  viewportMetrics.current = { ratio: metrics.ratio, rowHeight };
  const topRow = Math.floor(logicalScroll / rowHeight);
  const first = Math.max(0, topRow - 2);
  const last = Math.min((graph?.total ?? 0) - 1, topRow + Math.ceil(size.height / rowHeight) + 2);
  const pages = useGraphPages(repository.handle, graph, first, last, busy);
  const rows: PositionedRow[] = [];
  for (let index = first; index <= last; index++) {
    const page = pages.page(index);
    const row = page?.rows[index - page.start];
    if (!row) continue;
    const previous = page.rows[index - page.start - 1];
    const incoming = previous ? [
      ...previous.through.map((lane) => lane.column),
      ...previous.parents.flatMap((parent) => parent.lane ? [parent.lane.column] : []),
    ] : page.incoming.map((lane) => lane.column);
    rows.push({ row, index, top: index * rowHeight - logicalScroll, incoming });
  }

  const scrollTo = useCallback((row: number, offset = 0) => {
    const element = viewport.current;
    if (!element) return;
    const { ratio, rowHeight: height } = viewportMetrics.current;
    element.scrollTop = Math.max(0, (row * height - offset) / ratio);
    setScroll(element.scrollTop);
  }, []);

  useLayoutEffect(() => {
    const element = viewport.current;
    if (!element) return;
    const measure = () => setSize({ width: element.clientWidth, height: element.clientHeight });
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    measure();
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    let current = true;
    const request = nextRequest();
    const retained = selected.current;
    const { ratio, rowHeight: height } = viewportMetrics.current;
    const y = (viewport.current?.scrollTop ?? 0) * ratio;
    const offset = retained ? Math.max(0, Math.min((viewport.current?.clientHeight ?? height) - height, retained.row * height - y)) : 0;
    jumpEpoch.current++;
    currentSnapshot.current = null;
    pending.current = undefined;
    setBusy(true);
    setNotice("");
    setProblem(null);
    void graphBridge.open(repository.handle, request, filter).then(async (opened) => {
      if (!current) return;
      const anchor = retained ? await graphBridge.locate(repository.handle, opened.snapshot, retained.id) : null;
      if (!current) return;
      if (retained && anchor?.kind === "found") {
        const jump = { row: anchor.row, offset, id: retained.id };
        restore.current = jump;
        pending.current = jump;
        selected.current = { id: retained.id, row: anchor.row };
        setSelection(selected.current);
      } else {
        restore.current = { row: 0, offset: 0 };
        selected.current = undefined;
        setSelection(undefined);
        setSelectedCommit(undefined);
        if (retained) setNotice(anchor?.kind === "filtered" ? "The selected commit is hidden by this filter." : "The selected commit left this history.");
      }
      currentSnapshot.current = opened.snapshot;
      setGraph(opened);
      setBusy(false);
    }).catch((failure: unknown) => {
      if (!current) return;
      setGraph(null);
      setProblem(describeError(failure));
      setBusy(false);
    });
    return () => {
      current = false;
      void graphBridge.cancel(repository.handle, request).catch(() => {});
    };
  }, [repository, filter]);

  useLayoutEffect(() => {
    if (restore.current && !busy) {
      scrollTo(restore.current.row, restore.current.offset);
      restore.current = undefined;
    }
  }, [graph, busy, scrollTo, rowHeight]);

  function selectRow(index: number) {
    if (busy || !graph || index < 0 || index >= graph.total) return;
    const page = pages.page(index);
    const row = page?.rows[index - page.start];
    if (row) {
      const next = { id: row.id, row: index };
      selected.current = next;
      setSelection(next);
      setSelectedCommit(row);
      pending.current = undefined;
    } else {
      pending.current = { row: index, offset: 0 };
    }
    const y = index * rowHeight - logicalScroll;
    if (y < 0 || y + rowHeight > size.height) scrollTo(index, y < 0 ? 0 : size.height - rowHeight);
  }

  useLayoutEffect(() => {
    const target = pending.current;
    if (busy || !target) return;
    const page = pages.page(target.row);
    const row = page?.rows[target.row - page.start];
    if (row && (!target.id || target.id === row.id)) selectRow(target.row);
  });

  async function jump(id: string) {
    if (!graph || busy) return;
    const snapshot = graph.snapshot;
    const epoch = ++jumpEpoch.current;
    try {
      const anchor = await graphBridge.locate(repository.handle, snapshot, id);
      if (currentSnapshot.current !== snapshot || jumpEpoch.current !== epoch) return;
      if (anchor.kind !== "found") {
        setNotice(anchor.kind === "filtered" ? "That commit is hidden by this filter." : "That commit is outside this history.");
        return;
      }
      setNotice("");
      selectRow(anchor.row);
    } catch (failure) {
      if (currentSnapshot.current === snapshot && jumpEpoch.current === epoch) setNotice(describeError(failure));
    }
  }

  function keyboard(event: KeyboardEvent<HTMLDivElement>) {
    if (!graph || busy) return;
    const index = pending.current?.row ?? selection?.row ?? topRow;
    const current = pages.page(index);
    const row = current?.rows[index - current.start];
    const jumpSize = Math.max(1, Math.floor(size.height / rowHeight) - 1);
    let target: number;
    switch (event.key) {
      case "ArrowDown": target = selection ? index + 1 : index; break;
      case "ArrowUp": target = index - 1; break;
      case "PageDown": target = index + jumpSize; break;
      case "PageUp": target = index - jumpSize; break;
      case "Home": target = 0; break;
      case "End": target = graph.total - 1; break;
      case "ArrowRight":
        if (row?.parents[0]?.kind !== "parent") return;
        event.preventDefault();
        void jump(row.parents[0].id);
        return;
      case "Enter": target = index; break;
      default: return;
    }
    event.preventDefault();
    selectRow(Math.max(0, Math.min(graph.total - 1, target)));
  }

  function apply(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const data = new FormData(event.currentTarget);
    setFilter({
      query: String(data.get("query") ?? "").trim(),
      author: String(data.get("author") ?? "").trim(),
      path: String(data.get("path") ?? "").trim(),
      tip: String(data.get("tip") ?? "") || null,
      since: day(data.get("since"), false),
      until: day(data.get("until"), true),
    });
  }

  const activeRow = rows.find(({ row }) => row.id === selection?.id);
  const maxColumn = rows.reduce((max, { row }) => {
    max = Math.max(max, row.lane.column);
    for (const lane of row.through) max = Math.max(max, lane.column);
    for (const edge of row.parents) if (edge.lane) max = Math.max(max, edge.lane.column);
    return max;
  }, 0);
  const maxPan = Math.max(0, Math.ceil(25 + maxColumn * spacing - graphWidth));
  const names = graph?.refs ?? [];
  return (
    <section className="history" aria-label="Commit history">
      <div className="graph-heading">
        <h2>History</h2>
        <span role="status">{busy ? "Loading history…" : graph ? `${graph.total.toLocaleString()} ${graph.total === 1 ? "commit" : "commits"}${graph.partial ? " · Partial history" : ""}` : ""}</span>
      </div>
      <form className="graph-filter" aria-label="Filter history" onSubmit={apply} onReset={() => setFilter({ ...EMPTY })}>
        <label>Search commits<input name="query" placeholder="Subject or object ID" maxLength={128} /></label>
        <details>
          <summary>Filters</summary>
          <div className="graph-filter-options">
            <label>Author<input name="author" maxLength={64} /></label>
            <label>Repository path<input name="path" maxLength={1024} placeholder="src/main.rs" /></label>
            <label>Branch or tag<select name="tip"><option value="">All refs</option>
              {names.map((ref) => <option key={ref.key} value={ref.key}>{ref.name}</option>)}
            </select></label>
            <label>From date (UTC)<input type="date" name="since" /></label>
            <label>Through date (UTC)<input type="date" name="until" /></label>
          </div>
        </details>
        <button type="submit">Apply</button><button type="reset">Clear</button>
      </form>
      <div className="graph-controls">
        <label>Jump to ref<select value="" disabled={busy || !names.length} onChange={(event) => void jump(event.target.value)}>
          <option value="">Select a ref</option>
          {names.map((ref, i) => <option key={i} value={ref.id}>{ref.name}</option>)}
        </select></label>
        <label>Renderer<select value={renderer} onChange={(event) => setRenderer(event.target.value as Renderer)}>
          <option value="canvas">Canvas 2D</option><option value="webgl">WebGL</option>
        </select></label>
        <label>Zoom<select value={zoom} onChange={(event) => {
          const next = Number(event.target.value);
          const firstRow = logicalScroll / rowHeight;
          setZoom(next);
          restore.current = { row: firstRow, offset: 0 };
        }}><option value={0.75}>75%</option><option value={1}>100%</option><option value={1.25}>125%</option><option value={1.5}>150%</option></select></label>
        {maxPan > 0 && <label>Lane offset<input type="range" min={0} max={maxPan} value={Math.min(maxPan, pan)} onChange={(event) => setPan(Number(event.target.value))} /></label>}
      </div>
      {repository.worktree && <p className="graph-worktree"><strong>Working tree</strong> · {repository.indexEntries.toLocaleString()} index entries · {repository.unmergedEntries.toLocaleString()} unmerged</p>}
      {(problem || pages.error) && <p className="error" role="alert">{problem || pages.error}</p>}
      {notice && <p className="graph-notice" role="status">{notice}</p>}
      {!busy && graph?.total === 0 && <p className="graph-notice">No commits match this view.</p>}
      <div className="graph-scroll" ref={viewport} role="listbox" aria-label="Commits"
        aria-busy={busy} aria-activedescendant={activeRow ? `commit-${activeRow.index}` : undefined}
        tabIndex={0} onKeyDown={keyboard} onScroll={(event) => setScroll(event.currentTarget.scrollTop)}>
        <div className="graph-spacer" style={{ height: Math.max(metrics.height, size.height) }} />
        <div className="graph-viewport" style={{ height: size.height, "--lane-width": `${graphWidth}px` } as React.CSSProperties}>
          {rows.map(({ row, index, top }) => <div role="option" aria-selected={row.id === selection?.id}
            aria-posinset={index + 1} aria-setsize={graph?.total} id={`commit-${index}`} className="graph-row"
            key={row.id} style={{ top, height: rowHeight }} onClick={() => { viewport.current?.focus(); selectRow(index); }}>
            <span className="graph-subject">{row.subject || "(No subject)"}</span>
            {row.labels.map((ref, i) => <span className="graph-ref" title={ref} key={i}>{shortRef(ref)}</span>)}
            <code>{row.id.slice(0, 8)}</code>
            {row.parents.some((parent) => parent.kind !== "parent") && <span className="graph-gap">
              {Array.from(new Set(row.parents.filter((parent) => parent.kind !== "parent").map((parent) => parentLabels[parent.kind]))).join(", ")}
            </span>}
          </div>)}
          <GraphSurface rows={rows} selection={selection?.id} width={graphWidth} height={size.height} rowHeight={rowHeight}
            spacing={spacing} pan={Math.min(maxPan, pan)} renderer={renderer} select={(index) => { viewport.current?.focus(); selectRow(index); }} />
        </div>
      </div>
      {!busy && graph && selectedCommit && selection?.id === selectedCommit.id && (
        <DetailPanel key={`${graph.snapshot}-${selectedCommit.id}`} handle={repository.handle} snapshot={graph.snapshot}
          row={selectedCommit} base={base} setBase={setBase} jump={(id) => void jump(id)} />
      )}
    </section>
  );
}
import { useEffect, useMemo, useRef, useState } from "react";
import { graphBridge, type GraphPage, type OpenedGraph } from "./graphBridge";
import { describeError } from "./bridge";

export const PAGE_SIZE = 80;
const CACHE_LIMIT = 16 * 1024 * 1024;
const MAX_IN_FLIGHT = 3;
const MAX_SCROLL_HEIGHT = 16_000_000;
let sequence = 0;

export function nextRequest() {
  return ++sequence;
}

export function scrollMetrics(count: number, rowHeight: number, viewport: number) {
  const full = count * rowHeight;
  const height = Math.min(full, MAX_SCROLL_HEIGHT);
  const ratio = height > viewport ? (full - viewport) / (height - viewport) : 1;
  return { height, ratio };
}

export function useGraphPages(handle: string, graph: OpenedGraph | null, first: number, last: number, paused: boolean) {
  const [version, setVersion] = useState(0);
  const pool = useRef(0);
  const store = useMemo(() => ({
    pages: new Map<number, { page: GraphPage; size: number }>(),
    errors: new Map<number, string>(),
    pending: new Set<number>(),
    desired: new Set<number>(),
    bytes: 0,
  }), [graph?.snapshot]);
  const wanted = useMemo(() => {
    const locations: number[] = [];
    if (!graph || last < first) return locations;
    for (let start = Math.floor(first / PAGE_SIZE) * PAGE_SIZE; start <= last; start += PAGE_SIZE) {
      locations.push(start);
    }
    return locations;
  }, [first, last, graph]);

  useEffect(() => {
    store.desired = new Set(wanted);
    return () => { store.desired.clear(); };
  }, [store, wanted]);

  useEffect(() => {
    if (!graph || paused) return;
    for (const start of wanted) {
      if (start === 0 || store.pages.has(start) || store.pending.has(start) || store.errors.has(start)) continue;
      if (pool.current >= MAX_IN_FLIGHT) break;
      pool.current++;
      store.pending.add(start);
      const request = nextRequest();
      void graphBridge.page(handle, graph.snapshot, start, request).then((page) => {
        if (!store.desired.has(start) || page.request !== request || page.snapshot !== graph.snapshot || page.start !== start) return;
        // Include room for decoded JS objects and UTF-16 strings.
        const size = JSON.stringify(page).length * 6;
        if (size > CACHE_LIMIT) {
          store.errors.set(start, "This part of the graph exceeds the viewport cache limit.");
          return;
        }
        for (const [offset, entry] of store.pages) {
          if (store.bytes + size <= CACHE_LIMIT && store.pages.size < 7) break;
          if (store.desired.has(offset)) continue;
          store.pages.delete(offset);
          store.errors.delete(offset);
          store.bytes -= entry.size;
        }
        if (store.bytes + size <= CACHE_LIMIT) {
          store.pages.set(start, { page, size });
          store.bytes += size;
        } else {
          store.errors.set(start, "This viewport exceeds the graph cache limit.");
        }
      }).catch((failure: unknown) => {
        if (store.desired.has(start)) store.errors.set(start, describeError(failure));
      }).finally(() => {
        store.pending.delete(start);
        pool.current--;
        setVersion((value) => value + 1);
      });
    }
    for (const offset of store.errors.keys()) {
      if (!store.desired.has(offset)) store.errors.delete(offset);
    }
  }, [graph, handle, paused, store, version, wanted]);

  return {
    page: (row: number) => {
      const offset = Math.floor(row / PAGE_SIZE) * PAGE_SIZE;
      return offset === 0 ? graph?.page : store.pages.get(offset)?.page;
    },
    error: wanted.map((offset) => store.errors.get(offset)).find(Boolean),
  };
}
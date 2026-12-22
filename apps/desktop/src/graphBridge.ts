import { invoke } from "@tauri-apps/api/core";

export interface GraphFilter {
  query: string;
  author: string;
  path: string;
  since: number | null;
  until: number | null;
  tip: string | null;
}

export interface Lane {
  column: number;
  color: number;
}

export interface Parent {
  id: string;
  kind: "parent" | "shallow" | "missing" | "filtered";
  lane: Lane | null;
}

export interface GraphRow {
  id: string;
  subject: string;
  author: string;
  time: number;
  labels: string[];
  lane: Lane;
  through: Lane[];
  parents: Parent[];
}

export interface GraphPage {
  snapshot: string;
  request: number;
  start: number;
  next: number | null;
  incoming: Lane[];
  outgoing: Lane[];
  rows: GraphRow[];
}

export interface OpenedGraph {
  snapshot: string;
  total: number;
  partial: boolean;
  refs: { key: string; name: string; id: string }[];
  page: GraphPage;
}

type Anchor = { kind: "found"; row: number } | { kind: "filtered" } | { kind: "absent" };
export interface CommitDetails { message: string | null; paths: string[] | null }

export const graphBridge = {
  open: (handle: string, request: number, filter: GraphFilter) =>
    invoke<OpenedGraph>("graph_open", { handle, request, filter }),
  cancel: (handle: string, request: number) => invoke<void>("graph_cancel", { handle, request }),
  page: (handle: string, snapshot: string, start: number, request: number) =>
    invoke<GraphPage>("graph_window", { handle, snapshot, start, request }),
  locate: (handle: string, snapshot: string, id: string) =>
    invoke<Anchor>("graph_locate", { handle, snapshot, id }),
  details: (handle: string, snapshot: string, id: string, files: boolean, compareTo: string | null) =>
    invoke<CommitDetails>("graph_details", { handle, snapshot, id, files, compareTo }),
};
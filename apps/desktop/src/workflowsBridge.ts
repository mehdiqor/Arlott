import { invoke } from "@tauri-apps/api/core";
import type { RepositoryView } from "./bridge";

export interface StatusEntry {
  path: string;
  status: string;
}

export interface WorkingChanges {
  staged: StatusEntry[];
  unstaged: StatusEntry[];
  untracked: string[];
  conflicted: string[];
  operation: string;
}

export interface ChangesResponse {
  working: WorkingChanges;
  operation: string;
  head: string | null;
  clean: boolean;
  undoLabel: string | null;
  redoLabel: string | null;
}

export interface DiffLine {
  kind: "context" | "added" | "removed";
  text: string;
  oldLine: number | null;
  newLine: number | null;
}

export interface DiffHunk {
  oldStart: number;
  oldLines: number;
  newStart: number;
  newLines: number;
  section: string;
  lines: DiffLine[];
}

export interface FileDiffView {
  path: string;
  staged: boolean;
  binary: boolean;
  large: boolean;
  hunks: DiffHunk[];
  digest: string;
  indexOid: string | null;
  baseOid: string | null;
  mode: number | null;
}

export interface StageContentView {
  oid: string;
  mode: number;
  text: string | null;
  size: number;
}

export interface ConflictMarker {
  index: number;
  ours: string;
  theirs: string;
  oursLabel: string;
  theirsLabel: string;
}

export interface ConflictView {
  path: string;
  kind: string;
  binary: boolean;
  stages: Record<string, StageContentView>;
  markers: ConflictMarker[];
  fileDigest: string | null;
}

export interface BlameLine {
  commit: string;
  author: string;
  time: number;
  summary: string;
  line: number;
  content: string;
}

export interface BlameView {
  path: string;
  lines: BlameLine[];
}

export interface FileHistoryEntry {
  commit: string;
  author: string;
  time: number;
  subject: string;
  path: string;
  fromPath: string | null;
  status: string;
}

export interface CommitOption {
  id: string;
  author: string;
  time: number;
  subject: string;
}

export interface StashEntry {
  oid: string;
  selector: string;
  message: string;
}

export interface RefEntry {
  name: string;
  target: string;
  kind: string;
}

export interface RemoteEntry {
  name: string;
  url: string;
}

export interface RefsView {
  tags: RefEntry[];
  remotes: RemoteEntry[];
}

export interface HistoryResponse {
  refs: RefsView;
  stashes: StashEntry[];
  recent: CommitOption[];
}

export interface LfsFile {
  path: string;
  kind: string;
  oid: string | null;
  size: number | null;
}

export interface LfsStatus {
  available: boolean;
  files: LfsFile[];
}

export interface SubmoduleView {
  path: string;
  recorded: string | null;
  checkedOut: string | null;
  state: string;
  dirty: boolean;
}

export interface SigningStatus {
  configured: boolean;
  signCommit: boolean;
  format: string | null;
  key: string | null;
}

export interface AdvancedView {
  lfs: LfsStatus;
  submodules: SubmoduleView[];
  signing: SigningStatus;
}

export interface RebaseCommit {
  id: string;
  subject: string;
}

export interface RebaseCommitsResponse {
  base: string;
  commits: RebaseCommit[];
}

export interface RebaseStepInput {
  id: string;
  action: string;
  message?: string | null;
}

export interface SimulatedCommitView {
  sourceIds: string[];
  message: string;
}

export interface RebasePreviewView {
  commits: SimulatedCommitView[];
  dropped: string[];
}

export interface ActionResponse {
  preview: boolean;
  applied: boolean;
  paused: boolean;
  operationId: string;
  bindingDigest: string;
  action: string;
  target: string;
  summary: unknown;
  operation: string;
}

const rawWorkflows = {
  bindPath: (handle: string, path: string) => invoke<RepositoryView>("workspace_bind_path", { handle, path }),
  changes: (handle: string) => invoke<ChangesResponse>("workspace_changes", { handle }),
  diff: (handle: string, path: string, staged: boolean) =>
    invoke<FileDiffView>("workspace_diff", { handle, path, staged }),
  conflict: (handle: string, path: string) =>
    invoke<ConflictView>("workspace_conflict", { handle, path }),
  blame: (handle: string, path: string) =>
    invoke<BlameView>("workspace_blame", { handle, path }),
  fileHistory: (handle: string, path: string) =>
    invoke<FileHistoryEntry[]>("workspace_file_history", { handle, path }),
  history: (handle: string) => invoke<HistoryResponse>("workspace_history", { handle }),
  advanced: (handle: string) => invoke<AdvancedView>("workspace_advanced", { handle }),
  rebaseCommits: (handle: string, base: string) =>
    invoke<RebaseCommitsResponse>("workspace_rebase_commits", { handle, base }),
  rebaseSimulate: (handle: string, base: string, steps: RebaseStepInput[]) =>
    invoke<RebasePreviewView>("workspace_rebase_simulate", { handle, base, steps }),
  stageSelection: (
    handle: string,
    path: string,
    unstage: boolean,
    selection: { lines: Record<string, number[]>; diffDigest: string },
    approval?: string,
  ) =>
    invoke<ActionResponse>("workspace_stage_selection", {
      handle, path, unstage, selection, approval: approval ?? null,
    }),
  stageFile: (handle: string, path: string, staged: boolean, approval?: string) =>
    invoke<ActionResponse>("workspace_stage_file", {
      handle, path, staged, approval: approval ?? null,
    }),
  commit: (handle: string, message: string, sign: boolean, approval?: string) =>
    invoke<ActionResponse>("workspace_commit", {
      handle, message, sign, approval: approval ?? null,
    }),
  cherryPick: (handle: string, commit: string, approval?: string) =>
    invoke<ActionResponse>("workspace_cherry_pick", {
      handle, commit, approval: approval ?? null,
    }),
  revert: (handle: string, commit: string, approval?: string) =>
    invoke<ActionResponse>("workspace_revert", {
      handle, commit, approval: approval ?? null,
    }),
  stashApply: (handle: string, selector: string, approval?: string) =>
    invoke<ActionResponse>("workspace_stash_apply", {
      handle, selector, approval: approval ?? null,
    }),
  rebase: (handle: string, base: string, steps: RebaseStepInput[], approval?: string) =>
    invoke<ActionResponse>("workspace_rebase", {
      handle, base, steps, approval: approval ?? null,
    }),
  resolveConflict: (
    handle: string,
    path: string,
    hunks: Record<string, string>,
    whole: string | null,
    confirmBinary: boolean,
    approval?: string,
  ) =>
    invoke<ActionResponse>("workspace_resolve_conflict", {
      handle, path, hunks, whole, confirmBinary, approval: approval ?? null,
    }),
  operation: (handle: string, action: string, approval?: string) =>
    invoke<ActionResponse>("workspace_operation", {
      handle, action, approval: approval ?? null,
    }),
  tag: (
    handle: string,
    action: string,
    name: string,
    target: string | null,
    message: string | null,
    approval?: string,
  ) =>
    invoke<ActionResponse>("workspace_tag", {
      handle, action, name, target, message, approval: approval ?? null,
    }),
  remote: (handle: string, action: string, name: string, url: string | null, approval?: string) =>
    invoke<ActionResponse>("workspace_remote", {
      handle, action, name, url, approval: approval ?? null,
    }),
  submoduleUpdate: (handle: string, recursive: boolean, approval?: string) =>
    invoke<ActionResponse>("workspace_submodule_update", {
      handle, recursive, approval: approval ?? null,
    }),
  historyMove: (handle: string, direction: string, approval?: string) =>
    invoke<ActionResponse>("workspace_history_move", {
      handle, direction, approval: approval ?? null,
    }),
};

export type ActionRunner = (approval?: string) => Promise<ActionResponse>;

export const workflowsBridge = rawWorkflows;

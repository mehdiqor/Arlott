import { invoke } from "@tauri-apps/api/core";

type Head =
  | { kind: "branch"; name: string; commit: string }
  | { kind: "detached"; commit: string }
  | { kind: "unborn"; name: string };

export interface RepositoryView {
  handle: string;
  name: string;
  worktree: string | null;
  gitDirectory: string;
  head: Head;
  indexEntries: number;
  unmergedEntries: number;
  worktrees: {
    path: string;
    branch: string | null;
    active: boolean;
    locked: boolean;
    prunable: boolean;
  }[];
  remotes: string[];
  upstream: string | null;
  shallow: boolean;
}

export interface WorkspaceBridge {
  choose: () => Promise<RepositoryView | null>;
  refresh: (handle: string) => Promise<RepositoryView>;
  newWindow: () => Promise<void>;
}

export const workspaceBridge: WorkspaceBridge = {
  choose: () => invoke<RepositoryView | null>("choose_repository"),
  refresh: (handle) => invoke<RepositoryView>("refresh_repository", { handle }),
  newWindow: () => invoke<void>("new_workspace"),
};

const messages = {
  staleHandle: "This repository selection expired. Open the repository again.",
  outsideRepository: "Select a folder inside a Git worktree or a bare Git repository.",
  dependencyUnavailable: "Git is unavailable. Install Git or verify that the desktop app can find it.",
  changedRepository: "The repository changed during inspection. Open it again to use the new state.",
  cancelled: "Repository inspection was cancelled.",
  readFailed: "Git could not read the selected repository. Check access and try again.",
  windowFailed: "The workspace window could not be opened. Try again.",
  staleGraph: "This graph snapshot expired. Refresh the repository.",
  invalidGraphQuery: "Check the filter, revision or date range and try again.",
  graphLimit: "This graph request exceeds the local limit. Use a narrower filter.",
  graphMemory: "This history exceeds the graph memory budget. Close another graph window or use a repository with less history.",
  graphTimeout: "Git history took too long to read. Refresh to retry.",
  planChanged: "The repository changed after the preview. Preview the action again.",
  staleDiff: "The selected diff changed. Refresh and select the lines again.",
  conflict: "Another Git operation is in progress. Resolve or abort it first.",
  stateUnavailable: "The local operation journal is unavailable. Try again.",
  unavailable: "The Git operation could not be completed. Check access and try again.",
  invalidInput: "Check the request details and try again.",
  confirmationRequired: "Confirm the binary conflict decision before resolving.",
  unresolvedConflicts: "Resolve all conflicts before continuing.",
  dirtyWorktree: "Commit, stash or discard local changes before this operation.",
  busy: "Another operation is in progress. Wait for it to finish.",
  binaryDiff: "Binary files can only be staged or unstaged as a whole file.",
  largeDiff: "Large diffs cannot be staged line by line. Stage the whole file instead.",
} as const;

export function describeError(error: unknown) {
  if (typeof error === "object" && error && "code" in error && typeof error.code === "string"
      && Object.hasOwn(messages, error.code)) {
    return messages[error.code as keyof typeof messages];
  }
  return "The desktop command did not complete. Try again.";
}
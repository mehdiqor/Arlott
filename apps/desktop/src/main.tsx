import { StrictMode, useCallback, useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import appIcon from "../src-tauri/icons/icon.png";
import { describeError, workspaceBridge, type RepositoryView } from "./bridge";
import { HistoryGraph } from "./HistoryGraph";
import { ChangesView } from "./ChangesView";
import { ConflictsView } from "./ConflictsView";
import { HistoryOpsView } from "./HistoryOpsView";
import { AdvancedGitView } from "./AdvancedView";
import { workflowsBridge } from "./workflowsBridge";
import "./workspace.css";

function branchLabel(head: RepositoryView["head"]) {
  return head.kind === "detached" ? "Detached HEAD" : head.name;
}

function leaf(path: string) {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts.at(-1) ?? path;
}

type WorkspaceTab = "changes" | "history" | "conflicts" | "operations" | "advanced" | "overview";

const tabs: { id: WorkspaceTab; label: string }[] = [
  { id: "changes", label: "Changes" },
  { id: "history", label: "History" },
  { id: "conflicts", label: "Conflicts" },
  { id: "operations", label: "History operations" },
  { id: "advanced", label: "Advanced Git" },
  { id: "overview", label: "Overview" },
];

function RepositorySummary({ repository, onSwitchWorktree }: {
  repository: RepositoryView;
  onSwitchWorktree: (path: string) => Promise<void>;
}) {
  return (
    <>
      <section className="repo-heading" aria-label="Current repository">
        <span className="branch-glyph" aria-hidden />
        <div>
          <h1>{repository.name}</h1>
          <p className="path" title={repository.worktree ?? repository.gitDirectory}>
            {repository.worktree ?? repository.gitDirectory}
          </p>
        </div>
      </section>

      <section className="observation" aria-label="Repository overview">
        <div className="observation-title">
          <h2>Checkout</h2>
          {repository.shallow && <span className="indicator">Shallow history</span>}
        </div>
        <dl className="facts">
          <div><dt>HEAD</dt><dd>{branchLabel(repository.head)}</dd></div>
          <div>
            <dt>Revision</dt>
            <dd className="revision" title={repository.head.kind === "unborn" ? undefined : repository.head.commit}>
              {repository.head.kind === "unborn" ? "No commits yet" : repository.head.commit.slice(0, 12)}
            </dd>
          </div>
          <div><dt>Upstream</dt><dd>{repository.upstream ?? "None configured"}</dd></div>
          <div><dt>Index entries</dt><dd>{repository.indexEntries.toLocaleString()}</dd></div>
          <div>
            <dt>Unmerged entries</dt>
            <dd className={repository.unmergedEntries > 0 ? "attention" : undefined}>
              {repository.unmergedEntries.toLocaleString()}
            </dd>
          </div>
          <div>
            <dt>Remotes</dt>
            <dd>{repository.remotes.length ? repository.remotes.join(", ") : "None configured"}</dd>
          </div>
        </dl>
      </section>

      <section className="observation" aria-label="Registered worktrees">
        <div className="observation-title"><h2>Worktrees</h2></div>
        <ul className="worktrees">
          {repository.worktrees.map((worktree) => (
            <li key={worktree.path}>
              <div>
                <strong>{leaf(worktree.path)}</strong>
                <span className="path" title={worktree.path}>{worktree.path}</span>
              </div>
              <span>{worktree.branch ?? "Detached"}</span>
              <span className="worktree-state">
                {[
                  worktree.active ? "Current" : null,
                  worktree.locked ? "Locked" : null,
                  worktree.prunable ? "Prunable" : null,
                ].filter(Boolean).join(", ")}
              </span>
              {!worktree.active && !worktree.prunable && (
                <button type="button" onClick={() => void onSwitchWorktree(worktree.path)}>
                  Switch to {leaf(worktree.path)}
                </button>
              )}
            </li>
          ))}
        </ul>
      </section>
    </>
  );
}

function RepositoryWorkspace({ repository, revision, onSwitchWorktree, onRepositoryChanged }: {
  repository: RepositoryView;
  revision: number;
  onSwitchWorktree: (path: string) => Promise<void>;
  onRepositoryChanged: () => Promise<void>;
}) {
  const [tab, setTab] = useState<WorkspaceTab>("history");
  return (
    <>
      <nav className="repository-tabs" aria-label="Repository views">
        {tabs.map((entry) => (
          <button type="button" key={entry.id} aria-pressed={tab === entry.id} onClick={() => setTab(entry.id)}>
            {entry.label}
          </button>
        ))}
      </nav>
      {tab === "changes" && (
        <ChangesView repository={repository} revision={revision} onChanged={onRepositoryChanged}
          onOpenConflicts={() => setTab("conflicts")} />
      )}
      {tab === "history" && <HistoryGraph repository={repository} />}
      {tab === "conflicts" && (
        <ConflictsView repository={repository} revision={revision} onChanged={onRepositoryChanged} />
      )}
      {tab === "operations" && (
        <HistoryOpsView repository={repository} revision={revision} onChanged={onRepositoryChanged} />
      )}
      {tab === "advanced" && (
        <AdvancedGitView repository={repository} revision={revision} onChanged={onRepositoryChanged} />
      )}
      {tab === "overview" && (
        <RepositorySummary repository={repository} onSwitchWorktree={onSwitchWorktree} />
      )}
    </>
  );
}

function Workspace() {
  const [repository, setRepository] = useState<RepositoryView | null>(null);
  const [revision, setRevision] = useState(0);
  const [busy, setBusy] = useState<"open" | "refresh" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const pending = useRef(false);

  const choose = useCallback(async () => {
    if (pending.current) return;
    pending.current = true;
    setBusy("open");
    setError(null);
    try {
      const opened = await workspaceBridge.choose();
      if (opened) setRepository(opened);
    } catch (failure) {
      setError(describeError(failure));
    } finally {
      pending.current = false;
      setBusy(null);
    }
  }, []);

  const refresh = useCallback(async () => {
    if (!repository || pending.current) return;
    pending.current = true;
    setBusy("refresh");
    setError(null);
    const handle = repository.handle;
    try {
      const refreshed = await workspaceBridge.refresh(handle);
      setRepository((current) => current?.handle === handle ? refreshed : current);
      setRevision((value) => value + 1);
    } catch (failure) {
      setError(describeError(failure));
    } finally {
      pending.current = false;
      setBusy(null);
    }
  }, [repository]);

  const newWindow = useCallback(async () => {
    setError(null);
    try {
      await workspaceBridge.newWindow();
    } catch (failure) {
      setError(describeError(failure));
    }
  }, []);

  const refreshQuietly = useCallback(async () => {
    const current = repository;
    if (!current) return;
    setRevision((value) => value + 1);
    try {
      const refreshed = await workspaceBridge.refresh(current.handle);
      setRepository((latest) => latest?.handle === refreshed.handle ? refreshed : latest);
    } catch {
      // The mutation already reported its outcome; a later explicit refresh can retry.
    }
  }, [repository]);

  const switchWorktree = useCallback(async (path: string) => {
    if (!repository || pending.current) return;
    pending.current = true;
    setBusy("refresh");
    setError(null);
    try {
      const bound = await workflowsBridge.bindPath(repository.handle, path);
      setRepository(bound);
    } catch (failure) {
      setError(describeError(failure));
    } finally {
      pending.current = false;
      setBusy(null);
    }
  }, [repository]);

  useEffect(() => {
    const shortcut = (event: KeyboardEvent) => {
      if ((!event.metaKey && !event.ctrlKey) || event.altKey || event.shiftKey || event.repeat) return;
      const key = event.key.toLowerCase();
      if (key === "o") {
        event.preventDefault();
        void choose();
      }
      if (key === "n") {
        event.preventDefault();
        void newWindow();
      }
      if (key === "r" && repository) {
        event.preventDefault();
        void refresh();
      }
    };
    window.addEventListener("keydown", shortcut);
    return () => window.removeEventListener("keydown", shortcut);
  }, [choose, newWindow, refresh, repository]);

  return (
    <div className="workspace">
      <header className="toolbar">
        <img src={appIcon} alt="" width="34" height="34" />
        <span className="wordmark">Arlott</span>
        <div className="toolbar-actions">
          <button type="button" onClick={newWindow} title="New window (Ctrl or Command+N)">New window</button>
          {repository && (
            <button type="button" onClick={refresh} disabled={busy !== null} title="Refresh (Ctrl or Command+R)">
              {busy === "refresh" ? "Refreshing…" : "Refresh"}
            </button>
          )}
          {repository && (
            <button type="button" className="primary" onClick={choose} disabled={busy !== null}>
              Open repository
            </button>
          )}
        </div>
      </header>

      <div className="workspace-body">
        <aside className="context" aria-label="Workspace context">
          <h2>Repository</h2>
          <div className="context-selection">
            <span className="context-node" aria-hidden />
            <span>{repository?.name ?? "No repository open"}</span>
          </div>
          {repository && (
            <div className="context-details">
              <span>{branchLabel(repository.head)}</span>
              <span>{repository.worktree ? "Working tree" : "Bare repository"}</span>
            </div>
          )}
        </aside>
        <main aria-busy={busy !== null} className={repository ? "repository" : "repository empty"}>
          {error && <p role="alert" className="error">{error}</p>}
          {repository ? (
            <RepositoryWorkspace key={repository.handle} repository={repository} revision={revision}
              onSwitchWorktree={switchWorktree} onRepositoryChanged={refreshQuietly} />
          ) : (
            <section className="welcome">
              <span className="branch-glyph" aria-hidden />
              <h1>Open a Git repository</h1>
              <p>Choose a local checkout to inspect its branch, index and worktrees.</p>
              <button type="button" className="primary" onClick={choose} disabled={busy !== null}>
                {busy === "open" ? "Opening…" : "Open repository"}
              </button>
            </section>
          )}
        </main>
      </div>
    </div>
  );
}

const root = document.getElementById("root");
if (root) createRoot(root).render(<StrictMode><Workspace /></StrictMode>);
import { useCallback, useEffect, useState, type FormEvent } from "react";
import { describeError, type RepositoryView } from "./bridge";
import { ActionPreview, HistoryMoveBar, useActionRunner } from "./ActionReview";
import {
  workflowsBridge,
  type BlameView,
  type FileHistoryEntry,
  type HistoryResponse,
  type RebasePreviewView,
} from "./workflowsBridge";

interface RebaseRow {
  id: string;
  subject: string;
  action: "pick" | "reword" | "squash" | "fixup" | "drop";
  message: string;
}

const rebaseActions = ["pick", "reword", "squash", "fixup", "drop"] as const;

function commitLabel(subject: string, id: string) {
  return `${subject || "(no subject)"} — ${id.slice(0, 8)}`;
}

export function HistoryOpsView({ repository, revision, onChanged }: {
  repository: RepositoryView;
  revision: number;
  onChanged: () => void | Promise<void>;
}) {
  const [history, setHistory] = useState<HistoryResponse | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [path, setPath] = useState("");
  const [blame, setBlame] = useState<BlameView | null>(null);
  const [fileHistory, setFileHistory] = useState<FileHistoryEntry[] | null>(null);
  const [inspectError, setInspectError] = useState<string | null>(null);
  const [inspectBusy, setInspectBusy] = useState(false);

  const [pickCommit, setPickCommit] = useState("");
  const [tagName, setTagName] = useState("");
  const [tagTarget, setTagTarget] = useState("");
  const [tagMessage, setTagMessage] = useState("");
  const [remoteName, setRemoteName] = useState("");
  const [remoteUrl, setRemoteUrl] = useState("");

  const [rebaseBase, setRebaseBase] = useState("");
  const [rebaseRows, setRebaseRows] = useState<RebaseRow[] | null>(null);
  const [rebaseBaseResolved, setRebaseBaseResolved] = useState("");
  const [rebasePreview, setRebasePreview] = useState<RebasePreviewView | null>(null);
  const [rebaseError, setRebaseError] = useState<string | null>(null);
  const [rebaseBusy, setRebaseBusy] = useState(false);

  const pickRunner = useActionRunner(onChanged);
  const stashRunner = useActionRunner(onChanged);
  const tagRunner = useActionRunner(onChanged);
  const remoteRunner = useActionRunner(onChanged);
  const rebaseRunner = useActionRunner(onChanged);

  useEffect(() => {
    let current = true;
    setLoadError(null);
    void workflowsBridge.history(repository.handle).then((loaded) => {
      if (current) setHistory(loaded);
    }).catch((failure) => {
      if (current) setLoadError(describeError(failure));
    });
    return () => { current = false; };
  }, [repository.handle, revision]);

  const loadBlame = useCallback(async () => {
    if (!path.trim()) return;
    setInspectBusy(true);
    setInspectError(null);
    setFileHistory(null);
    try {
      setBlame(await workflowsBridge.blame(repository.handle, path.trim()));
    } catch (failure) {
      setBlame(null);
      setInspectError(describeError(failure));
    } finally {
      setInspectBusy(false);
    }
  }, [path, repository.handle]);

  const loadFileHistory = useCallback(async () => {
    if (!path.trim()) return;
    setInspectBusy(true);
    setInspectError(null);
    setBlame(null);
    try {
      setFileHistory(await workflowsBridge.fileHistory(repository.handle, path.trim()));
    } catch (failure) {
      setFileHistory(null);
      setInspectError(describeError(failure));
    } finally {
      setInspectBusy(false);
    }
  }, [path, repository.handle]);

  function pick(action: "cherry-pick" | "revert") {
    if (!pickCommit) return;
    const commit = pickCommit;
    void pickRunner.preview(
      action === "cherry-pick" ? `Cherry-pick ${commit.slice(0, 8)}` : `Revert ${commit.slice(0, 8)}`,
      (approval) => action === "cherry-pick"
        ? workflowsBridge.cherryPick(repository.handle, commit, approval)
        : workflowsBridge.revert(repository.handle, commit, approval),
    );
  }

  function applyStash(selector: string) {
    void stashRunner.preview(`Apply stash ${selector}`, (approval) =>
      workflowsBridge.stashApply(repository.handle, selector, approval));
  }

  function createTag(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const name = tagName.trim();
    if (!name) return;
    const target = tagTarget || null;
    const message = tagMessage.trim() || null;
    void tagRunner.preview(`Create tag ${name}`, (approval) =>
      workflowsBridge.tag(repository.handle, "create", name, target, message, approval));
  }

  function deleteTag(name: string) {
    void tagRunner.preview(`Delete tag ${name}`, (approval) =>
      workflowsBridge.tag(repository.handle, "delete", name, null, null, approval));
  }

  function addRemote(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const name = remoteName.trim();
    if (!name || !remoteUrl.trim()) return;
    void remoteRunner.preview(`Add remote ${name}`, (approval) =>
      workflowsBridge.remote(repository.handle, "add", name, remoteUrl.trim(), approval));
  }

  function removeRemote(name: string) {
    void remoteRunner.preview(`Remove remote ${name}`, (approval) =>
      workflowsBridge.remote(repository.handle, "remove", name, null, approval));
  }

  async function loadRebase() {
    if (!rebaseBase.trim()) return;
    setRebaseBusy(true);
    setRebaseError(null);
    setRebasePreview(null);
    try {
      const loaded = await workflowsBridge.rebaseCommits(repository.handle, rebaseBase.trim());
      setRebaseBaseResolved(loaded.base);
      setRebaseRows(loaded.commits.map((commit) => ({
        id: commit.id,
        subject: commit.subject,
        action: "pick",
        message: "",
      })));
    } catch (failure) {
      setRebaseRows(null);
      setRebaseBaseResolved("");
      setRebaseError(describeError(failure));
    } finally {
      setRebaseBusy(false);
    }
  }

  function rowsPayload(rows: RebaseRow[]) {
    return rows.map((row) => ({
      id: row.id,
      action: row.action,
      message: row.action === "reword" ? (row.message.trim() || null) : null,
    }));
  }

  async function simulateRebase() {
    if (!rebaseRows || !rebaseBaseResolved) return;
    setRebaseBusy(true);
    setRebaseError(null);
    try {
      setRebasePreview(await workflowsBridge.rebaseSimulate(
        repository.handle, rebaseBaseResolved, rowsPayload(rebaseRows)));
    } catch (failure) {
      setRebasePreview(null);
      setRebaseError(describeError(failure));
    } finally {
      setRebaseBusy(false);
    }
  }

  function executeRebase() {
    if (!rebaseRows || !rebaseBaseResolved) return;
    const base = rebaseBaseResolved;
    const steps = rowsPayload(rebaseRows);
    void rebaseRunner.preview(`Rebase onto ${base.slice(0, 8)}`, (approval) =>
      workflowsBridge.rebase(repository.handle, base, steps, approval));
  }

  function updateRow(index: number, change: Partial<RebaseRow>) {
    setRebaseRows((rows) => rows?.map((row, rowIndex) => rowIndex === index ? { ...row, ...change } : row) ?? rows);
    setRebasePreview(null);
  }

  function moveRow(index: number, direction: -1 | 1) {
    setRebaseRows((rows) => {
      if (!rows) return rows;
      const target = index + direction;
      const moving = rows[index];
      const swapping = rows[target];
      if (!moving || !swapping) return rows;
      const next = [...rows];
      next[index] = swapping;
      next[target] = moving;
      return next;
    });
    setRebasePreview(null);
  }

  if (loadError && !history) return <p className="error" role="alert">{loadError}</p>;
  if (!history) return <p role="status">Loading history operations…</p>;

  return (
    <section className="workflow-panel" aria-label="History operations">
      <div className="workflow-heading">
        <h2>History operations</h2>
      </div>
      {loadError && <p className="error" role="alert">{loadError}</p>}

      <HistoryMoveBar handle={repository.handle} revision={revision} onChanged={onChanged} />

      <section className="workflow-section" aria-label="File inspection">
        <h3>Blame and rename-aware history</h3>
        <label>
          File path
          <input value={path} onChange={(event) => setPath(event.target.value)} placeholder="src/example.ts" aria-label="File path for blame and history" />
        </label>
        <div className="button-row">
          <button type="button" disabled={!path.trim() || inspectBusy} onClick={() => void loadBlame()}>Show blame</button>
          <button type="button" disabled={!path.trim() || inspectBusy} onClick={() => void loadFileHistory()}>Show file history</button>
        </div>
        {inspectError && <p className="error" role="alert">{inspectError}</p>}
        {blame && (
          <div className="inspect-result" role="region" aria-label="Blame result">
            <h4>Blame: {blame.path}</h4>
            <ul className="blame-lines">
              {blame.lines.map((line) => (
                <li key={`${line.line}-${line.commit}`}>
                  <code>{line.commit.slice(0, 8)}</code>
                  <span className="blame-author">{line.author}</span>
                  <span className="blame-number">{line.line}</span>
                  <code className="blame-content">{line.content}</code>
                </li>
              ))}
            </ul>
          </div>
        )}
        {fileHistory && (
          <div className="inspect-result" role="region" aria-label="File history result">
            <h4>File history</h4>
            <ul className="file-history">
              {fileHistory.map((entry) => (
                <li key={`${entry.commit}-${entry.path}-${entry.status}`}>
                  <code>{entry.commit.slice(0, 8)}</code>
                  <span>{entry.subject}</span>
                  <span className="status-code">{entry.status}</span>
                  <span className="path">{entry.path}</span>
                  {entry.fromPath && <span className="rename-note">renamed from {entry.fromPath}</span>}
                </li>
              ))}
            </ul>
          </div>
        )}
      </section>

      <section className="workflow-section" aria-label="Cherry-pick and revert">
        <h3>Cherry-pick, revert and stash</h3>
        <label>
          Commit
          <select value={pickCommit} onChange={(event) => setPickCommit(event.target.value)} aria-label="Commit to cherry-pick or revert">
            <option value="">Select a commit</option>
            {history.recent.map((commit) => (
              <option key={commit.id} value={commit.id}>{commitLabel(commit.subject, commit.id)}</option>
            ))}
          </select>
        </label>
        <div className="button-row">
          <button type="button" disabled={!pickCommit || pickRunner.busy} onClick={() => pick("cherry-pick")}>Preview cherry-pick</button>
          <button type="button" disabled={!pickCommit || pickRunner.busy} onClick={() => pick("revert")}>Preview revert</button>
        </div>
        {pickRunner.notice && <p className="notice" role="status">{pickRunner.notice}</p>}
        <ActionPreview pending={pickRunner.pending} busy={pickRunner.busy} error={pickRunner.error}
          onApprove={() => void pickRunner.approve()} onCancel={pickRunner.cancel} />

        <h4>Stashes</h4>
        {history.stashes.length === 0
          ? <p className="empty-note">No stashes stored.</p>
          : (
            <ul className="stash-list">
              {history.stashes.map((stash) => (
                <li key={stash.selector}>
                  <span>{stash.selector} — {stash.message}</span>
                  <button type="button" disabled={stashRunner.busy} onClick={() => applyStash(stash.selector)}>
                    Apply stash
                  </button>
                </li>
              ))}
            </ul>
          )}
        {stashRunner.notice && <p className="notice" role="status">{stashRunner.notice}</p>}
        <ActionPreview pending={stashRunner.pending} busy={stashRunner.busy} error={stashRunner.error}
          onApprove={() => void stashRunner.approve()} onCancel={stashRunner.cancel} />
      </section>

      <section className="workflow-section" aria-label="Tags">
        <h3>Tags</h3>
        <form className="inline-form" onSubmit={createTag}>
          <label>
            Tag name
            <input value={tagName} onChange={(event) => setTagName(event.target.value)} placeholder="v1.0.0" />
          </label>
          <label>
            Target
            <select value={tagTarget} onChange={(event) => setTagTarget(event.target.value)} aria-label="Tag target">
              <option value="">HEAD (current)</option>
              {history.recent.map((commit) => (
                <option key={commit.id} value={commit.id}>{commitLabel(commit.subject, commit.id)}</option>
              ))}
            </select>
          </label>
          <label>
            Annotation (optional)
            <input value={tagMessage} onChange={(event) => setTagMessage(event.target.value)} placeholder="Release notes" />
          </label>
          <button type="submit" disabled={!tagName.trim() || tagRunner.busy}>Preview tag</button>
        </form>
        <ul className="ref-list">
          {history.refs.tags.map((tag) => (
            <li key={tag.name}>
              <code>{tag.name}</code>
              <span className="path">{tag.target.slice(0, 12)} ({tag.kind})</span>
              <button type="button" disabled={tagRunner.busy} onClick={() => deleteTag(tag.name)}>
                Delete {tag.name}
              </button>
            </li>
          ))}
        </ul>
        {tagRunner.notice && <p className="notice" role="status">{tagRunner.notice}</p>}
        <ActionPreview pending={tagRunner.pending} busy={tagRunner.busy} error={tagRunner.error}
          onApprove={() => void tagRunner.approve()} onCancel={tagRunner.cancel} />
      </section>

      <section className="workflow-section" aria-label="Remotes">
        <h3>Remotes</h3>
        <form className="inline-form" onSubmit={addRemote}>
          <label>
            Remote name
            <input value={remoteName} onChange={(event) => setRemoteName(event.target.value)} placeholder="upstream" />
          </label>
          <label>
            Remote URL
            <input value={remoteUrl} onChange={(event) => setRemoteUrl(event.target.value)} placeholder="https://example.com/repo.git" />
          </label>
          <button type="submit" disabled={!remoteName.trim() || !remoteUrl.trim() || remoteRunner.busy}>Preview remote</button>
        </form>
        <ul className="ref-list">
          {history.refs.remotes.map((remote) => (
            <li key={remote.name}>
              <code>{remote.name}</code>
              <span className="path">{remote.url}</span>
              <button type="button" disabled={remoteRunner.busy} onClick={() => removeRemote(remote.name)}>
                Delete {remote.name}
              </button>
            </li>
          ))}
        </ul>
        {remoteRunner.notice && <p className="notice" role="status">{remoteRunner.notice}</p>}
        <ActionPreview pending={remoteRunner.pending} busy={remoteRunner.busy} error={remoteRunner.error}
          onApprove={() => void remoteRunner.approve()} onCancel={remoteRunner.cancel} />
      </section>

      <section className="workflow-section" aria-label="Interactive rebase">
        <h3>Interactive rebase</h3>
        <div className="inline-form">
          <label>
            Base commit
            <input value={rebaseBase} onChange={(event) => setRebaseBase(event.target.value)}
              placeholder="Commit id or ref" aria-label="Rebase base commit" />
          </label>
          <button type="button" disabled={!rebaseBase.trim() || rebaseBusy} onClick={() => void loadRebase()}>
            Load commits to rebase
          </button>
        </div>
        {rebaseError && <p className="error" role="alert">{rebaseError}</p>}
        {rebaseRows && (
          <>
            <ol className="rebase-list" aria-label="Rebase steps">
              {rebaseRows.map((row, index) => (
                <li key={row.id}>
                  <span className="rebase-subject">{row.subject}</span>
                  <code>{row.id.slice(0, 8)}</code>
                  <select
                    aria-label={`Action for ${row.subject}`}
                    value={row.action}
                    onChange={(event) => updateRow(index, { action: event.target.value as RebaseRow["action"] })}
                  >
                    {rebaseActions.map((action) => (
                      <option key={action} value={action}>{action}</option>
                    ))}
                  </select>
                  {row.action === "reword" && (
                    <input
                      aria-label={`Reword message for ${row.subject}`}
                      value={row.message}
                      onChange={(event) => updateRow(index, { message: event.target.value })}
                      placeholder="New commit message"
                    />
                  )}
                  <button type="button" disabled={index === 0} aria-label={`Move ${row.subject} up`} onClick={() => moveRow(index, -1)}>Up</button>
                  <button type="button" disabled={index === rebaseRows.length - 1} aria-label={`Move ${row.subject} down`} onClick={() => moveRow(index, 1)}>Down</button>
                </li>
              ))}
            </ol>
            <div className="button-row">
              <button type="button" disabled={rebaseBusy} onClick={() => void simulateRebase()}>Simulate rebase</button>
              <button type="button" className="primary" disabled={rebaseRunner.busy} onClick={executeRebase}>Preview rebase</button>
            </div>
            {rebasePreview && (
              <div className="inspect-result" role="region" aria-label="Rebase simulation">
                <h4>Simulated result</h4>
                <ul>
                  {rebasePreview.commits.map((commit, index) => (
                    <li key={index}><strong>{commit.message.split("\n")[0]}</strong> ({commit.sourceIds.length} commit{commit.sourceIds.length === 1 ? "" : "s"})</li>
                  ))}
                </ul>
                {rebasePreview.dropped.length > 0 && (
                  <p className="hint">Dropped: {rebasePreview.dropped.map((id) => id.slice(0, 8)).join(", ")}</p>
                )}
              </div>
            )}
            {rebaseRunner.notice && <p className="notice" role="status">{rebaseRunner.notice}</p>}
            <ActionPreview pending={rebaseRunner.pending} busy={rebaseRunner.busy} error={rebaseRunner.error}
              onApprove={() => void rebaseRunner.approve()} onCancel={rebaseRunner.cancel} />
          </>
        )}
      </section>
    </section>
  );
}

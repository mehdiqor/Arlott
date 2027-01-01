import { useCallback, useEffect, useState, type FormEvent } from "react";
import { describeError, type RepositoryView } from "./bridge";
import { ActionPreview, HistoryMoveBar, useActionRunner } from "./ActionReview";
import {
  workflowsBridge,
  type ChangesResponse,
  type DiffHunk,
  type FileDiffView,
} from "./workflowsBridge";

interface SelectedFile {
  path: string;
  staged: boolean;
}

function lineLabel(kind: string, index: number, hunk: number) {
  const action = kind === "added" ? "Add" : "Remove";
  return `${action} line ${index + 1} of hunk ${hunk + 1}`;
}

function DiffView({ diff, selection, onToggle }: {
  diff: FileDiffView;
  selection: Record<string, number[]>;
  onToggle: (hunk: number, line: number) => void;
}) {
  if (diff.binary) {
    return <p className="diff-notice">Binary file — line staging is unavailable. Stage or unstage the whole file instead.</p>;
  }
  if (diff.large) {
    return <p className="diff-notice">Large diff — line staging is unavailable. Stage or unstage the whole file instead.</p>;
  }
  if (diff.hunks.length === 0) {
    return <p className="diff-notice">No textual diff. This file can be staged or unstaged as a whole file.</p>;
  }
  function changedLines(hunk: DiffHunk) {
    return hunk.lines.flatMap((line, index) => line.kind === "context" ? [] : [index]);
  }
  return (
    <div className="diff-hunks">
      {diff.hunks.map((hunk, hunkIndex) => {
        const changed = changedLines(hunk);
        const selected = selection[String(hunkIndex)] ?? [];
        const all = changed.length > 0 && changed.every((line) => selected.includes(line));
        return (
          <section className="diff-hunk" key={hunkIndex} aria-label={`Hunk ${hunkIndex + 1}`}>
            <header className="diff-hunk-heading">
              <label>
                <input
                  type="checkbox"
                  checked={all}
                  onChange={() => {
                    if (all) {
                      for (const line of selected) onToggle(hunkIndex, line);
                    } else {
                      for (const line of changed) if (!selected.includes(line)) onToggle(hunkIndex, line);
                    }
                  }}
                />
                {" "}Select hunk {hunkIndex + 1}
              </label>
              <span>@@ -{hunk.oldStart},{hunk.oldLines} +{hunk.newStart},{hunk.newLines} @@ {hunk.section}</span>
            </header>
            <div className="diff-lines">
              {hunk.lines.map((line, lineIndex) => {
                const selectable = line.kind !== "context";
                const checked = (selection[String(hunkIndex)] ?? []).includes(lineIndex);
                const prefix = line.kind === "added" ? "+" : line.kind === "removed" ? "-" : " ";
                return (
                  <div className={`diff-line diff-${line.kind}`} key={lineIndex}>
                    {selectable ? (
                      <input
                        type="checkbox"
                        checked={checked}
                        aria-label={lineLabel(line.kind, lineIndex, hunkIndex)}
                        onChange={() => onToggle(hunkIndex, lineIndex)}
                      />
                    ) : <span className="diff-check-space" aria-hidden />}
                    <span className="diff-number">{line.oldLine ?? ""}</span>
                    <span className="diff-number">{line.newLine ?? ""}</span>
                    <code>{prefix}{line.text}</code>
                  </div>
                );
              })}
            </div>
          </section>
        );
      })}
    </div>
  );
}

export function ChangesView({ repository, revision, onChanged, onOpenConflicts }: {
  repository: RepositoryView;
  revision: number;
  onChanged: () => void | Promise<void>;
  onOpenConflicts: () => void;
}) {
  const [changes, setChanges] = useState<ChangesResponse | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [selected, setSelected] = useState<SelectedFile | null>(null);
  const [diff, setDiff] = useState<FileDiffView | null>(null);
  const [diffError, setDiffError] = useState<string | null>(null);
  const [selection, setSelection] = useState<Record<string, number[]>>({});
  const [message, setMessage] = useState("");
  const [sign, setSign] = useState(false);

  const afterMutation = useCallback(async () => {
    setSelected(null);
    setDiff(null);
    setSelection({});
    setDiffError(null);
    await onChanged();
  }, [onChanged]);
  const runner = useActionRunner(afterMutation);
  const commitRunner = useActionRunner(async () => {
    setMessage("");
    await afterMutation();
  });

  useEffect(() => {
    let current = true;
    setLoadError(null);
    void workflowsBridge.changes(repository.handle).then((loaded) => {
      if (current) setChanges(loaded);
    }).catch((failure) => {
      if (current) setLoadError(describeError(failure));
    });
    return () => { current = false; };
  }, [repository.handle, revision]);

  useEffect(() => {
    let current = true;
    setDiffError(null);
    setDiff(null);
    setSelection({});
    if (!selected) return;
    void workflowsBridge.diff(repository.handle, selected.path, selected.staged).then((loaded) => {
      if (current) setDiff(loaded);
    }).catch((failure) => {
      if (current) setDiffError(describeError(failure));
    });
    return () => { current = false; };
  }, [repository.handle, revision, selected]);

  function toggleLine(hunk: number, line: number) {
    setSelection((previous) => {
      const key = String(hunk);
      const lines = previous[key] ?? [];
      const next = lines.includes(line) ? lines.filter((value) => value !== line) : [...lines, line].sort((a, b) => a - b);
      const updated = { ...previous };
      if (next.length) updated[key] = next;
      else delete updated[key];
      return updated;
    });
  }

  function stageSelection() {
    if (!selected || !diff) return;
    const payload: Record<string, number[]> = {};
    for (const [hunk, lines] of Object.entries(selection)) {
      if (lines.length && Number(hunk) < diff.hunks.length) payload[hunk] = lines;
    }
    if (!Object.keys(payload).length) return;
    const path = selected.path;
    const staged = selected.staged;
    const request = { lines: payload, diffDigest: diff.digest };
    void runner.preview(
      `${staged ? "Unstage" : "Stage"} selected lines in ${path}`,
      (approval) => workflowsBridge.stageSelection(repository.handle, path, staged, request, approval),
    );
  }

  function stageFile(path: string, staged: boolean) {
    void runner.preview(
      `${staged ? "Unstage" : "Stage"} ${path}`,
      (approval) => workflowsBridge.stageFile(repository.handle, path, staged, approval),
    );
  }

  function submitCommit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!message.trim()) return;
    const body = message.trimEnd();
    const signing = sign;
    void commitRunner.preview(
      signing ? "Commit signed changes" : "Commit staged changes",
      (approval) => workflowsBridge.commit(repository.handle, body, signing, approval),
    );
  }

  if (loadError && !changes) return <p className="error" role="alert">{loadError}</p>;
  if (!changes) return <p role="status">Loading working tree changes…</p>;
  const working = changes.working;
  const selectedLines = Object.values(selection).reduce((total, lines) => total + lines.length, 0);
  const hasConflicts = working.conflicted.length > 0;
  return (
    <section className="workflow-panel" aria-label="Working tree changes">
      <div className="workflow-heading">
        <h2>Changes</h2>
        {changes.operation !== "none" && <span className="badge attention">Operation: {changes.operation}</span>}
      </div>
      {loadError && <p className="error" role="alert">{loadError}</p>}
      {(hasConflicts || changes.operation !== "none") && (
        <div className="operation-banner">
          <span>{hasConflicts ? `${working.conflicted.length} unresolved conflict${working.conflicted.length === 1 ? "" : "s"}` : "Git operation is active"}</span>
          <button type="button" onClick={onOpenConflicts}>Open conflict editor</button>
        </div>
      )}
      <HistoryMoveBar handle={repository.handle} revision={revision} onChanged={onChanged} />

      <div className="changes-grid">
        <div className="changes-list">
          {working.conflicted.length > 0 && (
            <section className="status-group" aria-label="Conflicted files">
              <h3>Conflicted</h3>
              <ul>
                {working.conflicted.map((path) => (
                  <li key={path}><span>{path}</span><button type="button" onClick={onOpenConflicts}>Resolve</button></li>
                ))}
              </ul>
            </section>
          )}
          {working.staged.length > 0 && (
            <section className="status-group" aria-label="Staged changes">
              <h3>Staged</h3>
              <ul>
                {working.staged.map((entry) => (
                  <li key={`staged-${entry.path}`} className={selected?.staged && selected.path === entry.path ? "selected" : undefined}>
                    <button type="button" className="path-button" onClick={() => setSelected({ path: entry.path, staged: true })}>
                      {entry.path} <span className="status-code">{entry.status}</span>
                    </button>
                    <button type="button" aria-label={`Unstage ${entry.path}`} onClick={() => stageFile(entry.path, true)}>Unstage</button>
                  </li>
                ))}
              </ul>
            </section>
          )}
          {working.unstaged.length > 0 && (
            <section className="status-group" aria-label="Unstaged changes">
              <h3>Unstaged</h3>
              <ul>
                {working.unstaged.map((entry) => (
                  <li key={`unstaged-${entry.path}`} className={!selected?.staged && selected?.path === entry.path ? "selected" : undefined}>
                    <button type="button" className="path-button" onClick={() => setSelected({ path: entry.path, staged: false })}>
                      {entry.path} <span className="status-code">{entry.status}</span>
                    </button>
                    <button type="button" aria-label={`Stage ${entry.path}`} onClick={() => stageFile(entry.path, false)}>Stage file</button>
                  </li>
                ))}
              </ul>
            </section>
          )}
          {working.untracked.length > 0 && (
            <section className="status-group" aria-label="Untracked files">
              <h3>Untracked</h3>
              <ul>
                {working.untracked.map((path) => (
                  <li key={`untracked-${path}`} className={!selected?.staged && selected?.path === path ? "selected" : undefined}>
                    <button type="button" className="path-button" onClick={() => setSelected({ path, staged: false })}>{path}</button>
                    <button type="button" aria-label={`Stage ${path}`} onClick={() => stageFile(path, false)}>Stage file</button>
                  </li>
                ))}
              </ul>
            </section>
          )}
          {!working.staged.length && !working.unstaged.length && !working.untracked.length && !working.conflicted.length && (
            <p className="empty-note">No working tree changes. The worktree is clean.</p>
          )}
        </div>

        <div className="diff-panel" aria-label="Selected file diff">
          {!selected && <p className="empty-note">Select a file to inspect its diff and stage lines or hunks.</p>}
          {selected && (
            <>
              <div className="diff-heading">
                <h3>{selected.path} <span className="badge">{selected.staged ? "Staged" : "Unstaged"}</span></h3>
                <div className="button-row">
                  <button type="button" className="primary" disabled={runner.busy || selectedLines === 0 || !diff || diff.binary || diff.large}
                    onClick={stageSelection}>
                    {selected.staged ? "Unstage selection" : "Stage selection"} ({selectedLines})
                  </button>
                  <button type="button" onClick={() => stageFile(selected.path, selected.staged)}>
                    {selected.staged ? "Unstage file" : "Stage file"}
                  </button>
                </div>
              </div>
              {diffError && <p className="error" role="alert">{diffError}</p>}
              {!diff && !diffError && <p role="status">Loading diff…</p>}
              {diff && <DiffView diff={diff} selection={selection} onToggle={toggleLine} />}
            </>
          )}
        </div>
      </div>

      <form className="commit-form" aria-label="Commit staged changes" onSubmit={submitCommit}>
        <label>
          Commit message
          <textarea value={message} onChange={(event) => setMessage(event.target.value)} rows={3} maxLength={16384}
            placeholder="Describe the staged changes" />
        </label>
        <label className="inline-check">
          <input type="checkbox" checked={sign} onChange={(event) => setSign(event.target.checked)} />
          Sign commit
        </label>
        <button type="submit" className="primary" disabled={!message.trim() || commitRunner.busy}>Commit</button>
      </form>

      {runner.notice && <p className="notice" role="status">{runner.notice}</p>}
      <ActionPreview pending={runner.pending} busy={runner.busy} error={runner.error}
        onApprove={() => void runner.approve()} onCancel={runner.cancel} />
      {commitRunner.notice && <p className="notice" role="status">{commitRunner.notice}</p>}
      <ActionPreview pending={commitRunner.pending} busy={commitRunner.busy} error={commitRunner.error}
        onApprove={() => void commitRunner.approve()} onCancel={commitRunner.cancel} />
    </section>
  );
}

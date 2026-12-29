import { useCallback, useEffect, useState } from "react";
import { describeError, type RepositoryView } from "./bridge";
import { ActionPreview, useActionRunner } from "./ActionReview";
import { workflowsBridge, type ChangesResponse, type ConflictView } from "./workflowsBridge";

type MarkerChoice = "current" | "incoming" | "both";
type WholeChoice = "current" | "incoming" | "both" | "delete";

const kindLabels: Record<string, string> = {
  "both-modified": "Both sides modified this file",
  "deleted-by-incoming": "Incoming deleted this file",
  "deleted-by-current": "Current side deleted this file",
  "both-deleted": "Both sides deleted this file",
};

function stageText(conflict: ConflictView, stage: string) {
  const entry = conflict.stages[stage];
  if (!entry) return "(not present)";
  if (entry.text === null) return "(binary content)";
  return entry.text;
}

export function ConflictsView({ repository, revision, onChanged }: {
  repository: RepositoryView;
  revision: number;
  onChanged: () => void | Promise<void>;
}) {
  const [changes, setChanges] = useState<ChangesResponse | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [conflict, setConflict] = useState<ConflictView | null>(null);
  const [conflictError, setConflictError] = useState<string | null>(null);
  const [choices, setChoices] = useState<Record<number, MarkerChoice>>({});
  const [whole, setWhole] = useState<WholeChoice | "">("");
  const [confirmBinary, setConfirmBinary] = useState(false);
  const [checking, setChecking] = useState(false);

  const afterResolve = useCallback(async () => {
    setChoices({});
    setWhole("");
    setConfirmBinary(false);
    await onChanged();
  }, [onChanged]);
  const resolver = useActionRunner(afterResolve);
  const operationRunner = useActionRunner(onChanged);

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
    setConflict(null);
    setConflictError(null);
    setChoices({});
    setWhole("");
    setConfirmBinary(false);
    if (!selectedPath) return;
    void workflowsBridge.conflict(repository.handle, selectedPath).then((loaded) => {
      if (current) setConflict(loaded);
    }).catch((failure) => {
      if (current) setConflictError(describeError(failure));
    });
    return () => { current = false; };
  }, [repository.handle, revision, selectedPath]);

  const conflicted = changes?.working.conflicted ?? [];
  const operation = changes?.operation ?? "none";
  useEffect(() => {
    if (selectedPath && !conflicted.includes(selectedPath)) setSelectedPath(null);
    if (!selectedPath && conflicted[0]) setSelectedPath(conflicted[0]);
  }, [conflicted, selectedPath]);

  if (loadError && !changes) return <p className="error" role="alert">{loadError}</p>;
  if (!changes) return <p role="status">Loading conflicts…</p>;

  const markers = conflict?.markers ?? [];
  const allMarkersChosen = markers.length > 0 && markers.every((marker) => choices[marker.index]);
  const binaryBlocked = !!conflict?.binary && !confirmBinary;
  const canResolve = !!conflict && !resolver.busy && !binaryBlocked
    && (whole !== "" || allMarkersChosen);

  function resolve() {
    if (!conflict || !selectedPath) return;
    const path = selectedPath;
    const hunkPayload: Record<string, string> = {};
    if (!whole) {
      for (const marker of markers) {
        const choice = choices[marker.index];
        if (choice) hunkPayload[String(marker.index)] = choice;
      }
    }
    const wholeChoice = whole || null;
    const confirmed = confirmBinary;
    void resolver.preview(
      `Resolve ${path}`,
      (approval) => workflowsBridge.resolveConflict(repository.handle, path, hunkPayload, wholeChoice, confirmed, approval),
    );
  }

  async function recheckAndContinue() {
    if (checking) return;
    setChecking(true);
    resolver.setError(null);
    try {
      const fresh = await workflowsBridge.changes(repository.handle);
      setChanges(fresh);
      if (fresh.working.conflicted.length > 0) {
        resolver.setError("Resolve all conflicts before continuing.");
        return;
      }
      await operationRunner.preview("Continue operation", (approval) =>
        workflowsBridge.operation(repository.handle, "continue", approval));
    } catch (failure) {
      resolver.setError(describeError(failure));
    } finally {
      setChecking(false);
    }
  }

  function abort() {
    void operationRunner.preview("Abort operation", (approval) =>
      workflowsBridge.operation(repository.handle, "abort", approval));
  }

  const selectedView = selectedPath && conflicted.includes(selectedPath);

  return (
    <section className="workflow-panel" aria-label="Conflict editor">
      <div className="workflow-heading">
        <h2>Conflicts</h2>
        {operation !== "none" && <span className="badge attention">Operation: {operation}</span>}
      </div>
      {loadError && <p className="error" role="alert">{loadError}</p>}

      <div className="operation-bar">
        <span role="status">
          {conflicted.length > 0
            ? `${conflicted.length} unresolved conflict${conflicted.length === 1 ? "" : "s"}`
            : "No unresolved conflicts"}
        </span>
        {operation !== "none" && (
          <div className="button-row">
            <button type="button" className="primary" disabled={checking || operationRunner.busy}
              onClick={() => void recheckAndContinue()}>
              {checking ? "Checking…" : "Continue operation"}
            </button>
            <button type="button" disabled={operationRunner.busy} onClick={abort}>Abort operation</button>
          </div>
        )}
      </div>
      {operation === "none" && conflicted.length === 0 && (
        <p className="empty-note">There is no active merge, rebase, cherry-pick or revert with conflicts.</p>
      )}
      {operation !== "none" && conflicted.length > 0 && (
        <p className="hint">Continuing is blocked until every conflict has been resolved.</p>
      )}

      {operation !== "none" && (
        <>
          {operationRunner.notice && <p className="notice" role="status">{operationRunner.notice}</p>}
          <ActionPreview pending={operationRunner.pending} busy={operationRunner.busy} error={operationRunner.error}
            onApprove={() => void operationRunner.approve()} onCancel={operationRunner.cancel} />
        </>
      )}

      <div className="changes-grid">
        <div className="changes-list">
          <section className="status-group" aria-label="Conflicted files">
            <h3>Conflicted files</h3>
            {conflicted.length === 0
              ? <p className="empty-note">None</p>
              : (
                <ul>
                  {conflicted.map((path) => (
                    <li key={path} className={selectedPath === path ? "selected" : undefined}>
                      <button type="button" className="path-button" onClick={() => setSelectedPath(path)}>{path}</button>
                    </li>
                  ))}
                </ul>
              )}
          </section>
        </div>

        <div className="diff-panel" aria-label="Conflict details">
          {!selectedView && <p className="empty-note">Select a conflicted file to inspect its stages and resolve it.</p>}
          {selectedView && conflictError && <p className="error" role="alert">{conflictError}</p>}
          {selectedView && !conflict && !conflictError && <p role="status">Loading conflict…</p>}
          {selectedView && conflict && (
            <>
              <div className="diff-heading">
                <h3>{conflict.path} <span className="badge">{conflict.kind}</span></h3>
                <p className="hint">{kindLabels[conflict.kind] ?? conflict.kind}</p>
              </div>

              <section className="conflict-stages" aria-label="Conflict stages">
                <div>
                  <h4>Base</h4>
                  <pre>{stageText(conflict, "1")}</pre>
                </div>
                <div>
                  <h4>Current</h4>
                  <pre>{stageText(conflict, "2")}</pre>
                </div>
                <div>
                  <h4>Incoming</h4>
                  <pre>{stageText(conflict, "3")}</pre>
                </div>
              </section>

              {conflict.binary && (
                <label className="inline-check conflict-binary">
                  <input type="checkbox" checked={confirmBinary}
                    onChange={(event) => setConfirmBinary(event.target.checked)} />
                  I understand this is a binary conflict and want to resolve it explicitly
                </label>
              )}

              {conflict.markers.length > 0 && (
                <section className="conflict-markers" aria-label="Conflict hunks">
                  <h4>Resolve each conflict hunk</h4>
                  {conflict.markers.map((marker) => (
                    <fieldset className="conflict-marker" key={marker.index}>
                      <legend>Conflict {marker.index + 1}</legend>
                      <div className="marker-sides">
                        <div>
                          <span className="marker-label">Current {marker.oursLabel}</span>
                          <pre>{marker.ours}</pre>
                        </div>
                        <div>
                          <span className="marker-label">Incoming {marker.theirsLabel}</span>
                          <pre>{marker.theirs}</pre>
                        </div>
                      </div>
                      <div className="button-row" role="group" aria-label={`Choice for conflict ${marker.index + 1}`}>
                        {(["current", "incoming", "both"] as const).map((choice) => (
                          <button type="button" key={choice} disabled={whole !== ""}
                            aria-pressed={choices[marker.index] === choice}
                            onClick={() => setChoices((previous) => ({ ...previous, [marker.index]: choice }))}>
                            {choice === "current" ? "Keep current" : choice === "incoming" ? "Take incoming" : "Keep both"}
                          </button>
                        ))}
                      </div>
                    </fieldset>
                  ))}
                </section>
              )}

              <section className="conflict-whole" aria-label="Whole file resolution">
                <label>
                  Whole-file choice
                  <select value={whole} onChange={(event) => setWhole(event.target.value as WholeChoice | "")}>
                    <option value="">Resolve individual hunks</option>
                    <option value="current">Keep current file</option>
                    <option value="incoming">Take incoming file</option>
                    <option value="both">Combine both files</option>
                    <option value="delete">Delete file</option>
                  </select>
                </label>
                <div className="button-row">
                  <button type="button" className="primary" disabled={!canResolve || resolver.busy} onClick={resolve}>
                    Preview resolution
                  </button>
                </div>
                {!whole && markers.length > 0 && !allMarkersChosen && (
                  <p className="hint">Choose a side for every conflict hunk, or use a whole-file choice.</p>
                )}
              </section>

              {resolver.notice && <p className="notice" role="status">{resolver.notice}</p>}
              <ActionPreview pending={resolver.pending} busy={resolver.busy} error={resolver.error}
                onApprove={() => void resolver.approve()} onCancel={resolver.cancel} />
            </>
          )}
        </div>
      </div>
    </section>
  );
}

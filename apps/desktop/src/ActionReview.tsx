import { useCallback, useEffect, useState } from "react";
import { describeError } from "./bridge";
import { workflowsBridge, type ActionResponse, type ActionRunner } from "./workflowsBridge";

export interface PendingAction {
  label: string;
  preview: ActionResponse;
  confirm: ActionRunner;
}

function summaryRows(summary: unknown): [string, string][] {
  if (!summary || typeof summary !== "object" || Array.isArray(summary)) {
    return [["Value", String(summary ?? "")]];
  }
  return Object.entries(summary as Record<string, unknown>).map(([key, value]) => [
    key.replace(/([A-Z])/g, " $1").replace(/^./, (character) => character.toUpperCase()),
    typeof value === "string" ? value : JSON.stringify(value, null, 2),
  ]);
}

export function ActionPreview({ pending, busy, error, onApprove, onCancel }: {
  pending: PendingAction | null;
  busy: boolean;
  error: string | null;
  onApprove: () => void;
  onCancel: () => void;
}) {
  if (!pending && !error) return null;
  return (
    <section className="action-review" aria-label="Action preview" aria-live="polite">
      {pending && (
        <>
          <div className="action-review-heading">
            <h3>Preview: {pending.label}</h3>
            <span className="action-tag">{pending.preview.action}</span>
          </div>
          <p className="action-target">Target: <code>{pending.preview.target || "(repository)"}</code></p>
          <dl className="action-summary">
            {summaryRows(pending.preview.summary).map(([key, value]) => (
              <div key={key}><dt>{key}</dt><dd>{value}</dd></div>
            ))}
          </dl>
          <p className="action-note">
            This preview is bound to the current repository state. No change is applied until you approve it.
          </p>
          <div className="action-buttons">
            <button type="button" className="primary" disabled={busy} onClick={onApprove}>
              {busy ? "Applying…" : "Approve and apply"}
            </button>
            <button type="button" disabled={busy} onClick={onCancel}>Cancel</button>
          </div>
        </>
      )}
      {error && <p className="error" role="alert">{error}</p>}
    </section>
  );
}

export function useActionRunner(onApplied: (response: ActionResponse) => void | Promise<void>) {
  const [pending, setPending] = useState<PendingAction | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState("");

  const preview = useCallback(async (label: string, run: ActionRunner) => {
    setBusy(true);
    setError(null);
    setNotice("");
    try {
      const response = await run(undefined);
      if (response.preview) {
        setPending({ label, preview: response, confirm: run });
      } else {
        await onApplied(response);
      }
    } catch (failure) {
      setPending(null);
      setError(describeError(failure));
    } finally {
      setBusy(false);
    }
  }, [onApplied]);

  const approve = useCallback(async () => {
    if (!pending) return;
    setBusy(true);
    setError(null);
    try {
      const response = await pending.confirm(pending.preview.bindingDigest);
      setPending(null);
      if (response.paused) {
        setNotice(`Paused: ${response.operation} is in progress. Resolve any conflicts and continue or abort.`);
      } else {
        setNotice("Change applied.");
      }
      await onApplied(response);
    } catch (failure) {
      setError(describeError(failure));
    } finally {
      setBusy(false);
    }
  }, [pending, onApplied]);

  const cancel = useCallback(() => {
    if (busy) return;
    setPending(null);
    setError(null);
  }, [busy]);

  return { pending, busy, error, notice, preview, approve, cancel, setError, setNotice };
}

export function HistoryMoveBar({ handle, revision, onChanged }: {
  handle: string;
  revision: number;
  onChanged: () => void | Promise<void>;
}) {
  const [labels, setLabels] = useState<{ undo: string | null; redo: string | null }>({ undo: null, redo: null });
  const runner = useActionRunner(onChanged);
  useEffect(() => {
    let current = true;
    setLabels({ undo: null, redo: null });
    void workflowsBridge.changes(handle).then((changes) => {
      if (current) setLabels({ undo: changes.undoLabel, redo: changes.redoLabel });
    }).catch(() => {
      if (current) setLabels({ undo: null, redo: null });
    });
    return () => { current = false; };
  }, [handle, revision]);

  return (
    <div className="history-move">
      <div className="button-row">
        {labels.undo && (
          <button type="button" disabled={runner.busy} onClick={() => void runner.preview(
            `Undo ${labels.undo}`,
            (approval) => workflowsBridge.historyMove(handle, "undo", approval),
          )}>Undo {labels.undo}</button>
        )}
        {labels.redo && (
          <button type="button" disabled={runner.busy} onClick={() => void runner.preview(
            `Redo ${labels.redo}`,
            (approval) => workflowsBridge.historyMove(handle, "redo", approval),
          )}>Redo {labels.redo}</button>
        )}
      </div>
      {runner.notice && <p className="notice" role="status">{runner.notice}</p>}
      <ActionPreview pending={runner.pending} busy={runner.busy} error={runner.error}
        onApprove={() => void runner.approve()} onCancel={runner.cancel} />
    </div>
  );
}

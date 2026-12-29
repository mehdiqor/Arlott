import { useCallback, useEffect, useState } from "react";
import { describeError, type RepositoryView } from "./bridge";
import { ActionPreview, useActionRunner } from "./ActionReview";
import { workflowsBridge, type AdvancedView as AdvancedData } from "./workflowsBridge";

const stateLabels: Record<string, string> = {
  clean: "Matches recorded revision",
  "revision-mismatch": "Checked out revision differs from recorded",
  uninitialized: "Not initialized",
  missing: "Not checked out",
  dirty: "Submodule has local changes",
};

export function AdvancedGitView({ repository, revision, onChanged }: {
  repository: RepositoryView;
  revision: number;
  onChanged: () => void | Promise<void>;
}) {
  const [advanced, setAdvanced] = useState<AdvancedData | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [recursive, setRecursive] = useState(false);
  const runner = useActionRunner(onChanged);

  useEffect(() => {
    let current = true;
    setLoadError(null);
    void workflowsBridge.advanced(repository.handle).then((loaded) => {
      if (current) setAdvanced(loaded);
    }).catch((failure) => {
      if (current) setLoadError(describeError(failure));
    });
    return () => { current = false; };
  }, [repository.handle, revision]);

  const updateSubmodules = useCallback(() => {
    const recurse = recursive;
    void runner.preview(
      recurse ? "Update submodules recursively (network)" : "Update submodules (network)",
      (approval) => workflowsBridge.submoduleUpdate(repository.handle, recurse, approval),
    );
  }, [recursive, repository.handle, runner]);

  if (loadError && !advanced) return <p className="error" role="alert">{loadError}</p>;
  if (!advanced) return <p role="status">Loading advanced Git information…</p>;

  const pointers = advanced.lfs.files.filter((file) => file.kind === "pointer");
  const content = advanced.lfs.files.filter((file) => file.kind === "content");
  const signing = advanced.signing;

  return (
    <section className="workflow-panel" aria-label="Advanced Git">
      <div className="workflow-heading">
        <h2>Advanced Git</h2>
      </div>
      {loadError && <p className="error" role="alert">{loadError}</p>}

      <section className="workflow-section" aria-label="Git LFS">
        <h3>Git LFS</h3>
        {!advanced.lfs.available && (
          <p className="notice attention" role="status">
            Git LFS is not available. Install git-lfs to work with large file pointers.
          </p>
        )}
        {advanced.lfs.files.length === 0 && <p className="empty-note">No LFS-related files detected.</p>}
        {pointers.length > 0 && (
          <>
            <h4>Pointer files</h4>
            <ul className="ref-list">
              {pointers.map((file) => (
                <li key={file.path}>
                  <span>{file.path}</span>
                  <span className="badge">pointer</span>
                  <span className="path">
                    {file.oid ? file.oid.slice(0, 24) : "missing oid"}
                    {file.size !== null ? ` · ${file.size.toLocaleString()} bytes` : ""}
                  </span>
                </li>
              ))}
            </ul>
          </>
        )}
        {content.length > 0 && (
          <>
            <h4>LFS content</h4>
            <ul className="ref-list">
              {content.map((file) => (
                <li key={file.path}>
                  <span>{file.path}</span>
                  <span className="badge">content</span>
                  <span className="path">
                    {file.size !== null ? `${file.size.toLocaleString()} bytes` : ""}
                  </span>
                </li>
              ))}
            </ul>
          </>
        )}
      </section>

      <section className="workflow-section" aria-label="Submodules">
        <h3>Submodules</h3>
        {advanced.submodules.length === 0
          ? <p className="empty-note">No submodules configured.</p>
          : (
            <ul className="submodule-list">
              {advanced.submodules.map((submodule) => (
                <li key={submodule.path}>
                  <div>
                    <strong>{submodule.path}</strong>
                    <span className="path">
                      recorded {submodule.recorded?.slice(0, 12) ?? "none"} · checked out {submodule.checkedOut?.slice(0, 12) ?? "none"}
                    </span>
                  </div>
                  <span className={submodule.state === "clean" ? undefined : "attention"}>
                    {stateLabels[submodule.state] ?? submodule.state}
                    {submodule.dirty ? " · dirty" : ""}
                  </span>
                </li>
              ))}
            </ul>
          )}
        {advanced.submodules.length > 0 && (
          <>
            <label className="inline-check">
              <input type="checkbox" checked={recursive} onChange={(event) => setRecursive(event.target.checked)} />
              Update recursively (may fetch from the network)
            </label>
            <p className="hint" role="note">
              Submodule updates may contact remote servers. The preview shows the submodules and requires explicit approval before anything is fetched.
            </p>
            <div className="button-row">
              <button type="button" disabled={runner.busy} onClick={updateSubmodules}>Preview submodule update</button>
            </div>
            {runner.notice && <p className="notice" role="status">{runner.notice}</p>}
            <ActionPreview pending={runner.pending} busy={runner.busy} error={runner.error}
              onApprove={() => void runner.approve()} onCancel={runner.cancel} />
          </>
        )}
      </section>

      <section className="workflow-section" aria-label="Commit signing">
        <h3>Commit signing</h3>
        <dl className="facts signing-facts">
          <div><dt>Configured</dt><dd>{signing.configured ? "Yes" : "No"}</dd></div>
          <div><dt>Sign commits by default</dt><dd>{signing.signCommit ? "Yes" : "No"}</dd></div>
          <div><dt>Format</dt><dd>{signing.format ?? "default (openpgp)"}</dd></div>
          <div><dt>Signing key</dt><dd>{signing.key ?? "Not configured"}</dd></div>
        </dl>
        {!signing.configured && (
          <p className="hint">Configure user.signingkey and gpg.format before signing commits.</p>
        )}
      </section>
    </section>
  );
}

# Plugin SDK v1

Publish arlott-sdk and arlott-plugin-api as Rust crates. Official extensions ship as WASM modules or target-specific native executables. Keep external contracts independent of the internal model.

| Extension | Input | Result |
|---|---|---|
| Commit and branch rules | normalized facts, location and settings | findings with stable IDs and suggested edits |
| Merge rule | source, target, checks and strategy | allow, deny or unknown with reason |
| Commit template | selected files, issue and scope | editable message draft |
| Workflow provider | role graph and intent | declarative steps validated by the core |
| Hosting and issue providers | scoped request and provider identity | normalized capability and evidence records |
| Version strategy and changelog | baseline, affected projects and commits | proposed versions, rationale and text |
| Output formatter | redacted result document | bounded output with declared media type |

## Lifecycle and protocol

1. Discover metadata without loading code. Require package ID, exact version, supported protocol range, entry point, capability list, schema and source. Reject collisions with core rule IDs.
2. Resolve explicitly from approved feeds. Lock all direct and transitive artifacts by version, source and digest. Verify before installation and activation. Keep immutable cached packages for offline use. Updating invalidates affected trust.
3. For external plugins start a child host with allowlisted environment and private request stream. Negotiate protocol major and compatible minor features. Use length-bounded UTF-8 JSON frames with request ID, deadline, operation, payload and typed result. Keep logs separate. Propagate cancellation and terminate hung hosts.
4. Validate reply size, ID, schema, paths, rule namespace and severity. Re-run policy gates for requested effects. An extension cannot authorize its own writes. A child process provides crash isolation. Require OS isolation for untrusted code.
5. Required extension failure blocks the gate. Optional failures remain visible. Diagnostic `--no-plugins` cannot report a successful mandatory evaluation. Remove an extension only after showing dependent policies.

## Author acceptance exercise

Build a sample package that requires a ticket in feature subjects. Install it from a disposable feed, approve the digest and run the same fixture in CLI, hook and CI. Assert one namespaced finding for missing ticket and zero for a valid subject. Repeat with missing lock, incompatible major, malformed reply, timeout, dependency tampering and revoked grant. Publish a compatibility table and migration notes alongside SDK releases.

## Runtime and marketplace

Use WASM for bounded computation. Grant only declared host imports, limit memory and execution budget and deny ambient filesystem, environment and network access. Use an external executable for integrations. Negotiate JSON-RPC 2.0 over framed stdin/stdout with diagnostics on stderr. A manifest permission declaration alone cannot restrict a native binary. Run the same rule fixtures on both runtimes.

The proposed TOML manifest names the ID, version, runtime, target, entry point, API range, permissions and extension points. Pin registry origin and artifact digest in `arlott-plugins.lock`. Reject runtime substitution. A WASM failure cannot authorize native execution.

Use a reviewed public index with optional private sources. Marketplace and CLI share search, inspect, install, verify, enable, update, disable and remove. Verify publisher and artifact before activation. Show permission changes before updates and keep the last verified artifact for rollback. New installs must reject revoked artifacts. SDK author commands cover new, build, test, validate, pack and publish. Test source collisions, compromised index, offline verification and interrupted updates.
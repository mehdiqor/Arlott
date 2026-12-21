# Optional AI module | Local and cloud models

**Agreed scope.** Connect to user-managed local or remote HTTP services through protocol profiles. Arlott never bundles, starts or manages an inference runtime, downloads models or manages GPU resources. The ten scenarios below share the same application service. All deterministic Git functions remain available with AI disabled. Protocol details and consent defaults below are proposals.

## Connection profiles

Separate wire protocol from destination. The same adapter can call a local server, an internal gateway or a cloud endpoint. Provider names are optional presets. Desktop, TUI and CLI share profiles stored outside the repository.

1. Choose a profile name and compatibility family. For OpenAI-compatible servers choose Chat Completions or Responses explicitly. For Anthropic-compatible servers choose Messages.
2. Enter host, port, HTTP scheme and API base path, or paste a base URL to populate those fields. Preserve proxy prefixes and show the final request URL. Reject conflicting ports, embedded credentials, query strings, fragments and duplicate route suffixes. Default to HTTPS for remote hosts.
3. Enter an API key through a masked secure prompt. Keep a credential reference in the profile. Permit explicit no-auth mode for trusted loopback services. Never take a key from tracked YAML or a command-line argument.
4. Type the model ID or optionally discover it when supported. Do not require a model listing endpoint. Store supported streaming, structured output and embedding capabilities separately. Never silently change endpoint or API dialect.
5. Test Connection checks the selected profile with synthetic data only. Show any potential billable model probe before sending. Distinguish network/TLS errors, authentication, missing model, unsupported route and rate limits. Allow manual entry after failed discovery.

| Protocol | Relative POST route under the configured API base | Adapter contract |
|---|---|---|
| [OpenAI Chat Completions](https://platform.openai.com/docs/api-reference/chat/create) | chat/completions | messages request and assistant message result |
| [OpenAI Responses](https://developers.openai.com/api/docs/guides/migrate-to-responses) | responses | input request and typed output items |
| [Anthropic Messages](https://platform.claude.com/docs/en/api/messages/create) | messages | top-level system instruction, messages and content blocks. Configure [API version and authentication](https://platform.claude.com/docs/en/api/overview) for the endpoint. |

Example personal settings, illustrated as JSON. Neither profile contains a raw key.

```json
[
  {"name":"Local","protocol":"openai-chat","scheme":"http","host":"127.0.0.1","port":8080,"basePath":"/v1","model":"local-model","auth":"none"},
  {"name":"Team","protocol":"anthropic-messages","scheme":"https","host":"gateway.example.org","port":443,"basePath":"/team/v1","model":"team-model","auth":"x-api-key","credentialRef":"arlott/team","apiVersion":"2023-06-01"}
]
```

Expected paths are `/v1/chat/completions` and `/team/v1/messages`. Use bearer auth for OpenAI-compatible key profiles by default. Allow an explicit supported alternate authentication scheme for gateways. Treat changes to scheme, host, port or path as a new destination. Require credential rebinding and fresh authorization. Do not follow redirects with credentials. A local network host is still a remote destination for privacy purposes.

## Per-repository and per-operation model selection

**Agreed scope.** Users can save several connections, define a global default and select a connection and model for each operation in each repository. All clients share the resolver. The following priority order and storage rules are proposed.

| Priority | Selection | Example |
|---|---|---|
| 1 | Repository and operation | In payments, use Local / local-review for code review |
| 2 | Repository default | Use Local / local-model for other payments tasks |
| 3 | Global operation | Use Team / team-model for code review elsewhere |
| 4 | Global default | Use Local / local-model for remaining tasks |

Resolve one complete pair at the first configured level. A connection can serve several models. Never combine a model from one rule with a destination from another. An absent mapping inherits. An explicit disable stops resolution. A broken or prohibited selection blocks the request and identifies the setting to repair. Only a deliberate change can select a different connection.

Example user settings for the profiles above. The repository key represents a locally bound identity shared by linked worktrees. Display names alone cannot identify a repository or connection. Use stable IDs internally.

```json
{
  "default": {"connection": "Local", "model": "local-model"},
  "operations": {"review": {"connection": "Team", "model": "team-model"}},
  "repositories": {
    "payments": {
      "default": {"connection": "Local", "model": "local-model"},
      "operations": {"review": {"connection": "Local", "model": "local-review"}}
    }
  }
}
```

Intersect user and trusted team restrictions before selecting any data. A local-only policy applies across all four levels. If payments loses both overrides, its inherited Team review is blocked before discovery, key access or inference. Tracked files can tighten restrictions but never bind a profile or grant transmission. Keep routes outside version control and remote recovery. New clones require explicit binding.

Show the effective model, destination, setting source and policy result in the preflight preview and in `arlott ai status --operation review`. Inspecting settings makes no provider request. Changing repository, model or endpoint invalidates prior consent. Cancel stale work on context switches. Require a separate authorized binding for CI.

## User journeys

| Capability | Minimum context | Result and verification |
|---|---|---|
| Commit message | staged patch and commit rules | editable message, validated before commit. Exclude unstaged changes. |
| Branch naming | task summary and role template | suggestions checked against Git syntax, reserved names and existing refs |
| Code review | selected diff and requested lines | advisory findings tied to revision, file and line. Reject references outside supplied context. |
| PR description | base/head IDs, selected changes and template | editable title and body. Never claim tests ran without supplied results. |
| Conflict help | selected base, current and incoming hunks | side-by-side candidate resolution with original text retained. Reject stale index entries. |
| Release notes | selected project, tag range and verified changes | draft grouped by project with source commits. Version calculation stays deterministic. |
| Repository analysis | locally computed diagnostics and ref summaries | explain stale branches, missed return merges and policy failures with supporting evidence |
| Git assistant | user intent and allowed operation names | structured action preview. Require an unambiguous target and current snapshot. |
| History search | user query and authorized history scope | local retrieval with links to real commits. Respect shallow boundaries and index deletion. |
| Workflow designer | requested roles, current policy and schema | candidate configuration diff. Validate and simulate before saving. No implicit approval of executable content. |

## Request flow

1. Check the user and team policy before reading any project content. Keep AI inactive until enabled. A tracked configuration may restrict data use but cannot authorize a destination, secret or network request.
2. Select a provider profile outside the repository. Record endpoint, model, capabilities, timeout and request budget. Resolve an API key from the OS credential store only when sending to its approved destination.
3. Build the minimum bounded context from a pinned snapshot. Exclude secrets, credentials, binaries, ignored content and unrelated files. Redact sensitive values. Show omissions and truncation. Detection may miss secrets, so show the exact outgoing payload before cloud use.
4. Proposed default for cloud use is explicit approval of each payload, including destination, model, paths, prompt and estimated size. Changing the content or destination invalidates approval. Block unapproved unattended requests. Treat remote embedding calls and remote model gateways as external transfers.
5. For local-only mode use a user-managed loopback service with cloud fallback disabled. Test in an offline environment. A loopback address alone cannot establish that a third-party runtime performs inference locally. Require verified offline operation for strict isolation.
6. Treat prompts embedded in files, diffs, issues and model results as untrusted text. Disable autonomous tool calls. Parse a constrained response, verify cited objects and reject raw shell commands. Render model output as inert content.
7. Display an editable suggestion. Sending data, accepting a suggestion and executing an operation are separate decisions. Recheck policy, permissions and snapshot through the [execution engine](ARCHITECTURE.md). A changed index, ref or policy requires a refreshed preview.

## Rust application boundary

Use an inference port for draft generation and a separate optional embedding port. Providers expose supported operations, model identifier and request limits. Run inference outside the UI thread, stream display-only text, enforce timeouts and cancel stale requests on repository switches. Only complete validated responses can produce proposals.

CLI, TUI and Desktop share the same intent and result contract. Suggested commands include `arlott ai status`, `arlott ai commit --staged`, `arlott ai review --base main` and `arlott ai explain`. Automated jobs return drafts only. Existing hooks remain deterministic and do not initiate inference. No provider SDK belongs in the domain.

Keep any search index local, isolated by repository, model and authorization scope. Invalidate stale entries after rewrites. Provide purge and disable controls. Store only minimal audit metadata such as operation, provider profile ID, elapsed time and outcome. Exclude prompts, generated content, embeddings and API keys from logs, shared recovery records and telemetry.

## Acceptance gates

- Exercise all four selection levels, explicit disable and reset to inherited settings. Run two repositories concurrently, switch worktrees, rename a connection, then delete it. Verify no cross-repository result or outbound fallback.

- Replay each protocol against local mock servers. Verify path joining, auth headers, version handling, streamed frames, cancellation, missing discovery and sanitized errors. Confirm Test Connection sends no repository data and never forwards keys across redirects.

- Run all ten fixtures with a deterministic fake provider and exercise one user-hosted local endpoint and one authorized cloud endpoint using synthetic repositories. Test missing credentials, offline startup, denial, timeout, malformed output, rate limits and cancellation.
- Capture outbound requests in an isolated test harness. Verify zero unauthorized egress on denial, changed payload, local outage and malicious repository configuration. Check canaries in logs, cache, journal and error reports.
- Change a staged line during generation, inject misleading instructions into commit text and request a protected branch deletion. Confirm no automatic write or policy bypass. Verify clean manual completion when AI is unavailable.
- Measure response latency, peak memory, context size, invalid suggestions and unsupported claims against a fixed corpus. Keep provider qualification separate from offline CI. Do not send customer repositories to benchmark models.
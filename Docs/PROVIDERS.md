# Hosting providers

Arlott 1.0 must complete a protected release on all four hosts. The proposed certification targets are GitHub.com, GitLab.com, Azure DevOps Services and Bitbucket Cloud. Record the actual host, API version, account tier, auth method, runner and test date in release evidence. Reuse an adapter for an enterprise installation only after testing its version and URL layout. Bitbucket Data Center needs separate API verification.

## Contract between application and adapters

The application decides the workflow, approvals needed and allowed merge strategy. Each adapter translates host data, evaluates available evidence and performs one authorized action. Use PR as the shared term and show MR in GitLab links.

| Operation | Input | Evidence returned |
| --- | --- | --- |
| Identify | Explicit remote, trusted host mapping, repository path | Service origin, immutable repository ID, display URL, current principal |
| Discover | Repository, target ref, principal | Capability per operation with availability, policy constraint, cause and expiry |
| Find or create | Source repository and ref, expected head, target repository and ref, operation ID, title, description, reviewers | Canonical PR ID, current head, URL, state, draft flag |
| Inspect | Repository and PR ID | Source and target IDs, merge base if available, target revision, review decisions, required checks, discussions, conflicts and merge identity |
| Review | PR ID, current revision, explicit decision, text | Acting principal, review ID, observed revision and new decision |
| Mutate | PR ID, expected revision, requested change | Saved values, provider task ID if pending, fresh state |
| Complete | PR ID, expected head, allowed strategy, queue preference | Rejected, queued, pending or merged with verified landed revision |

Support list, status, checkout, edit, draft/ready, reviewer assignment, review, close, reopen and merge. Checkout fetches the exact reviewed revision and checks local modifications first. Never execute checked-out code as part of review. A host without a specific action must offer the canonical web link and instructions for manual completion. If a transition is impossible, require an explicit replacement PR and retain lineage.

## Host differences

| Host | Implementation details and evidence | Critical acceptance test |
| --- | --- | --- |
| GitHub | Resolve repository ID and PR number. Supply expected head SHA. Use the supported merge path for protected queues. Save asynchronous request UUIDs. [Pull request endpoints](https://docs.github.com/en/rest/pulls/pulls) | When a task result expires, reload the PR and landed commit. A stale SHA conflict stops execution. |
| GitLab | Use target project ID and project-local MR IID. Read source project separately for forks. Submit `sha` and use `auto_merge` where supported. Recheck detailed merge status and pipeline for the latest revision. [Merge requests API](https://docs.gitlab.com/api/merge_requests/) | A pipeline from a previous push cannot satisfy a gate. A merge train entry remains pending until landed. |
| Azure DevOps | Retain organization, project, repository GUID and PR ID. Read votes and policy evaluations. Use completion options and the authenticated identity for `autoCompleteSetBy`. Never request policy bypass. [Pull request update API](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-requests/update?view=azure-devops-rest-7.1) | A PR with auto-complete configured and a pending blocking policy stays open. Distinguish abandoned from completed. |
| Bitbucket Cloud | Resolve workspace and repository UUID plus PR ID. Read participants and available merge checks. Follow asynchronous merge task IDs returned with HTTP 202. [Pull request API](https://developer.atlassian.com/cloud/bitbucket/rest/api-group-pullrequests/) | A pending merge task or queue entry does not authorize tagging. A failed task retains the PR link and blocker. |

## Guardrails for the full lifecycle

1. Resolve the provider from trusted settings plus parsed HTTPS or SSH remote. A fork needs explicit source and upstream identities. Ask when multiple remotes qualify. Bind credentials to the approved API origin. Reject cross-origin forwarding, host substitution from PR files and URLs carrying embedded credentials in output.
2. Probe capabilities using read operations. Distinguish supported, unsupported, denied and unknown. Expire cached results after auth or policy changes. Missing access to an approval list is unknown. A required unknown gate blocks completion.
3. Before creation, search open and closed requests using exact repository IDs, refs and correlation marker. Paginate through all candidates. For ambiguous outcomes follow [recovery rules](STATE-MANAGEMENT.md). A marker in editable text only helps discovery.
4. Evaluate current head, policy, approvals from distinct eligible principals, review freshness, unresolved threads, checks and target constraints together. Re-evaluate on head change. Respect reviewer dismissal, changes requested and policy against self-approval. Only submit a review explicitly requested by that reviewer.
5. Offer only strategies allowed by both the configured profile and host. Require a host-side guard for mandatory conditions that could change during a merge. If the API cannot enforce it, pause for protected completion and verify its result. Do not silently downgrade squash, force a merge, bypass a queue or push directly to a protected target.
6. Treat accepted, queued and scheduled responses as pending. Verify merged state, source identity and the final commit reachable from the fetched target. After squash or rebase use the landed commit reported and verified for this PR. If identity is ambiguous, block tagging. Use the verified commit for all subsequent steps.
7. Record request IDs and timestamps without tokens, raw headers or private review bodies. For throttling honor retry delays with bounded jitter. Retry reads within a deadline. After ambiguous writes inspect remote state before any retry. On authentication failure retain an actionable checkpoint.

## Release evidence

For each host run the same suite against sanitized fixtures and an authorized disposable repository. Include forks, stale approvals, an incomplete page of checks, delayed CI, a rejected merge, a timeout immediately after creation, actor revocation and branch deletion after merge. Run the entire protected release, tag and back-merge with two principals. Save a capability report listing every native action, guarded fallback and unsupported feature. Mocks alone cannot certify a provider.
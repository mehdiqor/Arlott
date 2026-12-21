# Packaging and provider preflight

**Status** · Partial verification

**Reviewed** · 2026-12-22

**Area and references** · T04, R04, R06, R16, [distribution](../DISTRIBUTION.md), [providers](../PROVIDERS.md), [cross-machine handoff](../STATE-MANAGEMENT.md)

## Cargo and target evidence

On macOS ARM64, Rust 1.100.1 and Git 2.48.1, `cargo package --workspace --locked --offline` in a disposable clone of `4ad749a` packaged and verified all four workspace crates. Cargo used its temporary registry for interdependent packages. Each archive contained a lockfile. Archives lacked both required license texts and Cargo warned about missing descriptive metadata. `cargo install --path apps/cli --locked --offline --debug --root INSTALL_DIR` installed the workspace CLI into a disposable prefix. Its version and offline JSON branch check ran successfully. The public registry name queries timed out, so name availability and ownership are unknown. [Cargo package reference](https://doc.rust-lang.org/cargo/commands/cargo-package.html)

| Target | Evidence | Remaining prerequisites |
|---|---|---|
| macOS ARM64 | Cargo workspace packaging and a local CLI install | Bundle both license texts in every crate. Verify the Developer ID, notarization and Cask publisher workflow in staging. |
| macOS x64 | No native packaging probe | Use a clean x64 runner and verify the same signed archive, installer and Cask path. |
| Windows x64 and ARM64 | No native packaging probe | Use clean runners for both architectures. Verify Authenticode, installer behavior and WinGet, Scoop and Chocolatey IDs and submission access. |
| Linux glibc x64 and ARM64 | No native packaging probe | Use clean glibc runners for both architectures. Verify installer prerequisites, package signing and the APT, RPM, Flatpak and Arch staging channels. |

A crates.io source replacement prevented interdependent verification because the replacement registry lacked the first-party packages. A disposable Cargo cache with crates.io source identity and cached upstream dependencies let Cargo generate and use its own staging registry offline. Reproduce on a networked clean checkout with `cargo package --workspace --locked`. Inspect all `target/package/*.crate` archives with `tar -tzf` and verify the two license texts at qualification.

## Provider evidence and permission candidates

Public probes sampled response shapes. Authenticated sandbox checks are pending for all four providers. Permission candidates come from service documentation and require testing with the actual token type, project tier and branch policies.

| Host | Observed read and proposed review key | Review permission candidates | Checkpoint access to verify |
|---|---|---|---|
| GitHub.com | An anonymous public PR list returned a PR number, target repository numeric ID and exact head SHA. Key by host, target repo ID and PR number. | Fine-grained Pull requests read/write by operation. Discover separate checks and statuses permissions for gates. [PR endpoints](https://docs.github.com/en/rest/pulls/pulls) | Contents write for a fine-grained HTTPS writer. Apply effective restrictions to the namespace and prove rejection for a second, unapproved writer. [Git references](https://docs.github.com/en/rest/git/refs) |
| GitLab.com | The GitLab connector returned a project-local MR IID, target project ID and head SHA from a public MR list. This host returned HTTP 403 to the anonymous shell probe. Key by host, target project ID and MR IID. | Start with `read_api` for API reads and `api` for MR mutations. Verify project role and edition for required approval evidence. [MR API](https://docs.gitlab.com/api/merge_requests/), [token scopes](https://docs.gitlab.com/security/tokens/access_token_scopes/) | `write_repository` for Git over HTTPS and explicit push rights under all matching project and group rules. [Protected branch permissions](https://docs.gitlab.com/user/project/repository/branches/protection_rules/) |
| Azure DevOps Services | A public API 7.1 repository listing returned repository and project identities. Sampled repositories yielded no PR record, so the PR shape remains documented evidence. Key by organization, target repository GUID and PR ID. | `vso.code` for reads and `vso.code_write` for mutations where the credential type uses Azure DevOps scopes. Verify separate policy visibility and PR contribution rights. [Get PR](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-requests/get-pull-request?view=azure-devops-rest-7.1), [update PR](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-requests/update?view=azure-devops-rest-7.1) | Create branch and Contribute rights. Explicitly test effective inherited permissions because newly created branches can grant their creators force-push rights. [Branch security](https://learn.microsoft.com/en-us/azure/devops/repos/git/branch-permissions?view=azure-devops) |
| Bitbucket Cloud | The public PR probe timed out. The documented key uses the workspace and target repository UUIDs plus repository-local PR ID. The source commit hash is separate. | Use the selected credential's matching PR scopes. OAuth `pullrequest` and `pullrequest:write` differ from API token `read:pullrequest:bitbucket` and `write:pullrequest:bitbucket`. [PR endpoints](https://developer.atlassian.com/cloud/bitbucket/rest/api-group-pullrequests/), [scope model](https://developer.atlassian.com/cloud/bitbucket/rest/) | Repository push permission for the Git credential plus namespace restrictions. Verify the matching rule set prevents history rewrites. [Branch restrictions](https://support.atlassian.com/bitbucket-cloud/docs/use-branch-permissions/) |

## Checkpoint concurrency

A disposable bare remote accepted the first of two ordinary Git pushes from sibling checkpoint commits. The second push was rejected and fetching from that independent checkout returned the accepted checkpoint bytes. Reproduce by cloning an isolated branch in two checkouts at the same initial commit, creating one different child commit per checkout and pushing in order. This establishes Git's fast-forward behavior. Hosted checkpoint access requires separate evidence for restricted writers, namespace visibility, CI trigger filters and cleanup.

## Revisit when

Use authorized disposable projects and two identities on each provider. Capture the review key and revision, test approval and required-check visibility for that revision, then verify checkpoint branch creation, normal advancement and denied competing access under actual namespace policies. Record sanitized results before locking T10 or T18 contracts. Use evidence-only recovery when the host cannot enforce the checkpoint boundary.
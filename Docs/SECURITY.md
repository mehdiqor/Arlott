# Content-based trust and execution safety

Treat repo configuration, fork metadata, remote checkpoints, hooks and plugin manifests as untrusted input. Trust is local to a principal and repository identity. Cloning, changing branches or recovering a remote operation never grants execution permission.

## Authorization sequence

1. Parse data with bounded depth and size in read-only mode. Avoid loading project plugins, evaluating expressions or invoking repository scripts to discover behavior. Audit Git paths that can invoke helpers, filters, hooks or external diff drivers. Restrict discovery to approved Git operations.
2. Build an inspectable manifest of resolved executables, arguments, working directory, permitted environment names, script and plugin bytes, transitive package hashes and capabilities. Include the policy version and source identity. Exclude secret values.
3. Default to untrusted built-in validation. Restricted mode permits listed capabilities. Trusted mode permits the reviewed manifest. Present changed paths and commands before granting permission. Store grants outside the checkout with user-only access.
4. Recompute the digest before execution. Use verified immutable copies for executable content where possible. Reject path escapes, ambiguous command resolution and changed symlink targets. If a script can dynamically load unknown repository code, treat the execution as arbitrary code and require an appropriate isolated runner.
5. On change, expiration or revocation stop affected steps. Reapproval is explicit. Never prompt from a Git hook. Report the exact trust inspection command.
6. CI obtains protected policy and allowed hashes from a trusted source. Evaluate fork content with minimal permissions and no write credentials. Separate validation from privileged operations, then verify head and actor again before a write.

## Installed trust commands

Run `arlott trust inspect --task NAME --executable PATH --policy-digest DIGEST` in the selected worktree. Use `--argument`, `--script`, `--dependency`, `--working-directory`, `--allow-env` and `--capability` to describe the effect. The policy digest comes from `arlott config validate --json`. Supply the complete set of declared package and script inputs. Resolve executable names from the user's absolute PATH entries or specify a concrete path. Manifest inspection records both requested paths and their resolved identities.

Run `trust grant` with the same inputs, the reviewed `--digest` and an `--expires-in-seconds` value to store the grant. `trust status` recomputes the manifest and checks that grant. `trust revoke --task NAME` removes the scoped record even after resource changes. Use the same `--principal` across operations. The native account's protected store holds the grant digest and expiry. Linux needs an available Secret Service session.

The trust adapter re-observes inputs when checking an external grant. Execution integration must revalidate immediately before effects and use reviewed immutable input copies where possible. Run native processes with access limits appropriate to the declared capability. This work leaves the execution and sandbox integration to T11 and T16.

## Secrets and destructive actions

Use OS credential facilities or ephemeral CI credentials. Bind lookups to the approved HTTPS destination, purpose, principal and repository. An environment credential requires an explicit variable name and destination binding. Keep tokens out of arguments, URLs, SQLite, remote records, traces, crash reports and JSON findings. Redact provider payloads before logging. Test with unique secret canaries. Scope permissions separately for reading, creating reviews, merging and publishing.

Default-deny force pushes, protected branch deletion and history rewrites. Interactive consent cannot bypass server protections. Automated mode requires a specific external grant tied to target and operation. Never use a broad confirmation flag to skip required checks. Dry runs skip repository writes, hook execution, dependency installation and remote mutations. Report unknown evidence instead of fetching implicitly.

## Release tests

Change only a referenced file after consent. Swap an executable path. Replace a plugin dependency under the same version. Attempt to lower mandatory rules from a fork. Replay an old checkpoint after a force update. Each case must stop before an unauthorized side effect. Document residual risks from user-approved native programs and local machine compromise.

## AI data boundary

Apply [AI context and consent controls](AI.md) independently of plugin trust. A trusted repository does not authorize an external transfer. A model response never authorizes a Git action. Reject changed destinations and stale proposals before any effect.
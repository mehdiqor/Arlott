# Configuration contract v1

Discover exactly one of `arlott.yaml` and `arlott.json` at the worktree root. Reject ambiguity. An explicit path is permitted for preview. CI takes mandatory policy from its trusted base revision or a protected configuration, independent of the proposed change.

## Internal commands

- `arlott config validate` discovers the configuration at the selected worktree root. Use `--file PATH` to inspect a particular file outside a worktree.
- `arlott config show --explain --json` includes the normalized policy digest and winning file, line and column for each setting. Hook arguments and plugin options are redacted in display output.
- `arlott config validate --trusted BASE.yaml --file CANDIDATE.yaml` checks the candidate against a trusted baseline. The caller supplies the baseline from a protected source. Git event translation is tracked in the history and provider tasks.
- `arlott config migrate --file legacy.yaml` previews the v0 to v1 field changes for `version` and the legacy `workflow.profile: classic` spelling. It prints the proposed replacements and leaves the original document and comments intact. A supported v1 file yields an empty diff.

Use `--global-preferences PATH` for settings below the project document and repeat `--overlay PATH` for preferences applied above it in argument order. Configured trust still gates execution separately. These commands read UTF-8 files up to 256 KiB and use the [v1 JSON Schema](../crates/config/schema/v1.json) offline for YAML and JSON.

For editor completion, associate `arlott.json` with the schema using the editor's JSON schema associations. In the YAML language server, add `# yaml-language-server: $schema=./crates/config/schema/v1.json` when working from an Arlott source checkout, or point it to the published schema URL. Use the same schema URL for both file types.

## Equivalent inputs

```yaml
version: 1
workflow:
  profile: gitflow
  production: main
  development: develop
validation:
  branchName: error
  commitMessage: error
  issueReference: warning
commits:
  convention: conventional
  requireScope: true
  maxSubjectLength: 72
merge:
  feature:
    target: develop
    mode: pull-request
    strategy: squash
release:
  versioning: semver
  tagPrefix: v
hooks:
  commit-msg:
    - builtin: validate-commit
```

```json
{
  "version": 1,
  "workflow": {"profile":"gitflow","production":"main","development":"develop"},
  "validation": {"branchName":"error","commitMessage":"error","issueReference":"warning"},
  "commits": {"convention":"conventional","requireScope":true,"maxSubjectLength":72},
  "merge": {"feature":{"target":"develop","mode":"pull-request","strategy":"squash"}},
  "release": {"versioning":"semver","tagPrefix":"v"},
  "hooks": {"commit-msg":[{"builtin":"validate-commit"}]}
}
```

## Resolution algorithm

1. Load built-in defaults and the selected profile. Apply global preferences, repository rules, local preferences and explicit flags in that order. Maps merge recursively, arrays replace, scalars replace. Reject unknown keys, duplicate keys, unsafe YAML tags, aliases and unbounded input.
2. Enforce mandatory rules separately after merging. Personal overrides may change display preferences or tighten a gate. They cannot lower required severity, loosen approved targets or authorize code execution. Report conflicts with both sources.
3. Validate against a versioned JSON Schema shared by both readers. Publish editor associations and examples. Require integer version and known profile. Distinguish missing from null. Use explicit strings for versions and dates.
4. Check cross-field constraints. Reject missing branch roles, overlapping matchers without priority, recursive step dependencies, incompatible strategies, escaping paths and duplicate tag namespaces.
5. Produce a deterministic normalized model, source locations and digest. Show redacted values and winning source via `config show --explain`. Preserve the actual file on validation failure.
6. Migration previews a diff, requires consent, writes atomically with a backup and revalidates. Refuse newer unknown versions. Do not lose YAML comments silently.

## Commit policy options

The `commits` section selects `conventional`, `angular`, `gitmoji` or `custom`. `types` and `scopes` set allowed names and `requireScope` makes scopes mandatory. Separate multiple scopes with commas. `maxSubjectLength` counts Unicode code points. `requireBody` and `requiredTrailers` add independent checks. `breaking: both` requires the header marker and a trailer for a breaking commit in presets that support a header marker. The default `either` accepts both formats independently.

`validation.commitMessage` sets the severity for message findings. `validation.issueReference` sets the severity for a missing issue match. `requireIssue: true` makes that check an error. The default matcher recognizes common project issue identifiers and numbered references. Set `issuePattern` to a Rust regular expression to select a project-specific format. Issue verification here is local syntax matching.

With `inferScope: true`, a template preview can use the common top-level directory of all staged paths. Mixed directories and root-level files leave scope for explicit selection.

## Trusted exceptions

An exception is scoped to one `ruleId`, one `context` and one exact `subject`. The history subject is a full commit object ID. The review subject is the recorded source branch. Each exception includes a reason and an ISO 8601 expiry timestamp with an offset.

```yaml
exceptions:
  - ruleId: branch.name
    context: review
    subject: Legacy
    reason: Existing branch named before the naming policy
    expiresAt: '2099-01-01T00:00:00Z'
```

Exceptions are taken from the independently supplied trusted policy. Only specific message and source naming rules are waivable. Review target, ref syntax, input encoding and complete history remain mandatory for those checks.

## Extension sections

| Path | Contract |
|---|---|
| workflow.profile | gitflow, github-flow, gitlab-flow, trunk or custom |
| workflow.transitions[] | unique action, source role, destination role, guards and ordered step references |
| validation.* | off, info, warning or error with stable rule IDs |
| merge.* | target, mode, strategy, approval threshold, required checks and cleanup |
| hooks.*[] | built-in or executable task, arguments, file filters, dependencies and timeout |
| plugins[] | package, exact version, source and rule configuration validated by pinned schema |
| monorepo | strategy, projects, version files, dependency edges and tag templates |
| execution | preferred mode, timeout and worktree path template within externally allowed limits |

Executable hook tasks run only after a matching content-bound trust grant; built-in hook tasks use the repository validation policy. Hook task arguments remain redacted in `config show` output.

No credentials or trust grants belong in these files. Test round trips, unsupported schema, duplicate documents and an attempted relaxation of CI rules.
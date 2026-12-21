# Configuration contract v1

Discover exactly one of `arlott.yaml` and `arlott.json` at the worktree root. Reject ambiguity. An explicit path is permitted for preview. CI takes mandatory policy from its trusted base revision or a protected configuration, independent of the proposed change.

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

No credentials or trust grants belong in these files. Test round trips, unsupported schema, duplicate documents and an attempted relaxation of CI rules.
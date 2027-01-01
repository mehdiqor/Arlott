# Version planning and publication

For releases of Arlott itself, see the [product versioning policy](VERSIONING.md).

## Compute a reproducible plan

1. Pin head, release line, selected projects and configuration digest. Find the latest eligible reachable tag for each namespace by version precedence. Require an initial baseline if none exists. Exclude unrelated lines and prereleases unless explicitly selected.
2. Map both sides of renames, additions and deletions to project roots. Require ownership rules for shared build files and overlapping globs. A cross-project commit applies to each affected project. Display unmatched paths.
3. Derive proposed bumps from reviewed final messages. Default breaking changes to major, features to minor and fixes to patch. Apply the largest relevant change. Make pre-1.0 behavior, reverts, docs, performance and no-release types explicit. Use [SemVer](https://semver.org/) precedence, configured calendar format with timezone and counter, or validated manual versions. Support alpha, beta, rc and custom channels.
4. Build a dependency graph with edge type, source manifest and supported constraint syntax. Compute bumps to a fixed point using the original baseline. Promote dependents once when their range excludes the proposed version. Treat cycles as a group or stop with the cycle trace. Plan publication in dependency order.
5. Fixed uses one shared bump. Independent computes per project. Grouped shares a bump inside named groups. Require unique tag templates and explicit maintenance lines. Reject a lower version on the selected line or a tag already pointing elsewhere.

```yaml
monorepo:
  strategy: independent
  projects:
    - name: shared
      path: packages/shared
      versionFile: package.json
      tagPattern: "shared/v{version}"
    - name: web
      path: apps/web
      versionFile: package.json
      tagPattern: "web/v{version}"
```

## Read-only release previews

Run `arlott release preview --head HEAD --json` to see the pinned revision, eligible baseline tag, proposed version and changelog. Run `arlott changelog generate` with the same options to render the Markdown. The command checks complete local history and keeps the current refs and tags intact.

- `--line 1` or `--line 1.4` restricts a semantic maintenance line. The tag namespace comes from `release.tagPrefix`. Git must find the commit behind an eligible tag in the pinned head history. Annotated baselines include both the tag object ID and peeled commit ID.
- `--channel rc` selects prereleases with an `rc.N` suffix and orders the numeric sequence by SemVer. Stable previews exclude prerelease baselines. Use `--initial-version` when there is no baseline tag.
- Manual policy uses an explicit `--version` in SemVer form. Calendar policy uses `YYYY.MM.DD.N` with the date in `release.calendarZone` and increments the same-day counter. Pass `--date YYYY-MM-DD` for a reproducible calendar preview.
- The built-in SemVer policy treats breaking changes as a major bump after 1.0 and a minor bump before 1.0. Set `release.preOneBreaking: major` to override the latter. Set `release.minorTypes` and `release.patchTypes` to define other version-driving commit types. Changes outside those categories can appear in the changelog when another commit drives the version.

A version must increase within the selected line and its proposed tag must be absent, including on other lines. The planner rechecks the reachable tag evidence before returning.

## Monorepo planning

Add named entries under `monorepo.projects` and choose the `independent`, `grouped` or `fixed` strategy. Grouped projects use an explicit `group` name. Use `arlott release preview --json` for all projects or repeat `--project NAME` to seed changes from selected projects. Dependency ranges or membership in a version group can add projects to the resulting plan.

The preview reads each configured `versionFile` from the pinned head and finds reachable tags using that project's `tagPattern`. With no eligible tag it uses the literal manifest version as the initial project baseline. When both exist their versions must agree. Changed paths use the deepest configured project root. Paths outside project roots appear in `unmatchedPaths`.

Literal version and dependency discovery supports package.json, Cargo.toml, pyproject.toml and .NET project files. Generic JSON or TOML version files can supply `versionKey` as a JSON pointer or dotted TOML key. Use `dependsOn` for explicit ordering edges. Unsupported internal constraints, ambiguous manifest values and dependency cycles block planning. Native install or restore commands are unnecessary for these reads.

The current multi-project planner uses stable semantic versions. JSON includes publication order, reasons, old and proposed constraints where the format is supported, and the required dependency version when a replacement needs review.

## Transactional manifest edits

Run `arlott release edit --head HEAD --json` to preview minimal per-file patches for a monorepo release plan. Repeat `--project NAME` to seed projects as in `release preview`. Preview projects, dependency updates, the changelog, per-file changes and unified diffs, existing affected lockfiles, blockers and a digest-bound operation id. The preview does not modify manifests or tags.

Pass `--approve DIGEST` from that preview to apply exactly that plan. The digest binds the repository, policy, pinned head, reachable tags, manifest paths and before/after hashes. Edits read each manifest from the pinned head and require the working-tree file to match it; a dirty or changed manifest conflicts before any write. Each file becomes one guarded execution step in a stored operation plan. Replaying a completed approval verifies the pinned inputs and returns the receipt without rewriting files. A failed or conflicted operation requires a fresh preview.

Current edit adapters cover `package.json`, `Cargo.toml`, `pyproject.toml`, .NET project files (`csproj`, `fsproj` and `vbproj`) and generic JSON or TOML version files configured with `versionKey`. Minimal replacements preserve untouched bytes, whitespace and line endings. Ambiguous keys, unsupported dependency constraints, malformed targets and unrepresentable entries reject the plan. The remaining adapters in the edit contract table below are proposed follow-up [D15](ROADMAP.md#discoveries-and-scope-changes).

An existing lockfile in the manifest directory or a relevant ancestor that would be affected by a dependency-range edit blocks preview and approval with `release.lockfile_required`. Lockfile regeneration requires content-bound trust and explicit permission (T16), so publication stays blocked instead of leaving a stale lockfile. Version-only edits do not require a lockfile update. Apply rechecks lockfile presence, so a lockfile created after preview still blocks.

Applying follows the edit contract: same-directory temporary files preserve existing modes, the expected original hash is checked before replacement, the result is reread and validated, and each applied file is journaled. On failure only files that still match the exact tool-written bytes are restored; files with later user edits are preserved and reported. An unconfirmed post-write read pauses the operation for inspection and a fresh preview.

## Golden example

A breaking change moves shared from 1.2.0 to 2.0.0. Web 2.4.1 requires ^1.2.0. With a configured patch-on-range-change policy, preview ^2.0.0 and web 2.4.2. A worker already allowing both majors stays unchanged. Require compatibility tests before applying a major dependency update. If the range cannot be interpreted, report its file and stop.

## Edit contract

| Adapter | Inspect and edit boundary |
|---|---|
| .NET | Literal versions in project XML, Directory.Build.props, Directory.Packages.props and nuspec. Resolve central ownership. Flag computed MSBuild values. |
| Node | package.json dependencies and workspace references. Preserve protocol and range style. |
| Python / Rust | pyproject.toml and Cargo.toml with explicit supported version fields. Detect dynamic versions and workspace inheritance. |
| Java | Literal properties in pom.xml and gradle.properties. Reject ambiguous parent overrides. |
| PHP / Dart | composer.json and pubspec.yaml. Preserve absent optional version fields unless opted in. |
| Generic | Explicit path and field selectors for JSON, YAML, XML, TOML or one matched text span. Require exactly one match. |

The table describes the planned adapter catalog; current read and edit support covers the subset listed under [Transactional manifest edits](#transactional-manifest-edits). Remaining adapters are proposed in D15.

Each adapter reports discovery, confidence, read and write support. Never execute project builds to discover a value. Generate minimal patches preserving whitespace, encoding and line endings. Show the complete diff including changelog and lockfile implications. Run a lockfile tool only with content trust and explicit permission. If a required lock cannot be regenerated and checked, block publication.

## Finish and recover

Stage edits in temporary files, check original hashes before replacing, journal per-file changes and validate by rereading. On failure restore only unchanged tool-owned writes. Pause on user edits. Create a release commit from the planned paths only. Generate per-project CHANGELOG.md and aggregate notes grouped by breaking, features and fixes, deduplicating by review or commit identity.

Verify approval, landed revision and tag target before creating an annotated or signed tag. Never downgrade required signing. Publish notes through the provider where supported and record the URL or manual evidence. Complete required return merges and cleanup. A rerun verifies existing effects and skips identical content. Conflicting tag, missing signing key, partial push or uncertain provider response leaves a recoverable operation. Publishing arbitrary user packages requires a separate authorized pipeline.
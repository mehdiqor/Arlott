# Arlott versioning and release policy

Arlott uses [Semantic Versioning 2.0.0](https://semver.org/). Product versions use `MAJOR.MINOR.PATCH` and Git tags add a `v` prefix. The public contract includes documented CLI commands and exit codes, JSON and configuration schemas, supported workflow and integration behavior, published extension APIs, and supported on-disk state and migrations.

| Impact | Rule once the public contract reaches 1.0 |
|---|---|
| Major | A publicly supported contract becomes incompatible. Include migration instructions and reset minor and patch to zero. |
| Minor | Add compatible public features or deprecate public functionality. Reset patch to zero. |
| Patch | Fix behavior or security issues while preserving the public contract. |
| None | Internal changes or documentation that leave the shipped behavior and distribution intact. |

## Development releases

The `0.x` line is active development. Arlott uses a zero-series minor bump for new features or incompatible development changes, and a patch bump for compatible fixes. Call out breaking changes and upgrade steps in the release notes while the public contract is evolving. The first release is `0.1.0`, shown as a pre-release on [GitHub Releases](https://github.com/mehdiqor/Arlott/releases). GitHub's pre-release flag identifies the preview channel. For release candidates with a SemVer suffix, use tags such as `v1.0.0-rc.1` and keep candidate numbering ahead of the same stable version.

Before closing every task and preparing every commit, classify the change against the currently released public contract as none, patch, minor or major. Record the decision in the task handoff or pull request. Use the highest impact across the changes since the last tag. A published binary, package, platform support change, or user-facing contract change needs a release decision. Several changes can share one release. Keep a version when the change does not warrant new distributed bytes.

For an approved release, synchronize the root Cargo workspace version, first-party dependency requirements and lockfile, and the applicable Desktop Cargo, npm and Tauri versions and lockfiles. Verify the tag and reported binary versions, tests, archive contents, checksums and release notes. Tag the tested commit and keep each published version and its bytes immutable. Follow the [distribution guide](DISTRIBUTION.md) for publication and recovery.

## When to publish 1.0.0

Publish `1.0.0` when the documented public contract is stable enough to support, all seven [roadmap milestones](ROADMAP.md#milestone-checklist) and the committed Desktop and optional AI scope have passed their acceptance criteria, and a compatible upgrade path from the supported preview is documented and tested. Use the [backlog](IMPLEMENTATION-PLAN.md) to verify:

- T28 proves the protected release and recovery workflow, including signed tags, approved notes and return reviews.
- T30 passes the full regression, compatibility, security and performance matrix on the supported platforms, including operation with AI disabled.
- T31 qualifies signed release candidates, channel metadata, native installers, provenance and clean-host installation and upgrade.
- T32 records the final public release review and an explicit go decision. All advertised provider, OS, CPU and package combinations have current evidence.

Schedule the stable release after those gates have evidence. Until then, publish qualified zero-series previews with the supported scope listed in their notes.
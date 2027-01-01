# Separate zero-series CLI downloads from stable distribution qualification

**Status** · Verified public release and downloads

**Area and references** · R06, R17, T31, T32, [product versioning](../VERSIONING.md), [distribution](../DISTRIBUTION.md), [CI workflow](../../.github/workflows/preview-release.yml)

## Context and decision

The first GitHub distribution uses `v0.1.0` with the GitHub pre-release flag and publishes CLI archives. Hosted builds run with read-only permissions. A separate publish job receives the exact test-passing archives, checks the complete target matrix, computes a checksum manifest, and publishes against the existing tag.

## Consequences and verification

The preview can deliver download links while T31 and T32 qualify stable distribution. The release page lists preview scope. Signed native installers, Desktop bundling, package managers and stable release promotion retain their acceptance checks. A failed matrix job blocks publication of an incomplete set. An explicit main-branch request or separate build tag can retry the workflow while leaving the product tag and public artifact bytes immutable. The build always checks out the product tag. An Apple Silicon runner can test the Intel package with Rosetta.

The [v0.1.0 release](https://github.com/mehdiqor/Arlott/releases/tag/v0.1.0) was published by the [explicit main-branch workflow](https://github.com/mehdiqor/Arlott/actions/runs/52735588840) from the existing product tag. The six target jobs verified their extracted binaries and bundled license texts. Downloading all six public assets confirmed their sizes and SHA-256 digests against the published manifest. The tagged source is unchanged. Revisit this decision when signing identities, Desktop bundles and the stable release gates are ready.

## v0.2.0 CLI preview

GitHub published [v0.2.0](https://github.com/mehdiqor/Arlott/releases/tag/v0.2.0) after all six [packaging jobs and publication](https://github.com/mehdiqor/Arlott/actions/runs/53179423705) passed on `a97929e`. The released commit passed [Workspace CI](https://github.com/mehdiqor/Arlott/actions/runs/53177453323) and [Desktop CI](https://github.com/mehdiqor/Arlott/actions/runs/53177453276) on Windows, Linux and macOS.

Downloaded all six public archives for each of v0.1.0 and v0.2.0. Asset sizes, SHA-256 digests, CPU architecture and executable formats matched the two release manifests and advertised targets. The public v0.2.0 macOS ARM64 executable installed in a temporary binary directory, reported its version, passed JSON branch validation and hook inspection, and was removed. The local archive also passed replacement of an installed v0.1.0 binary with Git fixture configuration preserved.

The zero-series minor bump includes the Hook task graph and transactional `release edit` manifest previews and guarded writes. It also includes the CLI output fix from the [cross-interface audit](local-cross-interface-regression-audit.md#regression-fixes). The desktop source version is synchronized with the workspace.

For an upgrade from v0.1.0, [verify the new archive](../DISTRIBUTION.md#github-cli-previews), replace the installed binary with the matching OS and CPU build, and confirm the resolved binary reports `arlott 0.2.0`. Hook wrappers record the executable path used at installation. When upgrading an installation at a different path, use `hooks doctor` to check the recorded path and follow the dispatcher repair guidance. Desktop installer and package manager qualification remains with T31.

### Windows CLI stack and preview smoke

The [Windows Workspace run](https://github.com/mehdiqor/Arlott/actions/runs/53145146737/job/164571562247) reported stack overflow in the CLI subprocess for hook commands and an approved worktree workflow. The Windows binary now reserves 4 MiB and the CLI pins the dispatcher future on the heap. The preview package smoke probes hook status from the installed executable in addition to Git validation. The native Windows CLI integration suite and both Windows archive jobs passed. The public Windows executables report a 4 MiB stack reserve in their PE headers. The runtime correction has patch impact.
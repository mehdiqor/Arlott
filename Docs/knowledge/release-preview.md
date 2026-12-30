# Separate zero-series CLI downloads from stable distribution qualification

**Status** · Release policy and workflow

**Area and references** · R06, R17, T31, T32, [product versioning](../VERSIONING.md), [distribution](../DISTRIBUTION.md), [CI workflow](../../.github/workflows/preview-release.yml)

## Context and decision

The workspace already reports version 0.1.0. The first GitHub distribution uses `v0.1.0` with the GitHub pre-release flag and publishes CLI archives. Hosted builds run with read-only permissions. A separate publish job receives the exact test-passing archives, checks the complete target matrix, computes a checksum manifest, and publishes against the existing tag.

## Consequences and verification

The preview can deliver download links while T31 and T32 qualify stable distribution. The release page lists preview scope. Signed native installers, Desktop bundling, package managers and stable release promotion retain their acceptance checks. A failed matrix job blocks publication of an incomplete set. An explicit main-branch request or separate build tag can retry the workflow while leaving the product tag and public artifact bytes immutable. The build always checks out the product tag. An Apple Silicon runner can test the Intel package with Rosetta.

Check the tag against the executable version, test the extracted matching binary and inspect both license texts. Verify the GitHub release and asset list after publication. Revisit this decision when signing identities, Desktop bundles and the stable release gates are ready.
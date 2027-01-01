# Native distribution

Cargo and direct downloads deliver the Rust CLI and terminal interface. Desktop has independent [Tauri installers](https://v2.tauri.app/distribute/). No product or official plugin depends on .NET. Require Git for repository mutations. Help and version must work without Git. Verify package names, signing identities, support policies and publisher access before promotion.

| Target | CLI archive | Desktop targets |
|---|---|---|
| Windows x64 and ARM64 | ZIP | MSI, NSIS, WinGet |
| macOS x64 and ARM64 | tar.gz | signed and notarized DMG, Homebrew Cask |
| Linux glibc x64 and ARM64 | tar.gz | AppImage, DEB, RPM, Flatpak |

These are intended targets. Test WebView prerequisites, Git discovery, SSH agent access, credential helpers and repository permissions for each. Validate Flatpak sandbox access explicitly. Report unsupported combinations. Keep CLI independent of desktop libraries.

Publish approved Rust API and SDK crates before dependent packages. Test `cargo install arlott --locked` in a clean environment with the documented toolchain. Verify direct binaries without a Rust compiler. Provide signed APT and DNF repositories and an Arch package recipe. Validate manager upgrades, removals and architecture matching. Always identify which binary a hook resolves.

## GitHub CLI previews

A zero-series [preview tag](VERSIONING.md#development-releases) runs the [CLI preview workflow](../.github/workflows/preview-release.yml). It builds CLI ZIPs for Windows and tarballs for macOS and Linux glibc on x64 and ARM64. On Apple Silicon runners, the Intel package is smoke-tested with Rosetta. Linux uses Ubuntu 24.04 runner images. Each job checks both bundled license texts, installs the extracted CLI in a disposable binary directory, checks version, help and JSON validation, then removes the executable. The publish job requires the complete matrix and publishes its exact archives with `SHA256SUMS`.

Download the matching asset on [GitHub Releases](https://github.com/mehdiqor/Arlott/releases). Compare the archive's SHA-256 digest with its line in `SHA256SUMS` before extracting. On Linux, use `sha256sum -c SHA256SUMS` when all archives are present. On macOS, use `shasum -a 256 -c SHA256SUMS`. To verify a single download, calculate its digest and compare its entry. On Windows, use `Get-FileHash -Algorithm SHA256 <archive>`. Extract the archive and run `./arlott --version` on macOS or Linux, or `.\arlott.exe --version` in PowerShell. For a per-user installation, copy `arlott` or `arlott.exe` into a directory on your PATH. Verify the installed copy with `arlott --version` and remove that copy to uninstall.

Preview binaries are unsigned. The qualified 1.0 channel contracts below cover signing, provenance, Desktop installers and package management. An operator can retry an unresolved workflow by submitting the product tag in [.github/preview-release.request](../.github/preview-release.request) on the main branch or by pushing a build tag such as `release-build/v0.1.0/2`. This checks out the original product tag and publishes that release only if it is still missing. Product tags stay fixed.

## Free distribution

Apply the [product model](PRODUCT.md) across all channels. Check that release artifacts expose the same features without an Arlott payment or activation step. Document separately any external services and their credential requirements. Publish original Arlott code under `MIT OR Apache-2.0`.

## Dual-license release checks

- Use the exact [Cargo SPDX expression](https://doc.rust-lang.org/cargo/reference/manifest.html#the-license-and-license-file-fields) `MIT OR Apache-2.0`. Set `license = "MIT OR Apache-2.0"` under `[workspace.package]` and opt first-party member crates into inheritance with `license.workspace = true` under `[package]`. Check each published manifest, including the Rust SDK.
- Include `LICENSE-MIT` and `LICENSE-APACHE` in the source repository and distribute both texts with each first-party crate, binary archive and installer. Verify the actual packaged contents. Workspace inheritance alone does not establish that both texts were bundled. Cargo ignores parent-directory paths in `include`, so each workspace crate carries byte-identical license copies checked by `node scripts/check-package-metadata.mjs`; the CLI preview archives verify their bundled copies while building.
- Confirm the MIT copyright holder and year before release. Review third-party terms, attribution and applicable NOTICE files independently. Flag missing texts or incorrect metadata before promotion.

## Channel contracts

| Channel | Installation example | Maintainer deliverable and release gate |
|---|---|---|
| GitHub Releases | Download the matching archive and verify it before extraction | Publish all six archives, SHA-256 manifest, detached signature, SBOM, provenance and release notes with upgrade steps. Verify direct downloads against the approved release. |
| Homebrew | `brew install <owner>/tap/arlott` | Maintain a [project tap](https://docs.brew.sh/How-to-Create-and-Maintain-a-Tap) with per-platform URLs, hashes and a functional test. Preserve bundled sibling files under libexec. Treat [homebrew/core review](https://docs.brew.sh/Acceptable-Formulae) as a separate route. |
| WinGet | `winget install --id <publisher>.Arlott --exact` | Generate [manifests](https://learn.microsoft.com/en-us/windows/package-manager/package/manifest) with both Windows architectures and installer hashes. Test portable ZIP extraction and alias handling. If sibling dependencies fail, use a signed installer containing the approved payload. Validate locally and track community review. |
| Scoop | `scoop install <bucket>/arlott` after adding the project bucket | Publish a [bucket manifest](https://github.com/ScoopInstaller/Scoop/wiki/App-Manifests) with explicit architecture mapping, URL, checksum and executable shim. Exercise upgrade and uninstall. |
| Chocolatey | `choco install arlott` | Test a package that selects an approved Windows archive by architecture, verifies its hash and exposes a single shim. Verify it from a staging source and track [moderation](https://docs.chocolatey.org/en-us/community-repository/moderation/). |
| Linux installer | Inspect and verify a downloaded script, then run `sh install.sh --version <version>` | Resolve architecture and libc, reject unknown combinations, verify the release signature against a separately trusted identity and check archive integrity. Stage under a user-owned version directory and atomically switch the launcher in `$HOME/.local/bin`. Preserve the previous version and avoid shell profile edits. |

Record verified architectures per manager. If a manager cannot select a native package, document the standalone route for that architecture. Keep manager acceptance distinct from submission. A pending listing stays visibly pending in the 1.0 checklist. Do not mark the distribution goal complete while a requested channel remains unavailable.

## Release sequence and recovery

1. **Preflight.** Verify rights to publish the original code and artwork, license metadata, third-party notices and public naming availability. Scan the source archive, package metadata and binaries for private registry URLs, credentials and organization-specific settings. Confirm only approved public dependencies resolve on clean agents.
2. **Build once.** Run unprivileged pull request checks. For a protected release tag, verify the approved commit and consistent package, CLI and schema compatibility metadata. Pin SDK and action revisions, restore locked dependencies and run all six builds from that commit. Produce a dependency inventory per artifact. Keep signing and publishing permissions out of build jobs.
3. **Authenticate outputs.** Sign native binaries before archiving. Use Authenticode on Windows and Developer ID signing plus [notarization](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution) on macOS. Check signatures on clean hosts. Hash final bytes, issue a signed manifest and generate [build attestations](https://docs.github.com/en/actions/how-tos/secure-your-work/use-artifact-attestations/use-artifact-attestations). Verify expected repository and release identity as well as digest.
4. **Stage and test.** Download the candidate packages into isolated clean environments. Exercise the matrix below, including an upgrade from the previous supported release or a seeded pre-release fixture. Retain the exact tested artifacts by digest. Fail closed if a runner or signing identity is unavailable.
5. **Promote.** After explicit release authorization, publish the verified release assets and approved crates. Confirm ownership and first-package onboarding separately. Generate manager updates from the verified public asset URLs and hashes. Never expose publishing tokens to fork builds.
6. **Reconcile.** Track channel, version, artifact digest, submission link, approval state and last successful install. Retry only missing destinations. On a timeout read back the registry first. An existing version with a different digest stops promotion for investigation. For a defective release, publish an advisory, suspend promotion, deprecate affected packages where possible and issue a new patch version. Avoid replacing published bytes.

## Acceptance checklist

- [ ] Every target has a clean-host transcript recording OS, CPU, Git, installer, executable path, version and package digest. Include native ARM64 evidence.
- [ ] Run help and a read-only repository check in a path containing spaces and Unicode. Verify machine-readable output, exit code, SQLite access, schema loading and a trusted plugin. Simulate a terminal and a redirected pipeline.
- [ ] Verify missing Git, unsupported OS, corrupt archive, invalid signature, interrupted download and blocked network. A failed install preserves the existing executable and returns failure.
- [ ] Install twice, upgrade, test a compatible downgrade and uninstall. Document state migration limits and backup steps before downgrading. Keep user state and unrelated hooks intact. Explain how to remove managed hooks before uninstalling.
- [ ] Detect conflicting installations and identify the owning manager. Route updates through that manager. A package install must leave global Git configuration and repository trust unchanged.
- [ ] Test resuming a partial publication with one channel unavailable. Match all published payloads to their staged versions and record external review outcomes.
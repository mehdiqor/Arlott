# Bind a grant to current executable and dependency bytes

**Status** · Verified with a protected-store fixture on macOS ARM64

**Reviewed** · 2026-12-22

**Area and references** · R11, T09, T11, [trust contract](../SECURITY.md), [AI destination controls](../AI.md)

## Evidence and decision

The [trust fixtures](../../crates/security/tests/trust.rs) record a grant for an exact manifest digest and confirm that a changed script cannot reach a test execution call. They also change dependency bytes, add a capability, retarget a symlink and replace the repository directory. These changes invalidate the original scope or digest.

Record executable and declared dependency bytes, arguments without credentials, resolved paths, allowed environment names, capabilities and the policy digest. Store only the manifest digest and expiry under an opaque account, repository identity and task key in the protected store. Recompute the manifest before consulting the grant. A credential lookup binds the destination URL, repository, principal and purpose before accessing the store or an explicitly allowed environment variable.

## Verification

Run `cargo test --workspace --all-features --locked`. The canary fixture checks known secrets, URL user information and token query values. The CLI fixture verifies that inspection surfaces environment names and redacts credential values. Use bounded fixture inputs. An Ubuntu CI run rejected the debug Arlott binary as a manifest input because it exceeded the file limit. The test store substitutes for the native credential broker, keeping these checks isolated from user credentials. Verify native broker access when qualifying each supported host.

## Revisit when

Revalidate inside the execution engine, close the gap between observation and launch using verified inputs, and validate the complete declared dependency closure for each supported plugin or runner. Host-level containment is required for native effects that can dynamically read unlisted files or reach external services.
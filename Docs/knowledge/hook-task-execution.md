# Run hook task graphs with trust, bounded concurrency and forwarding

**Status** · Verified locally on macOS ARM64; T13 implementation verified, T12 dispatcher checkpoint gate recorded by D12

**Reviewed** · 2026-12-30

**Area and references** · Git hook task engine and CLI `hooks run`, R10, T12, T13, [hooks design](../HOOKS.md), [requirements](../REQUIREMENTS.md), [implementation backlog](../IMPLEMENTATION-PLAN.md), [dispatcher ownership](owned-hook-dispatcher.md)

## Context

Installed wrappers must run repository hook tasks before chaining the original Git hook. That includes multiple `pre-push` ref records, partial staging filters, commit-message editors and untrusted scripts. Task ordering, timeouts, output limits, recursion and side effects must stay inside the trust and ownership boundary. T12 owns dispatcher installation and removal; T13 owns task execution and forwarding. D12 records that split and removes their reciprocal completion gate.

## Evidence

The [Git hook task fixtures](../../crates/git/tests/hook_tasks.rs) run the packaged task engine with real Git repositories and cover:

- Bounded `pre-push` record parsing, rejection of malformed or oversized records and a 1 MiB standard-input limit.
- Read-only task concurrency bounded to four tasks, writer serialization and output reported in declaration order.
- Multiple `pre-push` records, deletion records and partial staging where only staged paths select tasks.
- A timeout that terminates the process tree, cancellation that drains running tasks, and dependent tasks skipped after failure or cancellation.
- Trust denial and unavailable trust infrastructure blocking all side effects with distinct exit codes 4 and 3.
- Forwarding of original arguments, standard input and nonzero exit status, plus missing forwarded hooks returning zero.
- Built-in validation findings blocking dependents, and a missing executable task failing without running dependents.

The [CLI hook fixtures](../../apps/cli/tests/hooks.rs) run the packaged executable against disposable repositories and cover:

- A `pre-push` wrapper forwarding stdin, arguments and a blocking exit through `hooks run` exactly once.
- Configured built-in `hooks run` tasks succeeding and failing in declaration order.
- An untrusted executable task denied without creating a Git tag, and recursion skipped when `ARLOTT_HOOK_ACTIVE` is set.
- Overlapping `commit-msg` runs serialized through the per-checkout editor lock.

Run:

```text
cargo test -p arlott-git --test hook_tasks --all-features --locked
cargo test -p arlott --test hooks --all-features --locked
```

The implementation is in [the task engine](../../crates/git/src/hook_tasks.rs), [the shared task models](../../crates/application/src/hooks.rs), [config task resolution](../../crates/config/src/hooks.rs), [the CLI command and trust adapter](../../apps/cli/src/hooks.rs) and [the wrapper generator](../../crates/git/src/hooks.rs). The 12-test Git task suite and 20-test CLI hook suite passed on macOS ARM64. `cargo fmt --all -- --check`, strict Clippy on both Cargo workspaces, the architecture check and `cargo test --workspace --all-features --locked --no-fail-fast` passed locally (154 tests passed; two opt-in graph fixtures ignored). Hosted Windows and Linux reruns of the new fixtures remain to be recorded. Earlier platform runs for the T12 dispatcher suites are recorded in [dispatcher ownership](owned-hook-dispatcher.md).

## Decision and rationale

Keep task models and validation in the application crate, execution in the Git adapter and content-bound authorization behind the `HookTaskAuthorizer` port. The CLI adapter captures the executable, arguments, referenced scripts, working directory, policy digest and capabilities through the security manifest before a task launches. The engine authorizes every executable task before any task runs and rechecks immediately before each launch, so a denied or unavailable task cannot leave earlier side effects. Built-in tasks reuse repository commit, branch and history validation policy.

Read-only tasks share a semaphore of four concurrent executions and an RwLock read guard; writer tasks take the exclusive lock. Output and findings are stored by declaration index regardless of completion order. Each task receives `ARLOTT_HOOK_ACTIVE=1` and `ARLOTT_HOOK_EVENT`; wrappers and the task engine both honor the recursion guard. The default timeout is 300 seconds, and timed-out or cancelled process groups are killed as a tree. Standard input is capped at 1 MiB, commit messages at 256 KiB and task output at 32 MiB.

Wrappers invoke the recorded Arlott executable with `hooks run EVENT --forward ORIGINAL -- "$@"`. The original hook runs only after configured tasks succeed, sharing the spooled input and preserving its exit status; cancellation maps to 130. If no tool path is recorded, the wrapper directly executes the original hook.

D12 resolves the T12/T13 cycle by assigning dispatcher installation, status, doctor, repair, uninstall and recovery plus the stable CLI/JSON automation contract to T12, and task graph execution, filtering, serialization, timeouts, bounded input, forwarding and shared R10 end-to-end acceptance to T13. T13 relies on the verified T12 dispatcher checkpoint, analogous to D04, rather than waiting for T11's unrelated remote-provider closure. No workflow-command coupling is introduced.

## Consequences and verification

Without preflight trust checks, filtering, bounded input and process-tree termination, an untrusted or runaway hook could mutate the repository before failure or hang Git indefinitely. Without recursion marking, a task that invokes Git would re-enter the installed wrapper. Without serialization, concurrent commit-message editors could race on Git's index or message file.

The CLI trust-denial test accepts exit 4 when the OS protected store denies a missing grant and exit 3 when the local store is unavailable, while still asserting the task status and that no side effect occurred. The deterministic distinction between those codes is covered with a stub authorizer in the Git task suite. On a platform where the keyring is unavailable, exit 3 is expected. This environment sensitivity is why the CLI fixture accepts both codes without weakening the no-side-effect assertion.

## Revisit when

T11/T12 closure adds workflow or non-CLI automation integration, new hook events or task configuration fields are introduced, the trust store or manifest contract changes, or hosted Windows/Linux evidence is required for the new fixtures. Revisit the T13 dispatcher-checkpoint assumption if T12's dispatcher protocol changes.


## Windows lint checkpoint

D21 originated in the non-Unix implementation of the chained-hook file check. It returned false for a non-file and a literal true for a file. Windows target Clippy rejected the resulting `needless_bool` under strict linting. The function now uses the regular-file predicate directly for non-Unix targets. Unix still requires a regular file with at least one execute permission bit.

On macOS the Windows GNU target passes `cargo clippy --target x86_64-pc-windows-gnu --workspace --all-targets --all-features --locked -- -D warnings` with `LIBSQLITE3_SYS_USE_PKG_CONFIG=1 PKG_CONFIG_ALLOW_CROSS=1` for Rust-only analysis. This cross-check does not link or run a Windows executable. The native Windows job runs with the usual bundled SQLite build. Release impact for the lint fix is none.
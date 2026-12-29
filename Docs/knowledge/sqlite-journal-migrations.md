# Make operation revisions atomic in SQLite

**Status** · Verified locally on Windows x64

**Reviewed** · 2026-12-26

**Area and references** · Storage, R16, T10, T11, T23, [state management](../STATE-MANAGEMENT.md), [architecture](../ARCHITECTURE.md)

## Context

An operation can stop between persisting an event and applying its external effect. Two resumptions must not both advance the same journal generation, an interrupted transaction must not leave a valid-looking intermediate revision, and a database created by a newer Arlott version must not be rewritten by an older build.

## Evidence

The [storage fixtures](../../crates/storage/tests/journal.rs) cover stale generations, invalid transitions, terminal immutability, a two-connection append race, newer-schema protection and a child-process crash that leaves a hot rollback journal. The [migration fixtures](../../crates/storage/src/migrations.rs) populate a version-1 database, verify the backup and upgraded rows, and check that a failing upgrade rolls back. The [execution fixtures](../../crates/storage/tests/execution.rs) cover schema version 3 immutable operation plans and single conflict-step reopening. Run `cargo test -p arlott-storage --locked`.

## Decision and rationale

Keep the SQLite adapter in `crates/storage` behind the application `Journal` port. Store the schema version in `PRAGMA user_version` and apply ordered migrations in one immediate transaction. Before upgrading a populated file, write a `VACUUM INTO` backup beside it and keep that backup if the migration fails. A database whose version is newer than supported opens for reads and diagnostics only; every write method rejects it with `NewerSchema`.

An operation row owns the current state and a monotonically increasing generation. Appending an event takes `expected_generation`, checks the domain transition before writing, updates the operation conditionally on the old generation and inserts the next numbered event in the same immediate transaction. A stale writer receives `Conflict` without changing rows. `Completed` and `Aborted` operations are closed to further events. Steps, repositories, worktrees, reservations and observation cache tables exist in schema version 2; schema version 3 adds an immutable `operation_plans` table so T15 saved-plan approvals replay the exact approved execution plan and conflict recovery reopens only the conflicted step.

The transition graph keeps waiting states resumptive: a waiting operation returns through `Validating` before running again. This matches the rule that resume revalidates inputs and policy instead of jumping straight back to execution.

## Consequences and verification

If the append and state update are split across connections or autocommit statements, a crash can leave a revision number without its event or allow two wins. If migrations run without a transaction or backup, a failed upgrade can strand a half-migrated database. If a newer schema is opened writable, an older binary can corrupt future data. The fixtures assert one winning generation, a single ordered event list, preservation of v1 rows, a readable v1 backup and rollback after an injected migration error.

Native SQLite is bundled so local operation journals do not depend on a host library. The current evidence is Windows x64 only. Remote identity, checkpoint claims and provider evidence remain pending the T04 provider sandbox and registry checks; T10 stays partially delivered until that contract is confirmed.

## Revisit when

T11 adds approvals, resource leases and reconciliation against the journal, or T23 adds remote checkpoints. Confirm the schema with T04 evidence before locking the migration, then rerun the upgrade, crash and concurrency checks on Linux and macOS. If WAL mode is enabled later, recheck backup consistency and crash recovery.

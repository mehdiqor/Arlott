use std::path::{Path, PathBuf};

use rusqlite::{Connection, TransactionBehavior};

use crate::{SchemaStatus, StorageError};

pub const SCHEMA_VERSION: u32 = 3;

const V1: &str = r#"
CREATE TABLE operations (
    operation_id TEXT PRIMARY KEY NOT NULL,
    repository_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    schema_version INTEGER NOT NULL CHECK(schema_version > 0),
    plan_digest TEXT NOT NULL,
    policy_digest TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN (
        'created', 'validating', 'running', 'waiting_for_approval',
        'waiting_for_ci', 'waiting_for_merge', 'conflict_detected', 'paused',
        'completed', 'failed', 'aborted'
    )),
    generation INTEGER NOT NULL DEFAULT 0 CHECK(generation >= 0),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX operations_by_repository
    ON operations(repository_id, operation_id);

CREATE TABLE steps (
    operation_id TEXT NOT NULL REFERENCES operations(operation_id) ON DELETE CASCADE,
    step_id TEXT NOT NULL,
    dependencies TEXT NOT NULL DEFAULT '[]',
    action TEXT NOT NULL,
    expected_refs TEXT NOT NULL DEFAULT '{}',
    effect_key TEXT,
    status TEXT NOT NULL DEFAULT 'pending',
    attempt INTEGER NOT NULL DEFAULT 0 CHECK(attempt >= 0),
    evidence TEXT,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(operation_id, step_id)
);

CREATE TABLE events (
    operation_id TEXT NOT NULL REFERENCES operations(operation_id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL CHECK(sequence > 0),
    prior_state TEXT NOT NULL,
    next_state TEXT NOT NULL,
    step_id TEXT,
    reason_code TEXT NOT NULL,
    outcome TEXT NOT NULL,
    occurred_at INTEGER NOT NULL,
    PRIMARY KEY(operation_id, sequence)
);
"#;

const V2: &str = r#"
CREATE TABLE repositories (
    clone_id TEXT PRIMARY KEY NOT NULL,
    remote_identity TEXT NOT NULL,
    common_directory TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    CHECK(length(clone_id) > 0),
    CHECK(length(remote_identity) > 0),
    CHECK(length(common_directory) > 0)
);

CREATE TABLE worktrees (
    worktree_id TEXT PRIMARY KEY NOT NULL,
    clone_id TEXT NOT NULL REFERENCES repositories(clone_id) ON DELETE CASCADE,
    local_path TEXT NOT NULL,
    last_head TEXT,
    observed_at INTEGER NOT NULL,
    CHECK(length(worktree_id) > 0),
    CHECK(length(local_path) > 0)
);

CREATE INDEX worktrees_by_repository
    ON worktrees(clone_id, worktree_id);

CREATE TABLE reservations (
    resource_key TEXT PRIMARY KEY NOT NULL,
    owner TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK(generation >= 0),
    lease_expires_at INTEGER NOT NULL,
    heartbeat_at INTEGER NOT NULL,
    CHECK(length(resource_key) > 0),
    CHECK(length(owner) > 0)
);

CREATE TABLE observations (
    remote_identity TEXT NOT NULL,
    principal TEXT NOT NULL,
    object TEXT NOT NULL,
    revision TEXT NOT NULL,
    result TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY(remote_identity, principal, object, revision)
);
"#;

const V3: &str = r#"
CREATE TABLE operation_plans (
    operation_id TEXT PRIMARY KEY NOT NULL,
    plan TEXT NOT NULL,
    CHECK(length(operation_id) > 0),
    CHECK(length(plan) > 0)
);
"#;

pub(crate) const MIGRATIONS: &[(u32, &str)] = &[(1, V1), (2, V2), (3, V3)];

pub(crate) fn migrate(
    connection: &mut Connection,
    database_path: Option<&Path>,
    current_version: u32,
) -> Result<(SchemaStatus, Option<PathBuf>), StorageError> {
    let pending: Vec<&(u32, &str)> = MIGRATIONS
        .iter()
        .filter(|(version, _)| *version > current_version)
        .collect();
    if pending.is_empty() {
        return Ok((
            SchemaStatus::Current {
                version: current_version,
            },
            None,
        ));
    }

    let backup = match database_path {
        Some(path) if should_backup(path, current_version) => {
            Some(create_backup(connection, path, current_version)?)
        }
        _ => None,
    };

    apply_migrations(connection, current_version, &pending, backup.as_deref())?;
    let version = pending
        .iter()
        .map(|(version, _)| *version)
        .max()
        .unwrap_or(current_version);
    Ok((SchemaStatus::Current { version }, backup))
}

fn should_backup(path: &Path, current_version: u32) -> bool {
    if current_version > 0 {
        return path.exists();
    }
    path.metadata().is_ok_and(|metadata| metadata.len() > 0)
}

fn apply_migrations(
    connection: &mut Connection,
    current_version: u32,
    migrations: &[&(u32, &str)],
    backup: Option<&Path>,
) -> Result<(), StorageError> {
    let mut next_version = current_version;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (version, sql) in migrations {
        if *version != next_version + 1 {
            return Err(StorageError::MigrationFailed {
                version: *version,
                backup: backup.map(Path::to_path_buf),
                message: "migrations are not contiguous".to_owned(),
            });
        }
        transaction
            .execute_batch(sql)
            .map_err(|error| StorageError::MigrationFailed {
                version: *version,
                backup: backup.map(Path::to_path_buf),
                message: error.to_string(),
            })?;
        transaction
            .execute_batch(&format!("PRAGMA user_version = {version};"))
            .map_err(|error| StorageError::MigrationFailed {
                version: *version,
                backup: backup.map(Path::to_path_buf),
                message: error.to_string(),
            })?;
        next_version = *version;
    }
    transaction.commit()?;
    Ok(())
}

fn create_backup(
    connection: &Connection,
    database_path: &Path,
    current_version: u32,
) -> Result<PathBuf, StorageError> {
    let backup = unique_backup_path(database_path, current_version);
    let escaped = backup.to_string_lossy().replace('\'', "''");
    connection.execute_batch(&format!("VACUUM INTO '{escaped}';"))?;
    Ok(backup)
}

fn unique_backup_path(database_path: &Path, current_version: u32) -> PathBuf {
    let base = database_path.to_string_lossy();
    let process = std::process::id();
    for attempt in 0..10_000_u32 {
        let candidate = PathBuf::from(format!("{base}.v{current_version}.{process}.{attempt}.bak"));
        if !candidate.exists() {
            return candidate;
        }
    }
    PathBuf::from(format!(
        "{base}.v{current_version}.{process}.{}.bak",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default()
    ))
}

#[cfg(test)]
mod tests {
    use super::{MIGRATIONS, SCHEMA_VERSION, apply_migrations};
    use crate::{SchemaStatus, Storage, StorageError};
    use rusqlite::Connection;

    fn v1_fixture(path: &std::path::Path) {
        let connection = Connection::open(path).expect("fixture database");
        connection
            .execute_batch(MIGRATIONS[0].1)
            .expect("v1 schema");
        connection
            .execute_batch("PRAGMA user_version = 1;")
            .expect("version");
        connection
            .execute(
                "INSERT INTO operations (
                    operation_id, repository_id, kind, schema_version, plan_digest,
                    policy_digest, state, generation, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                rusqlite::params![
                    "op-1",
                    "repo-1",
                    "feature",
                    1,
                    "plan-digest",
                    "policy-digest",
                    "validating",
                    1,
                    100,
                    101
                ],
            )
            .expect("fixture operation");
        connection
            .execute(
                "INSERT INTO events (
                    operation_id, sequence, prior_state, next_state, step_id,
                    reason_code, outcome, occurred_at
                 ) VALUES (?1, 1, 'created', 'validating', NULL, 'start', 'ok', 100)",
                ["op-1"],
            )
            .expect("fixture event");
        connection
            .execute(
                "INSERT INTO steps (
                    operation_id, step_id, action, updated_at
                 ) VALUES ('op-1', 'step-1', 'inspect', 101)",
                [],
            )
            .expect("fixture step");
    }

    #[test]
    fn upgrades_populated_v1_fixture_with_a_recoverable_backup() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("journal.sqlite3");
        v1_fixture(&path);

        let mut storage = Storage::open(&path).expect("migrated storage");
        assert_eq!(
            storage.schema_status(),
            SchemaStatus::Current {
                version: SCHEMA_VERSION
            }
        );
        let backup = storage
            .migration_backup_path()
            .expect("backup path")
            .to_path_buf();
        assert!(backup.exists(), "migration backup is kept on disk");

        let backup_connection = Connection::open(&backup).expect("backup database");
        let backup_version: u32 = backup_connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("backup version");
        assert_eq!(backup_version, 1);
        let backup_operations: i64 = backup_connection
            .query_row("SELECT count(*) FROM operations", [], |row| row.get(0))
            .expect("backup operation count");
        assert_eq!(backup_operations, 1);
        let has_v2_table: bool = backup_connection
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM sqlite_master
                    WHERE type = 'table' AND name = 'reservations'
                 )",
                [],
                |row| row.get(0),
            )
            .expect("backup table lookup");
        assert!(!has_v2_table);

        let connection = Connection::open(&path).expect("current database");
        let version: u32 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("current version");
        assert_eq!(version, SCHEMA_VERSION);
        let operation = storage
            .operation("op-1")
            .expect("operation query")
            .expect("operation");
        assert_eq!(operation.generation, 1);
        assert_eq!(operation.state.as_str(), "validating");
        let events = storage.events("op-1").expect("events");
        assert_eq!(events.len(), 1);
        let steps: i64 = connection
            .query_row(
                "SELECT count(*) FROM steps WHERE operation_id = 'op-1'",
                [],
                |row| row.get(0),
            )
            .expect("preserved step");
        assert_eq!(steps, 1);
        for table in [
            "repositories",
            "worktrees",
            "reservations",
            "observations",
            "operation_plans",
        ] {
            let exists: bool = connection
                .query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1
                     )",
                    [table],
                    |row| row.get(0),
                )
                .expect("table lookup");
            assert!(exists, "missing migrated table {table}");
        }

        let event = arlott_application::journal::NewEvent {
            operation_id: "op-1".to_owned(),
            expected_generation: 1,
            step_id: Some("step-1".to_owned()),
            next_state: arlott_domain::operation::OperationState::Running,
            reason_code: "continue".to_owned(),
            outcome: "resumed".to_owned(),
            occurred_at: 102,
        };
        storage.append_event(&event).expect("append after upgrade");
    }

    #[test]
    fn a_failed_migration_rolls_back_and_keeps_the_backup() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("journal.sqlite3");
        v1_fixture(&path);

        let mut connection = Connection::open(&path).expect("fixture open");
        connection
            .execute_batch("PRAGMA foreign_keys = ON;")
            .expect("foreign keys");
        let backup = super::create_backup(&connection, &path, 1).expect("backup");
        let broken = [(2_u32, "CREATE TABLE broken (")];
        let broken_refs = broken.iter().collect::<Vec<_>>();
        let error = apply_migrations(&mut connection, 1, &broken_refs, Some(&backup))
            .expect_err("broken migration");
        assert!(matches!(
            error,
            StorageError::MigrationFailed {
                version: 2,
                backup: Some(_),
                ..
            }
        ));
        let version: u32 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("version after rollback");
        assert_eq!(version, 1);
        let broken_exists: bool = connection
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'broken'
                 )",
                [],
                |row| row.get(0),
            )
            .expect("broken table lookup");
        assert!(!broken_exists);
        let operations: i64 = connection
            .query_row("SELECT count(*) FROM operations", [], |row| row.get(0))
            .expect("preserved operation");
        assert_eq!(operations, 1);
        assert!(backup.exists());
    }
}

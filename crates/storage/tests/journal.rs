use std::process::Command;
use std::sync::Barrier;

use arlott_application::journal::{Journal, NewEvent, NewOperation};
use arlott_domain::operation::OperationState;
use arlott_storage::{SchemaStatus, Storage, StorageError};

fn operation(operation_id: &str) -> NewOperation {
    NewOperation {
        operation_id: operation_id.to_owned(),
        repository_id: "repo-1".to_owned(),
        kind: "feature".to_owned(),
        schema_version: 1,
        plan_digest: "plan-digest".to_owned(),
        policy_digest: "policy-digest".to_owned(),
        created_at: 100,
        updated_at: 100,
    }
}

fn event(
    operation_id: &str,
    expected_generation: u64,
    next_state: OperationState,
    occurred_at: i64,
) -> NewEvent {
    NewEvent {
        operation_id: operation_id.to_owned(),
        expected_generation,
        step_id: None,
        next_state,
        reason_code: "test".to_owned(),
        outcome: "redacted outcome".to_owned(),
        occurred_at,
    }
}

#[test]
fn creates_operation_and_appends_revisions_with_compare_and_swap() {
    let mut storage = Storage::open_in_memory().expect("storage");
    assert_eq!(
        storage.schema_status(),
        SchemaStatus::Current {
            version: arlott_storage::SCHEMA_VERSION
        }
    );
    assert!(storage.migration_backup_path().is_none());

    let created = storage
        .create_operation(&operation("op-1"))
        .expect("create");
    assert_eq!(created.state, OperationState::Created);
    assert_eq!(created.generation, 0);
    assert!(storage.events("op-1").expect("events").is_empty());
    assert!(matches!(
        storage.create_operation(&operation("op-1")),
        Err(StorageError::AlreadyExists { .. })
    ));

    let first = storage
        .append_event(&event("op-1", 0, OperationState::Validating, 101))
        .expect("first event");
    assert_eq!(first.sequence, 1);
    assert_eq!(first.prior_state, OperationState::Created);
    assert_eq!(first.next_state, OperationState::Validating);
    let stale = storage
        .append_event(&event("op-1", 0, OperationState::Running, 102))
        .expect_err("stale generation");
    assert!(matches!(
        stale,
        StorageError::Conflict {
            expected: 0,
            actual: 1
        }
    ));
    let invalid = storage
        .append_event(&event("op-1", 1, OperationState::Completed, 102))
        .expect_err("invalid transition");
    assert!(matches!(invalid, StorageError::InvalidTransition { .. }));

    let second = storage
        .append_event(&event("op-1", 1, OperationState::Running, 103))
        .expect("second event");
    assert_eq!(second.sequence, 2);
    assert_eq!(second.prior_state, OperationState::Validating);
    let operation = storage.operation("op-1").expect("read").expect("present");
    assert_eq!(operation.state, OperationState::Running);
    assert_eq!(operation.generation, 2);
    assert_eq!(operation.updated_at, 103);
    assert_eq!(storage.events("op-1").expect("events").len(), 2);

    storage
        .append_event(&event("op-1", 2, OperationState::Completed, 104))
        .expect("complete");
    let closed = storage
        .append_event(&event("op-1", 3, OperationState::Completed, 105))
        .expect_err("terminal");
    assert!(matches!(closed, StorageError::Closed { .. }));
    assert_eq!(storage.events("op-1").expect("events").len(), 3);
}

#[test]
fn missing_operation_is_reported_without_creating_data() {
    let mut storage = Storage::open_in_memory().expect("storage");
    assert!(storage.operation("absent").expect("read").is_none());
    assert!(matches!(
        storage.events("absent"),
        Err(StorageError::NotFound { .. })
    ));
    assert!(matches!(
        storage.append_event(&event("absent", 0, OperationState::Validating, 100)),
        Err(StorageError::NotFound { .. })
    ));
}

#[test]
fn concurrent_compare_and_swap_appends_have_one_winner() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("journal.sqlite3");
    {
        let mut storage = Storage::open(&path).expect("storage");
        storage
            .create_operation(&operation("op-1"))
            .expect("create");
    }

    let barrier = std::sync::Arc::new(Barrier::new(2));
    let mut handles = Vec::new();
    for (target, at) in [
        (OperationState::Validating, 101_i64),
        (OperationState::Failed, 102_i64),
    ] {
        let path = path.clone();
        let barrier = barrier.clone();
        handles.push(std::thread::spawn(move || {
            let mut storage = Storage::open(&path).expect("connection");
            barrier.wait();
            storage.append_event(&event("op-1", 0, target, at))
        }));
    }
    let results: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().expect("thread"))
        .collect();
    let winners = results.iter().filter(|result| result.is_ok()).count();
    let conflicts = results
        .iter()
        .filter(|result| matches!(result, Err(StorageError::Conflict { .. })))
        .count();
    assert_eq!(winners, 1, "{results:?}");
    assert_eq!(conflicts, 1, "{results:?}");

    let mut storage = Storage::open(&path).expect("reopen");
    let operation = storage.operation("op-1").expect("read").expect("present");
    assert_eq!(operation.generation, 1);
    assert_eq!(storage.events("op-1").expect("events").len(), 1);
    assert_eq!(
        operation.state,
        results
            .iter()
            .find(|result| result.is_ok())
            .expect("winner")
            .as_ref()
            .expect("event")
            .next_state
    );
    storage
        .append_event(&event("op-1", 1, OperationState::Validating, 103))
        .expect("continue after conflict");
}

#[test]
fn newer_schema_opens_for_diagnostics_only() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("future.sqlite3");
    {
        let connection = rusqlite::Connection::open(&path).expect("raw connection");
        connection
            .execute_batch("PRAGMA user_version = 999;")
            .expect("future version");
    }
    let mut storage = Storage::open(&path).expect("diagnostic open");
    assert_eq!(
        storage.schema_status(),
        SchemaStatus::Newer {
            found: 999,
            supported: arlott_storage::SCHEMA_VERSION
        }
    );
    assert!(storage.migration_backup_path().is_none());
    assert!(matches!(
        storage.create_operation(&operation("op-1")),
        Err(StorageError::NewerSchema { .. })
    ));
    assert!(matches!(
        storage.append_event(&event("op-1", 0, OperationState::Validating, 100)),
        Err(StorageError::NewerSchema { .. })
    ));
}

#[test]
fn crash_during_transaction_helper() {
    let Ok(path) = std::env::var("ARLOTT_STORAGE_CRASH_DB") else {
        return;
    };
    let connection = rusqlite::Connection::open(path).expect("crash connection");
    connection
        .execute_batch(
            "PRAGMA cache_size = 1;
             BEGIN IMMEDIATE;
             UPDATE operations
             SET state = 'running', generation = 2, updated_at = 200
             WHERE operation_id = 'op-1';
             INSERT INTO events (
                 operation_id, sequence, prior_state, next_state, step_id,
                 reason_code, outcome, occurred_at
             ) VALUES (
                 'op-1', 2, 'validating', 'running', NULL,
                 'crash', 'uncommitted', 200
             );",
        )
        .expect("begin crash transaction");
    let large = "x".repeat(512 * 1024);
    connection
        .execute(
            "UPDATE events SET outcome = ?1
             WHERE operation_id = 'op-1' AND sequence = 2",
            [large],
        )
        .expect("spill transaction pages");
    std::process::exit(86);
}

#[test]
fn crashes_mid_transaction_and_recovers_one_valid_revision() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("journal.sqlite3");
    {
        let mut storage = Storage::open(&path).expect("storage");
        storage
            .create_operation(&operation("op-1"))
            .expect("create");
        storage
            .append_event(&event("op-1", 0, OperationState::Validating, 101))
            .expect("validating");
    }
    let status = Command::new(std::env::current_exe().expect("test executable"))
        .arg("--exact")
        .arg("crash_during_transaction_helper")
        .arg("--nocapture")
        .env("ARLOTT_STORAGE_CRASH_DB", &path)
        .status()
        .expect("spawn crash helper");
    assert_eq!(status.code(), Some(86), "helper must exit mid-transaction");
    let journal_path = std::path::PathBuf::from(format!("{}-journal", path.display()));
    assert!(
        journal_path.exists(),
        "the injected crash must leave a hot rollback journal"
    );

    let mut storage = Storage::open(&path).expect("recover");
    let operation = storage.operation("op-1").expect("read").expect("present");
    assert_eq!(operation.state, OperationState::Validating);
    assert_eq!(operation.generation, 1);
    assert_eq!(operation.updated_at, 101);
    let events = storage.events("op-1").expect("events");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, "redacted outcome");
    storage
        .append_event(&event("op-1", 1, OperationState::Running, 102))
        .expect("append after recovery");
    let operation = storage.operation("op-1").expect("read").expect("present");
    assert_eq!(operation.state, OperationState::Running);
    assert_eq!(operation.generation, 2);
}

#[test]
fn external_events_after_creation_stay_ordered() {
    let mut storage = Storage::open_in_memory().expect("storage");
    storage
        .create_operation(&operation("op-1"))
        .expect("create");
    for (generation, state) in [
        (0, OperationState::Validating),
        (1, OperationState::Running),
        (2, OperationState::WaitingForMerge),
        (3, OperationState::Validating),
        (4, OperationState::Running),
        (5, OperationState::Completed),
    ] {
        let timestamp = 1_000 + i64::try_from(generation).expect("generation");
        storage
            .append_event(&event("op-1", generation, state, timestamp))
            .expect("append event");
    }
    let events = Journal::events(&storage, "op-1").expect("trait events");
    assert_eq!(
        events
            .iter()
            .map(|event| event.sequence)
            .collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5, 6]
    );
    assert_eq!(
        events
            .iter()
            .map(|event| (event.prior_state, event.next_state))
            .collect::<Vec<_>>(),
        vec![
            (OperationState::Created, OperationState::Validating),
            (OperationState::Validating, OperationState::Running),
            (OperationState::Running, OperationState::WaitingForMerge),
            (OperationState::WaitingForMerge, OperationState::Validating),
            (OperationState::Validating, OperationState::Running),
            (OperationState::Running, OperationState::Completed),
        ]
    );
}

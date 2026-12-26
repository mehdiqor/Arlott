//! SQLite operation journal, migrations and compare-and-swap revisions.

mod migrations;

pub use migrations::SCHEMA_VERSION;

use std::path::{Path, PathBuf};
use std::time::Duration;

use arlott_application::journal::{
    EventRecord, Journal, JournalError, NewEvent, NewOperation, OperationRecord,
};
use arlott_domain::operation::OperationState;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SchemaStatus {
    Current { version: u32 },
    Newer { found: u32, supported: u32 },
}

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("the operation journal database failed")]
    Database(#[from] rusqlite::Error),
    #[error("the operation journal input is invalid: {0}")]
    InvalidInput(&'static str),
    #[error("the operation journal contains invalid data: {0}")]
    InvalidData(&'static str),
    #[error("the operation already exists: {operation_id}")]
    AlreadyExists { operation_id: String },
    #[error("the operation is not in the journal: {operation_id}")]
    NotFound { operation_id: String },
    #[error("journal revision conflict: expected {expected}, found {actual}")]
    Conflict { expected: u64, actual: u64 },
    #[error("cannot transition operation from {from} to {to}")]
    InvalidTransition {
        from: OperationState,
        to: OperationState,
    },
    #[error("the operation is already terminal: {operation_id}")]
    Closed { operation_id: String },
    #[error(
        "the operation journal schema {found} is newer than supported schema {supported}; opening for diagnostics only"
    )]
    NewerSchema { found: u32, supported: u32 },
    #[error("schema migration to version {version} failed: {message} (backup: {backup:?})")]
    MigrationFailed {
        version: u32,
        backup: Option<PathBuf>,
        message: String,
    },
}

impl From<StorageError> for JournalError {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::Conflict { expected, actual } => Self::Conflict { expected, actual },
            StorageError::NotFound { .. } => Self::NotFound,
            StorageError::AlreadyExists { .. } => Self::AlreadyExists,
            StorageError::InvalidTransition { from, to } => Self::InvalidTransition { from, to },
            StorageError::Closed { .. } => Self::Closed,
            StorageError::InvalidInput(_) | StorageError::InvalidData(_) => Self::InvalidInput,
            StorageError::Database(_)
            | StorageError::NewerSchema { .. }
            | StorageError::MigrationFailed { .. } => Self::Unavailable,
        }
    }
}

pub struct Storage {
    connection: Connection,
    status: SchemaStatus,
    backup: Option<PathBuf>,
}

impl Storage {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = path.as_ref();
        let connection = Connection::open(path)?;
        Self::initialize(connection, Some(path))
    }

    pub fn open_in_memory() -> Result<Self, StorageError> {
        let connection = Connection::open_in_memory()?;
        Self::initialize(connection, None)
    }

    fn initialize(mut connection: Connection, path: Option<&Path>) -> Result<Self, StorageError> {
        connection.busy_timeout(Duration::from_secs(2))?;
        connection.execute_batch("PRAGMA foreign_keys = ON;")?;
        let version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        let version = u32::try_from(version)
            .map_err(|_| StorageError::InvalidData("negative or oversized schema version"))?;
        if version > migrations::SCHEMA_VERSION {
            return Ok(Self {
                connection,
                status: SchemaStatus::Newer {
                    found: version,
                    supported: migrations::SCHEMA_VERSION,
                },
                backup: None,
            });
        }
        let (status, backup) = migrations::migrate(&mut connection, path, version)?;
        Ok(Self {
            connection,
            status,
            backup,
        })
    }

    pub fn schema_status(&self) -> SchemaStatus {
        self.status
    }

    pub fn migration_backup_path(&self) -> Option<&Path> {
        self.backup.as_deref()
    }

    fn ensure_current(&self) -> Result<(), StorageError> {
        match self.status {
            SchemaStatus::Current { .. } => Ok(()),
            SchemaStatus::Newer { found, supported } => {
                Err(StorageError::NewerSchema { found, supported })
            }
        }
    }

    pub fn create_operation(
        &mut self,
        operation: &NewOperation,
    ) -> Result<OperationRecord, StorageError> {
        self.ensure_current()?;
        require_text(&operation.operation_id, "operation_id")?;
        require_text(&operation.repository_id, "repository_id")?;
        require_text(&operation.kind, "kind")?;
        require_text(&operation.plan_digest, "plan_digest")?;
        require_text(&operation.policy_digest, "policy_digest")?;
        if operation.schema_version == 0 {
            return Err(StorageError::InvalidInput("schema_version"));
        }
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM operations WHERE operation_id = ?1)",
            [&operation.operation_id],
            |row| row.get(0),
        )?;
        if exists {
            return Err(StorageError::AlreadyExists {
                operation_id: operation.operation_id.clone(),
            });
        }
        let state = OperationState::Created;
        transaction.execute(
            "INSERT INTO operations (
                operation_id, repository_id, kind, schema_version, plan_digest,
                policy_digest, state, generation, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9)",
            params![
                operation.operation_id,
                operation.repository_id,
                operation.kind,
                i64::from(operation.schema_version),
                operation.plan_digest,
                operation.policy_digest,
                state.as_str(),
                operation.created_at,
                operation.updated_at,
            ],
        )?;
        transaction.commit()?;
        Ok(OperationRecord {
            operation_id: operation.operation_id.clone(),
            repository_id: operation.repository_id.clone(),
            kind: operation.kind.clone(),
            schema_version: operation.schema_version,
            plan_digest: operation.plan_digest.clone(),
            policy_digest: operation.policy_digest.clone(),
            state,
            generation: 0,
            created_at: operation.created_at,
            updated_at: operation.updated_at,
        })
    }

    pub fn operation(&self, operation_id: &str) -> Result<Option<OperationRecord>, StorageError> {
        let row = self
            .connection
            .query_row(
                "SELECT operation_id, repository_id, kind, schema_version, plan_digest,
                        policy_digest, state, generation, created_at, updated_at
                 FROM operations WHERE operation_id = ?1",
                [operation_id],
                operation_tuple,
            )
            .optional()?;
        row.map(operation_from_tuple).transpose()
    }

    pub fn append_event(&mut self, event: &NewEvent) -> Result<EventRecord, StorageError> {
        self.ensure_current()?;
        require_text(&event.operation_id, "operation_id")?;
        require_text(&event.reason_code, "reason_code")?;
        if let Some(step_id) = event.step_id.as_deref() {
            require_text(step_id, "step_id")?;
        }
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = transaction
            .query_row(
                "SELECT state, generation FROM operations WHERE operation_id = ?1",
                [&event.operation_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()?;
        let (state, generation) = current.ok_or_else(|| StorageError::NotFound {
            operation_id: event.operation_id.clone(),
        })?;
        let prior_state =
            OperationState::parse(&state).ok_or(StorageError::InvalidData("operation state"))?;
        let generation = to_u64(generation, "operation generation")?;
        if generation != event.expected_generation {
            return Err(StorageError::Conflict {
                expected: event.expected_generation,
                actual: generation,
            });
        }
        if prior_state.is_terminal() {
            return Err(StorageError::Closed {
                operation_id: event.operation_id.clone(),
            });
        }
        if !prior_state.can_transition_to(event.next_state) {
            return Err(StorageError::InvalidTransition {
                from: prior_state,
                to: event.next_state,
            });
        }
        let sequence = generation
            .checked_add(1)
            .ok_or(StorageError::InvalidData("operation generation overflow"))?;
        let updated = transaction.execute(
            "UPDATE operations
             SET state = ?1, generation = ?2, updated_at = ?3
             WHERE operation_id = ?4 AND generation = ?5",
            params![
                event.next_state.as_str(),
                to_i64(sequence)?,
                event.occurred_at,
                event.operation_id,
                to_i64(generation)?,
            ],
        )?;
        if updated != 1 {
            return Err(StorageError::Conflict {
                expected: event.expected_generation,
                actual: generation,
            });
        }
        transaction.execute(
            "INSERT INTO events (
                operation_id, sequence, prior_state, next_state, step_id,
                reason_code, outcome, occurred_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                event.operation_id,
                to_i64(sequence)?,
                prior_state.as_str(),
                event.next_state.as_str(),
                event.step_id,
                event.reason_code,
                event.outcome,
                event.occurred_at,
            ],
        )?;
        transaction.commit()?;
        Ok(EventRecord {
            operation_id: event.operation_id.clone(),
            sequence,
            prior_state,
            next_state: event.next_state,
            step_id: event.step_id.clone(),
            reason_code: event.reason_code.clone(),
            outcome: event.outcome.clone(),
            occurred_at: event.occurred_at,
        })
    }

    pub fn events(&self, operation_id: &str) -> Result<Vec<EventRecord>, StorageError> {
        let exists: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM operations WHERE operation_id = ?1)",
            [operation_id],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(StorageError::NotFound {
                operation_id: operation_id.to_owned(),
            });
        }
        let mut statement = self.connection.prepare(
            "SELECT operation_id, sequence, prior_state, next_state, step_id,
                    reason_code, outcome, occurred_at
             FROM events WHERE operation_id = ?1 ORDER BY sequence ASC",
        )?;
        let rows = statement.query_map([operation_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, i64>(7)?,
            ))
        })?;
        let mut events = Vec::new();
        for row in rows {
            let (
                operation_id,
                sequence,
                prior_state,
                next_state,
                step_id,
                reason_code,
                outcome,
                occurred_at,
            ) = row?;
            events.push(EventRecord {
                operation_id,
                sequence: to_u64(sequence, "event sequence")?,
                prior_state: OperationState::parse(&prior_state)
                    .ok_or(StorageError::InvalidData("prior state"))?,
                next_state: OperationState::parse(&next_state)
                    .ok_or(StorageError::InvalidData("next state"))?,
                step_id,
                reason_code,
                outcome,
                occurred_at,
            });
        }
        Ok(events)
    }
}

impl Journal for Storage {
    fn create_operation(
        &mut self,
        operation: &NewOperation,
    ) -> Result<OperationRecord, JournalError> {
        Storage::create_operation(self, operation).map_err(JournalError::from)
    }

    fn operation(&self, operation_id: &str) -> Result<Option<OperationRecord>, JournalError> {
        Storage::operation(self, operation_id).map_err(JournalError::from)
    }

    fn append_event(&mut self, event: &NewEvent) -> Result<EventRecord, JournalError> {
        Storage::append_event(self, event).map_err(JournalError::from)
    }

    fn events(&self, operation_id: &str) -> Result<Vec<EventRecord>, JournalError> {
        Storage::events(self, operation_id).map_err(JournalError::from)
    }
}

fn require_text(value: &str, field: &'static str) -> Result<(), StorageError> {
    if value.trim().is_empty() {
        return Err(StorageError::InvalidInput(field));
    }
    Ok(())
}

fn to_u64(value: i64, field: &'static str) -> Result<u64, StorageError> {
    u64::try_from(value).map_err(|_| StorageError::InvalidData(field))
}

fn to_i64(value: u64) -> Result<i64, StorageError> {
    i64::try_from(value).map_err(|_| StorageError::InvalidData("revision overflow"))
}

type OperationTuple = (
    String,
    String,
    String,
    i64,
    String,
    String,
    String,
    i64,
    i64,
    i64,
);

fn operation_tuple(row: &rusqlite::Row<'_>) -> rusqlite::Result<OperationTuple> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
    ))
}

fn operation_from_tuple(tuple: OperationTuple) -> Result<OperationRecord, StorageError> {
    let (
        operation_id,
        repository_id,
        kind,
        schema_version,
        plan_digest,
        policy_digest,
        state,
        generation,
        created_at,
        updated_at,
    ) = tuple;
    Ok(OperationRecord {
        operation_id,
        repository_id,
        kind,
        schema_version: u32::try_from(schema_version)
            .map_err(|_| StorageError::InvalidData("operation schema version"))?,
        plan_digest,
        policy_digest,
        state: OperationState::parse(&state).ok_or(StorageError::InvalidData("operation state"))?,
        generation: to_u64(generation, "operation generation")?,
        created_at,
        updated_at,
    })
}

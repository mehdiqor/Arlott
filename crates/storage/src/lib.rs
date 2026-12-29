//! SQLite operation journal, migrations and compare-and-swap revisions.

mod migrations;

pub use migrations::SCHEMA_VERSION;

use std::path::{Path, PathBuf};
use std::time::Duration;

use arlott_application::execution::{
    ExecutionStore, NewStep, Reservation, ReservationRequest, StepPreparation, StepRecord,
    StepResultUpdate, StepStatus,
};
use arlott_application::journal::{
    EventRecord, Journal, JournalError, NewEvent, NewOperation, OperationRecord,
};
use arlott_application::worktree::{
    NewRepositoryRecord, NewWorktreeRecord, RegistryError, RepositoryRecord, WorktreeChange,
    WorktreeRecord, WorktreeRegistry,
};
use arlott_domain::operation::OperationState;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::collections::BTreeMap;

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
    #[error("the resource is already held by {owner}: {resource_key}")]
    Locked { resource_key: String, owner: String },
    #[error("the reservation owner or generation no longer matches")]
    ReservationMismatch,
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
    #[error("the {entity} already exists: {id}")]
    RegistryExists { entity: &'static str, id: String },
    #[error("the {entity} was not found: {id}")]
    RegistryMissing { entity: &'static str, id: String },
    #[error("the clone {clone_id} does not match its registered repository identity")]
    IdentityMismatch { clone_id: String },
    #[error("the path is already registered: {local_path}")]
    PathOccupied { local_path: String },
    #[error("the worktree record no longer matches the expected observation: {worktree_id}")]
    WorktreeChanged { worktree_id: String },
}

impl From<StorageError> for JournalError {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::Conflict { expected, actual } => Self::Conflict { expected, actual },
            StorageError::NotFound { .. } => Self::NotFound,
            StorageError::AlreadyExists { .. } => Self::AlreadyExists,
            StorageError::InvalidTransition { from, to } => Self::InvalidTransition { from, to },
            StorageError::Closed { .. } => Self::Closed,
            StorageError::Locked {
                resource_key,
                owner,
            } => Self::Locked {
                resource_key,
                owner,
            },
            StorageError::ReservationMismatch => Self::ReservationMismatch,
            StorageError::InvalidInput(_)
            | StorageError::InvalidData(_)
            | StorageError::RegistryExists { .. }
            | StorageError::RegistryMissing { .. }
            | StorageError::IdentityMismatch { .. }
            | StorageError::PathOccupied { .. }
            | StorageError::WorktreeChanged { .. } => Self::InvalidInput,
            StorageError::Database(_)
            | StorageError::NewerSchema { .. }
            | StorageError::MigrationFailed { .. } => Self::Unavailable,
        }
    }
}

impl From<StorageError> for RegistryError {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::InvalidInput(field) | StorageError::InvalidData(field) => {
                Self::InvalidInput(field)
            }
            StorageError::RegistryExists { entity, id } => Self::Exists { entity, id },
            StorageError::RegistryMissing { entity, id } => Self::NotFound { entity, id },
            StorageError::IdentityMismatch { clone_id } => Self::IdentityMismatch { clone_id },
            StorageError::PathOccupied { local_path } => Self::PathOccupied { local_path },
            StorageError::WorktreeChanged { worktree_id } => Self::WorktreeChanged { worktree_id },
            StorageError::AlreadyExists { operation_id } => Self::Exists {
                entity: "operation",
                id: operation_id,
            },
            StorageError::NotFound { operation_id } => Self::NotFound {
                entity: "operation",
                id: operation_id,
            },
            StorageError::Conflict { .. } => Self::InvalidInput("conflicting revision"),
            StorageError::InvalidTransition { .. }
            | StorageError::Closed { .. }
            | StorageError::Locked { .. }
            | StorageError::ReservationMismatch
            | StorageError::Database(_)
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

    /// Read workflow state without creating or migrating the database.
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(Duration::from_secs(2))?;
        let found = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        let supported = migrations::SCHEMA_VERSION;
        if found != supported {
            return Err(StorageError::InvalidData(
                "read-only journal schema version",
            ));
        }
        Ok(Self {
            connection,
            status: SchemaStatus::Current { version: found },
            backup: None,
        })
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

    pub fn insert_step(&mut self, step: &NewStep) -> Result<StepRecord, StorageError> {
        self.ensure_current()?;
        require_text(&step.operation_id, "operation_id")?;
        require_text(&step.step_id, "step_id")?;
        require_text(&step.action, "action")?;
        let dependencies = serde_json::to_string(&step.dependencies)
            .map_err(|_| StorageError::InvalidInput("dependencies"))?;
        let expected_refs = serde_json::to_string(&step.expected_refs)
            .map_err(|_| StorageError::InvalidInput("expected_refs"))?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(\n                SELECT 1 FROM steps WHERE operation_id = ?1 AND step_id = ?2\n             )",
            params![step.operation_id, step.step_id],
            |row| row.get(0),
        )?;
        if exists {
            return Err(StorageError::AlreadyExists {
                operation_id: format!("{}:{}", step.operation_id, step.step_id),
            });
        }
        transaction.execute(
            "INSERT INTO steps (\n                operation_id, step_id, dependencies, action, expected_refs,\n                effect_key, status, attempt, evidence, updated_at\n             ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, 'pending', 0, NULL, ?6)",
            params![
                step.operation_id,
                step.step_id,
                dependencies,
                step.action,
                expected_refs,
                step.updated_at,
            ],
        )?;
        let record = load_step(&transaction, &step.operation_id, &step.step_id)?
            .ok_or(StorageError::InvalidData("step"))?;
        transaction.commit()?;
        Ok(record)
    }

    pub fn step(
        &self,
        operation_id: &str,
        step_id: &str,
    ) -> Result<Option<StepRecord>, StorageError> {
        load_step(&self.connection, operation_id, step_id)
    }

    pub fn steps(&self, operation_id: &str) -> Result<Vec<StepRecord>, StorageError> {
        let mut statement = self.connection.prepare(
            "SELECT operation_id, step_id, dependencies, action, expected_refs,\n                    effect_key, status, attempt, evidence, updated_at\n             FROM steps WHERE operation_id = ?1 ORDER BY rowid ASC",
        )?;
        let rows = statement.query_map([operation_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, i64>(9)?,
            ))
        })?;
        let mut steps = Vec::new();
        for row in rows {
            steps.push(step_from_tuple(row?)?);
        }
        Ok(steps)
    }

    pub fn prepare_step(
        &mut self,
        preparation: &StepPreparation,
    ) -> Result<StepRecord, StorageError> {
        self.ensure_current()?;
        require_text(&preparation.operation_id, "operation_id")?;
        require_text(&preparation.step_id, "step_id")?;
        require_text(&preparation.effect_key, "effect_key")?;
        require_text(&preparation.intent, "intent")?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = transaction.execute(
            "UPDATE steps\n             SET effect_key = ?1, status = 'prepared', attempt = attempt + 1,\n                 evidence = ?2, updated_at = ?3\n             WHERE operation_id = ?4 AND step_id = ?5 AND status = 'pending'",
            params![
                preparation.effect_key,
                preparation.intent,
                preparation.updated_at,
                preparation.operation_id,
                preparation.step_id,
            ],
        )?;
        if changed != 1 {
            return Err(StorageError::InvalidInput("step status"));
        }
        let record = load_step(
            &transaction,
            &preparation.operation_id,
            &preparation.step_id,
        )?
        .ok_or(StorageError::NotFound {
            operation_id: preparation.operation_id.clone(),
        })?;
        transaction.commit()?;
        Ok(record)
    }

    pub fn finish_step(&mut self, result: &StepResultUpdate) -> Result<StepRecord, StorageError> {
        self.finish_step_with_change(result, None)
    }

    fn finish_step_with_change(
        &mut self,
        result: &StepResultUpdate,
        change: Option<&WorktreeChange>,
    ) -> Result<StepRecord, StorageError> {
        self.ensure_current()?;
        require_text(&result.operation_id, "operation_id")?;
        require_text(&result.step_id, "step_id")?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = transaction.execute(
            "UPDATE steps\n             SET status = ?1, evidence = ?2, updated_at = ?3\n             WHERE operation_id = ?4 AND step_id = ?5 AND status = 'prepared'",
            params![
                result.status.as_str(),
                result.evidence,
                result.updated_at,
                result.operation_id,
                result.step_id,
            ],
        )?;
        if changed != 1 {
            return Err(StorageError::InvalidInput("step status"));
        }
        if let Some(change) = change {
            if result.status != StepStatus::Applied {
                return Err(StorageError::InvalidInput("worktree step status"));
            }
            match change {
                WorktreeChange::Register(worktree) => {
                    let record = register_worktree_row(&transaction, worktree)?;
                    if record.last_head != worktree.last_head {
                        return Err(StorageError::WorktreeChanged {
                            worktree_id: worktree.worktree_id.clone(),
                        });
                    }
                }
                WorktreeChange::Remove(worktree) => {
                    let removed = transaction.execute(
                        "DELETE FROM worktrees
                         WHERE worktree_id = ?1 AND clone_id = ?2 AND local_path = ?3
                           AND last_head IS ?4 AND observed_at = ?5",
                        params![
                            worktree.worktree_id,
                            worktree.clone_id,
                            worktree.local_path,
                            worktree.last_head,
                            worktree.observed_at,
                        ],
                    )?;
                    if removed != 1 {
                        return Err(StorageError::WorktreeChanged {
                            worktree_id: worktree.worktree_id.clone(),
                        });
                    }
                }
            }
        }
        let record = load_step(&transaction, &result.operation_id, &result.step_id)?.ok_or(
            StorageError::NotFound {
                operation_id: result.operation_id.clone(),
            },
        )?;
        transaction.commit()?;
        Ok(record)
    }

    pub fn reopen_conflict_step(
        &mut self,
        operation_id: &str,
        step_id: &str,
        updated_at: i64,
    ) -> Result<StepRecord, StorageError> {
        self.ensure_current()?;
        require_text(operation_id, "operation_id")?;
        require_text(step_id, "step_id")?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = transaction.execute(
            "UPDATE steps
             SET status = 'pending', evidence = NULL, updated_at = ?1
             WHERE operation_id = ?2 AND step_id = ?3 AND status = 'conflict'",
            params![updated_at, operation_id, step_id],
        )?;
        if changed != 1 {
            return Err(StorageError::InvalidInput("step status"));
        }
        let record = load_step(&transaction, operation_id, step_id)?.ok_or_else(|| {
            StorageError::NotFound {
                operation_id: operation_id.to_owned(),
            }
        })?;
        transaction.commit()?;
        Ok(record)
    }

    pub fn save_operation_plan(
        &mut self,
        operation_id: &str,
        plan: &str,
    ) -> Result<(), StorageError> {
        self.ensure_current()?;
        require_text(operation_id, "operation_id")?;
        require_text(plan, "plan")?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = transaction
            .query_row(
                "SELECT plan FROM operation_plans WHERE operation_id = ?1",
                [operation_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        if let Some(existing) = existing {
            if existing != plan {
                return Err(StorageError::InvalidInput("operation plan"));
            }
            return Ok(());
        }
        transaction.execute(
            "INSERT INTO operation_plans (operation_id, plan) VALUES (?1, ?2)",
            params![operation_id, plan],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn operation_plan(&self, operation_id: &str) -> Result<Option<String>, StorageError> {
        self.ensure_current()?;
        require_text(operation_id, "operation_id")?;
        Ok(self
            .connection
            .query_row(
                "SELECT plan FROM operation_plans WHERE operation_id = ?1",
                [operation_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?)
    }

    pub fn acquire_reservation(
        &mut self,
        request: &ReservationRequest,
    ) -> Result<Reservation, StorageError> {
        self.ensure_current()?;
        require_text(&request.resource_key, "resource_key")?;
        require_text(&request.owner, "owner")?;
        if request.lease_expires_at <= request.now {
            return Err(StorageError::InvalidInput("lease_expires_at"));
        }
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = transaction
            .query_row(
                "SELECT owner, generation, lease_expires_at\n                 FROM reservations WHERE resource_key = ?1",
                [&request.resource_key],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        let generation = match existing {
            None => 1,
            Some((current_owner, generation, lease_expires_at)) => {
                if current_owner != request.owner && lease_expires_at > request.now {
                    return Err(StorageError::Locked {
                        resource_key: request.resource_key.clone(),
                        owner: current_owner,
                    });
                }
                to_u64(generation, "reservation generation")?
                    .checked_add(1)
                    .ok_or(StorageError::InvalidData("reservation generation overflow"))?
            }
        };
        transaction.execute(
            "INSERT INTO reservations (\n                resource_key, owner, generation, lease_expires_at, heartbeat_at\n             ) VALUES (?1, ?2, ?3, ?4, ?5)\n             ON CONFLICT(resource_key) DO UPDATE SET\n                owner = excluded.owner,\n                generation = excluded.generation,\n                lease_expires_at = excluded.lease_expires_at,\n                heartbeat_at = excluded.heartbeat_at",
            params![
                request.resource_key,
                request.owner,
                to_i64(generation)?,
                request.lease_expires_at,
                request.now,
            ],
        )?;
        transaction.commit()?;
        Ok(Reservation {
            resource_key: request.resource_key.clone(),
            owner: request.owner.clone(),
            generation,
            lease_expires_at: request.lease_expires_at,
            heartbeat_at: request.now,
        })
    }

    pub fn release_reservation(
        &mut self,
        resource_key: &str,
        owner: &str,
        generation: u64,
    ) -> Result<(), StorageError> {
        self.ensure_current()?;
        require_text(resource_key, "resource_key")?;
        require_text(owner, "owner")?;
        let changed = self.connection.execute(
            "DELETE FROM reservations\n             WHERE resource_key = ?1 AND owner = ?2 AND generation = ?3",
            params![resource_key, owner, to_i64(generation)?],
        )?;
        if changed != 1 {
            return Err(StorageError::ReservationMismatch);
        }
        Ok(())
    }

    pub fn register_repository(
        &mut self,
        repository: &NewRepositoryRecord,
    ) -> Result<RepositoryRecord, StorageError> {
        self.ensure_current()?;
        require_text(&repository.clone_id, "clone_id")?;
        require_text(&repository.remote_identity, "remote_identity")?;
        require_text(&repository.common_directory, "common_directory")?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = transaction
            .query_row(
                "SELECT clone_id, remote_identity, common_directory, created_at
                 FROM repositories WHERE clone_id = ?1",
                [&repository.clone_id],
                repository_tuple,
            )
            .optional()?;
        if let Some(existing) = existing {
            let existing = repository_from_tuple(existing)?;
            if existing.remote_identity != repository.remote_identity
                || existing.common_directory != repository.common_directory
            {
                return Err(StorageError::IdentityMismatch {
                    clone_id: repository.clone_id.clone(),
                });
            }
            return Ok(existing);
        }
        let occupied = transaction
            .query_row(
                "SELECT clone_id FROM repositories WHERE common_directory = ?1",
                [&repository.common_directory],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        if occupied.is_some() {
            return Err(StorageError::PathOccupied {
                local_path: repository.common_directory.clone(),
            });
        }
        transaction.execute(
            "INSERT INTO repositories (
                clone_id, remote_identity, common_directory, created_at
             ) VALUES (?1, ?2, ?3, ?4)",
            params![
                repository.clone_id,
                repository.remote_identity,
                repository.common_directory,
                repository.created_at,
            ],
        )?;
        transaction.commit()?;
        Ok(RepositoryRecord {
            clone_id: repository.clone_id.clone(),
            remote_identity: repository.remote_identity.clone(),
            common_directory: repository.common_directory.clone(),
            created_at: repository.created_at,
        })
    }

    pub fn register_local_repository(
        &mut self,
        common_directory: &str,
        created_at: i64,
    ) -> Result<RepositoryRecord, StorageError> {
        if let Some(repository) = self.repository_by_common_dir(common_directory)? {
            return Ok(repository);
        }
        let clone_id =
            self.connection
                .query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))?;
        self.register_repository(&NewRepositoryRecord {
            clone_id,
            remote_identity: "local".to_owned(),
            common_directory: common_directory.to_owned(),
            created_at,
        })
    }

    pub fn repository(&self, clone_id: &str) -> Result<Option<RepositoryRecord>, StorageError> {
        let row = self
            .connection
            .query_row(
                "SELECT clone_id, remote_identity, common_directory, created_at
                 FROM repositories WHERE clone_id = ?1",
                [clone_id],
                repository_tuple,
            )
            .optional()?;
        row.map(repository_from_tuple).transpose()
    }

    pub fn repository_by_common_dir(
        &self,
        common_directory: &str,
    ) -> Result<Option<RepositoryRecord>, StorageError> {
        let row = self
            .connection
            .query_row(
                "SELECT clone_id, remote_identity, common_directory, created_at
                 FROM repositories WHERE common_directory = ?1",
                [common_directory],
                repository_tuple,
            )
            .optional()?;
        row.map(repository_from_tuple).transpose()
    }

    pub fn register_worktree(
        &mut self,
        worktree: &NewWorktreeRecord,
    ) -> Result<WorktreeRecord, StorageError> {
        self.ensure_current()?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let record = register_worktree_row(&transaction, worktree)?;
        transaction.commit()?;
        Ok(record)
    }

    pub fn worktree(&self, worktree_id: &str) -> Result<Option<WorktreeRecord>, StorageError> {
        let row = self
            .connection
            .query_row(
                "SELECT worktree_id, clone_id, local_path, last_head, observed_at
                 FROM worktrees WHERE worktree_id = ?1",
                [worktree_id],
                worktree_tuple,
            )
            .optional()?;
        row.map(worktree_from_tuple).transpose()
    }

    pub fn worktrees(&self, clone_id: &str) -> Result<Vec<WorktreeRecord>, StorageError> {
        let mut statement = self.connection.prepare(
            "SELECT worktree_id, clone_id, local_path, last_head, observed_at
             FROM worktrees WHERE clone_id = ?1 ORDER BY worktree_id ASC",
        )?;
        let rows = statement.query_map([clone_id], worktree_tuple)?;
        let mut worktrees = Vec::new();
        for row in rows {
            worktrees.push(worktree_from_tuple(row?)?);
        }
        Ok(worktrees)
    }

    pub fn update_worktree_head(
        &mut self,
        worktree_id: &str,
        expected_head: Option<&str>,
        last_head: Option<&str>,
        observed_at: i64,
    ) -> Result<WorktreeRecord, StorageError> {
        self.ensure_current()?;
        require_text(worktree_id, "worktree_id")?;
        validate_optional_object_id(expected_head, "expected_head")?;
        validate_optional_object_id(last_head, "last_head")?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = transaction
            .query_row(
                "SELECT worktree_id, clone_id, local_path, last_head, observed_at
                 FROM worktrees WHERE worktree_id = ?1",
                [worktree_id],
                worktree_tuple,
            )
            .optional()?;
        let existing = existing
            .map(worktree_from_tuple)
            .transpose()?
            .ok_or_else(|| StorageError::RegistryMissing {
                entity: "worktree",
                id: worktree_id.to_owned(),
            })?;
        if existing.last_head.as_deref() != expected_head {
            return Err(StorageError::WorktreeChanged {
                worktree_id: worktree_id.to_owned(),
            });
        }
        transaction.execute(
            "UPDATE worktrees SET last_head = ?1, observed_at = ?2 WHERE worktree_id = ?3",
            params![last_head, observed_at, worktree_id],
        )?;
        transaction.commit()?;
        Ok(WorktreeRecord {
            last_head: last_head.map(str::to_owned),
            observed_at,
            ..existing
        })
    }

    pub fn remove_worktree(&mut self, worktree_id: &str) -> Result<(), StorageError> {
        self.ensure_current()?;
        require_text(worktree_id, "worktree_id")?;
        let changed = self.connection.execute(
            "DELETE FROM worktrees WHERE worktree_id = ?1",
            [worktree_id],
        )?;
        if changed != 1 {
            return Err(StorageError::RegistryMissing {
                entity: "worktree",
                id: worktree_id.to_owned(),
            });
        }
        Ok(())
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

impl ExecutionStore for Storage {
    fn insert_step(&mut self, step: &NewStep) -> Result<StepRecord, JournalError> {
        Storage::insert_step(self, step).map_err(JournalError::from)
    }

    fn step(&self, operation_id: &str, step_id: &str) -> Result<Option<StepRecord>, JournalError> {
        Storage::step(self, operation_id, step_id).map_err(JournalError::from)
    }

    fn steps(&self, operation_id: &str) -> Result<Vec<StepRecord>, JournalError> {
        Storage::steps(self, operation_id).map_err(JournalError::from)
    }

    fn prepare_step(&mut self, preparation: &StepPreparation) -> Result<StepRecord, JournalError> {
        Storage::prepare_step(self, preparation).map_err(JournalError::from)
    }

    fn finish_step(&mut self, result: &StepResultUpdate) -> Result<StepRecord, JournalError> {
        Storage::finish_step(self, result).map_err(JournalError::from)
    }

    fn reopen_conflict_step(
        &mut self,
        operation_id: &str,
        step_id: &str,
        updated_at: i64,
    ) -> Result<StepRecord, JournalError> {
        Storage::reopen_conflict_step(self, operation_id, step_id, updated_at)
            .map_err(JournalError::from)
    }

    fn finish_worktree_step(
        &mut self,
        result: &StepResultUpdate,
        change: &WorktreeChange,
    ) -> Result<StepRecord, JournalError> {
        self.finish_step_with_change(result, Some(change))
            .map_err(JournalError::from)
    }

    fn acquire_reservation(
        &mut self,
        request: &ReservationRequest,
    ) -> Result<Reservation, JournalError> {
        Storage::acquire_reservation(self, request).map_err(JournalError::from)
    }

    fn release_reservation(
        &mut self,
        resource_key: &str,
        owner: &str,
        generation: u64,
    ) -> Result<(), JournalError> {
        Storage::release_reservation(self, resource_key, owner, generation)
            .map_err(JournalError::from)
    }
}

impl WorktreeRegistry for Storage {
    fn register_repository(
        &mut self,
        repository: &NewRepositoryRecord,
    ) -> Result<RepositoryRecord, RegistryError> {
        Storage::register_repository(self, repository).map_err(RegistryError::from)
    }

    fn repository(&self, clone_id: &str) -> Result<Option<RepositoryRecord>, RegistryError> {
        Storage::repository(self, clone_id).map_err(RegistryError::from)
    }

    fn repository_by_common_dir(
        &self,
        common_directory: &str,
    ) -> Result<Option<RepositoryRecord>, RegistryError> {
        Storage::repository_by_common_dir(self, common_directory).map_err(RegistryError::from)
    }

    fn register_worktree(
        &mut self,
        worktree: &NewWorktreeRecord,
    ) -> Result<WorktreeRecord, RegistryError> {
        Storage::register_worktree(self, worktree).map_err(RegistryError::from)
    }

    fn worktree(&self, worktree_id: &str) -> Result<Option<WorktreeRecord>, RegistryError> {
        Storage::worktree(self, worktree_id).map_err(RegistryError::from)
    }

    fn worktrees(&self, clone_id: &str) -> Result<Vec<WorktreeRecord>, RegistryError> {
        Storage::worktrees(self, clone_id).map_err(RegistryError::from)
    }

    fn update_worktree_head(
        &mut self,
        worktree_id: &str,
        expected_head: Option<&str>,
        last_head: Option<&str>,
        observed_at: i64,
    ) -> Result<WorktreeRecord, RegistryError> {
        Storage::update_worktree_head(self, worktree_id, expected_head, last_head, observed_at)
            .map_err(RegistryError::from)
    }

    fn remove_worktree(&mut self, worktree_id: &str) -> Result<(), RegistryError> {
        Storage::remove_worktree(self, worktree_id).map_err(RegistryError::from)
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

type StepTuple = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    String,
    i64,
    Option<String>,
    i64,
);

fn load_step(
    connection: &Connection,
    operation_id: &str,
    step_id: &str,
) -> Result<Option<StepRecord>, StorageError> {
    let row = connection
        .query_row(
            "SELECT operation_id, step_id, dependencies, action, expected_refs,
                    effect_key, status, attempt, evidence, updated_at
             FROM steps WHERE operation_id = ?1 AND step_id = ?2",
            params![operation_id, step_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, i64>(9)?,
                ))
            },
        )
        .optional()?;
    row.map(step_from_tuple).transpose()
}

fn step_from_tuple(tuple: StepTuple) -> Result<StepRecord, StorageError> {
    let (
        operation_id,
        step_id,
        dependencies,
        action,
        expected_refs,
        effect_key,
        status,
        attempt,
        evidence,
        updated_at,
    ) = tuple;
    let dependencies = serde_json::from_str::<Vec<String>>(&dependencies)
        .map_err(|_| StorageError::InvalidData("step dependencies"))?;
    let expected_refs = serde_json::from_str::<BTreeMap<String, Option<String>>>(&expected_refs)
        .map_err(|_| StorageError::InvalidData("step expected refs"))?;
    let attempt = u32::try_from(attempt).map_err(|_| StorageError::InvalidData("step attempt"))?;
    Ok(StepRecord {
        operation_id,
        step_id,
        dependencies,
        action,
        expected_refs,
        effect_key,
        status: StepStatus::parse(&status).ok_or(StorageError::InvalidData("step status"))?,
        attempt,
        evidence,
        updated_at,
    })
}

type RepositoryTuple = (String, String, String, i64);

fn repository_tuple(row: &rusqlite::Row<'_>) -> rusqlite::Result<RepositoryTuple> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
}

fn repository_from_tuple(tuple: RepositoryTuple) -> Result<RepositoryRecord, StorageError> {
    let (clone_id, remote_identity, common_directory, created_at) = tuple;
    Ok(RepositoryRecord {
        clone_id,
        remote_identity,
        common_directory,
        created_at,
    })
}

type WorktreeTuple = (String, String, String, Option<String>, i64);

fn register_worktree_row(
    transaction: &Connection,
    worktree: &NewWorktreeRecord,
) -> Result<WorktreeRecord, StorageError> {
    require_text(&worktree.worktree_id, "worktree_id")?;
    require_text(&worktree.clone_id, "clone_id")?;
    require_text(&worktree.local_path, "local_path")?;
    validate_optional_object_id(worktree.last_head.as_deref(), "last_head")?;
    let repository_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM repositories WHERE clone_id = ?1)",
        [&worktree.clone_id],
        |row| row.get(0),
    )?;
    if !repository_exists {
        return Err(StorageError::RegistryMissing {
            entity: "repository",
            id: worktree.clone_id.clone(),
        });
    }
    let existing = transaction
        .query_row(
            "SELECT worktree_id, clone_id, local_path, last_head, observed_at
                 FROM worktrees WHERE worktree_id = ?1",
            [&worktree.worktree_id],
            worktree_tuple,
        )
        .optional()?;
    if let Some(existing) = existing {
        let existing = worktree_from_tuple(existing)?;
        if existing.clone_id == worktree.clone_id && existing.local_path == worktree.local_path {
            return Ok(existing);
        }
        return Err(StorageError::RegistryExists {
            entity: "worktree",
            id: worktree.worktree_id.clone(),
        });
    }
    let occupied = transaction
        .query_row(
            "SELECT worktree_id FROM worktrees WHERE local_path = ?1",
            [&worktree.local_path],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    if occupied.is_some() {
        return Err(StorageError::PathOccupied {
            local_path: worktree.local_path.clone(),
        });
    }
    transaction.execute(
        "INSERT INTO worktrees (
                worktree_id, clone_id, local_path, last_head, observed_at
             ) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            worktree.worktree_id,
            worktree.clone_id,
            worktree.local_path,
            worktree.last_head,
            worktree.observed_at,
        ],
    )?;
    Ok(WorktreeRecord {
        worktree_id: worktree.worktree_id.clone(),
        clone_id: worktree.clone_id.clone(),
        local_path: worktree.local_path.clone(),
        last_head: worktree.last_head.clone(),
        observed_at: worktree.observed_at,
    })
}

fn worktree_tuple(row: &rusqlite::Row<'_>) -> rusqlite::Result<WorktreeTuple> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
    ))
}

fn worktree_from_tuple(tuple: WorktreeTuple) -> Result<WorktreeRecord, StorageError> {
    let (worktree_id, clone_id, local_path, last_head, observed_at) = tuple;
    validate_optional_object_id(last_head.as_deref(), "last_head")?;
    Ok(WorktreeRecord {
        worktree_id,
        clone_id,
        local_path,
        last_head,
        observed_at,
    })
}

fn validate_optional_object_id(
    value: Option<&str>,
    field: &'static str,
) -> Result<(), StorageError> {
    if let Some(value) = value
        && !(matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err(StorageError::InvalidInput(field));
    }
    Ok(())
}

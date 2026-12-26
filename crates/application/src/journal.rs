//! Durable operation journal port shared by execution and recovery handlers.

use arlott_domain::operation::OperationState;
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewOperation {
    pub operation_id: String,
    pub repository_id: String,
    pub kind: String,
    pub schema_version: u32,
    pub plan_digest: String,
    pub policy_digest: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperationRecord {
    pub operation_id: String,
    pub repository_id: String,
    pub kind: String,
    pub schema_version: u32,
    pub plan_digest: String,
    pub policy_digest: String,
    pub state: OperationState,
    pub generation: u64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewEvent {
    pub operation_id: String,
    pub expected_generation: u64,
    pub step_id: Option<String>,
    pub next_state: OperationState,
    pub reason_code: String,
    pub outcome: String,
    pub occurred_at: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventRecord {
    pub operation_id: String,
    pub sequence: u64,
    pub prior_state: OperationState,
    pub next_state: OperationState,
    pub step_id: Option<String>,
    pub reason_code: String,
    pub outcome: String,
    pub occurred_at: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum JournalError {
    Conflict {
        expected: u64,
        actual: u64,
    },
    NotFound,
    AlreadyExists,
    InvalidTransition {
        from: OperationState,
        to: OperationState,
    },
    Closed,
    InvalidInput,
    Unavailable,
    Locked {
        resource_key: String,
        owner: String,
    },
    ReservationMismatch,
}

impl fmt::Display for JournalError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict { expected, actual } => write!(
                formatter,
                "journal revision conflict: expected {expected}, found {actual}"
            ),
            Self::NotFound => write!(formatter, "the operation is not in the journal"),
            Self::AlreadyExists => write!(formatter, "the operation already exists"),
            Self::InvalidTransition { from, to } => {
                write!(formatter, "cannot transition operation from {from} to {to}")
            }
            Self::Closed => write!(formatter, "the operation is already terminal"),
            Self::InvalidInput => write!(formatter, "the operation journal input is invalid"),
            Self::Unavailable => write!(formatter, "the operation journal is unavailable"),
            Self::Locked {
                resource_key,
                owner,
            } => write!(
                formatter,
                "the resource {resource_key} is already held by {owner}"
            ),
            Self::ReservationMismatch => {
                write!(
                    formatter,
                    "the reservation owner or generation no longer matches"
                )
            }
        }
    }
}

impl std::error::Error for JournalError {}

/// Persists operation revisions. `expected_generation` makes each append a
/// compare-and-swap update; a failed write must not change the stored revision.
pub trait Journal {
    fn create_operation(
        &mut self,
        operation: &NewOperation,
    ) -> Result<OperationRecord, JournalError>;

    fn operation(&self, operation_id: &str) -> Result<Option<OperationRecord>, JournalError>;

    fn append_event(&mut self, event: &NewEvent) -> Result<EventRecord, JournalError>;

    fn events(&self, operation_id: &str) -> Result<Vec<EventRecord>, JournalError>;
}

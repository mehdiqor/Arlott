//! Repository and worktree registry shared by local handlers and storage adapters.

use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewRepositoryRecord {
    pub clone_id: String,
    pub remote_identity: String,
    pub common_directory: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepositoryRecord {
    pub clone_id: String,
    pub remote_identity: String,
    pub common_directory: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewWorktreeRecord {
    pub worktree_id: String,
    pub clone_id: String,
    pub local_path: String,
    pub last_head: Option<String>,
    pub observed_at: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorktreeRecord {
    pub worktree_id: String,
    pub clone_id: String,
    pub local_path: String,
    pub last_head: Option<String>,
    pub observed_at: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RegistryError {
    InvalidInput(&'static str),
    Exists { entity: &'static str, id: String },
    NotFound { entity: &'static str, id: String },
    IdentityMismatch { clone_id: String },
    PathOccupied { local_path: String },
    WorktreeChanged { worktree_id: String },
    Unavailable,
}

impl fmt::Display for RegistryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(field) => write!(formatter, "invalid registry input: {field}"),
            Self::Exists { entity, id } => write!(formatter, "the {entity} already exists: {id}"),
            Self::NotFound { entity, id } => write!(formatter, "the {entity} was not found: {id}"),
            Self::IdentityMismatch { clone_id } => write!(
                formatter,
                "the clone {clone_id} does not match the registered repository identity"
            ),
            Self::PathOccupied { local_path } => {
                write!(formatter, "the path is already registered: {local_path}")
            }
            Self::WorktreeChanged { worktree_id } => write!(
                formatter,
                "the worktree record no longer matches the expected observation: {worktree_id}"
            ),
            Self::Unavailable => formatter.write_str("the worktree registry is unavailable"),
        }
    }
}

impl std::error::Error for RegistryError {}

/// Durable mapping from resolved Git common directories and worktrees to stable IDs.
pub trait WorktreeRegistry {
    fn register_repository(
        &mut self,
        repository: &NewRepositoryRecord,
    ) -> Result<RepositoryRecord, RegistryError>;

    fn repository(&self, clone_id: &str) -> Result<Option<RepositoryRecord>, RegistryError>;

    fn repository_by_common_dir(
        &self,
        common_directory: &str,
    ) -> Result<Option<RepositoryRecord>, RegistryError>;

    fn register_worktree(
        &mut self,
        worktree: &NewWorktreeRecord,
    ) -> Result<WorktreeRecord, RegistryError>;

    fn worktree(&self, worktree_id: &str) -> Result<Option<WorktreeRecord>, RegistryError>;

    fn worktrees(&self, clone_id: &str) -> Result<Vec<WorktreeRecord>, RegistryError>;

    fn update_worktree_head(
        &mut self,
        worktree_id: &str,
        expected_head: Option<&str>,
        last_head: Option<&str>,
        observed_at: i64,
    ) -> Result<WorktreeRecord, RegistryError>;

    fn remove_worktree(&mut self, worktree_id: &str) -> Result<(), RegistryError>;
}

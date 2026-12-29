//! Repository and worktree registry shared by local handlers and storage adapters.

use crate::{
    execution::{ExecutionError, ExecutionPlan, ExecutionStep, digest_fields},
    workflow::{Effect, Plan},
};
use arlott_domain::workflow::Step;
use std::{collections::BTreeMap, fmt};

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

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorktreeRecord {
    pub worktree_id: String,
    pub clone_id: String,
    pub local_path: String,
    pub last_head: Option<String>,
    pub observed_at: i64,
}

/// The registry change committed with the applied execution step.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorktreeChange {
    Register(NewWorktreeRecord),
    Remove(WorktreeRecord),
}

/// Combine the guarded create/checkout route into one Git worktree effect.
pub fn plan_open(
    route: &Plan,
    repository: &str,
    root: &str,
    path: &str,
    minimum_free_bytes: u64,
    attempt: Option<&str>,
) -> Result<ExecutionPlan, ExecutionError> {
    let [create, checkout] = route.steps.as_slice() else {
        return Err(ExecutionError::InvalidPlan(
            "expected a branch creation and checkout route",
        ));
    };
    if create.effect != Effect::Builtin(Step::CreateBranch)
        || checkout.effect != Effect::Builtin(Step::CheckoutBranch)
        || create.branch != route.target
        || checkout.branch != route.target
        || route.merge.is_some()
        || route.remote.is_some()
    {
        return Err(ExecutionError::InvalidPlan(
            "expected a local branch creation and checkout route",
        ));
    }
    let source = route
        .worktree
        .to_str()
        .ok_or(ExecutionError::InvalidPlan("worktree path is not UTF-8"))?;
    let expected_refs = route
        .expected_refs
        .iter()
        .map(|reference| {
            (
                reference.branch.clone(),
                reference.current.as_ref().map(|id| id.as_str().to_owned()),
            )
        })
        .collect();
    worktree_plan(
        repository,
        &route.action,
        &route.target,
        path,
        &route.policy_digest,
        expected_refs,
        vec![
            root.to_owned(),
            source.to_owned(),
            minimum_free_bytes.to_string(),
        ],
        "open-worktree",
        attempt,
    )
}

/// Bind cleanup to the durable record and its last tracked tip.
pub fn plan_remove(
    repository: &str,
    policy_digest: &str,
    record: &WorktreeRecord,
    attempt: Option<&str>,
) -> Result<ExecutionPlan, ExecutionError> {
    worktree_plan(
        repository,
        "worktree.cleanup",
        &record.worktree_id,
        &record.local_path,
        policy_digest,
        BTreeMap::new(),
        vec![
            record.clone_id.clone(),
            record.observed_at.to_string(),
            record.last_head.clone().unwrap_or_default(),
        ],
        "remove-worktree",
        attempt,
    )
}

#[allow(clippy::too_many_arguments)]
fn worktree_plan(
    repository: &str,
    action: &str,
    target: &str,
    path: &str,
    policy_digest: &str,
    expected_refs: BTreeMap<String, Option<String>>,
    guards: Vec<String>,
    effect: &str,
    attempt: Option<&str>,
) -> Result<ExecutionPlan, ExecutionError> {
    let mut resources = vec![
        format!("repository:{repository}"),
        format!("worktree:{path}"),
    ];
    resources.extend(
        expected_refs
            .keys()
            .map(|branch| format!("ref:{repository}:{branch}")),
    );
    let step = ExecutionStep {
        id: effect.to_owned(),
        effect: effect.to_owned(),
        branch: target.to_owned(),
        depends_on: Vec::new(),
        guards: guards.iter().map(|guard| digest_fields([guard])).collect(),
        resources,
        strategy: None,
        protected_target: false,
    };
    let mut plan = ExecutionPlan::new(
        "worktree-preview",
        repository,
        action,
        target,
        path,
        policy_digest,
        expected_refs,
        vec![step],
    )?;
    let mut fields = vec![
        "arlott-worktree-operation-v1",
        repository,
        &plan.plan_digest,
    ];
    fields.extend(attempt);
    let operation = digest_fields(fields);
    plan.binding_digest = match attempt {
        Some(attempt) => format!("{attempt}.{operation}"),
        None => operation.clone(),
    };
    plan.operation_id = operation;
    Ok(plan)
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

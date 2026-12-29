//! Preview, consent binding and reconciliation for local execution effects.

use crate::journal::{EventRecord, Journal, JournalError, NewEvent, NewOperation, OperationRecord};
use crate::workflow::{self, Effect};
use crate::worktree::WorktreeChange;
use arlott_domain::execution::ExecutionMode;
use arlott_domain::operation::OperationState;
use arlott_domain::workflow::Step as WorkflowStep;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};

const OPERATION_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewStep {
    pub operation_id: String,
    pub step_id: String,
    pub dependencies: Vec<String>,
    pub action: String,
    pub expected_refs: BTreeMap<String, Option<String>>,
    pub updated_at: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StepStatus {
    Pending,
    Prepared,
    Applied,
    Conflict,
    Failed,
}

impl StepStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Prepared => "prepared",
            Self::Applied => "applied",
            Self::Conflict => "conflict",
            Self::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "prepared" => Some(Self::Prepared),
            "applied" => Some(Self::Applied),
            "conflict" => Some(Self::Conflict),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StepRecord {
    pub operation_id: String,
    pub step_id: String,
    pub dependencies: Vec<String>,
    pub action: String,
    pub expected_refs: BTreeMap<String, Option<String>>,
    pub effect_key: Option<String>,
    pub status: StepStatus,
    pub attempt: u32,
    pub evidence: Option<String>,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StepPreparation {
    pub operation_id: String,
    pub step_id: String,
    pub effect_key: String,
    pub intent: String,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StepResultUpdate {
    pub operation_id: String,
    pub step_id: String,
    pub status: StepStatus,
    pub evidence: String,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReservationRequest {
    pub resource_key: String,
    pub owner: String,
    pub now: i64,
    pub lease_expires_at: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reservation {
    pub resource_key: String,
    pub owner: String,
    pub generation: u64,
    pub lease_expires_at: i64,
    pub heartbeat_at: i64,
}

pub trait ExecutionStore: Journal {
    fn insert_step(&mut self, step: &NewStep) -> Result<StepRecord, JournalError>;
    fn step(&self, operation_id: &str, step_id: &str) -> Result<Option<StepRecord>, JournalError>;
    fn steps(&self, operation_id: &str) -> Result<Vec<StepRecord>, JournalError>;
    fn prepare_step(&mut self, preparation: &StepPreparation) -> Result<StepRecord, JournalError>;
    fn finish_step(&mut self, result: &StepResultUpdate) -> Result<StepRecord, JournalError>;
    fn reopen_conflict_step(
        &mut self,
        _operation_id: &str,
        _step_id: &str,
        _updated_at: i64,
    ) -> Result<StepRecord, JournalError> {
        Err(JournalError::Unavailable)
    }
    fn finish_worktree_step(
        &mut self,
        _result: &StepResultUpdate,
        _change: &WorktreeChange,
    ) -> Result<StepRecord, JournalError> {
        Err(JournalError::Unavailable)
    }
    fn acquire_reservation(
        &mut self,
        request: &ReservationRequest,
    ) -> Result<Reservation, JournalError>;
    fn release_reservation(
        &mut self,
        resource_key: &str,
        owner: &str,
        generation: u64,
    ) -> Result<(), JournalError>;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ExecutionStep {
    pub id: String,
    pub effect: String,
    pub branch: String,
    pub depends_on: Vec<String>,
    pub guards: Vec<String>,
    pub resources: Vec<String>,
    pub strategy: Option<String>,
    pub protected_target: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ExecutionPlan {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index_digest: Option<String>,
    pub operation_id: String,
    pub repository_id: String,
    pub action: String,
    pub source: String,
    pub target: String,
    pub worktree: String,
    pub policy_digest: String,
    pub plan_digest: String,
    pub binding_digest: String,
    pub expected_refs: BTreeMap<String, Option<String>>,
    pub steps: Vec<ExecutionStep>,
    pub strategy: Option<String>,
    pub protected_targets: Vec<String>,
    pub message: Option<String>,
}

impl ExecutionPlan {
    /// Include the observed index before binding a workflow attempt.
    pub fn pin_index(&mut self, digest: String) {
        self.plan_digest = digest_fields(["arlott-index-v1", &self.plan_digest, &digest]);
        self.index_digest = Some(digest);
    }

    pub fn from_workflow(
        operation_id: &str,
        repository_id: &str,
        plan: &workflow::Plan,
    ) -> Result<Self, ExecutionError> {
        Self::from_workflow_details(operation_id, repository_id, plan, None)
    }

    pub fn from_workflow_details(
        operation_id: &str,
        repository_id: &str,
        plan: &workflow::Plan,
        message: Option<&str>,
    ) -> Result<Self, ExecutionError> {
        let worktree = plan.worktree.to_string_lossy().into_owned();
        let expected_refs = plan
            .expected_refs
            .iter()
            .map(|expected| {
                (
                    expected.branch.clone(),
                    expected.current.as_ref().map(|id| id.as_str().to_owned()),
                )
            })
            .collect();
        let steps = plan
            .steps
            .iter()
            .map(|step| ExecutionStep {
                id: step.id.clone(),
                effect: step.effect.name().to_owned(),
                branch: step.branch.clone(),
                depends_on: step.depends_on.iter().cloned().collect(),
                guards: step
                    .guards
                    .iter()
                    .map(|guard| guard.name().to_owned())
                    .collect(),
                resources: workflow_resources(
                    step.effect,
                    &step.branch,
                    &worktree,
                    plan.remote.as_deref(),
                    (!plan.source.is_empty()).then_some(plan.source.as_str()),
                ),
                strategy: step.strategy.map(|strategy| strategy.name().to_owned()),
                protected_target: plan.protected_targets.contains(&step.branch),
            })
            .collect();
        Self::build(
            operation_id,
            repository_id,
            &plan.action,
            &plan.source,
            &plan.target,
            &worktree,
            &plan.policy_digest,
            expected_refs,
            steps,
            plan.merge
                .as_ref()
                .map(|merge| merge.strategy.name().to_owned()),
            plan.protected_targets.clone(),
            message.map(str::to_owned),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        operation_id: &str,
        repository_id: &str,
        action: &str,
        target: &str,
        worktree: &str,
        policy_digest: &str,
        expected_refs: BTreeMap<String, Option<String>>,
        steps: Vec<ExecutionStep>,
    ) -> Result<Self, ExecutionError> {
        Self::build(
            operation_id,
            repository_id,
            action,
            "",
            target,
            worktree,
            policy_digest,
            expected_refs,
            steps,
            None,
            Vec::new(),
            None,
        )
    }

    /// Build a plan for a local desktop action whose payload is bound in `message`.
    #[allow(clippy::too_many_arguments)]
    pub fn for_local_action(
        operation_id: &str,
        repository_id: &str,
        action: &str,
        target: &str,
        worktree: &str,
        policy_digest: &str,
        expected_refs: BTreeMap<String, Option<String>>,
        steps: Vec<ExecutionStep>,
        message: &str,
    ) -> Result<Self, ExecutionError> {
        Self::build(
            operation_id,
            repository_id,
            action,
            "",
            target,
            worktree,
            policy_digest,
            expected_refs,
            steps,
            None,
            Vec::new(),
            Some(message.to_owned()),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        operation_id: &str,
        repository_id: &str,
        action: &str,
        source: &str,
        target: &str,
        worktree: &str,
        policy_digest: &str,
        expected_refs: BTreeMap<String, Option<String>>,
        steps: Vec<ExecutionStep>,
        strategy: Option<String>,
        protected_targets: Vec<String>,
        message: Option<String>,
    ) -> Result<Self, ExecutionError> {
        require_text(operation_id, "operation_id")?;
        require_text(repository_id, "repository_id")?;
        require_text(action, "action")?;
        require_text(target, "target")?;
        require_text(worktree, "worktree")?;
        require_text(policy_digest, "policy_digest")?;
        if steps.is_empty() {
            return Err(ExecutionError::InvalidPlan("at least one step is required"));
        }
        let mut seen = BTreeSet::new();
        let mut normalized = Vec::with_capacity(steps.len());
        for step in steps {
            require_text(&step.id, "step_id")?;
            require_text(&step.effect, "step effect")?;
            if !seen.insert(step.id.clone()) {
                return Err(ExecutionError::InvalidPlan(
                    "step identifiers must be unique",
                ));
            }
            if step
                .depends_on
                .iter()
                .any(|dependency| dependency == &step.id || !seen.contains(dependency))
            {
                return Err(ExecutionError::InvalidPlan(
                    "step dependencies must name earlier steps",
                ));
            }
            let mut resources = step.resources;
            resources.sort();
            resources.dedup();
            normalized.push(ExecutionStep { resources, ..step });
        }
        let mut fields = vec![
            "arlott-plan-v1".to_owned(),
            action.to_owned(),
            source.to_owned(),
            target.to_owned(),
            worktree.to_owned(),
            policy_digest.to_owned(),
        ];
        fields.extend(message.iter().map(|message| format!("message:{message}")));
        for branch in &protected_targets {
            fields.push(format!("protected:{branch}"));
        }
        if let Some(strategy) = &strategy {
            fields.push(format!("merge-strategy:{strategy}"));
        }
        for (branch, current) in &expected_refs {
            fields.push("ref".to_owned());
            fields.push(branch.clone());
            fields.push(match current {
                Some(current) => format!("present:{current}"),
                None => "absent".to_owned(),
            });
        }
        for step in &normalized {
            fields.push("step".to_owned());
            fields.push(step.id.clone());
            fields.push(step.effect.clone());
            fields.push(step.branch.clone());
            fields.push(format!("dependencies:{}", step.depends_on.join(",")));
            fields.push(format!("guards:{}", step.guards.join(",")));
            fields.push(format!("resources:{}", step.resources.join(",")));
            fields.push(format!(
                "strategy:{}",
                step.strategy.as_deref().unwrap_or("none")
            ));
            fields.push(format!(
                "protected-target:{}",
                if step.protected_target {
                    "true"
                } else {
                    "false"
                }
            ));
        }
        let plan_digest = digest_fields(&fields);
        let binding_digest = digest_fields([
            "arlott-binding-v1",
            operation_id,
            repository_id,
            plan_digest.as_str(),
            policy_digest,
            worktree,
            target,
        ]);
        Ok(Self {
            operation_id: operation_id.to_owned(),
            repository_id: repository_id.to_owned(),
            action: action.to_owned(),
            source: source.to_owned(),
            target: target.to_owned(),
            worktree: worktree.to_owned(),
            policy_digest: policy_digest.to_owned(),
            plan_digest,
            index_digest: None,
            binding_digest,
            expected_refs,
            steps: normalized,
            strategy,
            protected_targets,
            message,
        })
    }

    pub fn effect_key(&self, step: &ExecutionStep) -> String {
        let expected = self
            .expected_refs
            .get(&step.branch)
            .and_then(Option::as_deref)
            .unwrap_or("absent");
        digest_fields([
            "arlott-effect-v1",
            self.operation_id.as_str(),
            self.repository_id.as_str(),
            step.id.as_str(),
            step.effect.as_str(),
            step.branch.as_str(),
            expected,
            step.strategy.as_deref().unwrap_or("none"),
            if step.protected_target {
                "protected"
            } else {
                "unprotected"
            },
            self.source.as_str(),
            self.message.as_deref().unwrap_or(""),
        ])
    }
}

/// Derive a fresh operation attempt while retaining exact approval replay.
pub fn bind_operation_attempt(
    plan: &mut ExecutionPlan,
    repository_id: &str,
    attempt: Option<&str>,
) -> Result<(), ExecutionError> {
    require_text(repository_id, "repository_id")?;
    let operation = match attempt {
        Some(attempt) => digest_fields([
            "arlott-workflow-operation-v1",
            repository_id,
            plan.plan_digest.as_str(),
            attempt,
        ]),
        None => digest_fields([
            "arlott-workflow-operation-v1",
            repository_id,
            plan.plan_digest.as_str(),
        ]),
    };
    plan.operation_id = operation.clone();
    plan.binding_digest = match attempt {
        Some(attempt) => format!("{attempt}.{operation}"),
        None => operation,
    };
    Ok(())
}

fn workflow_resources(
    effect: Effect,
    branch: &str,
    worktree: &str,
    remote: Option<&str>,
    source: Option<&str>,
) -> Vec<String> {
    let mut resources = vec![format!("ref:{branch}")];
    if let Some(source) = source
        && matches!(
            effect,
            Effect::Builtin(WorkflowStep::Merge | WorkflowStep::BackMerge) | Effect::Sync
        )
    {
        resources.push(format!("ref:{source}"));
    }
    if matches!(
        effect,
        Effect::Sync
            | Effect::Builtin(
                WorkflowStep::CheckoutBranch
                    | WorkflowStep::Commit
                    | WorkflowStep::Merge
                    | WorkflowStep::BackMerge
                    | WorkflowStep::CherryPick
            )
    ) {
        resources.push(format!("worktree:{worktree}"));
    }
    if let Some(remote) = remote
        && matches!(
            effect,
            Effect::Builtin(
                WorkflowStep::Push
                    | WorkflowStep::OpenReview
                    | WorkflowStep::VerifyReview
                    | WorkflowStep::Merge
            )
        )
    {
        resources.push(format!("remote:{remote}"));
    }
    resources.sort();
    resources.dedup();
    resources
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PreviewStep {
    pub id: String,
    pub effect: String,
    pub branch: String,
    pub depends_on: Vec<String>,
    pub guards: Vec<String>,
    pub resources: Vec<String>,
    pub strategy: Option<String>,
    pub protected_target: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanPreview {
    pub operation_id: String,
    pub action: String,
    pub target: String,
    pub plan_digest: String,
    pub binding_digest: String,
    pub steps: Vec<PreviewStep>,
}

pub fn preview(plan: &ExecutionPlan) -> PlanPreview {
    PlanPreview {
        operation_id: plan.operation_id.clone(),
        action: plan.action.clone(),
        target: plan.target.clone(),
        plan_digest: plan.plan_digest.clone(),
        binding_digest: plan.binding_digest.clone(),
        steps: plan
            .steps
            .iter()
            .map(|step| PreviewStep {
                id: step.id.clone(),
                effect: step.effect.clone(),
                branch: step.branch.clone(),
                depends_on: step.depends_on.clone(),
                guards: step.guards.clone(),
                resources: step.resources.clone(),
                strategy: step.strategy.clone(),
                protected_target: step.protected_target,
            })
            .collect(),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanConsent {
    pub binding_digest: String,
}

impl PlanConsent {
    pub fn for_plan(plan: &ExecutionPlan) -> Self {
        Self {
            binding_digest: plan.binding_digest.clone(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StepConsent {
    pub binding_digest: String,
    pub step_id: String,
}

impl StepConsent {
    pub fn for_step(plan: &ExecutionPlan, step_id: &str) -> Self {
        Self {
            binding_digest: plan.binding_digest.clone(),
            step_id: step_id.to_owned(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AutomatedGrant {
    pub grant_id: String,
    pub operation_id: String,
    pub target: String,
    pub plan_digest: String,
    pub policy_digest: String,
}

impl AutomatedGrant {
    pub fn for_plan(grant_id: &str, plan: &ExecutionPlan) -> Self {
        Self {
            grant_id: grant_id.to_owned(),
            operation_id: plan.operation_id.clone(),
            target: plan.target.clone(),
            plan_digest: plan.plan_digest.clone(),
            policy_digest: plan.policy_digest.clone(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Approval {
    Plan(PlanConsent),
    Step(StepConsent),
    Automated(AutomatedGrant),
}

#[derive(Clone, Debug)]
pub struct RunOptions {
    pub mode: ExecutionMode,
    pub owner: String,
    pub now: i64,
    pub lease_expires_at: i64,
    pub approval: Option<Approval>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExecutionOutcome {
    NeedsApproval {
        operation_id: String,
        binding_digest: String,
        step_id: Option<String>,
        generation: u64,
    },
    Completed {
        operation_id: String,
        generation: u64,
    },
    Cancelled {
        operation_id: String,
        generation: Option<u64>,
    },
}

#[derive(Debug, Eq, PartialEq)]
pub enum ExecutionError {
    Store(JournalError),
    Effect { step_id: String, error: EffectError },
    Conflict { step_id: String, evidence: String },
    StepFailed { step_id: String, evidence: String },
    Locked { resource_key: String, owner: String },
    PlanChanged,
    InvalidPlan(&'static str),
    InvalidInput(&'static str),
    MissingAuthorization,
    InvalidAuthorization,
    InvalidJournal(&'static str),
}

impl fmt::Display for ExecutionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => error.fmt(formatter),
            Self::Effect { step_id, error } => {
                write!(formatter, "effect for step {step_id} failed: {error}")
            }
            Self::Conflict { step_id, evidence } => {
                write!(formatter, "effect for step {step_id} conflicts: {evidence}")
            }
            Self::StepFailed { step_id, evidence } => {
                write!(formatter, "step {step_id} previously failed: {evidence}")
            }
            Self::Locked {
                resource_key,
                owner,
            } => write!(
                formatter,
                "the resource {resource_key} is already held by {owner}"
            ),
            Self::PlanChanged => formatter.write_str("the stored plan no longer matches"),
            Self::InvalidPlan(message) => write!(formatter, "invalid execution plan: {message}"),
            Self::InvalidInput(message) => write!(formatter, "invalid run options: {message}"),
            Self::MissingAuthorization => formatter.write_str("authorization is required"),
            Self::InvalidAuthorization => {
                formatter.write_str("authorization is not valid for this mode")
            }
            Self::InvalidJournal(message) => write!(formatter, "invalid journal data: {message}"),
        }
    }
}

impl std::error::Error for ExecutionError {}

impl From<JournalError> for ExecutionError {
    fn from(error: JournalError) -> Self {
        Self::Store(error)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EffectDraft {
    pub target: String,
    pub expected_before: Option<String>,
    pub intended_after: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EffectIntent {
    pub operation_id: String,
    pub step_id: String,
    pub effect_key: String,
    pub action: String,
    pub target: String,
    pub expected_before: Option<String>,
    pub intended_after: Option<String>,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub strategy: Option<String>,
    #[serde(default)]
    pub protected_target: bool,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EffectObservation {
    Absent,
    Applied { evidence: String },
    Conflict { evidence: String },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectError {
    Cancelled,
    Conflict,
    Unavailable,
    Unconfirmed,
    Failed,
}

impl fmt::Display for EffectError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Cancelled => "the effect was cancelled",
            Self::Conflict => "the observed state conflicts with the intent",
            Self::Unavailable => "the effect adapter is unavailable",
            Self::Unconfirmed => {
                "the write outcome is unconfirmed; retry the same approval to reconcile it"
            }
            Self::Failed => "the effect failed",
        })
    }
}

pub trait LocalEffects {
    fn prepare(
        &mut self,
        plan: &ExecutionPlan,
        step: &ExecutionStep,
    ) -> Result<EffectDraft, EffectError>;
    fn observe(&mut self, intent: &EffectIntent) -> Result<EffectObservation, EffectError>;
    fn apply(&mut self, intent: &EffectIntent) -> Result<String, EffectError>;
    fn worktree_change(&self, _intent: &EffectIntent) -> Option<WorktreeChange> {
        None
    }
}

pub trait Cancellation {
    fn is_cancelled(&self) -> bool;
}

impl Cancellation for () {
    fn is_cancelled(&self) -> bool {
        false
    }
}

impl Cancellation for AtomicBool {
    fn is_cancelled(&self) -> bool {
        self.load(Ordering::SeqCst)
    }
}

enum StepOutcome {
    Continue,
    Cancelled { generation: u64 },
}

pub fn execute<S: ExecutionStore, E: LocalEffects, C: Cancellation + ?Sized>(
    store: &mut S,
    effects: &mut E,
    plan: &ExecutionPlan,
    options: &RunOptions,
    cancellation: &C,
) -> Result<ExecutionOutcome, ExecutionError> {
    validate_options(options)?;
    let existing = store.operation(&plan.operation_id)?;
    if let Some(operation) = &existing {
        verify_operation(operation, plan)?;
        if operation.state == OperationState::Completed {
            return Ok(ExecutionOutcome::Completed {
                operation_id: operation.operation_id.clone(),
                generation: operation.generation,
            });
        }
        if operation.state == OperationState::Aborted {
            return Ok(ExecutionOutcome::Cancelled {
                operation_id: operation.operation_id.clone(),
                generation: Some(operation.generation),
            });
        }
    }
    if cancellation.is_cancelled() {
        if let Some(operation) = existing {
            let generation = append_transition(
                store,
                &operation.operation_id,
                operation.generation,
                OperationState::Aborted,
                "cancelled",
                None,
                options.now,
            )?;
            return Ok(ExecutionOutcome::Cancelled {
                operation_id: operation.operation_id,
                generation: Some(generation),
            });
        }
        return Ok(ExecutionOutcome::Cancelled {
            operation_id: plan.operation_id.clone(),
            generation: None,
        });
    }
    let operation = match existing {
        Some(operation) => operation,
        None => store.create_operation(&NewOperation {
            operation_id: plan.operation_id.clone(),
            repository_id: plan.repository_id.clone(),
            kind: plan.action.clone(),
            schema_version: OPERATION_SCHEMA_VERSION,
            plan_digest: plan.plan_digest.clone(),
            policy_digest: plan.policy_digest.clone(),
            created_at: options.now,
            updated_at: options.now,
        })?,
    };
    let mut state = operation.state;
    let mut generation = operation.generation;
    ensure_steps(store, plan, options.now)?;

    let mut first_pending = None;
    for step in &plan.steps {
        let record = store.step(&plan.operation_id, &step.id)?;
        if record.is_none_or(|record| record.status != StepStatus::Applied) {
            first_pending = Some(step.clone());
            break;
        }
    }

    if options.mode == ExecutionMode::Automated
        && !automated_authorized(options.approval.as_ref(), plan)?
    {
        match state {
            OperationState::Created => {
                generation = append_transition(
                    store,
                    &plan.operation_id,
                    generation,
                    OperationState::Validating,
                    "validate",
                    None,
                    options.now,
                )?;
                append_transition(
                    store,
                    &plan.operation_id,
                    generation,
                    OperationState::Failed,
                    "missing-authorization",
                    None,
                    options.now,
                )?;
            }
            OperationState::Failed => {}
            _ => {
                append_transition(
                    store,
                    &plan.operation_id,
                    generation,
                    OperationState::Failed,
                    "missing-authorization",
                    None,
                    options.now,
                )?;
            }
        }
        return Err(ExecutionError::MissingAuthorization);
    }

    if let Some(step) = &first_pending {
        let record = store
            .step(&plan.operation_id, &step.id)?
            .ok_or(ExecutionError::InvalidJournal("planned step is missing"))?;
        match record.status {
            StepStatus::Conflict => {
                if matches!(state, OperationState::Validating | OperationState::Running) {
                    append_transition(
                        store,
                        &plan.operation_id,
                        generation,
                        OperationState::ConflictDetected,
                        "effect-conflict",
                        Some(&step.id),
                        options.now,
                    )?;
                }
                return Err(ExecutionError::Conflict {
                    step_id: step.id.clone(),
                    evidence: record.evidence.unwrap_or_default(),
                });
            }
            StepStatus::Failed => {
                if matches!(state, OperationState::Validating | OperationState::Running) {
                    append_transition(
                        store,
                        &plan.operation_id,
                        generation,
                        OperationState::Failed,
                        "step-failed",
                        Some(&step.id),
                        options.now,
                    )?;
                }
                return Err(ExecutionError::StepFailed {
                    step_id: step.id.clone(),
                    evidence: record.evidence.unwrap_or_default(),
                });
            }
            StepStatus::Pending | StepStatus::Prepared | StepStatus::Applied => {}
        }
    }

    let waiting = match options.mode {
        ExecutionMode::Safe => !plan_authorized(options.approval.as_ref(), plan)?,
        ExecutionMode::Interactive => match &first_pending {
            Some(step) => !step_authorized(options.approval.as_ref(), plan, &step.id)?,
            None => false,
        },
        ExecutionMode::Automated => false,
    };
    if waiting {
        let step_id = match options.mode {
            ExecutionMode::Interactive => first_pending.as_ref().map(|step| step.id.clone()),
            _ => None,
        };
        if state == OperationState::WaitingForApproval {
            return Ok(ExecutionOutcome::NeedsApproval {
                operation_id: plan.operation_id.clone(),
                binding_digest: plan.binding_digest.clone(),
                step_id,
                generation,
            });
        }
        let (_, generation) = drive_to_waiting(
            store,
            plan,
            state,
            generation,
            options.now,
            step_id.as_deref(),
        )?;
        return Ok(ExecutionOutcome::NeedsApproval {
            operation_id: plan.operation_id.clone(),
            binding_digest: plan.binding_digest.clone(),
            step_id,
            generation,
        });
    }

    (state, generation) = drive_to_running(store, plan, state, generation, options.now)?;

    for step in &plan.steps {
        let record = store
            .step(&plan.operation_id, &step.id)?
            .ok_or(ExecutionError::InvalidJournal("planned step is missing"))?;
        match record.status {
            StepStatus::Applied => continue,
            StepStatus::Conflict => {
                if state == OperationState::Running {
                    append_transition(
                        store,
                        &plan.operation_id,
                        generation,
                        OperationState::ConflictDetected,
                        "effect-conflict",
                        Some(&step.id),
                        options.now,
                    )?;
                }
                return Err(ExecutionError::Conflict {
                    step_id: step.id.clone(),
                    evidence: record.evidence.unwrap_or_default(),
                });
            }
            StepStatus::Failed => {
                return Err(ExecutionError::StepFailed {
                    step_id: step.id.clone(),
                    evidence: record.evidence.unwrap_or_default(),
                });
            }
            StepStatus::Pending | StepStatus::Prepared => {}
        }
        if cancellation.is_cancelled() {
            generation = append_transition(
                store,
                &plan.operation_id,
                generation,
                OperationState::Aborted,
                "cancelled",
                Some(&step.id),
                options.now,
            )?;
            return Ok(ExecutionOutcome::Cancelled {
                operation_id: plan.operation_id.clone(),
                generation: Some(generation),
            });
        }
        if options.mode == ExecutionMode::Interactive
            && !step_authorized(options.approval.as_ref(), plan, &step.id)?
        {
            let (_, generation) =
                drive_to_waiting(store, plan, state, generation, options.now, Some(&step.id))?;
            return Ok(ExecutionOutcome::NeedsApproval {
                operation_id: plan.operation_id.clone(),
                binding_digest: plan.binding_digest.clone(),
                step_id: Some(step.id.clone()),
                generation,
            });
        }
        let acquired = acquire_reservations(store, step, options)?;
        let outcome = run_step(
            store,
            effects,
            plan,
            step,
            &record,
            options,
            cancellation,
            &mut state,
            &mut generation,
        );
        let released = release_reservations(store, &acquired);
        let outcome = outcome?;
        released?;
        match outcome {
            StepOutcome::Continue => {}
            StepOutcome::Cancelled { generation } => {
                return Ok(ExecutionOutcome::Cancelled {
                    operation_id: plan.operation_id.clone(),
                    generation: Some(generation),
                });
            }
        }
    }

    generation = append_transition(
        store,
        &plan.operation_id,
        generation,
        OperationState::Completed,
        "completed",
        None,
        options.now,
    )?;
    Ok(ExecutionOutcome::Completed {
        operation_id: plan.operation_id.clone(),
        generation,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_step<S: ExecutionStore, E: LocalEffects, C: Cancellation + ?Sized>(
    store: &mut S,
    effects: &mut E,
    plan: &ExecutionPlan,
    step: &ExecutionStep,
    record: &StepRecord,
    options: &RunOptions,
    cancellation: &C,
    state: &mut OperationState,
    generation: &mut u64,
) -> Result<StepOutcome, ExecutionError> {
    let effect_key = plan.effect_key(step);
    let intent = match record.status {
        StepStatus::Pending => {
            let draft = effects
                .prepare(plan, step)
                .map_err(|error| ExecutionError::Effect {
                    step_id: step.id.clone(),
                    error,
                })?;
            require_text(&draft.target, "effect target")?;
            let intent = EffectIntent {
                operation_id: plan.operation_id.clone(),
                step_id: step.id.clone(),
                effect_key: effect_key.clone(),
                action: step.effect.clone(),
                target: draft.target,
                expected_before: draft.expected_before,
                intended_after: draft.intended_after,
                source: plan.source.clone(),
                strategy: step.strategy.clone(),
                protected_target: step.protected_target,
                message: plan.message.clone(),
            };
            let intent_json = serde_json::to_string(&intent)
                .map_err(|_| ExecutionError::InvalidJournal("cannot encode effect intent"))?;
            store.prepare_step(&StepPreparation {
                operation_id: plan.operation_id.clone(),
                step_id: step.id.clone(),
                effect_key,
                intent: intent_json,
                updated_at: options.now,
            })?;
            intent
        }
        StepStatus::Prepared => {
            let evidence = record
                .evidence
                .as_deref()
                .ok_or(ExecutionError::InvalidJournal(
                    "prepared step has no intent",
                ))?;
            let intent: EffectIntent = serde_json::from_str(evidence)
                .map_err(|_| ExecutionError::InvalidJournal("prepared step has invalid intent"))?;
            if intent.operation_id != plan.operation_id
                || intent.step_id != step.id
                || intent.effect_key != effect_key
                || intent.action != step.effect
                || intent.source != plan.source
                || intent.strategy != step.strategy
                || intent.protected_target != step.protected_target
                || intent.message != plan.message
            {
                return Err(ExecutionError::InvalidJournal(
                    "stored intent does not match the plan",
                ));
            }
            intent
        }
        StepStatus::Failed => {
            return Err(ExecutionError::StepFailed {
                step_id: step.id.clone(),
                evidence: record.evidence.clone().unwrap_or_default(),
            });
        }
        StepStatus::Applied | StepStatus::Conflict => {
            return Err(ExecutionError::InvalidJournal(
                "step passed to run_step is already settled",
            ));
        }
    };

    let observation = match effects.observe(&intent) {
        Ok(observation) => observation,
        Err(EffectError::Cancelled) => {
            *generation = append_transition(
                store,
                &plan.operation_id,
                *generation,
                OperationState::Aborted,
                "cancelled",
                Some(&step.id),
                options.now,
            )?;
            *state = OperationState::Aborted;
            return Ok(StepOutcome::Cancelled {
                generation: *generation,
            });
        }
        Err(error) => {
            finish_step(
                store,
                plan,
                step,
                StepStatus::Failed,
                format!("observe failed: {error}"),
                options.now,
            )?;
            *generation = append_transition(
                store,
                &plan.operation_id,
                *generation,
                OperationState::Failed,
                "effect-failed",
                Some(&step.id),
                options.now,
            )?;
            *state = OperationState::Failed;
            return Err(ExecutionError::Effect {
                step_id: step.id.clone(),
                error,
            });
        }
    };

    match observation {
        EffectObservation::Applied { evidence } => {
            finish_applied_step(store, effects, &intent, evidence, options.now)?;
            Ok(StepOutcome::Continue)
        }
        EffectObservation::Conflict { evidence } => {
            finish_step(
                store,
                plan,
                step,
                StepStatus::Conflict,
                evidence.clone(),
                options.now,
            )?;
            *generation = append_transition(
                store,
                &plan.operation_id,
                *generation,
                OperationState::ConflictDetected,
                "effect-conflict",
                Some(&step.id),
                options.now,
            )?;
            *state = OperationState::ConflictDetected;
            Err(ExecutionError::Conflict {
                step_id: step.id.clone(),
                evidence,
            })
        }
        EffectObservation::Absent => {
            if cancellation.is_cancelled() {
                *generation = append_transition(
                    store,
                    &plan.operation_id,
                    *generation,
                    OperationState::Aborted,
                    "cancelled",
                    Some(&step.id),
                    options.now,
                )?;
                *state = OperationState::Aborted;
                return Ok(StepOutcome::Cancelled {
                    generation: *generation,
                });
            }
            match effects.apply(&intent) {
                Ok(evidence) => {
                    finish_applied_step(store, effects, &intent, evidence, options.now)?;
                    Ok(StepOutcome::Continue)
                }
                Err(EffectError::Conflict) => {
                    let evidence = "effect state changed before the write".to_owned();
                    finish_step(
                        store,
                        plan,
                        step,
                        StepStatus::Conflict,
                        evidence.clone(),
                        options.now,
                    )?;
                    *generation = append_transition(
                        store,
                        &plan.operation_id,
                        *generation,
                        OperationState::ConflictDetected,
                        "effect-conflict",
                        Some(&step.id),
                        options.now,
                    )?;
                    *state = OperationState::ConflictDetected;
                    Err(ExecutionError::Conflict {
                        step_id: step.id.clone(),
                        evidence,
                    })
                }
                Err(EffectError::Cancelled) => {
                    *generation = append_transition(
                        store,
                        &plan.operation_id,
                        *generation,
                        OperationState::Aborted,
                        "cancelled",
                        Some(&step.id),
                        options.now,
                    )?;
                    *state = OperationState::Aborted;
                    Ok(StepOutcome::Cancelled {
                        generation: *generation,
                    })
                }
                Err(error @ EffectError::Unconfirmed) => {
                    *generation = append_transition(
                        store,
                        &plan.operation_id,
                        *generation,
                        OperationState::Paused,
                        "effect-unconfirmed",
                        Some(&step.id),
                        options.now,
                    )?;
                    *state = OperationState::Paused;
                    Err(ExecutionError::Effect {
                        step_id: step.id.clone(),
                        error,
                    })
                }
                Err(error) => {
                    finish_step(
                        store,
                        plan,
                        step,
                        StepStatus::Failed,
                        format!("apply failed: {error}"),
                        options.now,
                    )?;
                    *generation = append_transition(
                        store,
                        &plan.operation_id,
                        *generation,
                        OperationState::Failed,
                        "effect-failed",
                        Some(&step.id),
                        options.now,
                    )?;
                    *state = OperationState::Failed;
                    Err(ExecutionError::Effect {
                        step_id: step.id.clone(),
                        error,
                    })
                }
            }
        }
    }
}

fn finish_applied_step<S: ExecutionStore, E: LocalEffects>(
    store: &mut S,
    effects: &E,
    intent: &EffectIntent,
    evidence: String,
    updated_at: i64,
) -> Result<(), ExecutionError> {
    let result = StepResultUpdate {
        operation_id: intent.operation_id.clone(),
        step_id: intent.step_id.clone(),
        status: StepStatus::Applied,
        evidence,
        updated_at,
    };
    match effects.worktree_change(intent) {
        Some(change) => store.finish_worktree_step(&result, &change)?,
        None => store.finish_step(&result)?,
    };
    Ok(())
}

fn finish_step<S: ExecutionStore>(
    store: &mut S,
    plan: &ExecutionPlan,
    step: &ExecutionStep,
    status: StepStatus,
    evidence: String,
    updated_at: i64,
) -> Result<(), ExecutionError> {
    store.finish_step(&StepResultUpdate {
        operation_id: plan.operation_id.clone(),
        step_id: step.id.clone(),
        status,
        evidence,
        updated_at,
    })?;
    Ok(())
}

fn acquire_reservations<S: ExecutionStore>(
    store: &mut S,
    step: &ExecutionStep,
    options: &RunOptions,
) -> Result<Vec<Reservation>, ExecutionError> {
    let mut keys: Vec<&str> = step.resources.iter().map(String::as_str).collect();
    keys.sort_unstable();
    keys.dedup();
    let mut acquired = Vec::with_capacity(keys.len());
    for resource_key in keys {
        match store.acquire_reservation(&ReservationRequest {
            resource_key: resource_key.to_owned(),
            owner: options.owner.clone(),
            now: options.now,
            lease_expires_at: options.lease_expires_at,
        }) {
            Ok(reservation) => acquired.push(reservation),
            Err(error) => {
                let _ = release_reservations(store, &acquired);
                return match error {
                    JournalError::Locked {
                        resource_key,
                        owner,
                    } => Err(ExecutionError::Locked {
                        resource_key,
                        owner,
                    }),
                    error => Err(ExecutionError::Store(error)),
                };
            }
        }
    }
    Ok(acquired)
}

fn release_reservations<S: ExecutionStore>(
    store: &mut S,
    reservations: &[Reservation],
) -> Result<(), ExecutionError> {
    let mut first_error = None;
    for reservation in reservations.iter().rev() {
        if let Err(error) = store.release_reservation(
            &reservation.resource_key,
            &reservation.owner,
            reservation.generation,
        ) && first_error.is_none()
        {
            first_error = Some(error);
        }
    }
    match first_error {
        Some(error) => Err(ExecutionError::Store(error)),
        None => Ok(()),
    }
}

fn ensure_steps<S: ExecutionStore>(
    store: &mut S,
    plan: &ExecutionPlan,
    now: i64,
) -> Result<(), ExecutionError> {
    for step in &plan.steps {
        let existing = match store.step(&plan.operation_id, &step.id) {
            Ok(existing) => existing,
            Err(error) => return Err(ExecutionError::Store(error)),
        };
        match existing {
            Some(record) => validate_step_record(&record, step, plan)?,
            None => {
                let inserted = store.insert_step(&NewStep {
                    operation_id: plan.operation_id.clone(),
                    step_id: step.id.clone(),
                    dependencies: step.depends_on.clone(),
                    action: step.effect.clone(),
                    expected_refs: plan.expected_refs.clone(),
                    updated_at: now,
                });
                match inserted {
                    Ok(_) => {}
                    Err(JournalError::AlreadyExists) => {
                        let record = store
                            .step(&plan.operation_id, &step.id)?
                            .ok_or(ExecutionError::InvalidJournal("planned step is missing"))?;
                        validate_step_record(&record, step, plan)?;
                    }
                    Err(error) => return Err(ExecutionError::Store(error)),
                }
            }
        }
    }
    Ok(())
}

fn validate_step_record(
    record: &StepRecord,
    step: &ExecutionStep,
    plan: &ExecutionPlan,
) -> Result<(), ExecutionError> {
    if record.action != step.effect
        || record.dependencies != step.depends_on
        || record.expected_refs != plan.expected_refs
    {
        return Err(ExecutionError::InvalidJournal(
            "stored step does not match the plan",
        ));
    }
    Ok(())
}

fn drive_to_waiting<S: ExecutionStore>(
    store: &mut S,
    plan: &ExecutionPlan,
    mut state: OperationState,
    mut generation: u64,
    now: i64,
    step_id: Option<&str>,
) -> Result<(OperationState, u64), ExecutionError> {
    if state == OperationState::Created {
        generation = append_transition(
            store,
            &plan.operation_id,
            generation,
            OperationState::Validating,
            "validate",
            None,
            now,
        )?;
        state = OperationState::Validating;
    }
    if matches!(
        state,
        OperationState::Paused | OperationState::Failed | OperationState::ConflictDetected
    ) {
        generation = append_transition(
            store,
            &plan.operation_id,
            generation,
            OperationState::Validating,
            "resume",
            None,
            now,
        )?;
        state = OperationState::Validating;
    }
    if state == OperationState::Validating {
        generation = append_transition(
            store,
            &plan.operation_id,
            generation,
            OperationState::Running,
            "ready",
            None,
            now,
        )?;
    }
    generation = append_transition(
        store,
        &plan.operation_id,
        generation,
        OperationState::WaitingForApproval,
        if step_id.is_some() {
            "await-step-approval"
        } else {
            "await-plan-approval"
        },
        step_id,
        now,
    )?;
    Ok((OperationState::WaitingForApproval, generation))
}

fn drive_to_running<S: ExecutionStore>(
    store: &mut S,
    plan: &ExecutionPlan,
    mut state: OperationState,
    mut generation: u64,
    now: i64,
) -> Result<(OperationState, u64), ExecutionError> {
    if state == OperationState::Created {
        generation = append_transition(
            store,
            &plan.operation_id,
            generation,
            OperationState::Validating,
            "validate",
            None,
            now,
        )?;
        state = OperationState::Validating;
    }
    if matches!(
        state,
        OperationState::WaitingForApproval
            | OperationState::Paused
            | OperationState::Failed
            | OperationState::ConflictDetected
    ) {
        generation = append_transition(
            store,
            &plan.operation_id,
            generation,
            OperationState::Validating,
            "resume",
            None,
            now,
        )?;
        state = OperationState::Validating;
    }
    if state == OperationState::Validating {
        generation = append_transition(
            store,
            &plan.operation_id,
            generation,
            OperationState::Running,
            "ready",
            None,
            now,
        )?;
        state = OperationState::Running;
    }
    Ok((state, generation))
}

fn append_transition<S: Journal>(
    store: &mut S,
    operation_id: &str,
    generation: u64,
    next_state: OperationState,
    reason_code: &str,
    step_id: Option<&str>,
    now: i64,
) -> Result<u64, ExecutionError> {
    let event: EventRecord = store.append_event(&NewEvent {
        operation_id: operation_id.to_owned(),
        expected_generation: generation,
        step_id: step_id.map(str::to_owned),
        next_state,
        reason_code: reason_code.to_owned(),
        outcome: "recorded".to_owned(),
        occurred_at: now,
    })?;
    Ok(event.sequence)
}

fn verify_operation(
    operation: &OperationRecord,
    plan: &ExecutionPlan,
) -> Result<(), ExecutionError> {
    if operation.repository_id != plan.repository_id
        || operation.plan_digest != plan.plan_digest
        || operation.policy_digest != plan.policy_digest
        || operation.kind != plan.action
    {
        return Err(ExecutionError::PlanChanged);
    }
    Ok(())
}

fn validate_options(options: &RunOptions) -> Result<(), ExecutionError> {
    if options.owner.trim().is_empty() {
        return Err(ExecutionError::InvalidInput("owner"));
    }
    if options.lease_expires_at <= options.now {
        return Err(ExecutionError::InvalidInput(
            "the lease must expire after the current time",
        ));
    }
    Ok(())
}

fn plan_authorized(
    approval: Option<&Approval>,
    plan: &ExecutionPlan,
) -> Result<bool, ExecutionError> {
    match approval {
        None => Ok(false),
        Some(Approval::Plan(consent)) => Ok(consent.binding_digest == plan.binding_digest),
        Some(Approval::Step(_) | Approval::Automated(_)) => {
            Err(ExecutionError::InvalidAuthorization)
        }
    }
}

fn step_authorized(
    approval: Option<&Approval>,
    plan: &ExecutionPlan,
    step_id: &str,
) -> Result<bool, ExecutionError> {
    match approval {
        None => Ok(false),
        Some(Approval::Step(consent)) => {
            Ok(consent.binding_digest == plan.binding_digest && consent.step_id == step_id)
        }
        Some(Approval::Plan(_) | Approval::Automated(_)) => {
            Err(ExecutionError::InvalidAuthorization)
        }
    }
}

fn automated_authorized(
    approval: Option<&Approval>,
    plan: &ExecutionPlan,
) -> Result<bool, ExecutionError> {
    match approval {
        None => Ok(false),
        Some(Approval::Automated(grant)) => Ok(!grant.grant_id.trim().is_empty()
            && grant.operation_id == plan.operation_id
            && grant.target == plan.target
            && grant.plan_digest == plan.plan_digest
            && grant.policy_digest == plan.policy_digest),
        Some(Approval::Plan(_) | Approval::Step(_)) => Err(ExecutionError::InvalidAuthorization),
    }
}

fn require_text(value: &str, field: &'static str) -> Result<(), ExecutionError> {
    if value.trim().is_empty() {
        return Err(ExecutionError::InvalidPlan(field));
    }
    Ok(())
}

pub(crate) fn digest_fields<I, S>(fields: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut hasher = Sha256::new();
    for field in fields {
        let field = field.as_ref();
        hasher.update((field.len() as u64).to_be_bytes());
        hasher.update(field.as_bytes());
    }
    let bytes = hasher.finalize();
    let mut digest = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(&mut digest, "{byte:02x}");
    }
    digest
}

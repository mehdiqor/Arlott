use super::worktree as shared;
use crate::{commit, output::Diagnostic};
use arlott_application::{
    execution::{ExecutionError, ExecutionPlan, StepStatus, bind_operation_attempt},
    workflow::{self, Facts, Plan},
};
use arlott_domain::{
    operation::OperationState,
    workflow::{Graph, Mode, Step, Strategy},
};
use arlott_git::{CancellationToken, Git, workflow_effect::GitWorkflowEffects};
use arlott_storage::Storage;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) async fn commit(
    message: Option<String>,
    approve: Option<String>,
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
    graph: &Graph,
    policy_digest: &str,
) -> Result<Value, Diagnostic> {
    if let Some(approval) = approve.as_deref()
        && let Some(plan) = saved_plan(approval)?
    {
        validate_saved_plan(&plan, directory, git, cancel, graph, policy_digest).await?;
        return apply_plan(plan, git, cancel, approval.to_owned()).await;
    }
    let snapshot = git
        .inspect(directory, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    let (branches, staged) = tokio::try_join!(
        git.branches(&snapshot.location, cancel),
        git.staged_paths(&snapshot.location, cancel),
    )
    .map_err(commit::git_diagnostic)?;
    let planned = workflow::plan_commit(
        graph,
        policy_digest,
        &snapshot,
        &branches,
        !staged.is_empty(),
    )
    .map_err(Diagnostic::workflow)?;
    submit(planned, message.as_deref(), approve, git, cancel).await
}

pub(super) struct SyncOptions {
    pub source: Option<String>,
    pub strategy: Option<String>,
    pub approve: Option<String>,
}

pub(super) async fn sync(
    SyncOptions {
        source,
        strategy,
        approve,
    }: SyncOptions,
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
    graph: &Graph,
    policy_digest: &str,
) -> Result<Value, Diagnostic> {
    if let Some(approval) = approve.as_deref()
        && let Some(plan) = saved_plan(approval)?
    {
        validate_saved_plan(&plan, directory, git, cancel, graph, policy_digest).await?;
        return apply_plan(plan, git, cancel, approval.to_owned()).await;
    }
    let strategy = match strategy.as_deref() {
        Some(name) => parse_strategy(name)?,
        None => Strategy::FastForward,
    };
    let snapshot = git
        .inspect(directory, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    let branches = git
        .branches(&snapshot.location, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    let dirty = git
        .repository_dirty(directory, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    let planned = workflow::plan_sync(
        graph,
        source.as_deref(),
        strategy,
        policy_digest,
        &snapshot,
        &branches,
        dirty,
    )
    .map_err(Diagnostic::workflow)?;
    submit(planned, None, approve, git, cancel).await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn finish(
    action: String,
    target: Option<String>,
    strategy: Option<String>,
    message: Option<String>,
    approve: Option<String>,
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
    graph: &Graph,
    policy_digest: &str,
) -> Result<Value, Diagnostic> {
    if let Some(approval) = approve.as_deref()
        && let Some(plan) = saved_plan(approval)?
    {
        validate_saved_plan(&plan, directory, git, cancel, graph, policy_digest).await?;
        return apply_plan(plan, git, cancel, approval.to_owned()).await;
    }
    let snapshot = git
        .inspect(directory, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    let (branches, staged) = tokio::try_join!(
        git.branches(&snapshot.location, cancel),
        git.staged_paths(&snapshot.location, cancel),
    )
    .map_err(commit::git_diagnostic)?;
    let mut planned = workflow::plan(
        graph,
        &action,
        target.as_deref(),
        Facts {
            snapshot: &snapshot,
            branches: &branches,
            staged_changes: !staged.is_empty(),
            remote: None,
            policy_digest,
        },
    )
    .map_err(Diagnostic::workflow)?;
    if let Some(strategy) = strategy.as_deref() {
        planned = workflow::with_strategy(planned, parse_strategy(strategy)?)
            .map_err(Diagnostic::workflow)?;
    }
    validate_local_finish(&planned)?;
    submit(planned, message.as_deref(), approve, git, cancel).await
}

fn validate_local_finish(plan: &Plan) -> Result<(), Diagnostic> {
    let local = plan
        .merge
        .as_ref()
        .is_some_and(|merge| merge.mode == Mode::Local);
    let supported = plan.steps.iter().all(|step| {
        matches!(
            step.effect,
            workflow::Effect::Builtin(Step::Merge | Step::VerifyLanding | Step::BackMerge)
        )
    });
    if !local || !supported || plan.steps.is_empty() {
        return Err(Diagnostic::workflow(
            arlott_domain::workflow::Error::InvalidRoute,
        ));
    }
    Ok(())
}

fn parse_strategy(name: &str) -> Result<Strategy, Diagnostic> {
    Strategy::from_name(name).ok_or_else(|| {
        Diagnostic::invocation(format!(
            "Unknown merge strategy '{name}'. Use fast-forward-only, merge-commit, no-fast-forward, squash or rebase."
        ))
    })
}

async fn submit(
    planned: Plan,
    message: Option<&str>,
    approve: Option<String>,
    git: &Git,
    cancel: &CancellationToken,
) -> Result<Value, Diagnostic> {
    let index = if planned.action == "commit" {
        Some(
            git.index_digest(&planned.worktree, cancel)
                .await
                .map_err(commit::git_diagnostic)?,
        )
    } else {
        None
    };
    let plan = execution_plan(&planned, message, approve.as_deref(), index)?;
    match approve {
        Some(approval) => apply_plan(plan, git, cancel, approval).await,
        None => Ok(plan_result(&plan, true)),
    }
}

fn execution_plan(
    planned: &Plan,
    message: Option<&str>,
    approval: Option<&str>,
    index: Option<String>,
) -> Result<ExecutionPlan, Diagnostic> {
    let common = fs::canonicalize(&planned.repository).map_err(|_| Diagnostic::workflow_state())?;
    let repository_id = common
        .to_str()
        .ok_or_else(|| Diagnostic::invocation("Use a UTF-8 repository path.".into()))?;
    let attempt = shared::approval_attempt(approval)?;
    let mut plan =
        ExecutionPlan::from_workflow_details("workflow-preview", repository_id, planned, message)
            .map_err(Diagnostic::workflow_execution)?;
    if let Some(index) = index {
        plan.pin_index(index);
    }
    bind_operation_attempt(&mut plan, repository_id, attempt.as_deref())
        .map_err(Diagnostic::workflow_execution)?;
    shared::verify_approval(&plan, approval)?;
    Ok(plan)
}

fn saved_plan(approval: &str) -> Result<Option<ExecutionPlan>, Diagnostic> {
    let Some((attempt, operation_id)) = approval.split_once('.') else {
        return Ok(None);
    };
    if attempt.is_empty() || operation_id.is_empty() {
        return Ok(None);
    }
    let path = shared::state_path()?;
    if !path.is_file() {
        return Ok(None);
    }
    let store = Storage::open_read_only(&path).map_err(|_| Diagnostic::workflow_state())?;
    let Some(encoded) = store
        .operation_plan(operation_id)
        .map_err(|_| Diagnostic::workflow_state())?
    else {
        return Ok(None);
    };
    let plan: ExecutionPlan =
        serde_json::from_str(&encoded).map_err(|_| Diagnostic::workflow_state())?;
    if plan.operation_id != operation_id || plan.binding_digest != approval {
        return Err(Diagnostic::workflow_execution(ExecutionError::PlanChanged));
    }
    Ok(Some(plan))
}

async fn validate_saved_plan(
    plan: &ExecutionPlan,
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
    graph: &Graph,
    policy_digest: &str,
) -> Result<(), Diagnostic> {
    let snapshot = git
        .inspect(directory, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    let common = fs::canonicalize(&snapshot.location.common_dir)
        .map_err(|_| Diagnostic::workflow_state())?;
    if common.to_str() != Some(plan.repository_id.as_str()) {
        return Err(Diagnostic::workflow_execution(ExecutionError::PlanChanged));
    }
    let current_checkout = snapshot
        .location
        .worktree
        .as_deref()
        .and_then(|path| fs::canonicalize(path).ok());
    let planned_checkout = fs::canonicalize(&plan.worktree).ok();
    if current_checkout.is_none() || current_checkout != planned_checkout {
        return Err(Diagnostic::workflow_execution(ExecutionError::PlanChanged));
    }
    if graph.is_protected(&plan.target)
        || plan
            .steps
            .iter()
            .any(|step| graph.is_protected(&step.branch))
    {
        return Err(Diagnostic::workflow(
            arlott_domain::workflow::Error::ProtectedTarget,
        ));
    }
    if plan.policy_digest != policy_digest {
        return Err(Diagnostic::workflow_execution(ExecutionError::PlanChanged));
    }
    Ok(())
}

async fn apply_plan(
    plan: ExecutionPlan,
    git: &Git,
    cancel: &CancellationToken,
    approval: String,
) -> Result<Value, Diagnostic> {
    let repository = PathBuf::from(&plan.repository_id);
    let _lock = arlott_git::lock_worktree_mutation(&repository)
        .map_err(|_| Diagnostic::workflow_state())?;
    let mut store = shared::open_state()?;
    let encoded = serde_json::to_string(&plan).map_err(|_| Diagnostic::workflow_state())?;
    store
        .save_operation_plan(&plan.operation_id, &encoded)
        .map_err(|_| Diagnostic::workflow_state())?;
    let now = shared::timestamp()?;
    if let Some(operation) = store
        .operation(&plan.operation_id)
        .map_err(|_| Diagnostic::workflow_state())?
        && operation.state == OperationState::ConflictDetected
    {
        for step in &plan.steps {
            let record = store
                .step(&plan.operation_id, &step.id)
                .map_err(|_| Diagnostic::workflow_state())?;
            if record.is_some_and(|record| record.status == StepStatus::Conflict) {
                store
                    .reopen_conflict_step(&plan.operation_id, &step.id, now)
                    .map_err(|_| Diagnostic::workflow_state())?;
            }
        }
    }
    let effects = GitWorkflowEffects::new(git.clone(), plan.clone(), cancel.clone());
    shared::execute(store, &plan, effects, Some(approval), now, cancel.clone()).await?;
    Ok(plan_result(&plan, false))
}

fn plan_result(plan: &ExecutionPlan, preview: bool) -> Value {
    let refs: Vec<_> = plan
        .expected_refs
        .iter()
        .map(|(branch, current)| {
            json!({
                "ref": format!("refs/heads/{branch}"),
                "current": current,
            })
        })
        .collect();
    let steps: Vec<_> = plan
        .steps
        .iter()
        .map(|step| {
            json!({
                "id": step.id,
                "action": step.effect,
                "branch": step.branch,
                "dependsOn": step.depends_on,
                "guards": step.guards,
                "resources": step.resources,
                "strategy": step.strategy,
                "protectedTarget": step.protected_target,
            })
        })
        .collect();
    json!({
        "preview": preview,
        "operationId": plan.operation_id,
        "bindingDigest": plan.binding_digest,
        "planDigest": plan.plan_digest,
        "policyDigest": plan.policy_digest,
        "action": plan.action,
        "source": plan.source,
        "target": plan.target,
        "worktree": plan.worktree,
        "strategy": plan.strategy,
        "protectedTargets": plan.protected_targets,
        "expectedRefs": refs,
        "steps": steps,
    })
}

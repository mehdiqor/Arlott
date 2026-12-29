use crate::{commit, output::Diagnostic, worktree};
use arlott_application::{
    execution::{
        self, Approval, Cancellation, EffectIntent, ExecutionError, ExecutionOutcome,
        ExecutionPlan, LocalEffects, PlanConsent, RunOptions, StepStatus,
    },
    git::{Head, ObjectId, ReadError, RepositorySnapshot},
    workflow::{self, Facts},
    worktree::{self as registry, NewWorktreeRecord, WorktreeRecord},
};
use arlott_domain::{execution::ExecutionMode, workflow::Graph};
use arlott_git::{
    CancellationToken, DEFAULT_MINIMUM_FREE_BYTES, Git, GitError, WorktreeError,
    lock_worktree_mutation,
    worktree_effect::{GitWorktreeEffects, WorktreeEffect},
};
use arlott_storage::Storage;
use clap::Args;
use serde_json::{Value, json};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Args)]
pub(super) struct StartOptions {
    /// Local start route from workflow list, such as hotfix.start.
    action: String,
    /// New branch selected by the route.
    #[arg(long)]
    target: String,
    /// Existing managed directory.
    #[arg(long)]
    root: PathBuf,
    /// Absolute path of the new linked checkout.
    #[arg(long)]
    path: PathBuf,
    #[arg(long, default_value_t = DEFAULT_MINIMUM_FREE_BYTES)]
    minimum_free_bytes: u64,
    /// Apply the exact plan returned by a preceding preview.
    #[arg(long, value_name = "DIGEST")]
    approve: Option<String>,
}

#[derive(Args)]
pub(super) struct CleanupOptions {
    /// Worktree ID returned by workflow start.
    worktree_id: String,
    /// Apply the exact plan returned by a preceding preview.
    #[arg(long, value_name = "DIGEST")]
    approve: Option<String>,
}

pub(super) async fn start(
    options: StartOptions,
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
    graph: &Graph,
    policy_digest: &str,
) -> Result<Value, Diagnostic> {
    let source = git
        .inspect(directory, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    let common = canonical_common(&source)?;
    let (mut branches, staged) = tokio::try_join!(
        git.branches(&source.location, cancel),
        git.staged_paths(&source.location, cancel),
    )
    .map_err(commit::git_diagnostic)?;
    if git
        .inspect(directory, cancel)
        .await
        .map_err(commit::git_diagnostic)?
        != source
        || git
            .branches(&source.location, cancel)
            .await
            .map_err(commit::git_diagnostic)?
            != branches
    {
        return Err(commit::git_diagnostic(GitError::Changed));
    }
    if options.approve.is_some() {
        // A prepared open may already have created its target. The Git effect
        // requires its recorded ownership marker before adopting that state.
        branches.remove(&options.target);
    }
    let route = workflow::plan(
        graph,
        &options.action,
        Some(&options.target),
        Facts {
            snapshot: &source,
            branches: &branches,
            staged_changes: !staged.is_empty(),
            remote: None,
            policy_digest,
        },
    )
    .map_err(Diagnostic::workflow)?;
    let attempt = approval_attempt(options.approve.as_deref())?;
    let plan = registry::plan_open(
        &route,
        path_text(&common)?,
        path_text(&options.root)?,
        path_text(&options.path)?,
        options.minimum_free_bytes,
        attempt.as_deref(),
    )
    .map_err(Diagnostic::workflow_execution)?;
    verify_approval(&plan, options.approve.as_deref())?;
    if options.approve.is_none() {
        let preview = git
            .preview_worktree_open_with_minimum(
                &source,
                &options.root,
                &options.path,
                &options.target,
                options.minimum_free_bytes,
                cancel,
            )
            .await
            .map_err(Diagnostic::worktree)?;
        let mut data = result(&plan, &plan.operation_id, true);
        data["head"] = json!(preview.head.as_str());
        data["space"] = json!({
            "availableBytes": preview.space.available_bytes,
            "requiredBytes": preview.space.required_bytes,
        });
        return Ok(data);
    }
    let Head::Branch { commit: head, .. } = &source.head else {
        return Err(Diagnostic::workflow_execution(ExecutionError::PlanChanged));
    };
    let _lock = lock_worktree_mutation(&common).map_err(Diagnostic::worktree)?;
    let mut store = open_state()?;
    let existing = store
        .operation(&plan.operation_id)
        .map_err(|_| Diagnostic::workflow_state())?;
    if existing.is_none() {
        git.preview_worktree_open_with_minimum(
            &source,
            &options.root,
            &options.path,
            &options.target,
            options.minimum_free_bytes,
            cancel,
        )
        .await
        .map_err(Diagnostic::worktree)?;
    }
    let now = timestamp()?;
    let repository = store
        .register_local_repository(path_text(&common)?, now)
        .map_err(|_| Diagnostic::workflow_state())?;
    let records = store
        .worktrees(&repository.clone_id)
        .map_err(|_| Diagnostic::workflow_state())?;
    if records
        .iter()
        .any(|record| record.local_path == plan.worktree && record.worktree_id != plan.operation_id)
    {
        return Err(Diagnostic::worktree(WorktreeError::PathOccupied));
    }
    let record = NewWorktreeRecord {
        worktree_id: plan.operation_id.clone(),
        clone_id: repository.clone_id.clone(),
        local_path: plan.worktree.clone(),
        last_head: Some(head.as_str().to_owned()),
        observed_at: now,
    };
    let effects = GitWorktreeEffects {
        git: git.clone(),
        source: source.clone(),
        path: options.path.clone(),
        cancel: cancel.clone(),
        effect: WorktreeEffect::Open {
            root: options.root,
            branch: options.target,
            head: head.clone(),
            minimum_free_bytes: options.minimum_free_bytes,
            record,
        },
    };
    let effects_cancel = effects.cancel.clone();
    execute(store, &plan, effects, options.approve, now, effects_cancel).await?;
    let finalize = CancellationToken::new();
    let current = git
        .inspect(directory, &finalize)
        .await
        .map_err(commit::git_diagnostic)?;
    let marker = GitWorktreeEffects::marker(&repository.clone_id, &plan.effect_key(&plan.steps[0]));
    git.release_worktree_ownership(&current, &options.path, &marker, &finalize)
        .await
        .map_err(Diagnostic::worktree)?;
    let mut data = result(&plan, &plan.operation_id, false);
    data["head"] = json!(head.as_str());
    Ok(data)
}

pub(super) async fn cleanup(
    options: CleanupOptions,
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
    policy_digest: &str,
) -> Result<Value, Diagnostic> {
    let source = git
        .inspect(directory, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    let common = canonical_common(&source)?;
    let state_path = state_path()?;
    let store = Storage::open_read_only(&state_path).map_err(|_| Diagnostic::workflow_state())?;
    let record = cleanup_record(&store, &options)?;
    let repository = store
        .repository_by_common_dir(path_text(&common)?)
        .map_err(|_| Diagnostic::workflow_state())?
        .ok_or_else(Diagnostic::workflow_state)?;
    if record.clone_id != repository.clone_id {
        return Err(Diagnostic::worktree(WorktreeError::NotRegistered));
    }
    let attempt = approval_attempt(options.approve.as_deref())?;
    let plan = registry::plan_remove(
        path_text(&common)?,
        policy_digest,
        &record,
        attempt.as_deref(),
    )
    .map_err(Diagnostic::workflow_execution)?;
    verify_approval(&plan, options.approve.as_deref())?;
    let path = PathBuf::from(&record.local_path);
    let same_checkout = fs::canonicalize(source.location.command_directory())
        .ok()
        .zip(fs::canonicalize(&path).ok())
        .is_some_and(|(source, target)| source == target);
    if same_checkout {
        return Err(Diagnostic::invocation(
            "Run workflow cleanup from a different checkout of the repository.".into(),
        ));
    }
    let head = record
        .last_head
        .as_deref()
        .and_then(ObjectId::from_hex)
        .ok_or_else(Diagnostic::workflow_state)?;
    if options.approve.is_none() {
        check_cleanup(git, &source, &path, &head, cancel).await?;
        let mut data = result(&plan, &options.worktree_id, true);
        data["head"] = json!(head.as_str());
        return Ok(data);
    }
    drop(store);
    let _lock = lock_worktree_mutation(&common).map_err(Diagnostic::worktree)?;
    let store = open_state()?;
    if cleanup_record(&store, &options)? != record {
        return Err(Diagnostic::workflow_execution(ExecutionError::PlanChanged));
    }
    if store
        .operation(&plan.operation_id)
        .map_err(|_| Diagnostic::workflow_state())?
        .is_none()
    {
        check_cleanup(git, &source, &path, &head, cancel).await?;
    }
    let effects = GitWorktreeEffects {
        git: git.clone(),
        source,
        path,
        cancel: cancel.clone(),
        effect: WorktreeEffect::Remove { head, record },
    };
    let effects_cancel = effects.cancel.clone();
    execute(
        store,
        &plan,
        effects,
        options.approve,
        timestamp()?,
        effects_cancel,
    )
    .await?;
    Ok(result(&plan, &options.worktree_id, false))
}

async fn check_cleanup(
    git: &Git,
    snapshot: &RepositorySnapshot,
    path: &Path,
    head: &ObjectId,
    cancel: &CancellationToken,
) -> Result<(), Diagnostic> {
    let preview = git
        .preview_worktree_cleanup(snapshot, path, head, cancel)
        .await
        .map_err(Diagnostic::worktree)?;
    if !preview.is_removable() {
        let blockers: Vec<_> = preview
            .blockers
            .into_iter()
            .map(worktree::blocker_name)
            .collect();
        return Err(Diagnostic::workflow_cleanup_blocked(
            json!({ "blockers": blockers }),
        ));
    }
    Ok(())
}

fn cleanup_record(store: &Storage, options: &CleanupOptions) -> Result<WorktreeRecord, Diagnostic> {
    if let Some(record) = store
        .worktree(&options.worktree_id)
        .map_err(|_| Diagnostic::workflow_state())?
    {
        return Ok(record);
    }
    let missing = || Diagnostic::worktree(WorktreeError::NotRegistered);
    let approval = options.approve.as_deref().ok_or_else(missing)?;
    let operation = approval.split_once('.').map_or(approval, |(_, id)| id);
    let step = store
        .step(operation, "remove-worktree")
        .map_err(|_| Diagnostic::workflow_state())?
        .ok_or_else(missing)?;
    let evidence = step.evidence.as_deref().ok_or_else(missing)?;
    let saved = match step.status {
        StepStatus::Prepared => {
            let intent: EffectIntent =
                serde_json::from_str(evidence).map_err(|_| Diagnostic::workflow_state())?;
            intent.expected_before.ok_or_else(missing)?
        }
        StepStatus::Applied => evidence.to_owned(),
        _ => return Err(missing()),
    };
    let record: WorktreeRecord =
        serde_json::from_str(&saved).map_err(|_| Diagnostic::workflow_state())?;
    if record.worktree_id != options.worktree_id {
        return Err(missing());
    }
    Ok(record)
}

pub(super) async fn execute<E>(
    mut store: Storage,
    plan: &ExecutionPlan,
    mut effects: E,
    approval: Option<String>,
    now: i64,
    cancel: CancellationToken,
) -> Result<(), Diagnostic>
where
    E: LocalEffects + Send + 'static,
{
    let plan = plan.clone();
    let approval = approval.map(|value| {
        Approval::Plan(PlanConsent {
            binding_digest: value,
        })
    });
    // A blocking worker owns the synchronous journal coordinator while Git
    // performs I/O on the calling runtime. The caller retains the OS lock.
    let outcome = tokio::task::spawn_blocking(move || {
        execution::execute(
            &mut store,
            &mut effects,
            &plan,
            &RunOptions {
                mode: ExecutionMode::Safe,
                owner: plan.repository_id.clone(),
                now,
                lease_expires_at: now.saturating_add(120),
                approval,
            },
            &RunCancellation(&cancel),
        )
        .map_err(Diagnostic::workflow_execution)
    })
    .await
    .map_err(|_| Diagnostic::workflow_state())??;
    match outcome {
        ExecutionOutcome::Completed { .. } => Ok(()),
        ExecutionOutcome::Cancelled { .. } => Err(Diagnostic::inspection(
            arlott_application::inspection::InspectionError::Git(ReadError::Cancelled),
        )),
        ExecutionOutcome::NeedsApproval { .. } => Err(Diagnostic::workflow_execution(
            ExecutionError::MissingAuthorization,
        )),
    }
}

struct RunCancellation<'a>(&'a CancellationToken);

impl Cancellation for RunCancellation<'_> {
    fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }
}

/// Give a fresh preview a new attempt while preserving exact approval replay.
pub(super) fn approval_attempt(approval: Option<&str>) -> Result<Option<String>, Diagnostic> {
    if let Some(approval) = approval {
        return Ok(approval
            .split_once('.')
            .map(|(attempt, _)| attempt.to_owned()));
    }
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| Diagnostic::workflow_state())?;
    Ok(Some(format!("{:032x}", u128::from_be_bytes(bytes))))
}

pub(super) fn verify_approval(
    plan: &ExecutionPlan,
    approval: Option<&str>,
) -> Result<(), Diagnostic> {
    if approval.is_some_and(|value| value != plan.binding_digest) {
        return Err(Diagnostic::workflow_execution(ExecutionError::PlanChanged));
    }
    Ok(())
}

fn result(plan: &ExecutionPlan, worktree_id: &str, preview: bool) -> Value {
    json!({
        "preview": preview,
        "operationId": plan.operation_id,
        "bindingDigest": plan.binding_digest,
        "worktreeId": worktree_id,
        "path": plan.worktree,
        "action": plan.action,
        "target": plan.target,
        "resources": plan.steps[0].resources,
    })
}

fn canonical_common(snapshot: &RepositorySnapshot) -> Result<PathBuf, Diagnostic> {
    fs::canonicalize(&snapshot.location.common_dir)
        .map_err(|error| Diagnostic::worktree(error.into()))
}

fn path_text(path: &Path) -> Result<&str, Diagnostic> {
    path.to_str().ok_or_else(|| {
        Diagnostic::invocation("Use a UTF-8 path for workflow worktree operations.".into())
    })
}

pub(super) fn timestamp() -> Result<i64, Diagnostic> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_secs()).ok())
        .ok_or_else(Diagnostic::workflow_state)
}

pub(super) fn state_path() -> Result<PathBuf, Diagnostic> {
    let directory = env::var_os("ARLOTT_STATE_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            if cfg!(windows) {
                env::var_os("LOCALAPPDATA")
                    .map(PathBuf::from)
                    .map(|path| path.join("Arlott"))
            } else if cfg!(target_os = "macos") {
                env::home_dir().map(|path| path.join("Library/Application Support/Arlott"))
            } else {
                env::var_os("XDG_STATE_HOME")
                    .map(PathBuf::from)
                    .or_else(|| env::home_dir().map(|path| path.join(".local/state")))
                    .map(|path| path.join("arlott"))
            }
        })
        .filter(|path| path.is_absolute())
        .ok_or_else(Diagnostic::workflow_state)?;
    Ok(directory.join("operations.sqlite3"))
}

pub(super) fn open_state() -> Result<Storage, Diagnostic> {
    let path = state_path()?;
    let directory = path.parent().ok_or_else(Diagnostic::workflow_state)?;
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(directory)
        .map_err(|_| Diagnostic::workflow_state())?;
    match fs::symlink_metadata(&path) {
        Ok(metadata) if !metadata.is_file() || metadata.file_type().is_symlink() => {
            return Err(Diagnostic::workflow_state());
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(Diagnostic::workflow_state()),
            }
        }
        Err(_) => return Err(Diagnostic::workflow_state()),
    }
    Storage::open(path).map_err(|_| Diagnostic::workflow_state())
}

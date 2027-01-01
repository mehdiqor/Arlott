//! Window-scoped desktop Git workflows executed through the shared plan/approval engine.

use crate::repositories::{Binding, BridgeError, Repositories, UndoHistory, UndoRecord};
use arlott_application::{
    changes::{PatchError, Selection, apply_selection, complement},
    execution::{
        self, Approval, Cancellation, EffectError, ExecutionError, ExecutionOutcome, ExecutionPlan,
        ExecutionStep, PlanConsent, RunOptions, bind_operation_attempt,
    },
    rebase::{RebaseAction, RebaseCommit, RebaseError, RebasePreview, RebaseStep, plan_rebase},
};
use arlott_domain::execution::ExecutionMode;
use arlott_git::{
    CancellationToken, Git, GitError, ProcessError, WorktreeError,
    advanced::AdvancedView,
    blame::BlameView,
    changes::{FileDiffView, OperationKind, WorkingChanges, validate_relative_path},
    desktop::{ConflictView, DesktopDetail, DesktopEffects, DesktopPayload},
    history_ops::{CommitOption, FileHistoryEntry, RefsView, StashEntry, redact_url},
    lock_worktree_mutation,
};
use arlott_storage::Storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{State, WebviewWindow};

const POLICY_DIGEST: &str = "desktop-workflow-policy-v1";
const MAX_REBASE_COMMITS: usize = 100;
const MAX_MESSAGE_BYTES: usize = 16 * 1024;
static ATTEMPT_COUNTER: AtomicU64 = AtomicU64::new(1);

struct Context {
    git: Git,
    binding: Binding,
    location: arlott_application::git::RepositoryLocation,
    worktree: PathBuf,
    common: PathBuf,
    common_text: String,
    worktree_text: String,
    cancel: CancellationToken,
}

impl Context {
    fn new(binding: Binding) -> Result<Self, BridgeError> {
        let cancel = binding.cancellation.clone();
        let location = binding.location.clone();
        let worktree = location.worktree.clone().ok_or(BridgeError::InvalidInput)?;
        let worktree = dunce::canonicalize(&worktree).unwrap_or(worktree);
        let common = dunce::canonicalize(&location.common_dir)
            .unwrap_or_else(|_| location.common_dir.clone());
        let common_text = common.to_str().ok_or(BridgeError::InvalidInput)?.to_owned();
        let worktree_text = worktree
            .to_str()
            .ok_or(BridgeError::InvalidInput)?
            .to_owned();
        Ok(Self {
            git: Git::default(),
            binding,
            location,
            worktree,
            common,
            common_text,
            worktree_text,
            cancel,
        })
    }
}

fn context(
    repositories: &Repositories,
    window: &WebviewWindow,
    handle: &str,
) -> Result<Context, BridgeError> {
    let binding = repositories.binding(window.label(), handle)?;
    Context::new(binding)
}

/// Acquire the repository-wide mutation lock and the durable execution store.
fn begin_mutation(
    ctx: &Context,
    approval: &Option<String>,
) -> Result<(Option<fs::File>, Storage), BridgeError> {
    let lock = if approval.is_some() {
        Some(lock_worktree_mutation(&ctx.common).map_err(lock_error)?)
    } else {
        None
    };
    let storage = open_state()?;
    Ok((lock, storage))
}

fn lock_error(error: WorktreeError) -> BridgeError {
    match error {
        WorktreeError::MutationBusy => BridgeError::Busy,
        _ => BridgeError::Unavailable,
    }
}

fn state_path() -> Result<PathBuf, BridgeError> {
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
        .ok_or(BridgeError::StateUnavailable)?;
    Ok(directory.join("operations.sqlite3"))
}

fn open_state() -> Result<Storage, BridgeError> {
    let path = state_path()?;
    let directory = path.parent().ok_or(BridgeError::StateUnavailable)?;
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(directory)
        .map_err(|_| BridgeError::StateUnavailable)?;
    match fs::symlink_metadata(&path) {
        Ok(metadata) if !metadata.is_file() || metadata.file_type().is_symlink() => {
            return Err(BridgeError::StateUnavailable);
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(BridgeError::StateUnavailable),
            }
        }
        Err(_) => return Err(BridgeError::StateUnavailable),
    }
    Storage::open(path).map_err(|_| BridgeError::StateUnavailable)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_secs()).ok())
        .unwrap_or_default()
}

fn attempt_for(approval: Option<&str>) -> Result<String, BridgeError> {
    if let Some(approval) = approval {
        let attempt = approval
            .split_once('.')
            .map(|(attempt, _)| attempt)
            .filter(|attempt| {
                attempt.len() == 32 && attempt.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            .ok_or(BridgeError::InvalidInput)?;
        return Ok(attempt.to_owned());
    }
    let counter = ATTEMPT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or_default();
    let mut state = nanos ^ counter.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let mut bytes = [0u8; 16];
    for chunk in bytes.chunks_mut(8) {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = state;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^= value >> 31;
        chunk.copy_from_slice(&value.to_le_bytes());
    }
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn git_error(error: GitError) -> BridgeError {
    match error {
        GitError::OutsideRepository => BridgeError::OutsideRepository,
        GitError::Changed => BridgeError::ChangedRepository,
        GitError::Process(ProcessError::Cancelled) => BridgeError::Cancelled,
        GitError::Process(ProcessError::OutputLimit) => BridgeError::LargeDiff,
        GitError::Process(ProcessError::Spawn(_)) => BridgeError::DependencyUnavailable,
        GitError::Process(ProcessError::TimedOut) => BridgeError::Conflict,
        GitError::InvalidOutput(_) | GitError::Unborn => BridgeError::InvalidInput,
        _ => BridgeError::Unavailable,
    }
}

fn execution_error(error: ExecutionError) -> BridgeError {
    match error {
        ExecutionError::PlanChanged => BridgeError::PlanChanged,
        ExecutionError::Conflict { .. } => BridgeError::Conflict,
        ExecutionError::Locked { .. } => BridgeError::Busy,
        ExecutionError::Effect {
            error: EffectError::Cancelled,
            ..
        } => BridgeError::Cancelled,
        ExecutionError::Effect {
            error: EffectError::Conflict,
            ..
        } => BridgeError::Conflict,
        ExecutionError::Effect { .. } | ExecutionError::StepFailed { .. } => {
            BridgeError::Unavailable
        }
        ExecutionError::InvalidInput(_) | ExecutionError::InvalidPlan(_) => {
            BridgeError::InvalidInput
        }
        _ => BridgeError::Unavailable,
    }
}

struct RunCancel<'a>(&'a CancellationToken);

impl Cancellation for RunCancel<'_> {
    fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }
}

async fn run_plan(
    ctx: &Context,
    mut storage: Storage,
    plan: ExecutionPlan,
    approval: String,
) -> Result<(), BridgeError> {
    if let Some(existing) = storage
        .operation_plan(&plan.operation_id)
        .map_err(|_| BridgeError::StateUnavailable)?
    {
        let encoded = serde_json::to_string(&plan).map_err(|_| BridgeError::Unavailable)?;
        if existing != encoded {
            return Err(BridgeError::PlanChanged);
        }
    } else {
        let encoded = serde_json::to_string(&plan).map_err(|_| BridgeError::Unavailable)?;
        storage
            .save_operation_plan(&plan.operation_id, &encoded)
            .map_err(|_| BridgeError::StateUnavailable)?;
    }
    let mut effects =
        DesktopEffects::new(ctx.git.clone(), ctx.location.clone(), ctx.cancel.clone());
    let cancel = ctx.cancel.clone();
    let timestamp = now();
    let task = plan.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        let options = RunOptions {
            mode: ExecutionMode::Safe,
            owner: task.repository_id.clone(),
            now: timestamp,
            lease_expires_at: timestamp.saturating_add(120),
            approval: Some(Approval::Plan(PlanConsent {
                binding_digest: approval,
            })),
        };
        execution::execute(
            &mut storage,
            &mut effects,
            &task,
            &options,
            &RunCancel(&cancel),
        )
    })
    .await
    .map_err(|_| BridgeError::Unavailable)?
    .map_err(execution_error)?;
    match outcome {
        ExecutionOutcome::Completed { .. } => Ok(()),
        ExecutionOutcome::Cancelled { .. } => Err(BridgeError::Cancelled),
        ExecutionOutcome::NeedsApproval { .. } => Err(BridgeError::PlanChanged),
    }
}

struct PlanRequest {
    target: String,
    detail: DesktopDetail,
    expected_before: Option<String>,
    intended_after: Option<String>,
    summary: Value,
    before_head: Option<String>,
    undo_label: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ActionResponse {
    preview: bool,
    applied: bool,
    paused: bool,
    operation_id: String,
    binding_digest: String,
    action: String,
    target: String,
    summary: Value,
    operation: String,
}

fn lock_history(binding: &Binding) -> Result<std::sync::MutexGuard<'_, UndoHistory>, BridgeError> {
    binding.history.lock().map_err(|_| BridgeError::Unavailable)
}

async fn record_undo(
    ctx: &Context,
    branch: Option<String>,
    before_head: Option<String>,
    label: String,
) -> Result<(), BridgeError> {
    let Some(before) = before_head else {
        return Ok(());
    };
    let Some(after) = ctx
        .git
        .head_oid(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?
    else {
        return Ok(());
    };
    if before == after {
        return Ok(());
    }
    if ctx
        .git
        .operation_kind(&ctx.location, &ctx.cancel)
        .await
        .map_err(git_error)?
        != "none"
    {
        return Ok(());
    }
    if !ctx
        .git
        .worktree_clean(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?
    {
        return Ok(());
    }
    let mut history = lock_history(&ctx.binding)?;
    history.undo.push(UndoRecord {
        branch,
        before,
        after,
        label,
    });
    history.redo.clear();
    Ok(())
}

async fn finish_action(
    ctx: &Context,
    mut storage: Storage,
    approval: Option<String>,
    request: PlanRequest,
) -> Result<ActionResponse, BridgeError> {
    let attempt = attempt_for(approval.as_deref())?;
    let payload = DesktopPayload {
        branch: ctx
            .git
            .symbolic_head(&ctx.worktree, &ctx.cancel)
            .await
            .map_err(git_error)?,
        target: request.target.clone(),
        expected_before: request.expected_before.clone(),
        intended_after: request.intended_after.clone(),
        detail: request.detail,
    };
    let action = payload.detail.action().to_owned();
    let message = payload.encode().map_err(|_| BridgeError::Unavailable)?;
    let repository = storage
        .register_local_repository(&ctx.common_text, now())
        .map_err(|_| BridgeError::StateUnavailable)?;
    let step = ExecutionStep {
        id: action.clone(),
        effect: action.clone(),
        branch: "HEAD".to_owned(),
        depends_on: Vec::new(),
        guards: Vec::new(),
        resources: vec![format!("worktree:{}", ctx.worktree_text)],
        strategy: None,
        protected_target: false,
    };
    let mut plan = ExecutionPlan::for_local_action(
        "desktop-preview",
        &repository.clone_id,
        &action,
        &request.target,
        &ctx.worktree_text,
        POLICY_DIGEST,
        BTreeMap::new(),
        vec![step],
        &message,
    )
    .map_err(execution_error)?;
    bind_operation_attempt(&mut plan, &repository.clone_id, Some(&attempt))
        .map_err(execution_error)?;
    if let Some(expected) = approval.as_deref()
        && plan.binding_digest != expected
    {
        return Err(BridgeError::PlanChanged);
    }
    if approval.is_none() {
        return Ok(ActionResponse {
            preview: true,
            applied: false,
            paused: false,
            operation_id: plan.operation_id.clone(),
            binding_digest: plan.binding_digest.clone(),
            action: plan.action.clone(),
            target: plan.target.clone(),
            summary: request.summary,
            operation: String::new(),
        });
    }
    let token = approval.unwrap_or_default();
    run_plan(ctx, storage, plan.clone(), token).await?;
    let operation = ctx
        .git
        .operation_kind(&ctx.location, &ctx.cancel)
        .await
        .map_err(git_error)?;
    let unmerged = ctx
        .git
        .unresolved_paths(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?;
    let paused = operation != "none" || !unmerged.is_empty();
    if !paused && let Some(label) = request.undo_label {
        record_undo(ctx, payload.branch, request.before_head, label).await?;
    }
    Ok(ActionResponse {
        preview: false,
        applied: true,
        paused,
        operation_id: plan.operation_id.clone(),
        binding_digest: plan.binding_digest.clone(),
        action,
        target: request.target,
        summary: request.summary,
        operation,
    })
}

fn parse_selection(input: BTreeMap<String, Vec<usize>>) -> Result<Selection, BridgeError> {
    if input.is_empty() {
        return Err(BridgeError::InvalidInput);
    }
    let mut selection = Selection::new();
    for (hunk, lines) in input {
        let index = hunk
            .parse::<usize>()
            .map_err(|_| BridgeError::InvalidInput)?;
        let values: BTreeSet<usize> = lines.into_iter().collect();
        if values.is_empty() {
            return Err(BridgeError::InvalidInput);
        }
        selection.insert(index, values);
    }
    Ok(selection)
}

fn parse_hunks(input: BTreeMap<String, String>) -> Result<BTreeMap<usize, String>, BridgeError> {
    let mut hunks = BTreeMap::new();
    for (key, value) in input {
        let index = key
            .parse::<usize>()
            .map_err(|_| BridgeError::InvalidInput)?;
        if !matches!(value.as_str(), "current" | "incoming" | "both") {
            return Err(BridgeError::InvalidInput);
        }
        if hunks.insert(index, value).is_some() {
            return Err(BridgeError::InvalidInput);
        }
    }
    Ok(hunks)
}

fn selected_lines(selection: &Selection) -> usize {
    selection.values().map(BTreeSet::len).sum()
}

// ---------------------------------------------------------------------------
// Read-only views
// ---------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChangesResponse {
    working: WorkingChanges,
    operation: String,
    head: Option<String>,
    clean: bool,
    undo_label: Option<String>,
    redo_label: Option<String>,
}

fn operation_name(operation: OperationKind) -> &'static str {
    match operation {
        OperationKind::None => "none",
        OperationKind::Merge => "merge",
        OperationKind::Rebase => "rebase",
        OperationKind::CherryPick => "cherry-pick",
        OperationKind::Revert => "revert",
    }
}

#[tauri::command]
pub(crate) async fn workspace_changes(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
) -> Result<ChangesResponse, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    let working = ctx
        .git
        .working_changes(&ctx.location, &ctx.cancel)
        .await
        .map_err(git_error)?;
    let operation = operation_name(working.operation).to_owned();
    let head = ctx
        .git
        .head_oid(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?;
    let clean = ctx
        .git
        .worktree_clean(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?;
    let branch = ctx
        .git
        .symbolic_head(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?;
    let (undo_label, redo_label) = {
        let history = lock_history(&ctx.binding)?;
        let matches = |expected: &str| clean && head.as_deref() == Some(expected);
        let undo = history
            .undo
            .last()
            .filter(|record| {
                operation == "none" && branch == record.branch && matches(&record.after)
            })
            .map(|record| record.label.clone());
        let redo = history
            .redo
            .last()
            .filter(|record| {
                operation == "none" && branch == record.branch && matches(&record.before)
            })
            .map(|record| record.label.clone());
        (undo, redo)
    };
    Ok(ChangesResponse {
        working,
        operation,
        head,
        clean,
        undo_label,
        redo_label,
    })
}

#[tauri::command]
pub(crate) async fn workspace_diff(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    path: String,
    staged: bool,
) -> Result<FileDiffView, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    let context = ctx
        .git
        .diff_context(&ctx.location, &path, staged, &ctx.cancel)
        .await
        .map_err(git_error)?;
    Ok(context.view())
}

#[tauri::command]
pub(crate) async fn workspace_conflict(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    path: String,
) -> Result<ConflictView, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    ctx.git
        .conflict_view(&ctx.location, &path, &ctx.cancel)
        .await
        .map_err(git_error)
}

#[tauri::command]
pub(crate) async fn workspace_blame(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    path: String,
) -> Result<BlameView, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    ctx.git
        .blame(&ctx.location, &path, &ctx.cancel)
        .await
        .map_err(git_error)
}

#[tauri::command]
pub(crate) async fn workspace_file_history(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    path: String,
) -> Result<Vec<FileHistoryEntry>, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    ctx.git
        .file_history(&ctx.location, &path, &ctx.cancel)
        .await
        .map_err(git_error)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HistoryResponse {
    refs: RefsView,
    stashes: Vec<StashEntry>,
    recent: Vec<CommitOption>,
}

#[tauri::command]
pub(crate) async fn workspace_history(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
) -> Result<HistoryResponse, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    let refs = ctx
        .git
        .refs_view(&ctx.location, &ctx.cancel)
        .await
        .map_err(git_error)?;
    let head = ctx
        .git
        .head_oid(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?;
    if head.is_none() {
        return Ok(HistoryResponse {
            refs,
            stashes: Vec::new(),
            recent: Vec::new(),
        });
    }
    let stashes = ctx
        .git
        .stash_list(&ctx.location, &ctx.cancel)
        .await
        .map_err(git_error)?;
    let recent = ctx
        .git
        .recent_commits(&ctx.location, &ctx.cancel)
        .await
        .map_err(git_error)?;
    Ok(HistoryResponse {
        refs,
        stashes,
        recent,
    })
}

#[tauri::command]
pub(crate) async fn workspace_advanced(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
) -> Result<AdvancedView, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    ctx.git
        .advanced_view(&ctx.location, &ctx.cancel)
        .await
        .map_err(git_error)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SimulatedCommitView {
    source_ids: Vec<String>,
    message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RebasePreviewView {
    commits: Vec<SimulatedCommitView>,
    dropped: Vec<String>,
}

fn rebase_preview_view(preview: &arlott_application::rebase::RebasePreview) -> RebasePreviewView {
    RebasePreviewView {
        commits: preview
            .commits
            .iter()
            .map(|commit| SimulatedCommitView {
                source_ids: commit.source_ids.clone(),
                message: commit.message.clone(),
            })
            .collect(),
        dropped: preview.dropped.clone(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RebaseStepInput {
    id: String,
    action: String,
    message: Option<String>,
}

fn parse_rebase_steps(inputs: Vec<RebaseStepInput>) -> Result<Vec<RebaseStep>, BridgeError> {
    if inputs.is_empty() || inputs.len() > MAX_REBASE_COMMITS {
        return Err(BridgeError::InvalidInput);
    }
    let mut steps = Vec::with_capacity(inputs.len());
    for input in inputs {
        let action = match input.action.as_str() {
            "pick" => RebaseAction::Pick,
            "reword" => {
                let message = input
                    .message
                    .map(|message| message.trim().to_owned())
                    .filter(|message| !message.is_empty());
                if let Some(message) = message.as_deref()
                    && (message.len() > MAX_MESSAGE_BYTES
                        || message.contains('\0')
                        || message.contains('\n')
                        || message.contains('\r'))
                {
                    return Err(BridgeError::InvalidInput);
                }
                RebaseAction::Reword { message }
            }
            "squash" => RebaseAction::Squash,
            "fixup" => RebaseAction::Fixup,
            "drop" => RebaseAction::Drop,
            _ => return Err(BridgeError::InvalidInput),
        };
        let length = input.id.len();
        if !(length == 40 || length == 64) || !input.id.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(BridgeError::InvalidInput);
        }
        steps.push(RebaseStep {
            id: input.id,
            action,
        });
    }
    Ok(steps)
}

async fn resolve_rebase(
    ctx: &Context,
    base: &str,
    steps: Option<&[RebaseStep]>,
) -> Result<(String, Vec<RebaseCommit>, Option<RebasePreview>), BridgeError> {
    let resolved = ctx
        .git
        .resolve_commit(&ctx.worktree, base, &ctx.cancel)
        .await
        .map_err(|_| BridgeError::InvalidInput)?;
    let head = ctx
        .git
        .head_oid(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?
        .ok_or(BridgeError::InvalidInput)?;
    let commits = ctx
        .git
        .commits_between(
            &ctx.worktree,
            &resolved,
            &head,
            &ctx.cancel,
            MAX_REBASE_COMMITS + 1,
        )
        .await
        .map_err(git_error)?;
    if commits.is_empty() || commits.len() > MAX_REBASE_COMMITS {
        return Err(BridgeError::InvalidInput);
    }
    let available: Vec<RebaseCommit> = commits
        .into_iter()
        .map(|(id, subject)| RebaseCommit { id, subject })
        .collect();
    let preview = match steps {
        Some(steps) => Some(plan_rebase(&available, steps).map_err(|error| match error {
            RebaseError::UnknownCommit(_)
            | RebaseError::DuplicateCommit(_)
            | RebaseError::MissingCommit(_)
            | RebaseError::NothingToSquash(_)
            | RebaseError::EmptyResult => BridgeError::InvalidInput,
        })?),
        None => None,
    };
    Ok((resolved, available, preview))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RebaseCommitsResponse {
    base: String,
    commits: Vec<RebaseCommit>,
}

#[tauri::command]
pub(crate) async fn workspace_rebase_commits(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    base: String,
) -> Result<RebaseCommitsResponse, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    let (base, commits, _) = resolve_rebase(&ctx, &base, None).await?;
    Ok(RebaseCommitsResponse { base, commits })
}

#[tauri::command]
pub(crate) async fn workspace_rebase_simulate(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    base: String,
    steps: Vec<RebaseStepInput>,
) -> Result<RebasePreviewView, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    let steps = parse_rebase_steps(steps)?;
    let (_, _, preview) = resolve_rebase(&ctx, &base, Some(&steps)).await?;
    Ok(rebase_preview_view(
        &preview.ok_or(BridgeError::InvalidInput)?,
    ))
}

// ---------------------------------------------------------------------------
// Editing workflows
// ---------------------------------------------------------------------------

async fn build_stage_selection(
    ctx: &Context,
    path: String,
    unstage: bool,
    selection: Selection,
    diff_digest: &str,
) -> Result<PlanRequest, BridgeError> {
    validate_relative_path(&path).map_err(git_error)?;
    let context = ctx
        .git
        .diff_context(&ctx.location, &path, unstage, &ctx.cancel)
        .await
        .map_err(git_error)?;
    if context.digest != diff_digest {
        return Err(BridgeError::StaleDiff);
    }
    if context.binary {
        return Err(BridgeError::BinaryDiff);
    }
    if context.large {
        return Err(BridgeError::LargeDiff);
    }
    if selection.is_empty() {
        return Err(BridgeError::InvalidInput);
    }
    let base = match context.base_oid.as_deref() {
        Some(oid) => ctx
            .git
            .read_blob(&ctx.worktree, oid, &ctx.cancel)
            .await
            .map_err(git_error)?,
        None => Vec::new(),
    };
    let selected = if unstage {
        complement(&context.patch.hunks, &selection)
    } else {
        selection.clone()
    };
    let content = match apply_selection(&base, &context.patch.hunks, &selected) {
        Ok(content) => content,
        Err(PatchError::EmptySelection) => base.clone(),
        Err(PatchError::StaleContext) => return Err(BridgeError::Conflict),
        Err(PatchError::InvalidSelection | PatchError::Binary) => {
            return Err(BridgeError::InvalidInput);
        }
        Err(PatchError::MalformedHeader | PatchError::MalformedHunk) => {
            return Err(BridgeError::Unavailable);
        }
    };
    let exists = fs::symlink_metadata(ctx.worktree.join(&path)).is_ok();
    let intended = if content.is_empty()
        && ((unstage && context.base_oid.is_none()) || (!unstage && !exists))
    {
        None
    } else {
        Some(
            ctx.git
                .hash_blob(&ctx.worktree, &content, &ctx.cancel)
                .await
                .map_err(git_error)?,
        )
    };
    let summary = json!({
        "path": path,
        "unstage": unstage,
        "hunks": selection.len(),
        "lines": selected_lines(&selection),
        "intendedAfter": intended,
    });
    let detail = DesktopDetail::StageSelection {
        path: path.clone(),
        staged_source: unstage,
        patch_digest: context.digest,
        index_oid: context.index_oid.clone(),
        base_oid: context.base_oid.clone(),
        mode: context.mode,
        selection,
    };
    Ok(PlanRequest {
        target: path,
        detail,
        expected_before: context.index_oid,
        intended_after: intended,
        summary,
        before_head: None,
        undo_label: None,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StageSelectionInput {
    lines: BTreeMap<String, Vec<usize>>,
    diff_digest: String,
}

#[tauri::command]
pub(crate) async fn workspace_stage_selection(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    path: String,
    unstage: bool,
    selection: StageSelectionInput,
    approval: Option<String>,
) -> Result<ActionResponse, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    let (_lock, storage) = begin_mutation(&ctx, &approval)?;
    let lines = parse_selection(selection.lines)?;
    let request = build_stage_selection(&ctx, path, unstage, lines, &selection.diff_digest).await?;
    finish_action(&ctx, storage, approval, request).await
}

async fn build_stage_file(
    ctx: &Context,
    path: String,
    stage: bool,
) -> Result<PlanRequest, BridgeError> {
    validate_relative_path(&path).map_err(git_error)?;
    let stages = ctx
        .git
        .index_state(&ctx.worktree, &path, &ctx.cancel)
        .await
        .map_err(git_error)?;
    if stages.iter().any(|stage| stage.stage > 0) {
        return Err(BridgeError::Conflict);
    }
    let current = stages
        .iter()
        .find(|stage| stage.stage == 0 && stage.oid != "0".repeat(stage.oid.len()))
        .map(|stage| stage.oid.clone());
    let head_entry = ctx
        .git
        .head_entry(&ctx.worktree, &path, &ctx.cancel)
        .await
        .map_err(git_error)?;
    if stage {
        let metadata = match fs::symlink_metadata(ctx.worktree.join(&path)) {
            Ok(metadata) => Some(metadata),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err(BridgeError::Unavailable),
        };
        let intended = match metadata {
            Some(metadata) if metadata.is_file() || metadata.is_symlink() => Some(
                ctx.git
                    .worktree_blob_oid(&ctx.worktree, &path, &ctx.cancel)
                    .await
                    .map_err(git_error)?
                    .ok_or(BridgeError::InvalidInput)?,
            ),
            Some(metadata) if metadata.is_dir() => {
                if current.is_none() && head_entry.is_none() {
                    return Err(BridgeError::InvalidInput);
                }
                return Err(BridgeError::InvalidInput);
            }
            _ => {
                if current.is_none() && head_entry.is_none() {
                    return Err(BridgeError::InvalidInput);
                }
                None
            }
        };
        if intended == current {
            return Err(BridgeError::InvalidInput);
        }
        let detail = DesktopDetail::StageFile {
            path: path.clone(),
            expected_index: current.clone(),
            intended_index: intended.clone(),
        };
        let summary = json!({
            "path": path,
            "action": "stage",
            "expectedIndex": current,
            "intendedIndex": intended,
        });
        Ok(PlanRequest {
            target: path,
            detail,
            expected_before: current,
            intended_after: intended,
            summary,
            before_head: None,
            undo_label: None,
        })
    } else {
        let intended = head_entry.map(|(_, oid)| oid);
        if current == intended {
            return Err(BridgeError::InvalidInput);
        }
        let detail = DesktopDetail::UnstageFile {
            path: path.clone(),
            expected_index: current.clone(),
            intended_index: intended.clone(),
        };
        let summary = json!({
            "path": path,
            "action": "unstage",
            "expectedIndex": current,
            "intendedIndex": intended,
        });
        Ok(PlanRequest {
            target: path,
            detail,
            expected_before: current,
            intended_after: intended,
            summary,
            before_head: None,
            undo_label: None,
        })
    }
}

#[tauri::command]
pub(crate) async fn workspace_stage_file(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    path: String,
    staged: bool,
    approval: Option<String>,
) -> Result<ActionResponse, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    let (_lock, storage) = begin_mutation(&ctx, &approval)?;
    let request = build_stage_file(&ctx, path, staged).await?;
    finish_action(&ctx, storage, approval, request).await
}

async fn build_commit(
    ctx: &Context,
    message: String,
    sign: bool,
) -> Result<PlanRequest, BridgeError> {
    let message = message.trim_end().to_owned();
    if message.trim().is_empty() || message.len() > MAX_MESSAGE_BYTES || message.contains('\0') {
        return Err(BridgeError::InvalidInput);
    }
    let unmerged = ctx
        .git
        .unresolved_paths(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?;
    if !unmerged.is_empty() {
        return Err(BridgeError::UnresolvedConflicts);
    }
    let head = ctx
        .git
        .head_oid(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?;
    let (staged, digest) = ctx
        .git
        .staged_digest(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?;
    if !staged {
        return Err(BridgeError::InvalidInput);
    }
    let detail = DesktopDetail::Commit {
        message: message.clone(),
        sign,
        head_oid: head.clone(),
        staged_digest: digest,
    };
    let summary = json!({
        "message": message,
        "sign": sign,
        "head": head,
    });
    Ok(PlanRequest {
        target: "HEAD".to_owned(),
        detail,
        expected_before: head.clone(),
        intended_after: None,
        summary,
        before_head: head,
        undo_label: Some("Commit".to_owned()),
    })
}

#[tauri::command]
pub(crate) async fn workspace_commit(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    message: String,
    sign: bool,
    approval: Option<String>,
) -> Result<ActionResponse, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    let (_lock, storage) = begin_mutation(&ctx, &approval)?;
    let request = build_commit(&ctx, message, sign).await?;
    finish_action(&ctx, storage, approval, request).await
}

async fn build_sequence(
    ctx: &Context,
    revert: bool,
    commit: String,
) -> Result<PlanRequest, BridgeError> {
    let resolved = ctx
        .git
        .resolve_commit(&ctx.worktree, &commit, &ctx.cancel)
        .await
        .map_err(|_| BridgeError::InvalidInput)?;
    if ctx
        .git
        .operation_kind(&ctx.location, &ctx.cancel)
        .await
        .map_err(git_error)?
        != "none"
    {
        return Err(BridgeError::Conflict);
    }
    if !ctx
        .git
        .worktree_clean(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?
    {
        return Err(BridgeError::DirtyWorktree);
    }
    let head = ctx
        .git
        .head_oid(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?
        .ok_or(BridgeError::InvalidInput)?;
    let subject = ctx
        .git
        .commit_subject(&ctx.worktree, &resolved, &ctx.cancel)
        .await
        .map_err(git_error)?;
    let detail = if revert {
        DesktopDetail::Revert {
            commit: resolved.clone(),
        }
    } else {
        DesktopDetail::CherryPick {
            commit: resolved.clone(),
        }
    };
    Ok(PlanRequest {
        target: resolved.clone(),
        detail,
        expected_before: Some(head.clone()),
        intended_after: None,
        summary: json!({ "commit": resolved, "subject": subject }),
        before_head: Some(head),
        undo_label: Some(if revert { "Revert" } else { "Cherry-pick" }.to_owned()),
    })
}

async fn run_sequence(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    commit: String,
    approval: Option<String>,
    revert: bool,
) -> Result<ActionResponse, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    let (_lock, storage) = begin_mutation(&ctx, &approval)?;
    let request = build_sequence(&ctx, revert, commit).await?;
    finish_action(&ctx, storage, approval, request).await
}

#[tauri::command]
pub(crate) async fn workspace_cherry_pick(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    commit: String,
    approval: Option<String>,
) -> Result<ActionResponse, BridgeError> {
    run_sequence(window, repositories, handle, commit, approval, false).await
}

#[tauri::command]
pub(crate) async fn workspace_revert(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    commit: String,
    approval: Option<String>,
) -> Result<ActionResponse, BridgeError> {
    run_sequence(window, repositories, handle, commit, approval, true).await
}

async fn build_stash_apply(ctx: &Context, selector: String) -> Result<PlanRequest, BridgeError> {
    if ctx
        .git
        .operation_kind(&ctx.location, &ctx.cancel)
        .await
        .map_err(git_error)?
        != "none"
    {
        return Err(BridgeError::Conflict);
    }
    if !ctx
        .git
        .worktree_clean(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?
    {
        return Err(BridgeError::DirtyWorktree);
    }
    let head = ctx
        .git
        .head_oid(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?
        .ok_or(BridgeError::InvalidInput)?;
    let entry = ctx
        .git
        .stash_list(&ctx.location, &ctx.cancel)
        .await
        .map_err(git_error)?
        .into_iter()
        .find(|entry| entry.selector == selector)
        .ok_or(BridgeError::InvalidInput)?;
    let status = ctx
        .git
        .status_digest(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?;
    let target = entry.selector.clone();
    let detail = DesktopDetail::StashApply {
        selector: entry.selector.clone(),
        oid: entry.oid.clone(),
        expected_status: status.clone(),
        expected_head: Some(head.clone()),
    };
    let summary = json!({
        "selector": entry.selector,
        "oid": entry.oid,
        "message": entry.message,
    });
    Ok(PlanRequest {
        target,
        detail,
        expected_before: Some(status),
        intended_after: None,
        summary,
        before_head: None,
        undo_label: None,
    })
}

#[tauri::command]
pub(crate) async fn workspace_stash_apply(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    selector: String,
    approval: Option<String>,
) -> Result<ActionResponse, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    let (_lock, storage) = begin_mutation(&ctx, &approval)?;
    let request = build_stash_apply(&ctx, selector).await?;
    finish_action(&ctx, storage, approval, request).await
}

fn render_rebase_todo(steps: &[RebaseStep]) -> String {
    let mut todo = String::new();
    for step in steps {
        match &step.action {
            RebaseAction::Pick => todo.push_str(&format!("pick {}\n", step.id)),
            RebaseAction::Reword { message } => {
                todo.push_str(&format!("pick {}\n", step.id));
                if let Some(message) = message.as_deref() {
                    let escaped = message.replace('\'', "'\\''");
                    todo.push_str(&format!(
                        "exec git commit --amend --no-verify -m '{escaped}'\n"
                    ));
                }
            }
            RebaseAction::Squash => todo.push_str(&format!("squash {}\n", step.id)),
            RebaseAction::Fixup => todo.push_str(&format!("fixup {}\n", step.id)),
            RebaseAction::Drop => todo.push_str(&format!("drop {}\n", step.id)),
        }
    }
    todo
}

async fn build_rebase(
    ctx: &Context,
    base: String,
    steps: Vec<RebaseStep>,
) -> Result<PlanRequest, BridgeError> {
    if ctx
        .git
        .operation_kind(&ctx.location, &ctx.cancel)
        .await
        .map_err(git_error)?
        != "none"
    {
        return Err(BridgeError::Conflict);
    }
    if !ctx
        .git
        .worktree_clean(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?
    {
        return Err(BridgeError::DirtyWorktree);
    }
    let head = ctx
        .git
        .head_oid(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?
        .ok_or(BridgeError::InvalidInput)?;
    let (resolved, _, preview) = resolve_rebase(ctx, &base, Some(&steps)).await?;
    let todo = render_rebase_todo(&steps);
    let detail = DesktopDetail::Rebase {
        base: resolved.clone(),
        todo,
        expected_head: head.clone(),
    };
    let summary = json!({
        "base": resolved,
        "preview": rebase_preview_view(&preview.ok_or(BridgeError::InvalidInput)?),
    });
    Ok(PlanRequest {
        target: resolved,
        detail,
        expected_before: Some(head.clone()),
        intended_after: None,
        summary,
        before_head: Some(head),
        undo_label: Some("Rebase".to_owned()),
    })
}

#[tauri::command]
pub(crate) async fn workspace_rebase(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    base: String,
    steps: Vec<RebaseStepInput>,
    approval: Option<String>,
) -> Result<ActionResponse, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    let (_lock, storage) = begin_mutation(&ctx, &approval)?;
    let steps = parse_rebase_steps(steps)?;
    let request = build_rebase(&ctx, base, steps).await?;
    finish_action(&ctx, storage, approval, request).await
}

// ---------------------------------------------------------------------------
// Conflicts
// ---------------------------------------------------------------------------

async fn build_conflict_resolve(
    ctx: &Context,
    path: String,
    hunks: BTreeMap<usize, String>,
    whole: Option<String>,
    confirm_binary: bool,
) -> Result<PlanRequest, BridgeError> {
    validate_relative_path(&path).map_err(git_error)?;
    let whole = whole.filter(|value| !value.is_empty());
    if let Some(choice) = whole.as_deref()
        && !matches!(choice, "current" | "incoming" | "both" | "delete")
    {
        return Err(BridgeError::InvalidInput);
    }
    let preview = ctx
        .git
        .preview_conflict_resolution(&ctx.location, &path, &hunks, whole.as_deref(), &ctx.cancel)
        .await
        .map_err(|error| match error {
            GitError::InvalidOutput(_) => BridgeError::InvalidInput,
            other => git_error(other),
        })?;
    if preview.binary && !confirm_binary {
        return Err(BridgeError::ConfirmationRequired);
    }
    let resolved_preview = preview
        .resolved_preview
        .as_ref()
        .map(|text| text.chars().take(2000).collect::<String>());
    let summary = json!({
        "path": path,
        "binary": preview.binary,
        "markers": hunks.len(),
        "whole": whole,
        "intendedAfter": preview.intended_after,
        "resolvedPreview": resolved_preview,
    });
    let detail = DesktopDetail::ConflictResolve {
        path: path.clone(),
        stages: preview.stages.clone(),
        file_digest: preview.file_digest.clone(),
        hunks,
        whole,
        confirm_binary,
    };
    Ok(PlanRequest {
        target: path,
        detail,
        expected_before: preview.file_digest,
        intended_after: preview.intended_after,
        summary,
        before_head: None,
        undo_label: None,
    })
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub(crate) async fn workspace_resolve_conflict(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    path: String,
    hunks: BTreeMap<String, String>,
    whole: Option<String>,
    confirm_binary: bool,
    approval: Option<String>,
) -> Result<ActionResponse, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    let (_lock, storage) = begin_mutation(&ctx, &approval)?;
    let hunks = parse_hunks(hunks)?;
    let request = build_conflict_resolve(&ctx, path, hunks, whole, confirm_binary).await?;
    finish_action(&ctx, storage, approval, request).await
}

async fn build_operation(ctx: &Context, action: &str) -> Result<PlanRequest, BridgeError> {
    let kind = ctx
        .git
        .operation_kind(&ctx.location, &ctx.cancel)
        .await
        .map_err(git_error)?;
    if kind == "none" || !matches!(action, "continue" | "abort") {
        return Err(BridgeError::InvalidInput);
    }
    if action == "continue" {
        let unmerged = ctx
            .git
            .unresolved_paths(&ctx.worktree, &ctx.cancel)
            .await
            .map_err(git_error)?;
        if !unmerged.is_empty() {
            return Err(BridgeError::UnresolvedConflicts);
        }
    }
    let head = ctx
        .git
        .head_oid(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?;
    let detail = if action == "continue" {
        DesktopDetail::OperationContinue {
            expected_kind: kind.clone(),
        }
    } else {
        DesktopDetail::OperationAbort {
            expected_kind: kind.clone(),
        }
    };
    Ok(PlanRequest {
        target: kind.clone(),
        detail,
        expected_before: head.clone(),
        intended_after: None,
        summary: json!({ "action": action, "operation": kind }),
        before_head: head,
        undo_label: (action == "continue").then(|| "Continue operation".to_owned()),
    })
}

#[tauri::command]
pub(crate) async fn workspace_operation(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    action: String,
    approval: Option<String>,
) -> Result<ActionResponse, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    let (_lock, storage) = begin_mutation(&ctx, &approval)?;
    let request = build_operation(&ctx, &action).await?;
    finish_action(&ctx, storage, approval, request).await
}

// ---------------------------------------------------------------------------
// Tags, remotes, submodules, signing-adjacent history management
// ---------------------------------------------------------------------------

async fn build_tag(
    ctx: &Context,
    action: &str,
    name: String,
    target: Option<String>,
    message: Option<String>,
) -> Result<PlanRequest, BridgeError> {
    if name.is_empty() || name.len() > 200 || name.contains('\0') {
        return Err(BridgeError::InvalidInput);
    }
    if !ctx
        .git
        .valid_tag_name(&ctx.worktree, &name, &ctx.cancel)
        .await
        .map_err(git_error)?
    {
        return Err(BridgeError::InvalidInput);
    }
    match action {
        "create" => {
            let resolved = match target.filter(|value| !value.is_empty()) {
                Some(target) => ctx
                    .git
                    .resolve_commit(&ctx.worktree, &target, &ctx.cancel)
                    .await
                    .map_err(|_| BridgeError::InvalidInput)?,
                None => ctx
                    .git
                    .head_oid(&ctx.worktree, &ctx.cancel)
                    .await
                    .map_err(git_error)?
                    .ok_or(BridgeError::InvalidInput)?,
            };
            if ctx
                .git
                .tag_commit(&ctx.worktree, &name, &ctx.cancel)
                .await
                .map_err(git_error)?
                .is_some()
            {
                return Err(BridgeError::InvalidInput);
            }
            let message = message
                .map(|message| message.trim().to_owned())
                .filter(|message| !message.is_empty());
            if let Some(message) = message.as_deref()
                && (message.len() > MAX_MESSAGE_BYTES || message.contains('\0'))
            {
                return Err(BridgeError::InvalidInput);
            }
            let annotated = message.is_some();
            let detail = DesktopDetail::TagCreate {
                name: name.clone(),
                target: resolved.clone(),
                message,
            };
            Ok(PlanRequest {
                target: name.clone(),
                detail,
                expected_before: None,
                intended_after: Some(resolved.clone()),
                summary: json!({
                    "action": "create",
                    "name": name,
                    "target": resolved,
                    "annotated": annotated,
                }),
                before_head: None,
                undo_label: None,
            })
        }
        "delete" => {
            let existing = ctx
                .git
                .tag_commit(&ctx.worktree, &name, &ctx.cancel)
                .await
                .map_err(git_error)?
                .ok_or(BridgeError::InvalidInput)?;
            let detail = DesktopDetail::TagDelete {
                name: name.clone(),
                target: existing.clone(),
            };
            Ok(PlanRequest {
                target: name.clone(),
                detail,
                expected_before: Some(existing),
                intended_after: None,
                summary: json!({ "action": "delete", "name": name }),
                before_head: None,
                undo_label: None,
            })
        }
        _ => Err(BridgeError::InvalidInput),
    }
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub(crate) async fn workspace_tag(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    action: String,
    name: String,
    target: Option<String>,
    message: Option<String>,
    approval: Option<String>,
) -> Result<ActionResponse, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    let (_lock, storage) = begin_mutation(&ctx, &approval)?;
    let request = build_tag(&ctx, &action, name, target, message).await?;
    finish_action(&ctx, storage, approval, request).await
}

fn valid_remote_url(url: &str) -> bool {
    if url.is_empty()
        || url.len() > 2048
        || url.starts_with('-')
        || url
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return false;
    }
    if let Some((scheme, rest)) = url.split_once("://") {
        if !matches!(
            scheme.to_ascii_lowercase().as_str(),
            "https" | "http" | "ssh" | "git" | "file"
        ) || rest.is_empty()
        {
            return false;
        }
        let authority = rest.split('/').next().unwrap_or(rest);
        if let Some((userinfo, _)) = authority.rsplit_once('@')
            && userinfo.contains(':')
        {
            return false;
        }
        return true;
    }
    if !url.contains(':') && url.starts_with('/') {
        return true;
    }
    if let Some((userinfo, _)) = url.split_once('@')
        && userinfo.contains(':')
    {
        return false;
    }
    url.contains(':')
}

async fn build_remote(
    ctx: &Context,
    action: &str,
    name: String,
    url: Option<String>,
) -> Result<PlanRequest, BridgeError> {
    if !ctx
        .git
        .valid_remote_name(&ctx.worktree, &name, &ctx.cancel)
        .await
        .map_err(git_error)?
    {
        return Err(BridgeError::InvalidInput);
    }
    match action {
        "add" => {
            let url = url
                .map(|url| url.trim().to_owned())
                .filter(|url| valid_remote_url(url))
                .ok_or(BridgeError::InvalidInput)?;
            if ctx
                .git
                .remote_url(&ctx.worktree, &name, &ctx.cancel)
                .await
                .map_err(git_error)?
                .is_some()
            {
                return Err(BridgeError::InvalidInput);
            }
            let detail = DesktopDetail::RemoteAdd {
                name: name.clone(),
                url: url.clone(),
            };
            Ok(PlanRequest {
                target: name.clone(),
                detail,
                expected_before: None,
                intended_after: Some(url.clone()),
                summary: json!({
                    "action": "add",
                    "name": name,
                    "url": redact_url(&url),
                }),
                before_head: None,
                undo_label: None,
            })
        }
        "remove" => {
            let existing = ctx
                .git
                .remote_url(&ctx.worktree, &name, &ctx.cancel)
                .await
                .map_err(git_error)?
                .ok_or(BridgeError::InvalidInput)?;
            let detail = DesktopDetail::RemoteRemove {
                name: name.clone(),
                url: existing.clone(),
            };
            Ok(PlanRequest {
                target: name.clone(),
                detail,
                expected_before: Some(existing.clone()),
                intended_after: None,
                summary: json!({
                    "action": "remove",
                    "name": name,
                    "url": redact_url(&existing),
                }),
                before_head: None,
                undo_label: None,
            })
        }
        _ => Err(BridgeError::InvalidInput),
    }
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub(crate) async fn workspace_remote(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    action: String,
    name: String,
    url: Option<String>,
    approval: Option<String>,
) -> Result<ActionResponse, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    let (_lock, storage) = begin_mutation(&ctx, &approval)?;
    let request = build_remote(&ctx, &action, name, url).await?;
    finish_action(&ctx, storage, approval, request).await
}

async fn build_submodule_update(
    ctx: &Context,
    recursive: bool,
) -> Result<PlanRequest, BridgeError> {
    let advanced = ctx
        .git
        .advanced_view(&ctx.location, &ctx.cancel)
        .await
        .map_err(git_error)?;
    if advanced.submodules.is_empty() {
        return Err(BridgeError::InvalidInput);
    }
    let (signature, clean) = ctx
        .git
        .submodule_signature(&ctx.location, &ctx.cancel)
        .await
        .map_err(git_error)?;
    if clean {
        return Err(BridgeError::InvalidInput);
    }
    let detail = DesktopDetail::SubmoduleUpdate {
        recursive,
        expected_signature: signature.clone(),
    };
    Ok(PlanRequest {
        target: "submodules".to_owned(),
        detail,
        expected_before: Some(signature),
        intended_after: None,
        summary: json!({
            "recursive": recursive,
            "requiresNetworkApproval": true,
            "submodules": advanced.submodules,
        }),
        before_head: None,
        undo_label: None,
    })
}

#[tauri::command]
pub(crate) async fn workspace_submodule_update(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    recursive: bool,
    approval: Option<String>,
) -> Result<ActionResponse, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    let (_lock, storage) = begin_mutation(&ctx, &approval)?;
    let request = build_submodule_update(&ctx, recursive).await?;
    finish_action(&ctx, storage, approval, request).await
}

// ---------------------------------------------------------------------------
// Undo / redo
// ---------------------------------------------------------------------------

#[tauri::command]
pub(crate) async fn workspace_history_move(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    direction: String,
    approval: Option<String>,
) -> Result<ActionResponse, BridgeError> {
    let ctx = context(&repositories, &window, &handle)?;
    history_move(&ctx, &direction, approval).await
}

async fn history_move(
    ctx: &Context,
    direction: &str,
    approval: Option<String>,
) -> Result<ActionResponse, BridgeError> {
    let undo = match direction {
        "undo" => true,
        "redo" => false,
        _ => return Err(BridgeError::InvalidInput),
    };
    let record = {
        let history = lock_history(&ctx.binding)?;
        if undo {
            history.undo.last().cloned()
        } else {
            history.redo.last().cloned()
        }
    }
    .ok_or(BridgeError::InvalidInput)?;
    let head = ctx
        .git
        .head_oid(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?;
    let clean = ctx
        .git
        .worktree_clean(&ctx.worktree, &ctx.cancel)
        .await
        .map_err(git_error)?;
    let (from, to) = if undo {
        (record.after.clone(), record.before.clone())
    } else {
        (record.before.clone(), record.after.clone())
    };
    if !clean
        || head.as_deref() != Some(from.as_str())
        || ctx
            .git
            .symbolic_head(&ctx.worktree, &ctx.cancel)
            .await
            .map_err(git_error)?
            != record.branch
        || ctx
            .git
            .operation_kind(&ctx.location, &ctx.cancel)
            .await
            .map_err(git_error)?
            != "none"
    {
        return Err(BridgeError::Conflict);
    }
    let detail = if undo {
        DesktopDetail::Undo {
            from: from.clone(),
            to: to.clone(),
        }
    } else {
        DesktopDetail::Redo {
            from: from.clone(),
            to: to.clone(),
        }
    };
    let request = PlanRequest {
        target: direction.to_owned(),
        detail,
        expected_before: Some(from.clone()),
        intended_after: Some(to.clone()),
        summary: json!({ "direction": direction, "label": record.label, "from": from, "to": to }),
        before_head: Some(from),
        undo_label: None,
    };
    let (_lock, storage) = begin_mutation(ctx, &approval)?;
    let response = finish_action(ctx, storage, approval, request).await?;
    if response.applied {
        let mut history = lock_history(&ctx.binding)?;
        if undo {
            if let Some(record) = history.undo.pop() {
                history.redo.push(record);
            }
        } else if let Some(record) = history.redo.pop() {
            history.undo.push(record);
        }
    }
    Ok(response)
}

// ---------------------------------------------------------------------------
// Worktree switching and window binding
// ---------------------------------------------------------------------------

#[tauri::command]
pub(crate) async fn workspace_bind_path(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    path: String,
) -> Result<crate::repositories::RepositoryView, BridgeError> {
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err(BridgeError::InvalidInput);
    }
    repositories
        .switch_worktree(window.label(), &handle, path)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::Path, process::Command, sync::OnceLock};
    use tempfile::TempDir;

    static STATE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    static ENV_LOCK: OnceLock<()> = OnceLock::new();

    // All workflow tests share process environment and the durable state directory.
    async fn lock_state() -> tokio::sync::MutexGuard<'static, ()> {
        STATE_LOCK.lock().await
    }

    struct Fixture {
        _temp: TempDir,
        root: PathBuf,
        repo: PathBuf,
        global_config: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().expect("temporary directory");
            let root = dunce::canonicalize(temp.path()).expect("canonical temporary directory");
            let repo = root.join("repo");
            fs::create_dir(&repo).expect("repository directory");
            let state = root.join("state");
            let global_config = root.join("global-config");
            fs::write(&global_config, "").expect("empty global config");
            ENV_LOCK.get_or_init(|| {
                // SAFETY: tests serialize all environment changes behind STATE_LOCK.
                unsafe {
                    env::set_var("GIT_CONFIG_NOSYSTEM", "1");
                    env::set_var("GIT_TERMINAL_PROMPT", "0");
                }
            });
            // SAFETY: all workflow tests hold STATE_LOCK while running.
            unsafe {
                env::set_var("ARLOTT_STATE_DIR", &state);
                env::set_var("GIT_CONFIG_GLOBAL", &global_config);
            }
            let fixture = Self {
                _temp: temp,
                root,
                repo,
                global_config,
            };
            fixture.git(&["init", "--initial-branch=main", "--template="]);
            // The adapter strips GIT_CONFIG_* while fixture commands isolate global config.
            // Keep both sides on the same line endings for byte-exact assertions.
            fixture.git(&["config", "core.autocrlf", "false"]);
            fixture.git(&["config", "user.name", "Fixture"]);
            fixture.git(&["config", "user.email", "fixture@example.invalid"]);
            fixture.git(&["config", "commit.gpgsign", "false"]);
            fixture
        }

        fn write(&self, path: &str, content: &[u8]) {
            let full = self.repo.join(path);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent).expect("parent directory");
            }
            fs::write(full, content).expect("write fixture file");
        }

        fn run_in(&self, directory: &Path, args: &[&str]) -> String {
            let output = Command::new("git")
                .current_dir(directory)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", &self.global_config)
                .env("GIT_TERMINAL_PROMPT", "0")
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .expect("run fixture Git command");
            assert!(
                output.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        }

        fn git(&self, args: &[&str]) -> String {
            self.run_in(&self.repo, args)
        }

        fn try_git(&self, args: &[&str]) -> bool {
            Command::new("git")
                .current_dir(&self.repo)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", &self.global_config)
                .env("GIT_TERMINAL_PROMPT", "0")
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .expect("run fixture Git command")
                .status
                .success()
        }

        fn commit_all(&self, message: &str) -> String {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-m", message]);
            self.git(&["rev-parse", "HEAD"])
        }

        async fn context(&self) -> Context {
            self.context_for(&self.repo).await
        }

        async fn context_for(&self, path: &Path) -> Context {
            let registry = Repositories::default();
            registry.register("main").expect("register window");
            let view = registry
                .bind_path("main", path.to_path_buf())
                .await
                .expect("bind fixture");
            let binding = registry
                .binding("main", &view.handle)
                .expect("window binding");
            Context::new(binding).expect("workflow context")
        }
    }

    async fn preview(ctx: &Context, request: PlanRequest) -> ActionResponse {
        let storage = open_state().expect("state");
        finish_action(ctx, storage, None, request)
            .await
            .expect("preview")
    }

    async fn approve(
        ctx: &Context,
        request: PlanRequest,
        token: String,
    ) -> Result<ActionResponse, BridgeError> {
        let storage = open_state().expect("state");
        finish_action(ctx, storage, Some(token), request).await
    }

    fn line_selection(input: &[(&str, &[usize])]) -> Selection {
        parse_selection(
            input
                .iter()
                .map(|(hunk, lines)| ((*hunk).to_owned(), lines.to_vec()))
                .collect(),
        )
        .expect("selection")
    }

    async fn stage_all(ctx: &Context, path: &str) -> ActionResponse {
        let preview_request = build_stage_file(ctx, path.to_owned(), true)
            .await
            .expect("stage preview");
        let token = preview(ctx, preview_request).await;
        let request = build_stage_file(ctx, path.to_owned(), true)
            .await
            .expect("stage request");
        approve(ctx, request, token.binding_digest)
            .await
            .expect("stage apply")
    }

    fn head(repo: &Fixture) -> String {
        repo.git(&["rev-parse", "HEAD"])
    }

    #[tokio::test]
    async fn partial_staging_keeps_unrelated_changes_and_rejects_stale_context() {
        let _guard = lock_state().await;
        let fixture = Fixture::new();
        fixture.write("file.txt", b"alpha\nbeta\ngamma\ndelta\n");
        fixture.write("other.txt", b"keep\n");
        fixture.commit_all("base");
        let ctx = fixture.context().await;

        fixture.write("file.txt", b"alpha\nBETA\ngamma\nnew\ndelta\n");
        fixture.write("other.txt", b"changed\n");
        stage_all(&ctx, "other.txt").await;

        let displayed = ctx
            .git
            .diff_context(&ctx.location, "file.txt", false, &ctx.cancel)
            .await
            .expect("displayed unstaged diff")
            .view();
        let selection = line_selection(&[("0", &[4])]);
        let request = build_stage_selection(
            &ctx,
            "file.txt".into(),
            false,
            selection.clone(),
            &displayed.digest,
        )
        .await
        .expect("build partial stage");
        let response = preview(&ctx, request).await;
        assert!(response.preview && !response.applied);
        assert_eq!(
            fixture.git(&["diff", "--cached", "--name-only"]),
            "other.txt"
        );

        let request =
            build_stage_selection(&ctx, "file.txt".into(), false, selection, &displayed.digest)
                .await
                .expect("rebuild partial stage");
        let applied = approve(&ctx, request, response.binding_digest)
            .await
            .expect("apply partial stage");
        assert!(applied.applied && !applied.paused);
        let staged = fixture.git(&["show", ":file.txt"]);
        assert_eq!(staged, "alpha\nbeta\ngamma\nnew\ndelta");
        let staged_diff = fixture.git(&["diff", "--cached", "--", "file.txt"]);
        assert!(staged_diff.contains("+new"));
        assert!(!staged_diff.contains("BETA"));
        let unstaged_diff = fixture.git(&["diff", "--", "file.txt"]);
        assert!(unstaged_diff.contains("-beta"));
        assert!(unstaged_diff.contains("+BETA"));
        assert_eq!(
            fixture.git(&["diff", "--cached", "--name-only"]),
            "file.txt\nother.txt"
        );

        let staged_context = ctx
            .git
            .diff_context(&ctx.location, "file.txt", true, &ctx.cancel)
            .await
            .expect("staged diff context");
        let changed: Vec<usize> =
            arlott_application::changes::all_changes(&staged_context.patch.hunks)
                .get(&0)
                .expect("staged changed lines")
                .iter()
                .copied()
                .collect();
        let unstage_selection = line_selection(&[("0", &changed)]);
        let request = build_stage_selection(
            &ctx,
            "file.txt".into(),
            true,
            unstage_selection.clone(),
            &staged_context.digest,
        )
        .await
        .expect("build unstage selection");
        let token = preview(&ctx, request).await;
        let request = build_stage_selection(
            &ctx,
            "file.txt".into(),
            true,
            unstage_selection,
            &staged_context.digest,
        )
        .await
        .expect("unstage selection request");
        approve(&ctx, request, token.binding_digest)
            .await
            .expect("unstage selection");
        assert_eq!(
            fixture.git(&["diff", "--cached", "--name-only"]),
            "other.txt"
        );
        let unstaged_diff = fixture.git(&["diff", "--", "file.txt"]);
        assert!(unstaged_diff.contains("+BETA"));
        assert!(unstaged_diff.contains("+new"));

        // Positional indexes from the displayed patch must not select replacement text.
        fixture.write("file.txt", b"alpha\nBETA\ngamma\nreplacement\ndelta\n");
        let before_preview = build_stage_selection(
            &ctx,
            "file.txt".into(),
            false,
            line_selection(&[("0", &[4])]),
            &displayed.digest,
        )
        .await;
        assert!(matches!(before_preview, Err(BridgeError::StaleDiff)));
        assert_eq!(
            fixture.git(&["diff", "--cached", "--name-only"]),
            "other.txt"
        );
        fixture.write("file.txt", b"alpha\nBETA\ngamma\nnew\ndelta\n");

        // A stale patch is rejected in the effect when the file changes after preview.
        let selection = line_selection(&[("0", &[4])]);
        let stale_request =
            build_stage_selection(&ctx, "file.txt".into(), false, selection, &displayed.digest)
                .await
                .expect("stale preview request");
        let stale_token = preview(&ctx, stale_request).await;
        // Rebuild once to get the payload captured by the preview, then mutate context.
        let stale_request = build_stage_selection(
            &ctx,
            "file.txt".into(),
            false,
            line_selection(&[("0", &[4])]),
            &displayed.digest,
        )
        .await
        .expect("stale request clone");
        fixture.write("file.txt", b"changed context\nbeta\ngamma\ndelta\n");
        let failure = approve(&ctx, stale_request, stale_token.binding_digest).await;
        assert!(
            matches!(
                failure,
                Err(BridgeError::Conflict | BridgeError::PlanChanged)
            ),
            "{failure:?}"
        );
        assert_eq!(
            fixture.git(&["diff", "--cached", "--name-only"]),
            "other.txt"
        );

        let changed = ctx
            .git
            .diff_context(&ctx.location, "file.txt", false, &ctx.cancel)
            .await
            .expect("refreshed diff")
            .view();
        let unknown = build_stage_selection(
            &ctx,
            "file.txt".into(),
            false,
            line_selection(&[("9", &[0])]),
            &changed.digest,
        )
        .await;
        assert!(matches!(unknown, Err(BridgeError::InvalidInput)));
    }

    #[tokio::test]
    async fn rejects_binary_and_large_partial_edits_and_stages_binary_whole() {
        let _guard = lock_state().await;
        let fixture = Fixture::new();
        fixture.write("base.txt", b"base\n");
        fixture.commit_all("base");
        let ctx = fixture.context().await;

        fixture.write("binary.bin", b"\x00\x01\x02\x03");
        let view = ctx
            .git
            .diff_context(&ctx.location, "binary.bin", false, &ctx.cancel)
            .await
            .expect("binary diff view")
            .view();
        assert!(view.binary);
        let binary_selection = build_stage_selection(
            &ctx,
            "binary.bin".into(),
            false,
            line_selection(&[("0", &[0])]),
            &view.digest,
        )
        .await;
        assert!(matches!(binary_selection, Err(BridgeError::BinaryDiff)));
        stage_all(&ctx, "binary.bin").await;
        assert!(
            ctx.git
                .index_state(&ctx.worktree, "binary.bin", &ctx.cancel)
                .await
                .expect("binary index")
                .iter()
                .any(|stage| stage.stage == 0)
        );

        let large: String = (0..30_000).map(|index| format!("line {index}\n")).collect();
        fixture.write("large.txt", large.as_bytes());
        let view = ctx
            .git
            .diff_context(&ctx.location, "large.txt", false, &ctx.cancel)
            .await
            .expect("large diff view")
            .view();
        assert!(view.large);
        let large_selection = build_stage_selection(
            &ctx,
            "large.txt".into(),
            false,
            line_selection(&[("0", &[0])]),
            &view.digest,
        )
        .await;
        assert!(matches!(large_selection, Err(BridgeError::LargeDiff)));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn signs_a_rename_and_follows_history_across_it() {
        let _guard = lock_state().await;
        let fixture = Fixture::new();
        fixture.write("old.txt", b"original line\n");
        let initial = fixture.commit_all("initial");
        let key = fixture.root.join("signing");
        let key_path = key.to_str().unwrap();
        assert!(
            Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-f", key_path])
                .status()
                .unwrap()
                .success()
        );
        fixture.git(&["config", "gpg.format", "ssh"]);
        fixture.git(&["config", "user.signingkey", key_path]);
        let public = fs::read_to_string(key.with_extension("pub")).unwrap();
        let allowed = fixture.root.join("allowed");
        fs::write(&allowed, format!("fixture@example.invalid {public}")).unwrap();
        fixture.git(&[
            "config",
            "gpg.ssh.allowedSignersFile",
            allowed.to_str().unwrap(),
        ]);
        fixture.git(&["mv", "old.txt", "new.txt"]);
        let ctx = fixture.context().await;
        let request = || build_commit(&ctx, "rename".into(), true);
        let token = preview(&ctx, request().await.unwrap()).await;
        approve(&ctx, request().await.unwrap(), token.binding_digest)
            .await
            .unwrap();
        fixture.git(&["verify-commit", "HEAD"]);
        let history = ctx
            .git
            .file_history(&ctx.location, "new.txt", &ctx.cancel)
            .await
            .unwrap();
        assert_eq!(history[0].from_path.as_deref(), Some("old.txt"));
        assert_eq!(history[1].commit, initial);
        let blame = ctx
            .git
            .blame(&ctx.location, "new.txt", &ctx.cancel)
            .await
            .unwrap();
        assert_eq!(blame.lines[0].commit, initial);
        fixture.git(&["switch", "-c", "delete", &initial]);
        fixture.git(&["rm", "old.txt"]);
        fixture.commit_all("delete");
        fixture.git(&["switch", "main"]);
        assert!(!fixture.try_git(&["merge", "delete"]));
        let resolve = || {
            build_conflict_resolve(
                &ctx,
                "new.txt".into(),
                BTreeMap::new(),
                Some("current".into()),
                false,
            )
        };
        let token = preview(&ctx, resolve().await.unwrap()).await;
        approve(&ctx, resolve().await.unwrap(), token.binding_digest)
            .await
            .unwrap();
        assert_eq!(fixture.git(&["ls-files", "-u"]), "");
        assert_eq!(fixture.git(&["show", ":new.txt"]), "original line");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn literal_paths_and_symlink_boundaries() {
        let _guard = lock_state().await;
        let fixture = Fixture::new();
        fixture.write("base", b"base");
        fixture.commit_all("initial");
        let ctx = fixture.context().await;
        fixture.write("*.txt", b"selected");
        fixture.write("other.txt", b"unrelated");
        stage_all(&ctx, "*.txt").await;
        assert_eq!(fixture.git(&["diff", "--cached", "--name-only"]), "*.txt");
        std::os::unix::fs::symlink(&fixture.root, fixture.repo.join("outside")).unwrap();
        assert!(arlott_git::desktop::file_digest(&fixture.repo, "outside/base").is_err());
        assert!(
            ctx.git
                .conflict_view(&ctx.location, "base", &ctx.cancel)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn commits_and_verifies_undo_redo_history() {
        let _guard = lock_state().await;
        let fixture = Fixture::new();
        fixture.write("file.txt", b"one\n");
        let initial = fixture.commit_all("initial");
        let ctx = fixture.context().await;

        fixture.write("file.txt", b"two\n");
        stage_all(&ctx, "file.txt").await;
        let request = build_commit(&ctx, "desktop commit\n".into(), false)
            .await
            .expect("commit preview");
        let response = preview(&ctx, request).await;
        let request = build_commit(&ctx, "desktop commit\n".into(), false)
            .await
            .expect("commit request");
        approve(&ctx, request, response.binding_digest)
            .await
            .expect("commit apply");
        let committed = head(&fixture);
        assert_ne!(committed, initial);
        assert_eq!(fixture.git(&["status", "--porcelain"]), "");
        let changes = ctx
            .git
            .working_changes(&ctx.location, &ctx.cancel)
            .await
            .expect("changes");
        assert!(changes.staged.is_empty() && changes.unstaged.is_empty());
        assert_eq!(fixture.git(&["log", "-1", "--format=%s"]), "desktop commit");

        let undo_preview = history_move(&ctx, "undo", None)
            .await
            .expect("undo preview");
        assert!(!undo_preview.applied);
        assert_eq!(head(&fixture), committed);
        fixture.git(&["switch", "-c", "same-tip"]);
        assert!(
            history_move(&ctx, "undo", Some(undo_preview.binding_digest.clone()))
                .await
                .is_err()
        );
        assert_eq!(head(&fixture), committed);
        fixture.git(&["switch", "-"]);
        let undo = history_move(&ctx, "undo", Some(undo_preview.binding_digest))
            .await
            .expect("undo apply");
        assert!(undo.applied);
        assert_eq!(head(&fixture), initial);
        let redo_preview = history_move(&ctx, "redo", None)
            .await
            .expect("redo preview");
        let redo = history_move(&ctx, "redo", Some(redo_preview.binding_digest))
            .await
            .expect("redo apply");
        assert!(redo.applied);
        assert_eq!(head(&fixture), committed);

        // A new history-changing action clears redo and keeps undo.
        let undo_preview = history_move(&ctx, "undo", None)
            .await
            .expect("second undo preview");
        history_move(&ctx, "undo", Some(undo_preview.binding_digest))
            .await
            .expect("second undo");
        fixture.write("file.txt", b"three\n");
        stage_all(&ctx, "file.txt").await;
        let request = build_commit(&ctx, "second commit".into(), false)
            .await
            .expect("second preview");
        let token = preview(&ctx, request).await;
        let request = build_commit(&ctx, "second commit".into(), false)
            .await
            .expect("second commit");
        approve(&ctx, request, token.binding_digest)
            .await
            .expect("second apply");
        let history = lock_history(&ctx.binding).expect("undo history");
        assert!(history.redo.is_empty());
        assert_eq!(
            history.undo.last().map(|record| record.label.as_str()),
            Some("Commit")
        );
    }

    #[tokio::test]
    async fn merge_conflict_resolution_hunks_and_continue() {
        let _guard = lock_state().await;
        let fixture = Fixture::new();
        fixture.write("common.txt", b"base\n");
        fixture.commit_all("base");
        fixture.git(&["checkout", "-b", "feature"]);
        fixture.write("common.txt", b"feature\n");
        fixture.commit_all("feature");
        fixture.git(&["checkout", "main"]);
        fixture.write("common.txt", b"main\n");
        fixture.commit_all("main");
        assert!(!fixture.try_git(&["merge", "feature"]));
        let ctx = fixture.context().await;

        let view = ctx
            .git
            .conflict_view(&ctx.location, "common.txt", &ctx.cancel)
            .await
            .expect("conflict view");
        assert_eq!(view.kind, "both-modified");
        assert!(!view.binary);
        assert_eq!(view.markers.len(), 1);
        assert!(view.stages.contains_key("1"));
        assert!(view.stages.contains_key("2"));
        assert!(view.stages.contains_key("3"));
        assert!(matches!(
            build_operation(&ctx, "continue").await,
            Err(BridgeError::UnresolvedConflicts)
        ));

        let parsed_hunks =
            parse_hunks(BTreeMap::from([("0".to_owned(), "current".to_owned())])).expect("hunks");
        let request =
            build_conflict_resolve(&ctx, "common.txt".into(), parsed_hunks.clone(), None, false)
                .await
                .expect("conflict preview");
        let response = preview(&ctx, request).await;
        let request = build_conflict_resolve(&ctx, "common.txt".into(), parsed_hunks, None, false)
            .await
            .expect("conflict request");
        approve(&ctx, request, response.binding_digest)
            .await
            .expect("resolve conflict");
        assert_eq!(fixture.git(&["show", ":common.txt"]), "main");
        assert_eq!(fixture.git(&["ls-files", "--unmerged"]), "");
        assert_eq!(fixture.git(&["status", "--porcelain"]), "");

        let request = build_operation(&ctx, "continue")
            .await
            .expect("continue preview");
        let token = preview(&ctx, request).await;
        let request = build_operation(&ctx, "continue")
            .await
            .expect("continue request");
        let continued = approve(&ctx, request, token.binding_digest)
            .await
            .expect("continue merge");
        assert!(continued.applied && !continued.paused);
        assert_eq!(continued.operation, "none");
        let parents = fixture.git(&["rev-list", "--parents", "-n", "1", "HEAD"]);
        assert_eq!(parents.split_whitespace().count(), 3);
    }

    #[tokio::test]
    async fn binary_and_delete_conflicts_require_explicit_choices() {
        let _guard = lock_state().await;
        let fixture = Fixture::new();
        fixture.write("binary.bin", b"\x00base");
        fixture.write("gone.txt", b"base\n");
        fixture.commit_all("base");
        fixture.git(&["checkout", "-b", "feature"]);
        fixture.write("binary.bin", b"\x00feature");
        fixture.git(&["rm", "gone.txt"]);
        fixture.commit_all("feature");
        fixture.git(&["checkout", "main"]);
        fixture.write("binary.bin", b"\x00main");
        fixture.write("gone.txt", b"main change\n");
        fixture.commit_all("main");
        assert!(!fixture.try_git(&["merge", "feature"]));
        let ctx = fixture.context().await;

        let binary = ctx
            .git
            .conflict_view(&ctx.location, "binary.bin", &ctx.cancel)
            .await
            .expect("binary view");
        assert!(binary.binary);
        assert!(binary.markers.is_empty());
        let error = build_conflict_resolve(
            &ctx,
            "binary.bin".into(),
            BTreeMap::new(),
            Some("current".into()),
            false,
        )
        .await;
        assert!(matches!(error, Err(BridgeError::ConfirmationRequired)));
        let request = build_conflict_resolve(
            &ctx,
            "binary.bin".into(),
            BTreeMap::new(),
            Some("current".into()),
            true,
        )
        .await
        .expect("binary resolve preview");
        let token = preview(&ctx, request).await;
        let request = build_conflict_resolve(
            &ctx,
            "binary.bin".into(),
            BTreeMap::new(),
            Some("current".into()),
            true,
        )
        .await
        .expect("binary resolve");
        approve(&ctx, request, token.binding_digest)
            .await
            .expect("resolve binary");
        assert_eq!(
            fs::read(fixture.repo.join("binary.bin")).expect("binary file"),
            b"\x00main"
        );

        let deleted = ctx
            .git
            .conflict_view(&ctx.location, "gone.txt", &ctx.cancel)
            .await
            .expect("delete view");
        assert_eq!(deleted.kind, "deleted-by-incoming");
        let request = build_conflict_resolve(
            &ctx,
            "gone.txt".into(),
            BTreeMap::new(),
            Some("incoming".into()),
            false,
        )
        .await
        .expect("delete resolve preview");
        let token = preview(&ctx, request).await;
        let request = build_conflict_resolve(
            &ctx,
            "gone.txt".into(),
            BTreeMap::new(),
            Some("incoming".into()),
            false,
        )
        .await
        .expect("delete resolve");
        approve(&ctx, request, token.binding_digest)
            .await
            .expect("resolve delete");
        assert!(!fixture.repo.join("gone.txt").exists());
        let request = build_operation(&ctx, "continue")
            .await
            .expect("continue preview");
        let token = preview(&ctx, request).await;
        let request = build_operation(&ctx, "continue").await.expect("continue");
        approve(&ctx, request, token.binding_digest)
            .await
            .expect("finish merge");
        assert_eq!(fixture.git(&["status", "--porcelain"]), "");
    }

    #[tokio::test]
    async fn interactive_rebase_reorders_squashes_reworks_and_drops() {
        let _guard = lock_state().await;
        let fixture = Fixture::new();
        fixture.write("base.txt", b"base\n");
        let base = fixture.commit_all("base");
        fixture.git(&["checkout", "-b", "topic"]);
        fixture.write("a.txt", b"a\n");
        let b = fixture.commit_all("B");
        fixture.write("b.txt", b"b\n");
        let c = fixture.commit_all("C");
        fixture.write("c.txt", b"c\n");
        let d = fixture.commit_all("D");
        fixture.write("d.txt", b"d\n");
        let e = fixture.commit_all("E");
        let ctx = fixture.context().await;

        let preview_request = build_rebase(
            &ctx,
            base.clone(),
            parse_rebase_steps(vec![
                RebaseStepInput {
                    id: e.clone(),
                    action: "reword".into(),
                    message: Some("Reworded E".into()),
                },
                RebaseStepInput {
                    id: b.clone(),
                    action: "pick".into(),
                    message: None,
                },
                RebaseStepInput {
                    id: c.clone(),
                    action: "squash".into(),
                    message: None,
                },
                RebaseStepInput {
                    id: d.clone(),
                    action: "drop".into(),
                    message: None,
                },
            ])
            .expect("steps"),
        )
        .await
        .expect("rebase preview");
        let response = preview(&ctx, preview_request).await;
        assert!(response.preview && !response.applied);
        assert_eq!(head(&fixture), e);

        let request = build_rebase(
            &ctx,
            base,
            parse_rebase_steps(vec![
                RebaseStepInput {
                    id: e.clone(),
                    action: "reword".into(),
                    message: Some("Reworded E".into()),
                },
                RebaseStepInput {
                    id: b,
                    action: "pick".into(),
                    message: None,
                },
                RebaseStepInput {
                    id: c,
                    action: "squash".into(),
                    message: None,
                },
                RebaseStepInput {
                    id: d,
                    action: "drop".into(),
                    message: None,
                },
            ])
            .expect("steps"),
        )
        .await
        .expect("rebase request");
        let applied = approve(&ctx, request, response.binding_digest)
            .await
            .expect("apply rebase");
        assert!(applied.applied && !applied.paused);
        let log = fixture.git(&["log", "--format=%s", "--reverse", "HEAD"]);
        let messages: Vec<&str> = log.lines().collect();
        assert_eq!(messages[0], "base");
        assert_eq!(messages[1], "Reworded E");
        assert!(messages[2].starts_with('B'));
        assert_eq!(messages.len(), 3);
        assert!(fixture.repo.join("a.txt").exists());
        assert!(fixture.repo.join("b.txt").exists());
        assert!(!fixture.repo.join("c.txt").exists());
        assert!(fixture.repo.join("d.txt").exists());
        assert_eq!(fixture.git(&["status", "--porcelain"]), "");

        let undo_preview = history_move(&ctx, "undo", None)
            .await
            .expect("undo preview");
        history_move(&ctx, "undo", Some(undo_preview.binding_digest))
            .await
            .expect("undo rebase");
        assert_eq!(head(&fixture), e);
        assert!(fixture.repo.join("c.txt").exists());
        let redo_preview = history_move(&ctx, "redo", None)
            .await
            .expect("redo preview");
        history_move(&ctx, "redo", Some(redo_preview.binding_digest))
            .await
            .expect("redo rebase");
        assert!(!fixture.repo.join("c.txt").exists());
    }

    #[tokio::test]
    async fn rebase_conflict_resolves_continues_and_unresolved_blocks_continue() {
        let _guard = lock_state().await;
        let fixture = Fixture::new();
        fixture.write("x.txt", b"base\n");
        fixture.commit_all("base");
        fixture.git(&["checkout", "-b", "topic"]);
        fixture.write("x.txt", b"topic\n");
        let topic = fixture.commit_all("topic change");
        fixture.git(&["checkout", "main"]);
        fixture.write("x.txt", b"main\n");
        let main = fixture.commit_all("main change");
        fixture.git(&["checkout", "topic"]);
        let ctx = fixture.context().await;

        let request = build_rebase(
            &ctx,
            main.clone(),
            parse_rebase_steps(vec![RebaseStepInput {
                id: topic.clone(),
                action: "pick".into(),
                message: None,
            }])
            .expect("steps"),
        )
        .await
        .expect("rebase request");
        let token = preview(&ctx, request).await;
        let request = build_rebase(
            &ctx,
            main.clone(),
            parse_rebase_steps(vec![RebaseStepInput {
                id: topic.clone(),
                action: "pick".into(),
                message: None,
            }])
            .expect("steps"),
        )
        .await
        .expect("rebase request");
        let paused = approve(&ctx, request, token.binding_digest)
            .await
            .expect("rebase pause");
        assert!(paused.paused);
        assert_eq!(paused.operation, "rebase");
        assert!(matches!(
            build_operation(&ctx, "continue").await,
            Err(BridgeError::UnresolvedConflicts)
        ));

        let request = build_conflict_resolve(
            &ctx,
            "x.txt".into(),
            BTreeMap::new(),
            Some("incoming".into()),
            false,
        )
        .await
        .expect("resolve preview");
        let token = preview(&ctx, request).await;
        let request = build_conflict_resolve(
            &ctx,
            "x.txt".into(),
            BTreeMap::new(),
            Some("incoming".into()),
            false,
        )
        .await
        .expect("resolve request");
        approve(&ctx, request, token.binding_digest)
            .await
            .expect("resolve");
        assert_eq!(
            fs::read_to_string(fixture.repo.join("x.txt")).expect("resolved content"),
            "topic\n"
        );

        let request = build_operation(&ctx, "continue")
            .await
            .expect("continue preview");
        let token = preview(&ctx, request).await;
        let request = build_operation(&ctx, "continue")
            .await
            .expect("continue request");
        let continued = approve(&ctx, request, token.binding_digest)
            .await
            .expect("continue rebase");
        assert_eq!(continued.operation, "none");
        assert_eq!(fixture.git(&["rev-parse", "HEAD^"]), main);
        assert_eq!(fixture.git(&["log", "-1", "--format=%s"]), "topic change");
        assert_eq!(fixture.git(&["status", "--porcelain"]), "");
    }

    #[tokio::test]
    async fn cherry_pick_revert_conflict_abort_and_stash_apply() {
        let _guard = lock_state().await;
        let fixture = Fixture::new();
        fixture.write("base.txt", b"base\n");
        let base = fixture.commit_all("base");
        fixture.git(&["checkout", "-b", "feature"]);
        fixture.write("feature.txt", b"feature\n");
        let feature = fixture.commit_all("feature");
        fixture.git(&["checkout", "main"]);
        fixture.write("main.txt", b"main\n");
        fixture.commit_all("main");
        let ctx = fixture.context().await;

        let request = build_sequence(&ctx, false, feature.clone())
            .await
            .expect("pick preview");
        let token = preview(&ctx, request).await;
        let request = build_sequence(&ctx, false, feature.clone())
            .await
            .expect("pick request");
        approve(&ctx, request, token.binding_digest)
            .await
            .expect("cherry-pick");
        assert_eq!(
            fs::read_to_string(fixture.repo.join("feature.txt")).expect("picked file"),
            "feature\n"
        );
        let picked_head = head(&fixture);

        let request = build_sequence(&ctx, true, picked_head.clone())
            .await
            .expect("revert preview");
        let token = preview(&ctx, request).await;
        let request = build_sequence(&ctx, true, picked_head)
            .await
            .expect("revert request");
        approve(&ctx, request, token.binding_digest)
            .await
            .expect("revert");
        assert!(!fixture.repo.join("feature.txt").exists());
        assert!(
            fixture
                .git(&["log", "-1", "--format=%s"])
                .starts_with("Revert")
        );
        assert_eq!(fixture.git(&["status", "--porcelain"]), "");

        // Stash apply restores changes without dropping the stash.
        fixture.write("base.txt", b"stashed\n");
        fixture.git(&["stash", "push", "-m", "saved work"]);
        assert_eq!(fixture.git(&["status", "--porcelain"]), "");
        let stashes = ctx
            .git
            .stash_list(&ctx.location, &ctx.cancel)
            .await
            .expect("stashes");
        assert_eq!(stashes.len(), 1);
        let selector = stashes[0].selector.clone();
        let request = build_stash_apply(&ctx, selector.clone())
            .await
            .expect("stash preview");
        let token = preview(&ctx, request).await;
        let request = build_stash_apply(&ctx, selector.clone())
            .await
            .expect("stash request");
        let applied = approve(&ctx, request, token.binding_digest)
            .await
            .expect("stash apply");
        assert!(applied.applied);
        assert_eq!(
            fs::read_to_string(fixture.repo.join("base.txt")).expect("stashed content"),
            "stashed\n"
        );
        assert_eq!(
            ctx.git
                .stash_list(&ctx.location, &ctx.cancel)
                .await
                .expect("stashes")
                .len(),
            1
        );
        assert!(matches!(
            build_stash_apply(&ctx, selector).await,
            Err(BridgeError::DirtyWorktree)
        ));

        // Resolve the applied edit before the next operation.
        fixture.git(&["checkout", "--", "base.txt"]);
        fixture.git(&["checkout", "-b", "conflict", &base]);
        fixture.write("base.txt", b"conflict\n");
        let conflict_commit = fixture.commit_all("conflict change");
        fixture.git(&["checkout", "main"]);
        fixture.write("base.txt", b"main local\n");
        fixture.commit_all("main local");
        let request = build_sequence(&ctx, false, conflict_commit.clone())
            .await
            .expect("conflict pick preview");
        let token = preview(&ctx, request).await;
        let request = build_sequence(&ctx, false, conflict_commit)
            .await
            .expect("conflict pick request");
        let paused = approve(&ctx, request, token.binding_digest)
            .await
            .expect("conflict pick");
        assert!(paused.paused);
        assert_eq!(paused.operation, "cherry-pick");
        assert!(
            !ctx.git
                .unresolved_paths(&ctx.worktree, &ctx.cancel)
                .await
                .expect("unmerged")
                .is_empty()
        );
        let request = build_operation(&ctx, "abort").await.expect("abort preview");
        let token = preview(&ctx, request).await;
        let request = build_operation(&ctx, "abort").await.expect("abort request");
        let aborted = approve(&ctx, request, token.binding_digest)
            .await
            .expect("abort cherry-pick");
        assert_eq!(aborted.operation, "none");
        assert_eq!(fixture.git(&["status", "--porcelain"]), "");
        assert_eq!(fixture.git(&["log", "-1", "--format=%s"]), "main local");
    }

    #[tokio::test]
    async fn tags_remotes_lfs_submodules_and_signing_are_inspected_and_guarded() {
        let _guard = lock_state().await;
        let fixture = Fixture::new();
        fixture.write("base.txt", b"base\n");
        fixture.write("asset.bin", b"version https://git-lfs.github.com/spec/v1\noid sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nsize 42\n");
        fixture.write("content.bin", b"actual lfs payload");
        fixture.write(".gitattributes", b"*.bin filter=lfs\n");
        let initial = fixture.commit_all("base");
        let ctx = fixture.context().await;

        // Tags.
        let request = build_tag(&ctx, "create", "v1".into(), Some(initial.clone()), None)
            .await
            .expect("tag preview");
        let token = preview(&ctx, request).await;
        let request = build_tag(&ctx, "create", "v1".into(), Some(initial.clone()), None)
            .await
            .expect("tag request");
        approve(&ctx, request, token.binding_digest)
            .await
            .expect("create tag");
        assert_eq!(fixture.git(&["tag", "--list"]), "v1");
        let request = build_tag(
            &ctx,
            "create",
            "v2".into(),
            None,
            Some("Annotated release".into()),
        )
        .await
        .expect("annotated tag preview");
        let token = preview(&ctx, request).await;
        let request = build_tag(
            &ctx,
            "create",
            "v2".into(),
            None,
            Some("Annotated release".into()),
        )
        .await
        .expect("annotated tag request");
        approve(&ctx, request, token.binding_digest)
            .await
            .expect("annotated tag");
        let refs = ctx
            .git
            .refs_view(&ctx.location, &ctx.cancel)
            .await
            .expect("refs");
        assert_eq!(refs.tags.len(), 2);
        assert!(matches!(
            build_tag(&ctx, "create", "v1".into(), None, None).await,
            Err(BridgeError::InvalidInput)
        ));
        let request = build_tag(&ctx, "delete", "v1".into(), None, None)
            .await
            .expect("delete tag preview");
        let token = preview(&ctx, request).await;
        let request = build_tag(&ctx, "delete", "v1".into(), None, None)
            .await
            .expect("delete tag");
        approve(&ctx, request, token.binding_digest)
            .await
            .expect("delete tag");
        assert_eq!(fixture.git(&["tag", "--list"]), "v2");

        // Remotes.
        assert!(matches!(
            build_remote(
                &ctx,
                "add",
                "origin".into(),
                Some("https://user:secret@example.com/repo.git".into())
            )
            .await,
            Err(BridgeError::InvalidInput)
        ));
        let request = build_remote(
            &ctx,
            "add",
            "origin".into(),
            Some("https://example.com/repo.git".into()),
        )
        .await
        .expect("remote preview");
        let token = preview(&ctx, request).await;
        let request = build_remote(
            &ctx,
            "add",
            "origin".into(),
            Some("https://example.com/repo.git".into()),
        )
        .await
        .expect("remote request");
        approve(&ctx, request, token.binding_digest)
            .await
            .expect("add remote");
        assert_eq!(
            fixture.git(&["remote", "get-url", "origin"]),
            "https://example.com/repo.git"
        );
        let request = build_remote(&ctx, "remove", "origin".into(), None)
            .await
            .expect("remove preview");
        let token = preview(&ctx, request).await;
        let request = build_remote(&ctx, "remove", "origin".into(), None)
            .await
            .expect("remove request");
        approve(&ctx, request, token.binding_digest)
            .await
            .expect("remove remote");
        assert_eq!(fixture.git(&["remote"]), "");

        // LFS classification and signing configuration.
        let advanced = ctx
            .git
            .advanced_view(&ctx.location, &ctx.cancel)
            .await
            .expect("advanced view");
        assert!(
            advanced
                .lfs
                .files
                .iter()
                .all(|file| file.path.ends_with(".bin"))
        );
        let asset = advanced
            .lfs
            .files
            .iter()
            .find(|file| file.path == "asset.bin")
            .expect("asset classified");
        assert_eq!(asset.kind, "pointer");
        assert_eq!(asset.size, Some(42));
        let content = advanced
            .lfs
            .files
            .iter()
            .find(|file| file.path == "content.bin")
            .expect("content classified");
        assert_eq!(content.kind, "content");
        assert!(!advanced.signing.sign_commit);
        fixture.git(&["config", "commit.gpgsign", "true"]);
        fixture.git(&["config", "gpg.format", "ssh"]);
        fixture.git(&["config", "user.signingkey", "ssh-ed25519 AAAA"]);
        let advanced = ctx
            .git
            .advanced_view(&ctx.location, &ctx.cancel)
            .await
            .expect("signed view");
        assert!(advanced.signing.configured);
        assert!(advanced.signing.sign_commit);
        assert_eq!(advanced.signing.format.as_deref(), Some("ssh"));
        assert_eq!(advanced.signing.key.as_deref(), Some("ssh-ed25519 AAAA"));

        // Submodule inspection and update with a local child repository.
        let child = fixture.root.join("child");
        fs::create_dir(&child).expect("child directory");
        let run_child = |args: &[&str]| fixture.run_in(&child, args);
        run_child(&["init", "--initial-branch=main", "--template="]);
        run_child(&["config", "user.name", "Fixture"]);
        run_child(&["config", "user.email", "fixture@example.invalid"]);
        run_child(&["config", "commit.gpgsign", "false"]);
        fs::write(child.join("child.txt"), b"child one\n").expect("child file");
        run_child(&["add", "-A"]);
        run_child(&["commit", "-m", "child one"]);
        let child_head = fixture.run_in(&child, &["rev-parse", "HEAD"]);
        let child_text = child.to_str().expect("child path");
        fixture.git(&[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            child_text,
            "modules/child",
        ]);
        fixture.git(&["commit", "-m", "add submodule"]);
        let advanced = ctx
            .git
            .advanced_view(&ctx.location, &ctx.cancel)
            .await
            .expect("submodule view");
        assert_eq!(advanced.submodules.len(), 1);
        assert_eq!(
            advanced.submodules[0].recorded.as_deref(),
            Some(child_head.as_str())
        );
        assert_eq!(
            advanced.submodules[0].checked_out.as_deref(),
            Some(child_head.as_str())
        );
        assert_eq!(advanced.submodules[0].state, "clean");

        // Move the checked out child ahead of the recorded commit and repair it.
        fs::write(child.join("child.txt"), b"child two\n").expect("child change");
        run_child(&["add", "-A"]);
        run_child(&["commit", "-m", "child two"]);
        let newer = fixture.run_in(&child, &["rev-parse", "HEAD"]);
        let module = fixture.repo.join("modules/child");
        fixture.run_in(
            &module,
            &["-c", "protocol.file.allow=always", "fetch", "origin"],
        );
        fixture.run_in(&module, &["checkout", &newer]);
        let (_, clean) = ctx
            .git
            .submodule_signature(&ctx.location, &ctx.cancel)
            .await
            .expect("signature");
        assert!(!clean);
        let request = build_submodule_update(&ctx, true)
            .await
            .expect("submodule preview");
        let token = preview(&ctx, request).await;
        let request = build_submodule_update(&ctx, true)
            .await
            .expect("submodule request");
        approve(&ctx, request, token.binding_digest)
            .await
            .expect("submodule update");
        let advanced = ctx
            .git
            .advanced_view(&ctx.location, &ctx.cancel)
            .await
            .expect("updated view");
        assert_eq!(
            advanced.submodules[0].checked_out.as_deref(),
            Some(child_head.as_str())
        );
        assert_eq!(advanced.submodules[0].state, "clean");
    }

    #[tokio::test]
    async fn binds_linked_worktrees_and_cancels_the_previous_checkout() {
        let _guard = lock_state().await;
        let fixture = Fixture::new();
        fixture.write("base.txt", b"base\n");
        fixture.commit_all("base");
        let linked = fixture.root.join("linked");
        fixture.git(&[
            "worktree",
            "add",
            "-b",
            "linked-branch",
            linked.to_str().unwrap(),
        ]);
        let registry = Repositories::default();
        registry.register("main").expect("register");
        let first = registry
            .bind_path("main", fixture.repo.clone())
            .await
            .expect("bind main");
        assert!(
            registry
                .switch_worktree("main", &first.handle, fixture.root.clone())
                .await
                .is_err()
        );
        let second = registry
            .switch_worktree("main", &first.handle, linked.clone())
            .await
            .expect("bind linked worktree");
        let first_json = serde_json::to_value(&first).expect("serialized view");
        let second_json = serde_json::to_value(&second).expect("serialized view");
        assert_ne!(first_json["worktree"], second_json["worktree"]);
        assert_eq!(second_json["head"]["kind"], "branch");
        assert_eq!(second_json["head"]["name"], "linked-branch");
        assert!(registry.refresh("main", &first.handle).await.is_err());
        assert!(registry.refresh("main", &second.handle).await.is_ok());
    }
}

//! Hook task graph execution, event forwarding and bounded pre-push spooling.

use crate::{CancellationToken, Git, GitError};
use arlott_application::{
    git::RepositoryLocation,
    hooks::{
        HookEvent, HookTask, HookTaskAccess, HookTaskAuthorizationError, HookTaskAuthorizer,
        HookTaskMessage, validate_hook_graph,
    },
};
use command_group::AsyncCommandGroup;
use std::{
    collections::{BTreeMap, VecDeque},
    ffi::OsStr,
    fs,
    io::{self, Read as _},
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::{
        OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock, Semaphore,
        OwnedSemaphorePermit,
    },
    task::JoinSet,
    time::sleep,
};

const MAX_STDIN: usize = 1024 * 1024;
const MAX_MESSAGE: u64 = 256 * 1024;
const MAX_OUTPUT: usize = 32 * 1024 * 1024;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_CONCURRENT_READ_ONLY: usize = 4;
const RECURSION_ENV: &str = "ARLOTT_HOOK_ACTIVE";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PrePushRecord {
    pub local_ref: String,
    pub local_oid: String,
    pub remote_ref: String,
    pub remote_oid: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HookTaskStatus {
    Success,
    Failed,
    TimedOut,
    Cancelled,
    Skipped,
    Filtered,
    TrustDenied,
    TrustUnavailable,
}

impl HookTaskStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
            Self::Cancelled => "cancelled",
            Self::Skipped => "skipped",
            Self::Filtered => "filtered",
            Self::TrustDenied => "trust_denied",
            Self::TrustUnavailable => "trust_unavailable",
        }
    }
}

#[derive(Clone, Debug)]
pub struct HookTaskResult {
    pub id: String,
    pub status: HookTaskStatus,
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub findings: Vec<HookTaskMessage>,
    pub message: Option<String>,
}

impl HookTaskResult {
    fn simple(task: &HookTask, status: HookTaskStatus, message: impl Into<String>) -> Self {
        Self {
            id: task.id.clone(),
            status,
            exit_code: None,
            stdout: Vec::new(),
            stderr: Vec::new(),
            findings: Vec::new(),
            message: Some(message.into()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct HookRunOutcome {
    pub event: HookEvent,
    pub tasks: Vec<HookTaskResult>,
    pub pre_push_records: Vec<PrePushRecord>,
    pub skipped_recursion: bool,
    pub exit_code: u8,
}

impl HookRunOutcome {
    pub fn has_failures(&self) -> bool {
        self.exit_code != 0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookForwardOutcome {
    pub exit_code: i32,
}

#[derive(Debug, thiserror::Error)]
pub enum HookRunError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("a hook task was invalid: {0}")]
    InvalidTask(String),
    #[error("could not read hook input: {0}")]
    Input(String),
    #[error("could not read a hook task message file: {0}")]
    Message(String),
    #[error("hook execution failed internally: {0}")]
    Internal(String),
}

#[derive(Clone)]
struct SharedRun {
    git: Git,
    location: RepositoryLocation,
    worktree: PathBuf,
    event: HookEvent,
    args: Vec<String>,
    stdin: Vec<u8>,
    validation: arlott_application::hooks::HookValidation,
    records: Vec<PrePushRecord>,
    authorizer: Arc<dyn HookTaskAuthorizer>,
    cancel: CancellationToken,
    lock: Arc<RwLock<()>>,
    read_slots: Arc<Semaphore>,
    now: i64,
}

/// Parse and validate bounded pre-push standard input into ref update records.
pub fn parse_pre_push_records(input: &[u8]) -> Result<Vec<PrePushRecord>, HookRunError> {
    if input.len() > MAX_STDIN {
        return Err(HookRunError::Input(
            "pre-push input exceeds the 1 MiB limit".into(),
        ));
    }
    let text = std::str::from_utf8(input)
        .map_err(|_| HookRunError::Input("pre-push input is not UTF-8".into()))?;
    let mut records = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split(' ').collect();
        if fields.len() != 4 || fields.iter().any(|field| field.is_empty()) {
            return Err(HookRunError::Input(format!(
                "pre-push input line {} must contain local ref, local object, remote ref and remote object",
                index + 1
            )));
        }
        if !fields.iter().all(|field| {
            field
                .bytes()
                .all(|byte| !byte.is_ascii_control() && byte != b'\0')
        }) {
            return Err(HookRunError::Input(format!(
                "pre-push input line {} contains a control character",
                index + 1
            )));
        }
        if !is_oid(fields[1]) || !is_oid(fields[3]) {
            return Err(HookRunError::Input(format!(
                "pre-push input line {} has an invalid object ID",
                index + 1
            )));
        }
        records.push(PrePushRecord {
            local_ref: fields[0].to_owned(),
            local_oid: fields[1].to_owned(),
            remote_ref: fields[2].to_owned(),
            remote_oid: fields[3].to_owned(),
        });
    }
    Ok(records)
}

fn is_oid(value: &str) -> bool {
    (value.len() == 40 || value.len() == 64)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

/// Read at most the bounded hook input size from an arbitrary reader.
pub fn read_bounded_input(mut reader: impl io::Read) -> Result<Vec<u8>, HookRunError> {
    let mut bytes = Vec::new();
    reader
        .by_ref()
        .take((MAX_STDIN + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| HookRunError::Input(error.to_string()))?;
    if bytes.len() > MAX_STDIN {
        return Err(HookRunError::Input(
            "hook input exceeds the 1 MiB limit".into(),
        ));
    }
    Ok(bytes)
}

#[allow(clippy::too_many_arguments)]
pub async fn run_hook_tasks(
    git: &Git,
    location: &RepositoryLocation,
    event: HookEvent,
    tasks: Vec<HookTask>,
    validation: &arlott_application::hooks::HookValidation,
    args: &[String],
    stdin: &[u8],
    authorizer: Arc<dyn HookTaskAuthorizer>,
    cancel: &CancellationToken,
) -> Result<HookRunOutcome, HookRunError> {
    if std::env::var_os(RECURSION_ENV).is_some() {
        return Ok(HookRunOutcome {
            event,
            tasks: Vec::new(),
            pre_push_records: Vec::new(),
            skipped_recursion: true,
            exit_code: 0,
        });
    }
    let records = if event == HookEvent::PrePush {
        parse_pre_push_records(stdin)?
    } else {
        Vec::new()
    };
    validate_hook_graph(&tasks).map_err(HookRunError::InvalidTask)?;
    let worktree = location
        .worktree
        .clone()
        .ok_or_else(|| HookRunError::InvalidTask("hook tasks require a worktree".into()))?;
    let needs_paths = tasks
        .iter()
        .any(|task| !task.include.is_empty() || !task.exclude.is_empty());
    let paths = if needs_paths {
        relevant_paths(git, location, event, &records, cancel).await?
    } else {
        None
    };
    let filtered = tasks
        .iter()
        .map(|task| !matches_filters(task, &paths))
        .collect::<Vec<_>>();

    let mut results: Vec<Option<HookTaskResult>> = vec![None; tasks.len()];
    for (index, task) in tasks.iter().enumerate() {
        if filtered[index] {
            results[index] = Some(HookTaskResult::simple(
                task,
                HookTaskStatus::Filtered,
                "file filters did not select this task",
            ));
        }
    }

    // Trust checks happen before any task executes, and again immediately
    // before each executable is launched.
    let mut authorization_failures = Vec::new();
    for (index, task) in tasks.iter().enumerate() {
        if filtered[index] || !task.is_executable() {
            continue;
        }
        if let Err(error) = authorizer.authorize(event, task, args) {
            authorization_failures.push((index, error));
        }
    }
    if !authorization_failures.is_empty() {
        return Ok(trust_failure_outcome(
            event,
            &tasks,
            &filtered,
            results,
            records,
            authorization_failures,
        ));
    }
    if cancel.is_cancelled() {
        for (index, task) in tasks.iter().enumerate() {
            if results[index].is_none() {
                results[index] = Some(HookTaskResult::simple(
                    task,
                    HookTaskStatus::Cancelled,
                    "hook execution was cancelled",
                ));
            }
        }
        return Ok(build_outcome(event, tasks, results, records));
    }

    let shared = Arc::new(SharedRun {
        git: git.clone(),
        location: location.clone(),
        worktree,
        event,
        args: args.to_vec(),
        stdin: stdin.to_vec(),
        validation: validation.clone(),
        records: records.clone(),
        authorizer,
        cancel: cancel.clone(),
        lock: Arc::new(RwLock::new(())),
        read_slots: Arc::new(Semaphore::new(MAX_CONCURRENT_READ_ONLY)),
        now: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs() as i64),
    });

    let ids: BTreeMap<&str, usize> = tasks
        .iter()
        .enumerate()
        .map(|(index, task)| (task.id.as_str(), index))
        .collect();
    let mut dependents = vec![Vec::new(); tasks.len()];
    let mut remaining = vec![0usize; tasks.len()];
    for (index, task) in tasks.iter().enumerate() {
        for dependency in &task.after {
            let prerequisite = ids[dependency.as_str()];
            dependents[prerequisite].push(index);
            if !filtered[prerequisite] {
                remaining[index] += 1;
            }
        }
    }
    let mut ready: VecDeque<usize> = tasks
        .iter()
        .enumerate()
        .filter_map(|(index, _)| {
            (!filtered[index] && remaining[index] == 0).then_some(index)
        })
        .collect();
    let mut in_flight = JoinSet::new();
    let mut cancelled = false;

    loop {
        if !cancelled {
            while let Some(index) = ready.pop_front() {
                let task = tasks[index].clone();
                let shared = Arc::clone(&shared);
                in_flight.spawn(async move {
                    let result = execute_task(shared, task.clone()).await;
                    (index, result)
                });
            }
        }
        if in_flight.is_empty() {
            if cancelled {
                break;
            }
            if ready.is_empty() {
                break;
            }
            continue;
        }
        tokio::select! {
            biased;
            () = cancel.cancelled(), if !cancelled => {
                cancelled = true;
                for (index, task) in tasks.iter().enumerate() {
                    if results[index].is_none() {
                        results[index] = Some(HookTaskResult::simple(
                            task,
                            HookTaskStatus::Cancelled,
                            "hook execution was cancelled",
                        ));
                    }
                }
            }
            joined = in_flight.join_next() => {
                let Some(joined) = joined else { continue; };
                let (index, result) = joined
                    .map_err(|error| HookRunError::Internal(error.to_string()))?;
                if cancelled {
                    continue;
                }
                let succeeded = result.status == HookTaskStatus::Success
                    || result.status == HookTaskStatus::Filtered;
                results[index] = Some(result);
                if succeeded {
                    for &dependent in &dependents[index] {
                        if results[dependent].is_some() {
                            continue;
                        }
                        remaining[dependent] -= 1;
                        if remaining[dependent] == 0 && !cancelled {
                            ready.push_back(dependent);
                        }
                    }
                } else if !cancelled {
                    block_dependents(index, &tasks, &dependents, &mut results);
                }
            }
        }
    }

    Ok(build_outcome(event, tasks, results, records))
}

fn trust_failure_outcome(
    event: HookEvent,
    tasks: &[HookTask],
    filtered: &[bool],
    mut results: Vec<Option<HookTaskResult>>,
    records: Vec<PrePushRecord>,
    failures: Vec<(usize, HookTaskAuthorizationError)>,
) -> HookRunOutcome {
    let mut failed = BTreeMap::new();
    for (index, error) in failures {
        failed.insert(index, error);
    }
    for (index, task) in tasks.iter().enumerate() {
        if results[index].is_some() {
            continue;
        }
        if !filtered[index]
            && task.is_executable()
            && let Some(error) = failed.get(&index)
        {
            let (status, message) = match error {
                HookTaskAuthorizationError::Denied(message) => {
                    (HookTaskStatus::TrustDenied, message)
                }
                HookTaskAuthorizationError::Unavailable(message) => {
                    (HookTaskStatus::TrustUnavailable, message)
                }
            };
            results[index] = Some(HookTaskResult::simple(task, status, message.clone()));
        } else {
            results[index] = Some(HookTaskResult::simple(
                task,
                HookTaskStatus::Skipped,
                "skipped because another task failed trust validation",
            ));
        }
    }
    build_outcome(event, tasks.to_vec(), results, records)
}

fn block_dependents(
    failed: usize,
    tasks: &[HookTask],
    dependents: &[Vec<usize>],
    results: &mut [Option<HookTaskResult>],
) {
    let mut stack = dependents[failed].clone();
    while let Some(index) = stack.pop() {
        if results[index].is_some() {
            continue;
        }
        let task = &tasks[index];
        results[index] = Some(HookTaskResult::simple(
            task,
            HookTaskStatus::Skipped,
            format!("skipped because dependency {} did not succeed", tasks[failed].id),
        ));
        stack.extend(dependents[index].iter().copied());
    }
}

fn build_outcome(
    event: HookEvent,
    tasks: Vec<HookTask>,
    results: Vec<Option<HookTaskResult>>,
    pre_push_records: Vec<PrePushRecord>,
) -> HookRunOutcome {
    let tasks = results
        .into_iter()
        .zip(tasks.into_iter())
        .map(|(result, task)| {
            result.unwrap_or_else(|| {
                HookTaskResult::simple(&task, HookTaskStatus::Skipped, "task was not executed")
            })
        })
        .collect::<Vec<_>>();
    let trust_denied = tasks
        .iter()
        .any(|task| task.status == HookTaskStatus::TrustDenied);
    let trust_unavailable = tasks
        .iter()
        .any(|task| task.status == HookTaskStatus::TrustUnavailable);
    let cancelled = tasks
        .iter()
        .any(|task| task.status == HookTaskStatus::Cancelled);
    let failed = tasks.iter().any(|task| {
        matches!(
            task.status,
            HookTaskStatus::Failed | HookTaskStatus::TimedOut
        )
    });
    let exit_code = if cancelled {
        130
    } else if trust_denied {
        4
    } else if trust_unavailable {
        3
    } else if failed {
        1
    } else {
        0
    };
    HookRunOutcome {
        event,
        tasks,
        pre_push_records,
        skipped_recursion: false,
        exit_code,
    }
}

fn cancelled_task(task: &HookTask) -> HookTaskResult {
    HookTaskResult::simple(task, HookTaskStatus::Cancelled, "hook execution was cancelled")
}

async fn acquire_access(
    shared: &SharedRun,
    task: &HookTask,
) -> Result<(Option<OwnedSemaphorePermit>, AccessGuard), HookTaskResult> {
    if task.access == HookTaskAccess::ReadOnly {
        let permit = tokio::select! {
            biased;
            () = shared.cancel.cancelled() => return Err(cancelled_task(task)),
            permit = shared.read_slots.clone().acquire_owned() => {
                permit.map_err(|_| cancelled_task(task))?
            }
        };
        let guard = tokio::select! {
            biased;
            () = shared.cancel.cancelled() => return Err(cancelled_task(task)),
            guard = shared.lock.clone().read_owned() => guard,
        };
        Ok((Some(permit), AccessGuard::Read(guard)))
    } else {
        let guard = tokio::select! {
            biased;
            () = shared.cancel.cancelled() => return Err(cancelled_task(task)),
            guard = shared.lock.clone().write_owned() => guard,
        };
        Ok((None, AccessGuard::Write(guard)))
    }
}

async fn execute_task(shared: Arc<SharedRun>, task: HookTask) -> HookTaskResult {
    if shared.cancel.is_cancelled() {
        return cancelled_task(&task);
    }
    let (_read_slot, _guard) = match acquire_access(&shared, &task).await {
        Ok(access) => access,
        Err(result) => return result,
    };
    if shared.cancel.is_cancelled() {
        return cancelled_task(&task);
    }
    if let Some(builtin) = task.builtin {
        return execute_builtin(&shared, &task, builtin).await;
    }
    let executable = task.executable.as_deref().unwrap_or_default();
    if let Err(error) = shared.authorizer.authorize(shared.event, &task, &shared.args) {
        let (status, message) = match error {
            HookTaskAuthorizationError::Denied(message) => {
                (HookTaskStatus::TrustDenied, message)
            }
            HookTaskAuthorizationError::Unavailable(message) => {
                (HookTaskStatus::TrustUnavailable, message)
            }
        };
        return HookTaskResult::simple(&task, status, message);
    }
    let directory = match task.working_directory.as_deref() {
        Some(relative) => shared.worktree.join(relative),
        None => shared.worktree.clone(),
    };
    let directory = match (shared.worktree.canonicalize(), directory.canonicalize()) {
        (Ok(root), Ok(directory)) if directory.starts_with(&root) => directory,
        (Ok(_), Ok(_)) => {
            return HookTaskResult::simple(
                &task,
                HookTaskStatus::Failed,
                "task working directory escapes the worktree",
            );
        }
        (_, Err(error)) => {
            return HookTaskResult::simple(
                &task,
                HookTaskStatus::Failed,
                format!("task working directory is unavailable: {error}"),
            );
        }
        (Err(error), _) => {
            return HookTaskResult::simple(
                &task,
                HookTaskStatus::Failed,
                format!("worktree is unavailable: {error}"),
            );
        }
    };
    let mut args = task.args.clone();
    args.extend(shared.args.iter().cloned());
    let timeout = task
        .timeout_seconds
        .map(Duration::from_secs)
        .unwrap_or(DEFAULT_TIMEOUT);
    match run_process(
        executable,
        &args,
        &directory,
        &shared.stdin,
        timeout,
        &shared.cancel,
        shared.event,
    )
    .await
    {
        Ok(output) if output.status.success() => HookTaskResult {
            id: task.id.clone(),
            status: HookTaskStatus::Success,
            exit_code: output.status.code(),
            stdout: output.stdout,
            stderr: output.stderr,
            findings: Vec::new(),
            message: None,
        },
        Ok(output) => HookTaskResult {
            id: task.id.clone(),
            status: HookTaskStatus::Failed,
            exit_code: output.status.code(),
            stdout: output.stdout,
            stderr: output.stderr,
            findings: Vec::new(),
            message: Some(format!("task exited with {}", output.status)),
        },
        Err(ProcessFailure::Cancelled) => {
            HookTaskResult::simple(&task, HookTaskStatus::Cancelled, "hook task was cancelled")
        }
        Err(ProcessFailure::TimedOut) => HookTaskResult::simple(
            &task,
            HookTaskStatus::TimedOut,
            format!("task exceeded its {} second timeout", timeout.as_secs()),
        ),
        Err(ProcessFailure::OutputLimit) => HookTaskResult::simple(
            &task,
            HookTaskStatus::Failed,
            "task output exceeded the 32 MiB limit",
        ),
        Err(ProcessFailure::Failure(message)) => {
            HookTaskResult::simple(&task, HookTaskStatus::Failed, message)
        }
    }
}

#[allow(dead_code)]
enum AccessGuard {
    Read(OwnedRwLockReadGuard<()>),
    Write(OwnedRwLockWriteGuard<()>),
}

async fn execute_builtin(
    shared: &SharedRun,
    task: &HookTask,
    builtin: arlott_application::hooks::BuiltinHookTask,
) -> HookTaskResult {
    use arlott_application::hooks::BuiltinHookTask;
    match builtin {
        BuiltinHookTask::ValidateBranch => {
            let branch = if let Some(name) = task.args.first().or_else(|| shared.args.first()) {
                name.clone()
            } else {
                match shared
                    .git
                    .checked(
                        &shared.worktree,
                        &["symbolic-ref", "--quiet", "--short", "HEAD"],
                        &shared.cancel,
                    )
                    .await
                {
                    Ok(bytes) => match String::from_utf8(bytes) {
                        Ok(text) => text.trim_end_matches(['\r', '\n']).to_owned(),
                        Err(_) => {
                            return HookTaskResult::simple(
                                task,
                                HookTaskStatus::Failed,
                                "branch name is not UTF-8",
                            );
                        }
                    },
                    Err(_) => {
                        return HookTaskResult::simple(
                            task,
                            HookTaskStatus::Failed,
                            "cannot validate a detached HEAD branch; pass the branch name",
                        );
                    }
                }
            };
            findings_result(task, shared.validation.validate_branch(&branch))
        }
        BuiltinHookTask::ValidateCommit => {
            let Some(path) = task.args.first().or_else(|| shared.args.first()) else {
                return HookTaskResult::simple(
                    task,
                    HookTaskStatus::Failed,
                    "validate-commit requires a commit message file argument",
                );
            };
            let path = Path::new(path);
            let path = if path.is_absolute() {
                path.to_path_buf()
            } else {
                shared.worktree.join(path)
            };
            let message = match read_message(&path) {
                Ok(message) => message,
                Err(error) => {
                    return HookTaskResult::simple(
                        task,
                        HookTaskStatus::Failed,
                        error.to_string(),
                    );
                }
            };
            findings_result(task, shared.validation.validate_commit(&message))
        }
        BuiltinHookTask::ValidateHistory => {
            let mut findings = Vec::new();
            if task.args.len() >= 2 {
                match shared
                    .git
                    .history(
                        &shared.location,
                        &task.args[0],
                        &task.args[1],
                        true,
                        &[],
                        &shared.cancel,
                    )
                    .await
                {
                    Ok(range) => {
                        findings.extend(shared.validation.validate_history(&range, shared.now));
                    }
                    Err(error) => {
                        return HookTaskResult::simple(
                            task,
                            HookTaskStatus::Failed,
                            format!("history validation is unavailable: {error}"),
                        );
                    }
                }
            } else if shared.event == HookEvent::PrePush && !shared.records.is_empty() {
                for record in &shared.records {
                    if record.local_oid.bytes().all(|byte| byte == b'0') {
                        continue;
                    }
                    let range = if record.remote_oid.bytes().all(|byte| byte == b'0') {
                        shared
                            .git
                            .history_from_root(&shared.location, &record.local_oid, &shared.cancel)
                            .await
                    } else {
                        shared
                            .git
                            .history(
                                &shared.location,
                                &record.remote_oid,
                                &record.local_oid,
                                true,
                                &[],
                                &shared.cancel,
                            )
                            .await
                    };
                    match range {
                        Ok(range) => {
                            findings.extend(shared.validation.validate_history(&range, shared.now));
                        }
                        Err(error) => {
                            return HookTaskResult::simple(
                                task,
                                HookTaskStatus::Failed,
                                format!("history validation is unavailable: {error}"),
                            );
                        }
                    }
                }
            } else {
                return HookTaskResult::simple(
                    task,
                    HookTaskStatus::Failed,
                    "validate-history requires base and head arguments or a pre-push event",
                );
            }
            findings_result(task, findings)
        }
    }
}

fn findings_result(task: &HookTask, findings: Vec<HookTaskMessage>) -> HookTaskResult {
    let failed = findings
        .iter()
        .any(|finding| finding.severity == "error");
    HookTaskResult {
        id: task.id.clone(),
        status: if failed {
            HookTaskStatus::Failed
        } else {
            HookTaskStatus::Success
        },
        exit_code: failed.then_some(1),
        stdout: Vec::new(),
        stderr: Vec::new(),
        findings,
        message: None,
    }
}

fn read_message(path: &Path) -> Result<String, HookRunError> {
    let metadata = fs::metadata(path)
        .map_err(|error| HookRunError::Message(format!("{}: {error}", path.display())))?;
    if !metadata.is_file() {
        return Err(HookRunError::Message(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| io::Read::take(file, MAX_MESSAGE + 1).read_to_end(&mut bytes))
        .map_err(|error| HookRunError::Message(format!("{}: {error}", path.display())))?;
    if bytes.len() as u64 > MAX_MESSAGE {
        return Err(HookRunError::Message(format!(
            "{} exceeds the 256 KiB message limit",
            path.display()
        )));
    }
    String::from_utf8(bytes)
        .map_err(|_| HookRunError::Message(format!("{} is not UTF-8", path.display())))
}

async fn relevant_paths(
    git: &Git,
    location: &RepositoryLocation,
    event: HookEvent,
    records: &[PrePushRecord],
    cancel: &CancellationToken,
) -> Result<Option<Vec<String>>, HookRunError> {
    if event.uses_staged_paths() {
        let paths = git.staged_paths(location, cancel).await?;
        return Ok(Some(
            paths
                .into_iter()
                .map(|path| String::from_utf8_lossy(&path).into_owned())
                .collect(),
        ));
    }
    if event == HookEvent::PrePush && !records.is_empty() {
        let cwd = location.command_directory();
        let mut paths = Vec::new();
        for record in records {
            if record.local_oid.bytes().all(|byte| byte == b'0') {
                continue;
            }
            let bytes = if record.remote_oid.bytes().all(|byte| byte == b'0') {
                git.checked(
                    cwd,
                    &[
                        "-c",
                        "core.fsmonitor=false",
                        "ls-tree",
                        "-r",
                        "--name-only",
                        "-z",
                        &record.local_oid,
                    ],
                    cancel,
                )
                .await?
            } else {
                git.checked(
                    cwd,
                    &[
                        "-c",
                        "core.fsmonitor=false",
                        "diff",
                        "--name-only",
                        "--no-renames",
                        "-z",
                        &record.remote_oid,
                        &record.local_oid,
                        "--",
                    ],
                    cancel,
                )
                .await?
            };
            paths.extend(
                bytes
                    .split(|byte| *byte == 0)
                    .filter(|path| !path.is_empty())
                    .map(|path| String::from_utf8_lossy(path).into_owned()),
            );
        }
        paths.sort();
        paths.dedup();
        return Ok(Some(paths));
    }
    Ok(None)
}

fn matches_filters(task: &HookTask, paths: &Option<Vec<String>>) -> bool {
    if task.include.is_empty() && task.exclude.is_empty() {
        return true;
    }
    let Some(paths) = paths else {
        return false;
    };
    let selected: Vec<&String> = paths
        .iter()
        .filter(|path| !task.exclude.iter().any(|pattern| glob_match(pattern, path)))
        .collect();
    if task.include.is_empty() {
        return !selected.is_empty();
    }
    selected
        .iter()
        .any(|path| task.include.iter().any(|pattern| glob_match(pattern, path)))
}

fn glob_match(pattern: &str, path: &str) -> bool {
    let pattern = pattern.replace('\\', "/");
    let pattern: Vec<&str> = pattern.split('/').filter(|part| !part.is_empty()).collect();
    let path: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    glob_components(&pattern, &path)
}

fn glob_components(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((&"**", rest)) => {
            glob_components(rest, path)
                || (!path.is_empty() && glob_components(pattern, &path[1..]))
        }
        Some((part, rest)) => {
            let Some((candidate, remaining)) = path.split_first() else {
                return false;
            };
            glob_component(part.as_bytes(), candidate.as_bytes()) && glob_components(rest, remaining)
        }
    }
}

fn glob_component(pattern: &[u8], value: &[u8]) -> bool {
    match pattern.split_first() {
        None => value.is_empty(),
        Some((&b'*', rest)) => {
            glob_component(rest, value)
                || (!value.is_empty() && glob_component(pattern, &value[1..]))
        }
        Some((&b'?', rest)) => !value.is_empty() && glob_component(rest, &value[1..]),
        Some((byte, rest)) => value.first() == Some(byte) && glob_component(rest, &value[1..]),
    }
}

struct ProcessOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

enum ProcessFailure {
    Cancelled,
    TimedOut,
    OutputLimit,
    Failure(String),
}

struct RunningChild(Option<command_group::AsyncGroupChild>);

impl Drop for RunningChild {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.start_kill();
        }
    }
}

async fn run_process(
    program: &str,
    args: &[String],
    directory: &Path,
    input: &[u8],
    timeout: Duration,
    cancel: &CancellationToken,
    event: HookEvent,
) -> Result<ProcessOutput, ProcessFailure> {
    let mut command = Command::new(program);
    command
        .args(args.iter().map(OsStr::new))
        .current_dir(dunce::simplified(directory))
        .stdin(if input.is_empty() {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env(RECURSION_ENV, "1")
        .env("ARLOTT_HOOK_EVENT", event.as_str())
        .kill_on_drop(true);
    let child = command
        .group()
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| ProcessFailure::Failure(format!("could not start {program}: {error}")))?;
    let mut running = RunningChild(Some(child));
    let child = running
        .0
        .as_mut()
        .ok_or_else(|| ProcessFailure::Failure("missing child process".into()))?;
    let mut stdin = child.inner().stdin.take();
    let mut stdout = child
        .inner()
        .stdout
        .take()
        .ok_or_else(|| ProcessFailure::Failure("missing stdout pipe".into()))?;
    let mut stderr = child
        .inner()
        .stderr
        .take()
        .ok_or_else(|| ProcessFailure::Failure("missing stderr pipe".into()))?;
    let result = tokio::select! {
        biased;
        () = cancel.cancelled() => Err(ProcessFailure::Cancelled),
        () = sleep(timeout) => Err(ProcessFailure::TimedOut),
        output = async {
            let writer = async {
                if let Some(mut stdin) = stdin.take() {
                    if let Err(error) = stdin.write_all(input).await {
                        if error.kind() != io::ErrorKind::BrokenPipe {
                            return Err(ProcessFailure::Failure(error.to_string()));
                        }
                    }
                }
                Ok(())
            };
            let (status, (), stdout, stderr) = tokio::try_join!(
                async { child.wait().await.map_err(|error| ProcessFailure::Failure(error.to_string())) },
                writer,
                async { drain(&mut stdout).await },
                async { drain(&mut stderr).await },
            )?;
            Ok(ProcessOutput { status, stdout, stderr })
        } => output,
    };
    if result.is_err() {
        match child.start_kill() {
            Ok(()) => {}
            Err(error)
                if error.kind() == io::ErrorKind::InvalidInput
                    || error.kind() == io::ErrorKind::NotFound
                    || (cfg!(unix) && error.raw_os_error() == Some(3)) => {}
            Err(error) => return Err(ProcessFailure::Failure(error.to_string())),
        }
        let _ = child.wait().await;
    }
    running.0.take();
    result
}

async fn drain(pipe: &mut (impl AsyncRead + Unpin)) -> Result<Vec<u8>, ProcessFailure> {
    let mut bytes = Vec::new();
    pipe.take((MAX_OUTPUT + 1) as u64)
        .read_to_end(&mut bytes)
        .await
        .map_err(|error| ProcessFailure::Failure(error.to_string()))?;
    if bytes.len() > MAX_OUTPUT {
        return Err(ProcessFailure::OutputLimit);
    }
    Ok(bytes)
}

/// Forward the original hook event to the chained executable after Arlott tasks.
pub async fn forward_hook(
    path: &Path,
    args: &[String],
    input: &[u8],
    event: HookEvent,
    cancel: &CancellationToken,
) -> Result<HookForwardOutcome, HookRunError> {
    if cancel.is_cancelled() {
        return Ok(HookForwardOutcome { exit_code: 130 });
    }
    if !hook_is_executable(path) {
        return Ok(HookForwardOutcome { exit_code: 0 });
    }
    let mut command;
    #[cfg(windows)]
    let via_shell = hook_script_needs_shell(path);
    #[cfg(not(windows))]
    let via_shell = false;
    if via_shell {
        command = Command::new("sh");
        command.arg(dunce::simplified(path));
    } else {
        command = Command::new(path);
    }
    command
        .args(args.iter().map(OsStr::new))
        .stdin(if input.is_empty() {
            Stdio::inherit()
        } else {
            Stdio::piped()
        })
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .env(RECURSION_ENV, "1")
        .env("ARLOTT_HOOK_EVENT", event.as_str())
        .kill_on_drop(true);
    let mut child = command
        .spawn()
        .map_err(|error| HookRunError::Input(format!("could not start chained hook: {error}")))?;
    let stdin = child.stdin.take();
    let result = tokio::select! {
        biased;
        () = cancel.cancelled() => Err(()),
        status = async {
            let writer = async move {
                if let (Some(mut stdin), false) = (stdin, input.is_empty()) {
                    let _ = stdin.write_all(input).await;
                }
            };
            let (status, ()) = tokio::join!(child.wait(), writer);
            status.map_err(|error| HookRunError::Input(error.to_string()))
        } => Ok(status),
    };
    let status = match result {
        Ok(status) => status?,
        Err(()) => {
            let _ = child.kill().await;
            return Ok(HookForwardOutcome { exit_code: 130 });
        }
    };
    Ok(HookForwardOutcome {
        exit_code: status.code().unwrap_or(1),
    })
}

#[cfg(windows)]
fn hook_script_needs_shell(path: &Path) -> bool {
    use std::io::Read as _;
    let mut magic = [0u8; 2];
    match fs::File::open(path).and_then(|mut file| file.read_exact(&mut magic)) {
        Ok(()) => &magic != b"MZ",
        Err(_) => true,
    }
}

fn hook_is_executable(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

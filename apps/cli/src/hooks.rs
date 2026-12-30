use crate::{
    commit,
    output::{Diagnostic, Report},
};
use arlott_application::hooks::{
    HookEvent, HookTask, HookTaskAccess, HookTaskAuthorizationError, HookTaskAuthorizer,
    hook_trust_task_name,
};
use arlott_git::{
    CancellationToken, Git, GlobalHookConsent, GlobalHookInstallation, HookError, HookFile,
    HookFinding, HookInstallOptions, HookInstallation, HookManager, HookRepairPlan, HookScope,
    HookSeverity, HookState, HookStatus, WorktreeHookInstallation, forward_hook,
    read_bounded_input, run_hook_tasks,
};
use arlott_security::{Capability, ManifestInput, OsStore, Redactor, SecurityError};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::IsTerminal,
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Args)]
pub(super) struct Options {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Install or verify an owned hook dispatcher.
    Install {
        /// Install into the user-global Git configuration.
        #[arg(long)]
        global: bool,
        /// Install into this checkout's worktree Git configuration.
        #[arg(long, conflicts_with = "global")]
        worktree: bool,
        /// Explicitly consent to changing global Git configuration.
        #[arg(long)]
        consent_global: bool,
        /// Chain a detected third-party hook manager (repeatable).
        #[arg(long, value_enum)]
        chain: Vec<ManagerArg>,
    },
    /// Remove only the dispatcher owned by Arlott.
    Uninstall {
        /// Remove the user-global dispatcher.
        #[arg(long)]
        global: bool,
        /// Remove this checkout's worktree dispatcher.
        #[arg(long, conflicts_with = "global")]
        worktree: bool,
    },
    /// Show hook ownership, managers and existing hooks.
    Status,
    /// Report hook findings and preview available repairs.
    Doctor,
    /// Apply the repair plan for its exact previewed digest.
    Repair {
        /// Digest printed by arlott hooks doctor.
        #[arg(long)]
        digest: String,
    },
    /// Run configured hook tasks for a Git event.
    Run {
        /// Git hook event name.
        event: String,
        /// Internal: forward to the chained hook after configured tasks succeed.
        #[arg(long, hide = true)]
        forward: Option<PathBuf>,
        /// Arguments supplied by Git to the hook.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ManagerArg {
    Husky,
    Lefthook,
    PreCommit,
}

impl From<ManagerArg> for HookManager {
    fn from(value: ManagerArg) -> Self {
        match value {
            ManagerArg::Husky => Self::Husky,
            ManagerArg::Lefthook => Self::Lefthook,
            ManagerArg::PreCommit => Self::PreCommit,
        }
    }
}

impl Options {
    pub fn name(&self) -> &'static str {
        match &self.action {
            Action::Install { .. } => "hooks install",
            Action::Uninstall { .. } => "hooks uninstall",
            Action::Status => "hooks status",
            Action::Doctor => "hooks doctor",
            Action::Repair { .. } => "hooks repair",
            Action::Run { .. } => "hooks run",
        }
    }
}

pub(super) async fn run(
    options: Options,
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
) -> Report {
    let command = options.name();
    match execute(options.action, command, directory, git, cancel).await {
        Ok(report) => report,
        Err(error) => Report::error(Some(command), error),
    }
}

async fn execute(
    action: Action,
    command: &'static str,
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
) -> Result<Report, Diagnostic> {
    match action {
        Action::Install {
            global,
            worktree,
            consent_global,
            chain,
        } => {
            if !global && consent_global {
                return Err(Diagnostic::invocation(
                    "Pass --global with --consent-global to confirm a global hook installation."
                        .into(),
                ));
            }
            if global && !chain.is_empty() {
                return Err(Diagnostic::invocation(
                    "--chain only applies to repository-local or worktree hook installation."
                        .into(),
                ));
            }
            let tool_path = std::env::current_exe().map_err(|error| {
                Diagnostic::internal(format!(
                    "cannot determine the Arlott executable path for hooks: {error}"
                ))
            })?;
            if global {
                if !consent_global {
                    return Err(Diagnostic::hooks(HookError::GlobalConsentRequired));
                }
                let options = HookInstallOptions::default().with_tool_path(tool_path);
                let outcome = git
                    .install_global_hooks_with_options(
                        directory,
                        GlobalHookConsent::explicit_user_consent(),
                        &options,
                        cancel,
                    )
                    .await
                    .map_err(Diagnostic::hooks)?;
                let data = json!({
                    "scope": "global",
                    "changed": outcome.changed,
                    "installation": global_installation_data(&outcome.installation),
                });
                return Ok(Report::Structured { command, data });
            }
            let snapshot = git
                .inspect(directory, cancel)
                .await
                .map_err(commit::git_diagnostic)?;
            let options = HookInstallOptions::chain(chain.into_iter().map(HookManager::from))
                .with_tool_path(tool_path);
            if worktree {
                let outcome = git
                    .install_worktree_hooks(&snapshot, &options, cancel)
                    .await
                    .map_err(Diagnostic::hooks)?;
                let data = json!({
                    "scope": "worktree",
                    "changed": outcome.changed,
                    "installation": worktree_installation_data(&outcome.installation),
                });
                return Ok(Report::Structured { command, data });
            }
            let outcome = git
                .install_hooks_with_options(&snapshot, &options, cancel)
                .await
                .map_err(Diagnostic::hooks)?;
            let data = json!({
                "scope": "local",
                "changed": outcome.changed,
                "installation": local_installation_data(&outcome.installation),
            });
            Ok(Report::Structured { command, data })
        }
        Action::Uninstall { global, worktree } => {
            if global {
                let outcome = git
                    .uninstall_global_hooks(directory, cancel)
                    .await
                    .map_err(Diagnostic::hooks)?;
                let data = json!({
                    "scope": "global",
                    "removed": outcome.removed,
                    "restoredHooksPath": outcome.restored_global_hooks_path,
                });
                return Ok(Report::Structured { command, data });
            }
            let snapshot = git
                .inspect(directory, cancel)
                .await
                .map_err(commit::git_diagnostic)?;
            if worktree {
                let outcome = git
                    .uninstall_worktree_hooks(&snapshot, cancel)
                    .await
                    .map_err(Diagnostic::hooks)?;
                let data = json!({
                    "scope": "worktree",
                    "removed": outcome.removed,
                    "restoredHooksPath": outcome.restored_worktree_hooks_path,
                });
                return Ok(Report::Structured { command, data });
            }
            let outcome = git
                .uninstall_hooks(&snapshot, cancel)
                .await
                .map_err(Diagnostic::hooks)?;
            let data = json!({
                "scope": "local",
                "removed": outcome.removed,
                "restoredHooksPath": outcome.restored_local_hooks_path,
            });
            Ok(Report::Structured { command, data })
        }
        Action::Status => inspect(command, false, directory, git, cancel).await,
        Action::Doctor => inspect(command, true, directory, git, cancel).await,
        Action::Repair { digest } => {
            let snapshot = git
                .inspect(directory, cancel)
                .await
                .map_err(commit::git_diagnostic)?;
            let preview = git
                .inspect_hooks(&snapshot, cancel)
                .await
                .map_err(Diagnostic::hooks)?;
            let matched = preview
                .repair
                .as_ref()
                .is_some_and(|plan| plan.digest == digest);
            let plan = HookRepairPlan {
                digest: digest.clone(),
                changes: Vec::new(),
            };
            let status = git
                .apply_hook_repair(&snapshot, &plan, cancel)
                .await
                .map_err(Diagnostic::hooks)?;
            let data = json!({
                "repaired": matched,
                "digest": digest,
                "healthy": !status.has_errors(),
                "status": status_data(&status),
            });
            Ok(Report::Structured { command, data })
        }
        Action::Run {
            event,
            forward,
            args,
        } => {
            run_event(
                command,
                &event,
                forward.as_deref(),
                &args,
                directory,
                git,
                cancel,
            )
            .await
        }
    }
}

async fn run_event(
    command: &'static str,
    event: &str,
    forward: Option<&Path>,
    args: &[String],
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
) -> Result<Report, Diagnostic> {
    let event = HookEvent::parse(event).ok_or_else(|| {
        Diagnostic::invocation(format!(
            "Unknown hook event {event:?}. Use one of: {}.",
            arlott_application::hooks::event_names().join(", ")
        ))
    })?;
    let location = git
        .discover(directory, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    let worktree = location
        .worktree
        .clone()
        .ok_or_else(|| Diagnostic::invocation("Hook tasks require a non-bare worktree.".into()))?;
    let config = match arlott_config::discover(&worktree) {
        Ok(path) => Some(path),
        Err(arlott_config::ConfigError::Missing(_)) => None,
        Err(error) => return Err(Diagnostic::config(&error)),
    };
    let (tasks, validation, policy_digest) = if let Some(path) = config {
        let document = arlott_config::read(&path).map_err(|error| Diagnostic::config(&error))?;
        let effective = arlott_config::resolve(&document, None, &[], None)
            .map_err(|error| Diagnostic::config(&error))?;
        let tasks = effective
            .hook_tasks(event)
            .map_err(|error| Diagnostic::config(&error))?;
        let validation = effective
            .hook_validation()
            .map_err(|error| Diagnostic::config(&error))?;
        (tasks, validation, effective.digest)
    } else {
        (
            Vec::new(),
            arlott_application::hooks::HookValidation::default_policy(),
            String::new(),
        )
    };
    let stdin = if (event.receives_stdin() || forward.is_some()) && !std::io::stdin().is_terminal()
    {
        read_bounded_input(std::io::stdin().lock())
            .map_err(|error| Diagnostic::invocation(error.to_string()))?
    } else {
        Vec::new()
    };
    let _editor_lock = if matches!(event, HookEvent::PrepareCommitMsg | HookEvent::CommitMsg) {
        Some(acquire_editor_lock(&location.git_dir)?)
    } else {
        None
    };
    let authorizer = Arc::new(CliHookAuthorizer {
        location: location.clone(),
        worktree: worktree.clone(),
        policy_digest,
        cancel: cancel.clone(),
    });
    let outcome = run_hook_tasks(
        git,
        &location,
        event,
        tasks,
        &validation,
        args,
        &stdin,
        authorizer,
        cancel,
    )
    .await
    .map_err(hook_run_diagnostic)?;
    let mut exit = outcome.exit_code;
    let mut forwarded = false;
    let mut forward_exit = None;
    if exit == 0
        && !outcome.skipped_recursion
        && let Some(path) = forward
    {
        let result = forward_hook(path, args, &stdin, event, cancel)
            .await
            .map_err(hook_run_diagnostic)?;
        forward_exit = Some(result.exit_code);
        exit = result.exit_code.clamp(0, 255) as u8;
        forwarded = true;
    }
    let data = json!({
        "event": event.as_str(),
        "skippedRecursion": outcome.skipped_recursion,
        "prePushRecords": outcome.pre_push_records.iter().map(|record| json!({
            "localRef": &record.local_ref,
            "localOid": &record.local_oid,
            "remoteRef": &record.remote_ref,
            "remoteOid": &record.remote_oid,
        })).collect::<Vec<_>>(),
        "forwarded": forwarded,
        "forwardExitCode": forward_exit,
        "tasks": outcome.tasks.iter().map(|task| json!({
            "id": &task.id,
            "status": task.status.as_str(),
            "exitCode": task.exit_code,
            "message": &task.message,
            "stdout": String::from_utf8_lossy(&task.stdout),
            "stderr": String::from_utf8_lossy(&task.stderr),
            "findings": task.findings.iter().map(|finding| json!({
                "ruleId": finding.rule,
                "severity": finding.severity,
                "message": finding.message,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    });
    Ok(Report::HookRun {
        command,
        data,
        exit,
    })
}

struct CliHookAuthorizer {
    location: arlott_application::git::RepositoryLocation,
    worktree: PathBuf,
    policy_digest: String,
    cancel: CancellationToken,
}

impl HookTaskAuthorizer for CliHookAuthorizer {
    fn authorize(
        &self,
        event: HookEvent,
        task: &HookTask,
        event_args: &[String],
    ) -> Result<(), HookTaskAuthorizationError> {
        if self.cancel.is_cancelled() {
            return Err(HookTaskAuthorizationError::Denied(
                "hook execution was cancelled".into(),
            ));
        }
        let executable = PathBuf::from(task.executable.as_deref().unwrap_or_default());
        let working_directory = task
            .working_directory
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let mut arguments = task.args.clone();
        arguments.extend(event_args.iter().cloned());
        let mut scripts = Vec::new();
        for argument in &task.args {
            let path = Path::new(argument);
            if path.is_relative()
                && path
                    .components()
                    .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
                && self.worktree.join(path).is_file()
            {
                scripts.push(path.to_path_buf());
            }
        }
        let mut capabilities = vec![Capability::NativeProcess, Capability::ReadWorktree];
        if task.access == HookTaskAccess::Write {
            capabilities.push(Capability::WriteWorktree);
        }
        let input = ManifestInput {
            repository: self.location.common_dir.clone(),
            worktree: self.worktree.clone(),
            working_directory,
            principal: "local".into(),
            task: hook_trust_task_name(event, &task.id),
            policy_digest: self.policy_digest.clone(),
            executable,
            arguments,
            environment_names: Vec::new(),
            scripts,
            dependencies: Vec::new(),
            capabilities,
        };
        let redactor = Redactor::for_environment(&[])
            .map_err(|error| HookTaskAuthorizationError::Unavailable(error.to_string()))?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| HookTaskAuthorizationError::Unavailable("system clock is invalid".into()))?
            .as_secs();
        match arlott_security::authorize(&OsStore, &input, &redactor, now) {
            Ok(_) => Ok(()),
            Err(SecurityError::StoreUnavailable) => Err(HookTaskAuthorizationError::Unavailable(
                "the protected credential store is unavailable for hook trust".into(),
            )),
            Err(SecurityError::Cancelled) => Err(HookTaskAuthorizationError::Denied(
                "hook trust verification was cancelled".into(),
            )),
            Err(error) => Err(HookTaskAuthorizationError::Denied(format!(
                "No valid content-bound trust grant for hook task {}: {error}. Review it with `arlott trust inspect` and grant the digest before running.",
                task.id
            ))),
        }
    }
}

fn hook_run_diagnostic(error: arlott_git::HookRunError) -> Diagnostic {
    match error {
        arlott_git::HookRunError::Git(error) => commit::git_diagnostic(error),
        arlott_git::HookRunError::Internal(message) => Diagnostic::internal(message),
        error => Diagnostic::invocation(error.to_string()),
    }
}

fn acquire_editor_lock(git_dir: &Path) -> Result<fs::File, Diagnostic> {
    let path = git_dir.join("arlott-hook-editor.lock");
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(Diagnostic::internal(
                "the hook editor lock is not a regular file",
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(Diagnostic::internal(format!(
                "cannot inspect the hook editor lock: {error}"
            )));
        }
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|error| {
            Diagnostic::internal(format!("cannot open the hook editor lock: {error}"))
        })?;
    file.lock().map_err(|error| {
        Diagnostic::internal(format!("cannot lock hook editor execution: {error}"))
    })?;
    Ok(file)
}

async fn inspect(
    command: &'static str,
    fail_on_error: bool,
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
) -> Result<Report, Diagnostic> {
    let snapshot = git
        .inspect(directory, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    let status = git
        .inspect_hooks(&snapshot, cancel)
        .await
        .map_err(Diagnostic::hooks)?;
    let data = status_data(&status);
    let findings = status.findings;
    Ok(Report::Hooks {
        command,
        data,
        findings,
        fail_on_error,
    })
}

fn status_data(status: &HookStatus) -> Value {
    json!({
        "healthy": !status.has_errors(),
        "local": scope_status_data(&status.local),
        "worktree": scope_status_data(&status.worktree),
        "global": scope_status_data(&status.global),
        "managers": status
            .managers
            .iter()
            .map(|manager| {
                json!({
                    "manager": manager.manager.name(),
                    "evidence": &manager.evidence,
                })
            })
            .collect::<Vec<_>>(),
        "existingHooks": &status.existing_hooks,
        "findings": status.findings.iter().map(finding_data).collect::<Vec<_>>(),
        "repair": status.repair.as_ref().map(repair_plan_data),
    })
}

fn scope_status_data(status: &arlott_git::HookScopeStatus) -> Value {
    json!({
        "scope": hook_scope(status.scope),
        "state": hook_state(status.state),
        "configuredHooksPath": &status.configured_hooks_path,
        "effectiveHooksDirectory": &status.effective_hooks_directory,
        "chainedHooksDirectory": &status.chained_hooks_directory,
        "dispatcherDirectory": &status.dispatcher_directory,
        "toolPath": &status.tool_path,
        "managedFiles": &status.managed_files,
    })
}

fn finding_data(finding: &HookFinding) -> Value {
    json!({
        "scope": hook_scope(finding.scope),
        "code": &finding.code,
        "severity": hook_severity(finding.severity),
        "message": &finding.message,
        "path": &finding.path,
    })
}

fn repair_plan_data(plan: &HookRepairPlan) -> Value {
    json!({
        "digest": &plan.digest,
        "changes": plan
            .changes
            .iter()
            .map(|change| {
                json!({
                    "scope": hook_scope(change.scope),
                    "action": &change.action,
                    "path": &change.path,
                    "event": &change.event,
                    "diff": &change.diff,
                })
            })
            .collect::<Vec<_>>(),
    })
}

fn local_installation_data(installation: &HookInstallation) -> Value {
    json!({
        "version": installation.version,
        "configuredHooksPath": &installation.configured_hooks_path,
        "previousLocalHooksPath": &installation.previous_local_hooks_path,
        "chainedHooksDirectory": &installation.chained_hooks_directory,
        "dispatcherDirectory": &installation.dispatcher_directory,
        "toolPath": &installation.tool_path,
        "files": files_data(&installation.files),
    })
}

fn worktree_installation_data(installation: &WorktreeHookInstallation) -> Value {
    json!({
        "version": installation.version,
        "configuredHooksPath": &installation.configured_hooks_path,
        "previousWorktreeHooksPath": &installation.previous_worktree_hooks_path,
        "chainedHooksDirectory": &installation.chained_hooks_directory,
        "dispatcherDirectory": &installation.dispatcher_directory,
        "toolPath": &installation.tool_path,
        "files": files_data(&installation.files),
    })
}

fn global_installation_data(installation: &GlobalHookInstallation) -> Value {
    json!({
        "version": installation.version,
        "configuredHooksPath": &installation.configured_hooks_path,
        "previousGlobalHooksPath": &installation.previous_global_hooks_path,
        "dispatcherDirectory": &installation.dispatcher_directory,
        "toolPath": &installation.tool_path,
        "files": files_data(&installation.files),
    })
}

fn files_data(files: &[HookFile]) -> Vec<Value> {
    files
        .iter()
        .map(|file| {
            json!({
                "event": &file.event,
                "sha256": &file.sha256,
            })
        })
        .collect()
}

fn hook_scope(scope: HookScope) -> &'static str {
    match scope {
        HookScope::Local => "local",
        HookScope::Worktree => "worktree",
        HookScope::Global => "global",
    }
}

fn hook_state(state: HookState) -> &'static str {
    match state {
        HookState::NotInstalled => "not-installed",
        HookState::Installed => "installed",
        HookState::OwnershipConflict => "ownership-conflict",
        HookState::MissingState => "missing-state",
        HookState::InvalidState => "invalid-state",
        HookState::AmbiguousConfig => "ambiguous-config",
    }
}

fn hook_severity(severity: HookSeverity) -> &'static str {
    match severity {
        HookSeverity::Info => "info",
        HookSeverity::Warning => "warning",
        HookSeverity::Error => "error",
    }
}

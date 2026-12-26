use crate::{
    commit,
    output::{Diagnostic, Report},
};
use arlott_git::{
    CancellationToken, Git, GlobalHookConsent, GlobalHookInstallation, HookError, HookFile,
    HookFinding, HookInstallOptions, HookInstallation, HookManager, HookRepairPlan, HookScope,
    HookSeverity, HookState, HookStatus, WorktreeHookInstallation,
};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Value, json};
use std::path::Path;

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
            if global {
                if !consent_global {
                    return Err(Diagnostic::hooks(HookError::GlobalConsentRequired));
                }
                let outcome = git
                    .install_global_hooks(
                        directory,
                        GlobalHookConsent::explicit_user_consent(),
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
            let options = HookInstallOptions::chain(chain.into_iter().map(HookManager::from));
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
    }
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
        "files": files_data(&installation.files),
    })
}

fn global_installation_data(installation: &GlobalHookInstallation) -> Value {
    json!({
        "version": installation.version,
        "configuredHooksPath": &installation.configured_hooks_path,
        "previousGlobalHooksPath": &installation.previous_global_hooks_path,
        "dispatcherDirectory": &installation.dispatcher_directory,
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

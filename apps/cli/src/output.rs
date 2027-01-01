use arlott_application::{
    git::{Head, ReadError, RepositorySnapshot},
    inspection::{BranchReport, InspectionError},
};
use arlott_domain::commit::{Finding, Severity};
use arlott_git::{HookError, HookFinding, HookScope, HookSeverity, WorktreeError};
use serde_json::{Value, json};
use std::io::{self, Write};

// Report writers pass complete UTF-8 strings. Escape controls at the text boundary
// so paths, messages, and forwarded hook output use the same policy.
struct PlainText<W>(W);

impl<W: Write> Write for PlainText<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let text = std::str::from_utf8(bytes).map_err(io::Error::other)?;
        let mut start = 0;
        for (index, character) in text.char_indices() {
            if character.is_control() && !matches!(character, '\n' | '\t') {
                self.0.write_all(&bytes[start..index])?;
                write!(self.0, "{}", character.escape_default())?;
                start = index + character.len_utf8();
            }
        }
        self.0.write_all(&bytes[start..])?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

pub(super) struct Diagnostic {
    exit: u8,
    key: &'static str,
    message: String,
    details: Option<Value>,
}

impl Diagnostic {
    pub fn invocation(message: String) -> Self {
        Self {
            exit: 2,
            key: "invocation.invalid",
            message,
            details: None,
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            exit: 7,
            key: "internal.error",
            message: message.into(),
            details: None,
        }
    }

    pub fn inspection(error: InspectionError) -> Self {
        let (exit, key, message) = match error {
            InspectionError::MissingBranch => (
                2,
                "git.detached_head",
                "HEAD is detached. Pass a branch name to arlott validate branch NAME.",
            ),
            InspectionError::Git(ReadError::OutsideRepository) => (
                2,
                "git.outside_repository",
                "Run inside a Git repository or select one with --repo PATH.",
            ),
            InspectionError::Git(ReadError::DependencyUnavailable) => (
                3,
                "git.unavailable",
                "Git is unavailable or timed out. Check that git --version runs on PATH.",
            ),
            InspectionError::Git(ReadError::Changed) => (
                6,
                "git.changed",
                "The repository changed during inspection. Retry the command.",
            ),
            InspectionError::Git(ReadError::Cancelled) => {
                (130, "operation.cancelled", "Git inspection was cancelled.")
            }
            InspectionError::Git(ReadError::Failed) => (
                7,
                "git.failed",
                "Git could not read the repository. Run git status in the selected directory to inspect the failure.",
            ),
        };
        Self {
            exit,
            key,
            message: message.into(),
            details: None,
        }
    }
    pub fn incomplete_history(reason: &str) -> Self {
        Self {
            exit: 4,
            key: "history.incomplete",
            message: format!(
                "History validation is incomplete because {reason}. Use explicit available revisions and a complete local history."
            ),
            details: None,
        }
    }
    pub fn project_issue(key: &'static str, message: String, details: Value) -> Self {
        Self {
            exit: 4,
            key,
            message,
            details: Some(details),
        }
    }
    pub fn release(error: arlott_domain::release::Error) -> Self {
        use arlott_domain::release::Error;
        let (key, message) = match error {
            Error::InvalidVersion => (
                "release.version",
                "Use a valid version in the selected versioning scheme.",
            ),
            Error::InvalidLine => (
                "release.line",
                "Select a semantic major or major.minor line that contains the proposed version.",
            ),
            Error::InvalidChannel => (
                "release.channel",
                "Choose a supported channel and a version belonging to it.",
            ),
            Error::MissingInitialVersion => (
                "release.initial_version",
                "Supply --initial-version when there is no eligible reachable tag.",
            ),
            Error::MissingManualVersion => (
                "release.manual_version",
                "Supply --version for a manual version policy.",
            ),
            Error::NonIncreasingVersion => (
                "release.lower_version",
                "Propose a version with higher precedence than the selected baseline.",
            ),
            Error::AmbiguousTag => (
                "release.ambiguous_tag",
                "Resolve eligible tags with equal version precedence.",
            ),
            Error::VersionOverflow => (
                "release.version_overflow",
                "Select a version or line with room for the requested increment.",
            ),
            Error::MissingCalendarDate => (
                "release.date",
                "Provide a valid calendar date with --date YYYY-MM-DD.",
            ),
            Error::ExistingTag => (
                "release.tag_exists",
                "Choose a release version whose tag is absent.",
            ),
            Error::InvalidMessage => (
                "release.commit_message",
                "Validate the release commits against the current message policy.",
            ),
        };
        Self {
            exit: 4,
            key,
            message: message.into(),
            details: None,
        }
    }

    pub fn release_message(commit: &arlott_application::git::ObjectId) -> Self {
        let mut diagnostic = Self::release(arlott_domain::release::Error::InvalidMessage);
        diagnostic.exit = 1;
        diagnostic.details = Some(json!({ "commit": commit.as_str() }));
        diagnostic.message = format!("{} Commit {}.", diagnostic.message, commit.as_str());
        diagnostic
    }
    pub fn security(error: arlott_security::SecurityError) -> Self {
        use arlott_security::SecurityError;
        let (exit, key, message) = match error {
            SecurityError::Cancelled => (
                130,
                "operation.cancelled",
                "The trust operation was cancelled.",
            ),
            SecurityError::MissingGrant => (
                4,
                "trust.missing_grant",
                "Inspect the current manifest and grant its exact digest if you approve it.",
            ),
            SecurityError::ExpiredGrant => (
                4,
                "trust.expired",
                "Inspect the current manifest before renewing its grant.",
            ),
            SecurityError::DigestMismatch | SecurityError::ChangedInput => (
                4,
                "trust.changed",
                "The manifest changed. Inspect the current inputs and review the new digest.",
            ),
            SecurityError::StoreUnavailable => (
                3,
                "trust.store_unavailable",
                "Unlock the operating system credential store or use an authorized environment credential for a provider.",
            ),
            SecurityError::OutsideWorktree => (
                4,
                "trust.path_escape",
                "Use scripts, dependencies and a working directory within the selected worktree.",
            ),
            SecurityError::ReadInput => (
                4,
                "trust.unreadable_input",
                "Use readable regular files within the manifest size limits.",
            ),
            SecurityError::InvalidManifest => (
                2,
                "trust.invalid_manifest",
                "Check manifest paths, names and the policy digest. Pass credentials through the protected store or approved environment names.",
            ),
            _ => (
                4,
                "trust.invalid_entry",
                "Check the protected entry and its approved destination.",
            ),
        };
        Self {
            exit,
            key,
            message: message.into(),
            details: None,
        }
    }
    pub fn hooks(error: HookError) -> Self {
        let (exit, key, message) = match error {
            HookError::Git(error) => {
                return Self::inspection(InspectionError::Git(error.into()));
            }
            HookError::Io(error) => (
                7,
                "hooks.io_failed",
                format!("The hook operation could not read or write files: {error}"),
            ),
            HookError::AmbiguousConfig => (
                6,
                "hooks.ambiguous_config",
                "core.hooksPath has multiple values. Resolve them before continuing.".into(),
            ),
            HookError::DispatcherExists(_) => (
                6,
                "hooks.dispatcher_exists",
                "An unowned dispatcher path already exists. Inspect it with arlott hooks doctor."
                    .into(),
            ),
            HookError::InvalidState(_) => (
                6,
                "hooks.invalid_state",
                "The hook installation state is invalid. Inspect it with arlott hooks doctor before reinstalling.".into(),
            ),
            HookError::OwnershipConflict(reason) => (
                6,
                "hooks.ownership_conflict",
                format!(
                    "The hook installation changed outside Arlott: {reason}. Inspect it with arlott hooks doctor."
                ),
            ),
            HookError::MissingState => (
                6,
                "hooks.missing_state",
                "core.hooksPath points to the Arlott dispatcher without installation state. Restore the setting manually.".into(),
            ),
            HookError::NonUtf8 => (
                6,
                "hooks.non_utf8_path",
                "The hook path is not valid UTF-8. Choose a UTF-8 path.".into(),
            ),
            HookError::ExistingManagerConflict(managers) => (
                4,
                "hooks.manager_conflict",
                format!(
                    "Existing hook managers require explicit chaining consent: {managers}. Pass --chain for each detected manager."
                ),
            ),
            HookError::WorktreeConfigRequired => (
                6,
                "hooks.worktree_config_required",
                "Worktree hook installation requires extensions.worktreeConfig=true. Run `git config extensions.worktreeConfig true` and retry.".into(),
            ),
            HookError::GlobalConsentRequired => (
                4,
                "hooks.global_consent_required",
                "Global hook installation requires explicit consent. Pass --global --consent-global to confirm.".into(),
            ),
            HookError::StaleRepairPlan => (
                6,
                "hooks.stale_repair_plan",
                "The hook repair plan is stale. Run arlott hooks doctor again and use the new digest.".into(),
            ),
            HookError::RepairUnavailable(reason) => (
                6,
                "hooks.repair_unavailable",
                format!("The hook installation cannot be repaired automatically: {reason}."),
            ),
            HookError::ToolUnavailable(path) => (
                3,
                "hooks.tool_unavailable",
                format!(
                    "The Arlott tool path {} is missing or not executable. Install or restore the executable and retry.",
                    path.display()
                ),
            ),
        };
        Self {
            exit,
            key,
            message,
            details: None,
        }
    }
    pub fn worktree(error: WorktreeError) -> Self {
        let mut details = None;
        let (exit, key, message) = match error {
            WorktreeError::Git(error) => {
                return Self::inspection(InspectionError::Git(error.into()));
            }
            WorktreeError::PathNotAbsolute => (
                2,
                "worktree.path_not_absolute",
                "Pass an absolute --root and worktree path.".into(),
            ),
            WorktreeError::PathOutsideRoot => (
                4,
                "worktree.path_outside_root",
                "Keep the worktree path inside the managed root.".into(),
            ),
            WorktreeError::UnsafePath(reason) => (
                4,
                "worktree.unsafe_path",
                format!("The worktree path is unsafe: {reason}."),
            ),
            WorktreeError::PathOccupied => (
                6,
                "worktree.path_occupied",
                "Choose an unoccupied path inside the managed root.".into(),
            ),
            WorktreeError::BranchOccupied(branch) => (
                6,
                "worktree.branch_occupied",
                format!("Branch {branch} is already checked out in another worktree."),
            ),
            WorktreeError::BranchExists(branch) => (
                6,
                "worktree.branch_exists",
                format!("Branch {branch} already exists. Choose a new branch name."),
            ),
            WorktreeError::NotRegistered => (
                6,
                "worktree.not_registered",
                "Select a registered worktree path from arlott worktree list.".into(),
            ),
            WorktreeError::Bare => (
                6,
                "worktree.bare",
                "Bare repositories do not have removable worktrees.".into(),
            ),
            WorktreeError::Locked => (
                6,
                "worktree.locked",
                "Unlock the worktree before removing it.".into(),
            ),
            WorktreeError::HeadDrift => (
                6,
                "worktree.head_drift",
                "The worktree HEAD no longer matches --head. Review it with arlott worktree list."
                    .into(),
            ),
            WorktreeError::Dirty => (
                6,
                "worktree.dirty",
                "Commit, stash or remove local changes and untracked files before removal.".into(),
            ),
            WorktreeError::MissingDirectory => (
                6,
                "worktree.missing_directory",
                "The directory is missing. Use arlott worktree prune --confirm to remove the stale registration."
                    .into(),
            ),
            WorktreeError::Replaced => (
                6,
                "worktree.replaced",
                "The directory no longer matches the registered checkout. Review it before cleanup."
                    .into(),
            ),
            WorktreeError::InsufficientSpace {
                available,
                required,
            } => {
                details = Some(json!({
                    "availableBytes": available,
                    "requiredBytes": required,
                }));
                (
                    6,
                    "worktree.insufficient_space",
                    format!(
                        "The worktree destination has {available} bytes available; at least {required} bytes are required."
                    ),
                )
            }
            WorktreeError::Io(error) => (
                7,
                "worktree.io_failed",
                format!("The worktree filesystem check failed: {error}"),
            ),
            WorktreeError::MutationBusy => (
                6,
                "worktree.busy",
                "Wait for the other Arlott worktree operation to finish.".into(),
            ),
            WorktreeError::RemovalIncomplete => (
                6,
                "worktree.removal_incomplete",
                "Git left the worktree directory or registration behind. Inspect it before retrying."
                    .into(),
            ),
        };
        Self {
            exit,
            key,
            message,
            details,
        }
    }
    pub fn workflow_execution(error: arlott_application::execution::ExecutionError) -> Self {
        use arlott_application::execution::ExecutionError;
        let (exit, key) = match error {
            ExecutionError::InvalidPlan(_) => (4, "workflow.worktree_plan"),
            ExecutionError::PlanChanged
            | ExecutionError::MissingAuthorization
            | ExecutionError::InvalidAuthorization => (6, "workflow.approval_changed"),
            ExecutionError::Locked { .. } => (6, "workflow.resource_busy"),
            ExecutionError::Conflict { .. } | ExecutionError::StepFailed { .. } => {
                (6, "workflow.worktree_conflict")
            }
            _ => (7, "workflow.execution_failed"),
        };
        Self {
            exit,
            key,
            message: error.to_string(),
            details: None,
        }
    }

    pub fn release_edit_issue(
        key: &'static str,
        message: impl Into<String>,
        details: Option<Value>,
    ) -> Self {
        Self {
            exit: 4,
            key,
            message: message.into(),
            details,
        }
    }

    pub fn release_edit_retry() -> Self {
        Self {
            exit: 6,
            key: "release.edit_retry",
            message:
                "The previous release edit stopped with a conflict or failure. Generate a fresh preview before applying again."
                    .into(),
            details: None,
        }
    }

    pub fn release_lockfile_blocked(details: Value) -> Self {
        Self {
            exit: 4,
            key: "release.lockfile_required",
            message:
                "A dependency range edit affects an existing lockfile. Regenerate and verify the lockfile before applying manifest edits."
                    .into(),
            details: Some(details),
        }
    }

    pub fn release_edit_execution(
        error: arlott_application::execution::ExecutionError,
        restored: Vec<String>,
        preserved: Vec<String>,
    ) -> Self {
        use arlott_application::execution::{EffectError, ExecutionError};
        let (exit, key, message) = match &error {
            ExecutionError::PlanChanged
            | ExecutionError::MissingAuthorization
            | ExecutionError::InvalidAuthorization => (
                6,
                "release.approval_changed",
                "The release edit preview changed. Generate a fresh preview and approval digest.",
            ),
            ExecutionError::Locked { .. } => (
                6,
                "release.edit_busy",
                "Wait for the other operation using the manifest before retrying.",
            ),
            ExecutionError::Conflict { .. } => (
                6,
                "release.edit_conflict",
                "A manifest changed after the preview. Restore the pinned content or preview again.",
            ),
            ExecutionError::StepFailed { .. } => (
                6,
                "release.edit_conflict",
                "A manifest step failed earlier. Restore the pinned content and preview again.",
            ),
            ExecutionError::Effect {
                error: EffectError::Cancelled,
                ..
            } => (
                130,
                "operation.cancelled",
                "The release edit was cancelled.",
            ),
            ExecutionError::Effect {
                error: EffectError::Unconfirmed,
                ..
            } => (
                6,
                "release.edit_unconfirmed",
                "The manifest write outcome is unconfirmed. Inspect the file and generate a fresh preview before applying again.",
            ),
            ExecutionError::Effect { .. } => {
                (7, "release.edit_failed", "The manifest write failed.")
            }
            ExecutionError::Store(_) => (
                7,
                "release.state_unavailable",
                "The local release edit journal is unavailable.",
            ),
            ExecutionError::InvalidPlan(_)
            | ExecutionError::InvalidInput(_)
            | ExecutionError::InvalidJournal(_) => {
                (7, "release.edit_plan", "The release edit plan is invalid.")
            }
        };
        let details = (!restored.is_empty() || !preserved.is_empty()).then(|| {
            json!({
                "error": error.to_string(),
                "restored": restored,
                "preserved": preserved,
            })
        });
        Self {
            exit,
            key,
            message: message.into(),
            details,
        }
    }

    pub fn workflow_state() -> Self {
        Self {
            exit: 7,
            key: "workflow.state_unavailable",
            message:
                "The local workflow state is unavailable. Check the state directory and journal."
                    .into(),
            details: None,
        }
    }

    pub fn workflow_cleanup_blocked(details: Value) -> Self {
        Self {
            exit: 6,
            key: "workflow.cleanup_blocked",
            message: "Resolve the worktree cleanup blockers before approving removal.".into(),
            details: Some(details),
        }
    }

    pub fn workflow(error: arlott_domain::workflow::Error) -> Self {
        use arlott_domain::workflow::Error;
        let (key, message) = match error {
            Error::UnknownAction => (
                "workflow.unknown_action",
                "Select an action from arlott workflow list.",
            ),
            Error::WrongSourceRole => (
                "workflow.source_role",
                "Select a checkout whose current branch matches the action's source role.",
            ),
            Error::WrongTargetRole => (
                "workflow.target_role",
                "Choose a target within the configured destination role and merge policy.",
            ),
            Error::AmbiguousTarget => (
                "workflow.target_ambiguous",
                "Select one matching branch with --target NAME.",
            ),
            Error::MissingTarget => (
                "workflow.target_missing",
                "Select the destination branch explicitly or create the required integration branch.",
            ),
            Error::SameBranch => (
                "workflow.same_branch",
                "Choose separate source and target branches for this transition.",
            ),
            Error::TargetExists => (
                "workflow.target_exists",
                "Choose a new branch name for this start action.",
            ),
            Error::FollowUpAmbiguous => (
                "workflow.follow_up_ambiguous",
                "Resolve the competing active release branches before planning the back-merge.",
            ),
            Error::GuardBlocked => (
                "workflow.guard_blocked",
                "Resolve staged changes, conflicts, incomplete history or detached repository state before planning this route.",
            ),
            Error::MissingRemote => (
                "workflow.remote_required",
                "Select one configured remote with --remote NAME.",
            ),
            Error::ProtectedTarget => (
                "workflow.protected_target",
                "Protected branches cannot be changed locally. Choose an unprotected target or use a review-based merge route.",
            ),
            _ => (
                "workflow.invalid_graph",
                "Review the role matchers, merge policy and transition definitions.",
            ),
        };
        Self {
            exit: 4,
            key,
            message: message.into(),
            details: None,
        }
    }
    pub fn config(error: &arlott_config::ConfigError) -> Self {
        use arlott_config::ConfigError;
        let (exit, key, details) = match error {
            ConfigError::Invalid {
                location,
                path,
                issue,
                remedy,
            } => (
                2,
                "config.invalid",
                Some(json!({
                    "file": location.file.to_string_lossy(),
                    "line": location.line, "column": location.column,
                    "path": path, "issue": issue, "remedy": remedy,
                })),
            ),
            ConfigError::Protected {
                location,
                baseline,
                path,
            } => (
                4,
                "config.protected",
                Some(json!({
                    "file": location.file.to_string_lossy(),
                    "line": location.line, "column": location.column,
                    "path": path, "trustedSource": baseline.to_string(),
                })),
            ),
            ConfigError::Schema => (7, "config.schema", None),
            _ => (2, "config.read", None),
        };
        Self {
            exit,
            key,
            message: error.to_string(),
            details,
        }
    }
}

pub(super) enum Report {
    Doctor(String),
    Status(RepositorySnapshot),
    Branch(BranchReport),
    Release {
        command: &'static str,
        data: Value,
    },
    Structured {
        command: &'static str,
        data: Value,
    },
    History {
        command: &'static str,
        data: Value,
        findings: Vec<arlott_application::history::ValidationFinding>,
    },
    Commit {
        command: &'static str,
        data: Value,
        findings: Vec<Finding>,
    },
    Hooks {
        command: &'static str,
        data: Value,
        findings: Vec<HookFinding>,
        fail_on_error: bool,
    },
    HookRun {
        command: &'static str,
        data: Value,
        exit: u8,
    },
    Worktree {
        command: &'static str,
        data: Value,
        exit: u8,
    },
    Config {
        command: &'static str,
        data: Value,
    },
    Error {
        command: Option<&'static str>,
        diagnostic: Diagnostic,
    },
}

impl Report {
    pub fn error(command: Option<&'static str>, diagnostic: Diagnostic) -> Self {
        Self::Error {
            command,
            diagnostic,
        }
    }

    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Error { diagnostic, .. } => diagnostic.exit,
            Self::Branch(report) if report.finding.is_some() => 1,
            Self::History { findings, .. }
                if findings
                    .iter()
                    .any(|entry| entry.finding.severity == Severity::Error) =>
            {
                1
            }
            Self::Commit { findings, .. }
                if findings
                    .iter()
                    .any(|finding| finding.severity == Severity::Error) =>
            {
                1
            }
            Self::Hooks {
                findings,
                fail_on_error: true,
                ..
            } if findings
                .iter()
                .any(|finding| finding.severity == HookSeverity::Error) =>
            {
                1
            }
            Self::Worktree { exit, .. } | Self::HookRun { exit, .. } => *exit,
            _ => 0,
        }
    }

    pub fn write(&self, as_json: bool) -> io::Result<()> {
        if as_json {
            writeln!(io::stdout().lock(), "{}", self.json())?;
        }
        if let Self::Error { diagnostic, .. } = self {
            return writeln!(
                PlainText(io::stderr().lock()),
                "{}",
                diagnostic.message.trim_end()
            );
        }
        if !as_json {
            self.write_text(&mut PlainText(io::stdout().lock()))?;
        }
        Ok(())
    }

    fn json(&self) -> Value {
        let (command, data, findings, diagnostics) = match self {
            Self::Doctor(version) => (
                Some("doctor"),
                json!({ "gitVersion": version }),
                json!([]),
                json!([]),
            ),
            Self::Status(snapshot) => (Some("status"), status_data(snapshot), json!([]), json!([])),
            Self::Branch(report) => {
                let findings = report.finding.as_ref().map(|finding| {
                    json!({
                        "ruleId": finding.violation.rule_id(),
                        "severity": "error",
                        "actual": report.branch,
                        "suggestion": finding.suggestion,
                    })
                });
                (
                    Some("validate branch"),
                    json!({ "branch": report.branch }),
                    json!(findings.into_iter().collect::<Vec<_>>()),
                    json!([]),
                )
            }
            Self::History {
                command,
                data,
                findings,
            } => {
                let findings: Vec<_> = findings
                    .iter()
                    .map(|entry| {
                        json!({
                            "ruleId": entry.finding.rule,
                            "severity": entry.finding.severity.as_str(),
                            "suggestion": entry.finding.remedy,
                            "commit": entry.commit.as_ref().map(|commit| commit.as_str()),
                        })
                    })
                    .collect();
                (Some(*command), data.clone(), json!(findings), json!([]))
            }
            Self::Commit {
                command,
                data,
                findings,
            } => {
                let findings: Vec<_> = findings
                    .iter()
                    .map(|finding| {
                        json!({
                            "ruleId": finding.rule,
                            "severity": finding.severity.as_str(),
                            "suggestion": finding.remedy,
                        })
                    })
                    .collect();
                (Some(*command), data.clone(), json!(findings), json!([]))
            }
            Self::Hooks {
                command,
                data,
                findings,
                ..
            } => {
                let findings: Vec<_> = findings
                    .iter()
                    .map(|finding| {
                        json!({
                            "ruleId": &finding.code,
                            "severity": hook_severity_name(finding.severity),
                            "scope": hook_scope_name(finding.scope),
                            "actual": finding.path.clone().unwrap_or_else(|| finding.message.clone()),
                            "suggestion": &finding.message,
                            "message": &finding.message,
                            "path": &finding.path,
                        })
                    })
                    .collect();
                (Some(*command), data.clone(), json!(findings), json!([]))
            }
            Self::Config { command, data }
            | Self::Structured { command, data }
            | Self::Worktree { command, data, .. }
            | Self::HookRun { command, data, .. }
            | Self::Release { command, data } => {
                (Some(*command), data.clone(), json!([]), json!([]))
            }
            Self::Error {
                command,
                diagnostic,
            } => (
                *command,
                Value::Null,
                json!([]),
                json!([{
                    "key": diagnostic.key,
                    "message": diagnostic.message.trim_end(),
                "details": diagnostic.details,
                }]),
            ),
        };
        let exit = self.exit_code();
        let status = match exit {
            0 => "success",
            130 => "cancelled",
            _ => "failed",
        };

        json!({
            "schemaVersion": 1,
            "command": command,
            "status": status,
            "exitCode": exit,
            "operationId": null,
            "findings": findings,
            "diagnostics": diagnostics,
            "data": data,
        })
    }

    fn write_text(&self, writer: &mut impl Write) -> io::Result<()> {
        match self {
            Self::Doctor(version) => writeln!(writer, "Git available ({version})"),
            Self::Status(snapshot) => {
                let (kind, branch, commit) = head_fields(&snapshot.head);
                writeln!(writer, "Repository {:?}", snapshot.location.common_dir)?;
                if let Some(worktree) = &snapshot.location.worktree {
                    writeln!(writer, "Worktree {worktree:?}")?;
                }
                write!(writer, "HEAD {kind}")?;
                if let Some(branch) = branch {
                    write!(writer, " {branch}")?;
                }
                if let Some(commit) = commit {
                    write!(writer, " {commit}")?;
                }
                writeln!(writer)?;
                writeln!(writer, "Index entries {}", snapshot.index.len())?;
                writeln!(writer, "Unmerged entries {}", unmerged_entries(snapshot))?;
                writeln!(writer, "Registered worktrees {}", snapshot.worktrees.len())?;
                writeln!(writer, "Remotes {:?}", snapshot.remotes)?;
                if let Some(upstream) = &snapshot.upstream {
                    writeln!(writer, "Upstream {upstream:?}")?;
                }
                writeln!(writer, "Shallow {}", snapshot.shallow)
            }
            Self::Branch(report) => {
                if let Some(finding) = &report.finding {
                    writeln!(
                        writer,
                        "{} failed for {:?}",
                        finding.violation.rule_id(),
                        report.branch
                    )?;
                    if let Some(suggestion) = &finding.suggestion {
                        writeln!(writer, "Try {suggestion:?}")?;
                    }
                    Ok(())
                } else {
                    writeln!(writer, "Branch {:?} passed", report.branch)
                }
            }
            Self::History { data, findings, .. } => {
                writeln!(writer, "{data:#}")?;
                for entry in findings {
                    let id = entry.commit.as_ref().map_or("", |id| id.as_str());
                    writeln!(
                        writer,
                        "{} {} {id} {}",
                        entry.finding.severity.as_str(),
                        entry.finding.rule,
                        entry.finding.remedy
                    )?;
                }
                Ok(())
            }
            Self::Commit { data, findings, .. } => {
                if let Some(message) = data["message"].as_str() {
                    writeln!(writer, "{message}")?;
                }
                if findings.is_empty() && data["preview"] == false {
                    writeln!(writer, "Commit message passed")?;
                }
                for finding in findings {
                    writeln!(
                        writer,
                        "{} {}. {}",
                        finding.severity.as_str(),
                        finding.rule,
                        finding.remedy
                    )?;
                }
                Ok(())
            }
            Self::Release {
                command: "changelog generate",
                data,
            } => {
                writeln!(writer, "{}", data["changelog"].as_str().unwrap_or_default())
            }
            Self::Hooks {
                command,
                data,
                findings,
                ..
            } => write_hooks_text(writer, command, data, findings),
            Self::HookRun { data, .. } => write_hook_run_text(writer, data),
            Self::Worktree { command, data, .. } => write_worktree_text(writer, command, data),
            Self::Release {
                command: "release edit",
                data,
            } => write_release_edit_text(writer, data),
            Self::Release { data, .. } => writeln!(writer, "{data:#}"),
            Self::Config { data, .. } | Self::Structured { data, .. } => {
                writeln!(writer, "{data:#}")
            }
            Self::Error { .. } => Ok(()),
        }
    }
}

fn write_release_edit_text(writer: &mut impl Write, data: &Value) -> io::Result<()> {
    let preview = data["preview"].as_bool().unwrap_or(false);
    writeln!(
        writer,
        "{} at {}",
        if preview {
            "Release edit preview"
        } else {
            "Applied release edit"
        },
        data["head"].as_str().unwrap_or("")
    )?;
    for edit in data["edits"].as_array().into_iter().flatten() {
        writeln!(
            writer,
            "\n{} ({})",
            edit["path"].as_str().unwrap_or(""),
            edit["format"].as_str().unwrap_or("")
        )?;
        if let Some(diff) = edit["diff"].as_str()
            && !diff.is_empty()
        {
            write!(writer, "{diff}")?;
        }
    }
    for lockfile in data["lockfiles"].as_array().into_iter().flatten() {
        writeln!(
            writer,
            "Lockfile {}: {} ({})",
            lockfile["path"].as_str().unwrap_or(""),
            if lockfile["required"].as_bool().unwrap_or(false) {
                "required"
            } else {
                "unchanged"
            },
            lockfile["reason"].as_str().unwrap_or(
                if lockfile["required"].as_bool().unwrap_or(false) {
                    "regenerate before applying"
                } else {
                    "no dependency range edit"
                }
            )
        )?;
    }
    if let Some(operation) = data["operationId"].as_str() {
        writeln!(writer, "Operation {operation}")?;
        if let Some(digest) = data["bindingDigest"].as_str() {
            writeln!(writer, "Approval {digest}")?;
        }
    }
    if preview {
        if data["canApply"].as_bool().unwrap_or(false) {
            writeln!(
                writer,
                "Apply this exact preview with --approve {}",
                data["bindingDigest"].as_str().unwrap_or("")
            )?;
        } else {
            writeln!(writer, "This edit plan cannot be applied.")?;
        }
    } else if let Some(applied) = data["applied"].as_array() {
        writeln!(writer, "Applied {} manifest(s)", applied.len())?;
    }
    if let Some(changelog) = data["changelog"].as_str()
        && !changelog.is_empty()
    {
        writeln!(writer, "\nChangelog\n{changelog}")?;
    }
    Ok(())
}

fn write_worktree_text(writer: &mut impl Write, command: &str, data: &Value) -> io::Result<()> {
    match command {
        "worktree list" => {
            let worktrees = data["worktrees"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            if worktrees.is_empty() {
                return writeln!(writer, "No registered worktrees");
            }
            for worktree in worktrees {
                let path = worktree["path"].as_str().unwrap_or("");
                let branch = worktree["branch"].as_str().unwrap_or("(detached)");
                let head = worktree["head"].as_str().unwrap_or("-");
                let mut flags = Vec::new();
                if worktree["bare"].as_bool().unwrap_or(false) {
                    flags.push("bare");
                }
                if worktree["locked"].as_bool().unwrap_or(false) {
                    flags.push("locked");
                }
                if worktree["prunable"].as_bool().unwrap_or(false) {
                    flags.push("prunable");
                }
                if flags.is_empty() {
                    writeln!(writer, "{path} {branch} {head}")?;
                } else {
                    writeln!(writer, "{path} {branch} {head} [{}]", flags.join(", "))?;
                }
            }
            Ok(())
        }
        "worktree open" => {
            if data["preview"].as_bool().unwrap_or(false) {
                writeln!(
                    writer,
                    "Preview worktree {} at {} from {} ({} bytes available, minimum {}); pass --confirm to create.",
                    data["branch"].as_str().unwrap_or(""),
                    data["path"].as_str().unwrap_or(""),
                    data["head"].as_str().unwrap_or(""),
                    data["space"]["availableBytes"].as_u64().unwrap_or(0),
                    data["space"]["requiredBytes"].as_u64().unwrap_or(0),
                )
            } else {
                writeln!(writer, "{}", data["path"].as_str().unwrap_or(""))
            }
        }
        "worktree remove" => {
            let path = data["path"].as_str().unwrap_or("");
            if data["removed"].as_bool().unwrap_or(false) {
                return writeln!(writer, "Removed worktree {path}");
            }
            if data["removable"].as_bool().unwrap_or(false) {
                return writeln!(
                    writer,
                    "Worktree {path} is removable at {}; pass --confirm to remove.",
                    data["trackedHead"].as_str().unwrap_or(""),
                );
            }
            let blockers: Vec<&str> = data["blockers"]
                .as_array()
                .map(|blockers| blockers.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            writeln!(
                writer,
                "Worktree {path} is not removable: {}",
                blockers.join(", ")
            )
        }
        "worktree prune" => {
            if data["preview"].as_bool().unwrap_or(false) {
                let prunable = data["prunableRegistrations"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                if prunable.is_empty() {
                    return writeln!(writer, "No stale worktree registrations");
                }
                for registration in prunable {
                    writeln!(
                        writer,
                        "Prunable {}",
                        registration["path"].as_str().unwrap_or("")
                    )?;
                }
                writeln!(writer, "Pass --confirm to prune stale registrations")
            } else {
                let pruned = data["prunedRegistrations"].as_array().map_or(0, Vec::len);
                if pruned == 0 {
                    writeln!(writer, "No stale worktree registrations were pruned")
                } else {
                    writeln!(writer, "Pruned {pruned} stale worktree registrations")
                }
            }
        }
        _ => writeln!(writer, "{data:#}"),
    }
}

fn hook_scope_name(scope: HookScope) -> &'static str {
    match scope {
        HookScope::Local => "local",
        HookScope::Worktree => "worktree",
        HookScope::Global => "global",
    }
}

fn hook_severity_name(severity: HookSeverity) -> &'static str {
    match severity {
        HookSeverity::Info => "info",
        HookSeverity::Warning => "warning",
        HookSeverity::Error => "error",
    }
}

fn write_hook_run_text(writer: &mut impl Write, data: &Value) -> io::Result<()> {
    if data["skippedRecursion"].as_bool().unwrap_or(false) {
        return writeln!(writer, "Hook tasks skipped to prevent recursion");
    }
    let tasks = data["tasks"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    for task in tasks {
        let id = task["id"].as_str().unwrap_or("");
        let status = task["status"].as_str().unwrap_or("unknown");
        let mut wrote = false;
        if let Some(stdout) = task["stdout"].as_str().filter(|output| !output.is_empty()) {
            writer.write_all(stdout.as_bytes())?;
            if !stdout.ends_with('\n') {
                writeln!(writer)?;
            }
            wrote = true;
        }
        if let Some(stderr) = task["stderr"].as_str().filter(|output| !output.is_empty()) {
            writer.write_all(stderr.as_bytes())?;
            if !stderr.ends_with('\n') {
                writeln!(writer)?;
            }
            wrote = true;
        }
        if let Some(findings) = task["findings"].as_array() {
            for finding in findings {
                writeln!(
                    writer,
                    "{} {} {}",
                    finding["severity"].as_str().unwrap_or("error"),
                    finding["ruleId"].as_str().unwrap_or("hook.task"),
                    finding["message"].as_str().unwrap_or("")
                )?;
                wrote = true;
            }
        }
        if status != "success" && status != "filtered" {
            if let Some(message) = task["message"]
                .as_str()
                .filter(|message| !message.is_empty())
            {
                writeln!(writer, "{status} {id}: {message}")?;
            } else {
                writeln!(writer, "{status} {id}")?;
            }
        } else if !wrote {
            writeln!(writer, "{status} {id}")?;
        }
    }
    Ok(())
}

fn write_hooks_text(
    writer: &mut impl Write,
    command: &str,
    data: &Value,
    findings: &[HookFinding],
) -> io::Result<()> {
    match command {
        "hooks status" | "hooks doctor" => {
            for (scope, label) in [
                ("local", "Local"),
                ("worktree", "Worktree"),
                ("global", "Global"),
            ] {
                writeln!(
                    writer,
                    "{label} hooks {}",
                    data[scope]["state"].as_str().unwrap_or("unknown")
                )?;
                if let Some(value) = data[scope]["dispatcherDirectory"].as_str() {
                    writeln!(writer, "  Dispatcher {value:?}")?;
                }
                if let Some(value) = data[scope]["configuredHooksPath"].as_str() {
                    writeln!(writer, "  Configured hooks path {value:?}")?;
                }
                if let Some(value) = data[scope]["effectiveHooksDirectory"].as_str() {
                    writeln!(writer, "  Effective hooks directory {value:?}")?;
                }
                if let Some(value) = data[scope]["chainedHooksDirectory"].as_str() {
                    writeln!(writer, "  Chained hooks directory {value:?}")?;
                }
            }
            if let Some(managers) = data["managers"].as_array() {
                let names: Vec<&str> = managers
                    .iter()
                    .filter_map(|manager| manager["manager"].as_str())
                    .collect();
                if names.is_empty() {
                    writeln!(writer, "Managers none")?;
                } else {
                    writeln!(writer, "Managers {}", names.join(", "))?;
                }
            }
            if let Some(hooks) = data["existingHooks"].as_array()
                && !hooks.is_empty()
            {
                let names: Vec<&str> = hooks.iter().filter_map(Value::as_str).collect();
                writeln!(writer, "Existing hooks {}", names.join(", "))?;
            }
            if findings.is_empty() {
                writeln!(writer, "Findings none")?;
            } else {
                for finding in findings {
                    writeln!(
                        writer,
                        "{} {} {}",
                        hook_severity_name(finding.severity),
                        finding.code,
                        finding.message
                    )?;
                    if let Some(path) = &finding.path {
                        writeln!(writer, "  Path {path}")?;
                    }
                }
            }
            if let Some(plan) = data["repair"].as_object() {
                if let Some(digest) = plan.get("digest").and_then(Value::as_str) {
                    writeln!(writer, "Repair digest {digest}")?;
                }
                if let Some(changes) = plan.get("changes").and_then(Value::as_array) {
                    for change in changes {
                        writeln!(
                            writer,
                            "  {} {} {} ({})",
                            change["action"].as_str().unwrap_or(""),
                            change["scope"].as_str().unwrap_or(""),
                            change["path"].as_str().unwrap_or(""),
                            change["event"].as_str().unwrap_or("")
                        )?;
                        if let Some(diff) = change["diff"].as_str() {
                            for line in diff.lines() {
                                writeln!(writer, "    {line}")?;
                            }
                        }
                    }
                }
            }
            Ok(())
        }
        "hooks install" => {
            let scope = data["scope"].as_str().unwrap_or("local");
            let dispatcher = data["installation"]["dispatcherDirectory"]
                .as_str()
                .unwrap_or("");
            if data["changed"].as_bool().unwrap_or(false) {
                writeln!(
                    writer,
                    "Installed {scope} hook dispatcher at {dispatcher:?}"
                )?;
            } else {
                writeln!(
                    writer,
                    "Hook dispatcher already installed at {dispatcher:?}"
                )?;
            }
            if let Some(chained) = data["installation"]["chainedHooksDirectory"].as_str() {
                writeln!(writer, "Chained hooks directory {chained:?}")?;
            }
            if let Some(previous) = data["installation"]["previousLocalHooksPath"]
                .as_str()
                .or_else(|| data["installation"]["previousWorktreeHooksPath"].as_str())
                .or_else(|| data["installation"]["previousGlobalHooksPath"].as_str())
            {
                writeln!(writer, "Previous hooks path {previous:?}")?;
            }
            Ok(())
        }
        "hooks uninstall" => {
            let scope = data["scope"].as_str().unwrap_or("local");
            if data["removed"].as_bool().unwrap_or(false) {
                writeln!(writer, "Removed {scope} hook dispatcher")?;
            } else {
                writeln!(writer, "No owned {scope} hook dispatcher was installed")?;
            }
            if let Some(restored) = data["restoredHooksPath"].as_str() {
                writeln!(writer, "Restored hooks path {restored:?}")?;
            }
            Ok(())
        }
        "hooks repair" => {
            if data["repaired"].as_bool().unwrap_or(false) {
                writeln!(writer, "Repaired owned hook dispatcher")?;
            } else {
                writeln!(writer, "No hook repair was required")?;
            }
            Ok(())
        }
        _ => writeln!(writer, "{data:#}"),
    }
}

fn head_fields(head: &Head) -> (&'static str, Option<&str>, Option<&str>) {
    match head {
        Head::Branch { name, commit } => ("branch", Some(name), Some(commit.as_str())),
        Head::Detached { commit } => ("detached", None, Some(commit.as_str())),
        Head::Unborn { name } => ("unborn", Some(name), None),
    }
}

fn unmerged_entries(snapshot: &RepositorySnapshot) -> usize {
    snapshot
        .index
        .iter()
        .filter(|entry| entry.stage != 0)
        .count()
}

fn status_data(snapshot: &RepositorySnapshot) -> Value {
    let (kind, branch, commit) = head_fields(&snapshot.head);
    json!({
        "repository": snapshot.location.common_dir.to_string_lossy(),
        "worktree": snapshot.location.worktree.as_ref().map(|path| path.to_string_lossy()),
        "head": { "kind": kind, "branch": branch, "commit": commit },
        "indexEntries": snapshot.index.len(),
        "unmergedEntries": unmerged_entries(snapshot),
        "registeredWorktrees": snapshot.worktrees.len(),
        "remotes": snapshot.remotes,
        "upstream": snapshot.upstream,
        "shallow": snapshot.shallow,
    })
}

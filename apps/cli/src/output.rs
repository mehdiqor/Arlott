use arlott_application::{
    git::{Head, ReadError, RepositorySnapshot},
    inspection::{BranchReport, InspectionError},
};
use arlott_domain::commit::{Finding, Severity};
use serde_json::{Value, json};
use std::io::{self, Write};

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
            _ => 0,
        }
    }

    pub fn write(&self, as_json: bool) -> io::Result<()> {
        if as_json {
            writeln!(io::stdout().lock(), "{}", self.json())?;
        }
        if let Self::Error { diagnostic, .. } = self {
            return writeln!(io::stderr().lock(), "{}", diagnostic.message.trim_end());
        }
        if !as_json {
            self.write_text(&mut io::stdout().lock())?;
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
            Self::Config { command, data }
            | Self::Structured { command, data }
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
            Self::Release { data, .. } => writeln!(writer, "{data:#}"),
            Self::Config { data, .. } | Self::Structured { data, .. } => {
                writeln!(writer, "{data:#}")
            }
            Self::Error { .. } => Ok(()),
        }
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

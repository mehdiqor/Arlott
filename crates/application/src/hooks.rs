//! Hook event models, task graph invariants and built-in validation.

use crate::history::{Exception, Range, Validation};
use arlott_domain::{
    branch,
    commit::{Policy, Severity},
};
use std::collections::{BTreeMap, BTreeSet};

const HOOK_EVENTS: &[&str] = &[
    "prepare-commit-msg",
    "commit-msg",
    "pre-commit",
    "pre-push",
    "pre-rebase",
    "pre-merge-commit",
    "post-checkout",
    "post-merge",
    "post-commit",
    "post-rewrite",
];

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HookEvent {
    PrepareCommitMsg,
    CommitMsg,
    PreCommit,
    PrePush,
    PreRebase,
    PreMergeCommit,
    PostCheckout,
    PostMerge,
    PostCommit,
    PostRewrite,
}

impl HookEvent {
    pub const ALL: [Self; 10] = [
        Self::PrepareCommitMsg,
        Self::CommitMsg,
        Self::PreCommit,
        Self::PrePush,
        Self::PreRebase,
        Self::PreMergeCommit,
        Self::PostCheckout,
        Self::PostMerge,
        Self::PostCommit,
        Self::PostRewrite,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PrepareCommitMsg => "prepare-commit-msg",
            Self::CommitMsg => "commit-msg",
            Self::PreCommit => "pre-commit",
            Self::PrePush => "pre-push",
            Self::PreRebase => "pre-rebase",
            Self::PreMergeCommit => "pre-merge-commit",
            Self::PostCheckout => "post-checkout",
            Self::PostMerge => "post-merge",
            Self::PostCommit => "post-commit",
            Self::PostRewrite => "post-rewrite",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|event| event.as_str() == value)
    }

    /// Git passes hook input on standard input for these events.
    pub const fn receives_stdin(self) -> bool {
        matches!(self, Self::PrePush | Self::PostRewrite)
    }

    /// Commit-message and staged-file filtering events inspect the index.
    pub const fn uses_staged_paths(self) -> bool {
        matches!(
            self,
            Self::PrepareCommitMsg | Self::CommitMsg | Self::PreCommit | Self::PreMergeCommit
        )
    }
}

impl std::fmt::Display for HookEvent {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BuiltinHookTask {
    ValidateBranch,
    ValidateCommit,
    ValidateHistory,
}

impl BuiltinHookTask {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ValidateBranch => "validate-branch",
            Self::ValidateCommit => "validate-commit",
            Self::ValidateHistory => "validate-history",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "validate-branch" => Some(Self::ValidateBranch),
            "validate-commit" => Some(Self::ValidateCommit),
            "validate-history" => Some(Self::ValidateHistory),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum HookTaskAccess {
    ReadOnly,
    #[default]
    Write,
}

impl HookTaskAccess {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "read-only" => Some(Self::ReadOnly),
            "write" => Some(Self::Write),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::Write => "write",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookTask {
    pub id: String,
    pub builtin: Option<BuiltinHookTask>,
    pub executable: Option<String>,
    pub args: Vec<String>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub after: Vec<String>,
    pub timeout_seconds: Option<u64>,
    pub working_directory: Option<String>,
    pub access: HookTaskAccess,
}

impl HookTask {
    pub fn is_executable(&self) -> bool {
        self.executable.is_some()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HookTaskAuthorizationError {
    Denied(String),
    Unavailable(String),
}

/// Port for content-bound trust checks applied before an executable task runs.
pub trait HookTaskAuthorizer: Send + Sync {
    fn authorize(
        &self,
        event: HookEvent,
        task: &HookTask,
        event_args: &[String],
    ) -> Result<(), HookTaskAuthorizationError>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookTaskMessage {
    pub rule: &'static str,
    pub severity: &'static str,
    pub message: &'static str,
}

#[derive(Clone, Debug)]
pub struct HookValidation {
    policy: Policy,
    branch_severity: Severity,
    exceptions: Vec<Exception>,
}

impl HookValidation {
    pub fn new(policy: Policy, branch_severity: Severity, exceptions: Vec<Exception>) -> Self {
        Self {
            policy,
            branch_severity,
            exceptions,
        }
    }

    pub fn default_policy() -> Self {
        Self::new(Policy::default(), Severity::Error, Vec::new())
    }

    pub fn validate_branch(&self, branch_name: &str) -> Vec<HookTaskMessage> {
        let severity = severity_name(self.branch_severity);
        if self.branch_severity == Severity::Off {
            return Vec::new();
        }
        branch::check(branch_name)
            .err()
            .map(|violation| HookTaskMessage {
                rule: violation.rule_id(),
                severity,
                message: match violation {
                    branch::BranchViolation::RefSyntax => {
                        "Use a valid, lowercase branch name component."
                    }
                    branch::BranchViolation::Naming => {
                        "Use lowercase ASCII letters, digits, hyphens and dots in branch components."
                    }
                },
            })
            .into_iter()
            .collect()
    }

    pub fn validate_commit(&self, message: &str) -> Vec<HookTaskMessage> {
        self.policy
            .validate(message)
            .findings
            .into_iter()
            .map(|finding| HookTaskMessage {
                rule: finding.rule,
                severity: severity_name(finding.severity),
                message: finding.remedy,
            })
            .collect()
    }

    pub fn validate_history(&self, range: &Range, now: i64) -> Vec<HookTaskMessage> {
        let validation: Validation = crate::history::validate_range(
            range,
            &self.policy,
            &self.exceptions,
            now,
        );
        validation
            .findings
            .into_iter()
            .map(|entry| HookTaskMessage {
                rule: entry.finding.rule,
                severity: severity_name(entry.finding.severity),
                message: entry.finding.remedy,
            })
            .collect()
    }

    pub fn validate_commit_text(&self, message: &str) -> bool {
        self.validate_commit(message)
            .iter()
            .all(|finding| finding.severity != "error")
    }
}

fn severity_name(severity: Severity) -> &'static str {
    severity.as_str()
}

/// Verify duplicate IDs, dependencies and acyclicity before execution.
pub fn validate_hook_graph(tasks: &[HookTask]) -> Result<(), String> {
    let mut ids = BTreeMap::new();
    for (index, task) in tasks.iter().enumerate() {
        if task.id.trim().is_empty() {
            return Err(format!("hook task {} has an empty ID", index + 1));
        }
        if ids.insert(task.id.as_str(), index).is_some() {
            return Err(format!("duplicate hook task ID {}", task.id));
        }
        if task.builtin.is_none() == task.executable.is_none() {
            return Err(format!(
                "hook task {} must declare exactly one builtin or executable",
                task.id
            ));
        }
    }
    let mut dependents = vec![Vec::new(); tasks.len()];
    let mut remaining = vec![0usize; tasks.len()];
    for (index, task) in tasks.iter().enumerate() {
        let mut seen = BTreeSet::new();
        for dependency in &task.after {
            let Some(&prerequisite) = ids.get(dependency.as_str()) else {
                return Err(format!(
                    "hook task {} depends on unknown task {dependency}",
                    task.id
                ));
            };
            if prerequisite == index {
                return Err(format!("hook task {} depends on itself", task.id));
            }
            if !seen.insert(prerequisite) {
                continue;
            }
            dependents[prerequisite].push(index);
            remaining[index] += 1;
        }
    }
    let mut ready: Vec<usize> = remaining
        .iter()
        .enumerate()
        .filter_map(|(index, count)| (*count == 0).then_some(index))
        .collect();
    let mut visited = 0;
    while let Some(task) = ready.pop() {
        visited += 1;
        for &dependent in &dependents[task] {
            remaining[dependent] -= 1;
            if remaining[dependent] == 0 {
                ready.push(dependent);
            }
        }
    }
    if visited != tasks.len() {
        return Err("hook task dependencies contain a cycle".into());
    }
    Ok(())
}

pub fn event_names() -> &'static [&'static str] {
    HOOK_EVENTS
}

/// Stable trust-grant task identity for an executable hook task.
pub fn hook_trust_task_name(event: HookEvent, task_id: &str) -> String {
    format!("hook:{}:{task_id}", event.as_str())
}

//! Shared read-only validation of pinned history and review evidence.

use crate::git::ObjectId;
use arlott_domain::{
    branch,
    commit::{Finding, Policy, Severity},
};

pub struct CommitRecord {
    pub id: ObjectId,
    pub message: Vec<u8>,
}

pub struct Range {
    pub base: ObjectId,
    pub head: ObjectId,
    pub commits: Vec<CommitRecord>,
    pub forbidden: Vec<ObjectId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Context {
    History,
    Review,
}

#[derive(Debug)]
pub struct ValidationFinding {
    pub finding: Finding,
    pub commit: Option<ObjectId>,
}

#[derive(Clone, Debug)]
pub struct Exception {
    pub rule: String,
    pub context: Context,
    pub subject: String,
    pub reason: String,
    pub expires_at: i64,
}

pub struct AppliedException {
    pub rule: &'static str,
    pub reason: String,
    pub expires_at: i64,
    pub commit: Option<ObjectId>,
}

#[derive(Default)]
pub struct Validation {
    pub findings: Vec<ValidationFinding>,
    pub applied: Vec<AppliedException>,
}

pub struct Review<'a> {
    pub title: &'a str,
    pub body: &'a str,
    pub source: &'a str,
    pub target: &'a str,
    pub source_severity: Severity,
    pub expected_target: &'a str,
}

pub fn validate_range(
    range: &Range,
    policy: &Policy,
    exceptions: &[Exception],
    now: i64,
) -> Validation {
    let mut result = Validation::default();
    for commit in &range.commits {
        let findings = match std::str::from_utf8(&commit.message) {
            Ok(message) => policy.validate(message).findings,
            Err(_) => vec![Finding {
                rule: "commit.encoding",
                severity: Severity::Error,
                remedy: "Use a UTF-8 commit message before submitting this revision.",
            }],
        };
        for finding in findings {
            result.push(
                finding,
                Some(&commit.id),
                (Context::History, commit.id.as_str()),
                exceptions,
                now,
            );
        }
    }
    for id in &range.forbidden {
        result.push(Finding {
            rule: "history.forbidden_ancestry",
            severity: Severity::Error,
            remedy: "Remove commits introduced from the forbidden branch outside the base range.",
        }, Some(id), (Context::History, id.as_str()), exceptions, now);
    }
    result
}

pub fn validate_review(
    review: &Review<'_>,
    policy: &Policy,
    exceptions: &[Exception],
    now: i64,
) -> Validation {
    let mut result = Validation::default();
    let mut report = |finding| {
        result.push(
            finding,
            None,
            (Context::Review, review.source),
            exceptions,
            now,
        )
    };
    if let Err(violation) = branch::check(review.source) {
        let severity = match violation {
            branch::BranchViolation::RefSyntax => Severity::Error,
            branch::BranchViolation::Naming => review.source_severity,
        };
        if severity != Severity::Off {
            report(Finding {
                rule: violation.rule_id(),
                severity,
                remedy: "Use a valid source branch name.",
            });
        }
    }
    if review.target != review.expected_target
        || review.target == review.source
        || branch::check(review.target) == Err(branch::BranchViolation::RefSyntax)
    {
        report(Finding {
            rule: "review.target",
            severity: Severity::Error,
            remedy: "Select the target from the trusted workflow policy.",
        });
    }
    if review.title.contains(['\r', '\n']) {
        report(Finding {
            rule: "review.title",
            severity: Severity::Error,
            remedy: "Use a single-line review title.",
        });
    } else {
        let message = format!("{}\n\n{}", review.title, review.body);
        for finding in policy.validate(&message).findings {
            report(finding);
        }
    }
    result
}

impl Validation {
    fn push(
        &mut self,
        finding: Finding,
        commit: Option<&ObjectId>,
        (context, subject): (Context, &str),
        exceptions: &[Exception],
        now: i64,
    ) {
        let approved = exceptions.iter().find(|exception| {
            exception.context == context
                && exception.subject == subject
                && exception.rule == finding.rule
                && exception.expires_at > now
                && waivable(context, finding.rule)
        });
        if let Some(exception) = approved {
            self.applied.push(AppliedException {
                rule: finding.rule,
                reason: exception.reason.clone(),
                expires_at: exception.expires_at,
                commit: commit.cloned(),
            });
        } else {
            self.findings.push(ValidationFinding {
                finding,
                commit: commit.cloned(),
            });
        }
    }
}

pub fn waivable(context: Context, rule: &str) -> bool {
    context == Context::Review && rule == "branch.name"
        || matches!(
            rule,
            "commit.type"
                | "commit.scope.required"
                | "commit.scope.allowed"
                | "commit.subject.length"
                | "commit.subject.style"
                | "commit.body"
                | "commit.breaking.forms"
                | "commit.trailers"
                | "commit.issue"
        )
}

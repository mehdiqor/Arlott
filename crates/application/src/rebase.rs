//! Pure preview of an interactive rebase plan.

use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RebaseCommit {
    pub id: String,
    pub subject: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum RebaseAction {
    Pick,
    Reword { message: Option<String> },
    Squash,
    Fixup,
    Drop,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RebaseStep {
    pub id: String,
    pub action: RebaseAction,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SimulatedCommit {
    pub source_ids: Vec<String>,
    pub message: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RebasePreview {
    pub commits: Vec<SimulatedCommit>,
    pub dropped: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RebaseError {
    UnknownCommit(String),
    DuplicateCommit(String),
    MissingCommit(String),
    NothingToSquash(String),
    EmptyResult,
}

impl fmt::Display for RebaseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownCommit(id) => {
                write!(formatter, "commit {id} is not part of the selection")
            }
            Self::DuplicateCommit(id) => write!(formatter, "commit {id} appears more than once"),
            Self::MissingCommit(id) => write!(formatter, "commit {id} has no planned action"),
            Self::NothingToSquash(id) => {
                write!(formatter, "commit {id} cannot squash into a dropped commit")
            }
            Self::EmptyResult => formatter.write_str("the rebase would drop every commit"),
        }
    }
}

impl std::error::Error for RebaseError {}

/// Simulate the resulting commit list from an ordered list of actions.
///
/// `available` is ordered oldest first. `steps` is the desired final order,
/// oldest first, and must account for every available commit.
pub fn plan_rebase(
    available: &[RebaseCommit],
    steps: &[RebaseStep],
) -> Result<RebasePreview, RebaseError> {
    let known: BTreeSet<&str> = available.iter().map(|commit| commit.id.as_str()).collect();
    let subjects: BTreeMap<&str, &str> = available
        .iter()
        .map(|commit| (commit.id.as_str(), commit.subject.as_str()))
        .collect();
    let mut seen = BTreeSet::new();
    let mut commits: Vec<SimulatedCommit> = Vec::new();
    let mut dropped = Vec::new();
    for step in steps {
        if !known.contains(step.id.as_str()) {
            return Err(RebaseError::UnknownCommit(step.id.clone()));
        }
        if !seen.insert(step.id.as_str()) {
            return Err(RebaseError::DuplicateCommit(step.id.clone()));
        }
        let subject = subjects.get(step.id.as_str()).copied().unwrap_or_default();
        match &step.action {
            RebaseAction::Pick => commits.push(SimulatedCommit {
                source_ids: vec![step.id.clone()],
                message: subject.to_owned(),
            }),
            RebaseAction::Reword { message } => commits.push(SimulatedCommit {
                source_ids: vec![step.id.clone()],
                message: message
                    .as_deref()
                    .map(str::trim)
                    .filter(|message| !message.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| subject.to_owned()),
            }),
            RebaseAction::Squash => {
                let Some(previous) = commits.last_mut() else {
                    return Err(RebaseError::NothingToSquash(step.id.clone()));
                };
                previous.source_ids.push(step.id.clone());
                if !subject.is_empty() {
                    if !previous.message.is_empty() {
                        previous.message.push_str("\n\n");
                    }
                    previous.message.push_str(subject);
                }
            }
            RebaseAction::Fixup => {
                let Some(previous) = commits.last_mut() else {
                    return Err(RebaseError::NothingToSquash(step.id.clone()));
                };
                previous.source_ids.push(step.id.clone());
            }
            RebaseAction::Drop => dropped.push(step.id.clone()),
        }
    }
    for commit in available {
        if !seen.contains(commit.id.as_str()) {
            return Err(RebaseError::MissingCommit(commit.id.clone()));
        }
    }
    if commits.is_empty() {
        return Err(RebaseError::EmptyResult);
    }
    Ok(RebasePreview { commits, dropped })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commits() -> Vec<RebaseCommit> {
        ["a", "b", "c", "d"]
            .into_iter()
            .map(|id| RebaseCommit {
                id: id.into(),
                subject: format!("subject {id}"),
            })
            .collect()
    }

    fn step(id: &str, action: RebaseAction) -> RebaseStep {
        RebaseStep {
            id: id.into(),
            action,
        }
    }

    #[test]
    fn simulates_reorder_squash_fixup_reword_and_drop() {
        let preview = plan_rebase(
            &commits(),
            &[
                step(
                    "b",
                    RebaseAction::Reword {
                        message: Some("reworded b".into()),
                    },
                ),
                step("a", RebaseAction::Fixup),
                step("c", RebaseAction::Squash),
                step("d", RebaseAction::Drop),
            ],
        )
        .expect("preview");
        assert_eq!(
            preview.commits,
            vec![SimulatedCommit {
                source_ids: vec!["b".into(), "a".into(), "c".into()],
                message: "reworded b\n\nsubject c".into(),
            }]
        );
        assert_eq!(preview.dropped, vec!["d"]);
        assert_eq!(step("a", RebaseAction::Pick).id, "a");
    }

    #[test]
    fn rejects_unknown_duplicate_missing_and_orphan_actions() {
        let available = commits();
        assert_eq!(
            plan_rebase(&available, &[step("z", RebaseAction::Pick)]),
            Err(RebaseError::UnknownCommit("z".into()))
        );
        assert_eq!(
            plan_rebase(
                &available,
                &[
                    step("a", RebaseAction::Pick),
                    step("a", RebaseAction::Pick),
                    step("b", RebaseAction::Pick),
                    step("c", RebaseAction::Pick),
                    step("d", RebaseAction::Pick),
                ],
            ),
            Err(RebaseError::DuplicateCommit("a".into()))
        );
        assert_eq!(
            plan_rebase(
                &available,
                &[
                    step("a", RebaseAction::Pick),
                    step("b", RebaseAction::Pick),
                    step("c", RebaseAction::Pick),
                ],
            ),
            Err(RebaseError::MissingCommit("d".into()))
        );
        assert_eq!(
            plan_rebase(
                &available,
                &[
                    step("a", RebaseAction::Drop),
                    step("b", RebaseAction::Squash),
                    step("c", RebaseAction::Pick),
                    step("d", RebaseAction::Pick),
                ],
            ),
            Err(RebaseError::NothingToSquash("b".into()))
        );
        assert_eq!(
            plan_rebase(
                &available,
                &[
                    step("a", RebaseAction::Drop),
                    step("b", RebaseAction::Drop),
                    step("c", RebaseAction::Drop),
                    step("d", RebaseAction::Drop),
                ],
            ),
            Err(RebaseError::EmptyResult)
        );
    }
}

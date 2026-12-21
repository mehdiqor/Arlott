//! Read-only commands shared by entry points.

use crate::git::{Head, ReadError, RepositoryReader, RepositorySnapshot};
use arlott_domain::branch::{self, BranchViolation};
use std::path::Path;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InspectionError {
    Git(ReadError),
    MissingBranch,
}

impl From<ReadError> for InspectionError {
    fn from(value: ReadError) -> Self {
        Self::Git(value)
    }
}

#[derive(Debug)]
pub struct BranchFinding {
    pub violation: BranchViolation,
    pub suggestion: Option<String>,
}

#[derive(Debug)]
pub struct BranchReport {
    pub branch: String,
    pub finding: Option<BranchFinding>,
}

pub async fn doctor(
    git: &impl RepositoryReader,
    directory: &Path,
) -> Result<String, InspectionError> {
    Ok(git.version(directory).await?)
}

pub async fn status(
    git: &impl RepositoryReader,
    directory: &Path,
) -> Result<RepositorySnapshot, InspectionError> {
    Ok(git.inspect(directory).await?)
}

pub async fn validate_branch(
    git: &impl RepositoryReader,
    directory: &Path,
    supplied: Option<String>,
) -> Result<BranchReport, InspectionError> {
    let name = match supplied {
        Some(name) => name,
        None => match git.inspect(directory).await?.head {
            Head::Branch { name, .. } | Head::Unborn { name } => name,
            Head::Detached { .. } => return Err(InspectionError::MissingBranch),
        },
    };
    let finding = branch::check(&name).err().map(|violation| {
        let lower = name.to_ascii_lowercase();
        let suggestion = (lower != name && branch::check(&lower).is_ok()).then_some(lower);
        BranchFinding {
            violation,
            suggestion,
        }
    });
    Ok(BranchReport {
        branch: name,
        finding,
    })
}

pub fn validate_commit<'a>(
    message: &'a str,
    policy: &arlott_domain::commit::Policy,
) -> arlott_domain::commit::Report<'a> {
    policy.validate(message)
}

pub fn preview_commit(
    template: &arlott_domain::commit::Template,
    policy: &arlott_domain::commit::Policy,
) -> String {
    template.render(policy.convention, policy.require_both_breaking_forms)
}

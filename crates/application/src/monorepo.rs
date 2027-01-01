//! Project definitions, ownership of paths at a pinned release head and guarded manifest edits.

use crate::execution::{ExecutionError, ExecutionPlan, ExecutionStep, digest_fields};
use arlott_domain::monorepo::{Strategy, Version};
use std::collections::{BTreeMap, BTreeSet};

pub struct Specification {
    pub strategy: Strategy,
    pub projects: Vec<ProjectSpec>,
}

pub struct ProjectSpec {
    pub name: String,
    pub root: String,
    pub version_file: String,
    pub version_key: Option<String>,
    pub tag_pattern: String,
    pub group: Option<String>,
    pub depends_on: Vec<String>,
}

impl ProjectSpec {
    pub fn manifest_path(&self) -> String {
        if self.root == "." {
            self.version_file.clone()
        } else {
            format!("{}/{}", self.root, self.version_file)
        }
    }

    pub fn tag_version(&self, tag: &str) -> Option<Version> {
        let (prefix, suffix) = self.tag_pattern.split_once("{version}")?;
        tag.strip_prefix(prefix)?.strip_suffix(suffix)?.parse().ok()
    }

    pub fn tag(&self, version: &Version) -> String {
        self.tag_pattern.replace("{version}", &version.to_string())
    }
}

impl Specification {
    pub fn owner(&self, path: &[u8]) -> Option<&ProjectSpec> {
        self.projects
            .iter()
            .filter(|project| {
                project.root == "."
                    || path
                        .strip_prefix(project.root.as_bytes())
                        .is_some_and(|relative| relative.starts_with(b"/"))
            })
            .max_by_key(|project| {
                if project.root == "." {
                    0
                } else {
                    project.root.len()
                }
            })
    }
}

pub struct Manifest {
    pub package: Option<String>,
    pub version: Version,
    pub dependencies: Vec<Dependency>,
}

pub struct Dependency {
    pub package: String,
    pub constraint: Option<String>,
    pub location: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileChange {
    pub path: String,
    pub before_hash: String,
    pub after_hash: String,
}

/// Bind one guarded manifest replacement per file to a fresh approval attempt.
pub fn edit_plan(
    repository: &str,
    policy_digest: &str,
    head: &str,
    worktree: &str,
    files: &[FileChange],
    attempt: Option<&str>,
) -> Result<ExecutionPlan, ExecutionError> {
    if files.is_empty() {
        return Err(ExecutionError::InvalidPlan(
            "at least one manifest edit is required",
        ));
    }
    let mut paths = BTreeSet::new();
    let mut sorted: Vec<&FileChange> = files.iter().collect();
    sorted.sort_by(|left, right| left.path.cmp(&right.path));
    let mut steps = Vec::with_capacity(sorted.len());
    for (index, file) in sorted.into_iter().enumerate() {
        if file.path.is_empty()
            || file.before_hash.is_empty()
            || file.after_hash.is_empty()
            || !paths.insert(file.path.as_str())
        {
            return Err(ExecutionError::InvalidPlan(
                "manifest edits must have unique paths and content hashes",
            ));
        }
        steps.push(ExecutionStep {
            id: format!("edit-manifest-{index}"),
            effect: "edit-manifest".to_owned(),
            branch: "HEAD".to_owned(),
            depends_on: Vec::new(),
            guards: vec![
                format!("path:{}", file.path),
                format!("before:{}", file.before_hash),
                format!("after:{}", file.after_hash),
            ],
            resources: vec![
                format!("repository:{repository}"),
                format!("path:{}", file.path),
            ],
            strategy: None,
            protected_target: false,
        });
    }
    let expected_refs = BTreeMap::from([("HEAD".to_owned(), Some(head.to_owned()))]);
    let mut plan = ExecutionPlan::new(
        "edit-preview",
        repository,
        "release.edit",
        head,
        worktree,
        policy_digest,
        expected_refs,
        steps,
    )?;
    let mut fields = vec![
        "arlott-release-edit-operation-v1",
        repository,
        plan.plan_digest.as_str(),
    ];
    fields.extend(attempt);
    let operation = digest_fields(fields);
    plan.binding_digest = match attempt {
        Some(attempt) => format!("{attempt}.{operation}"),
        None => operation.clone(),
    };
    plan.operation_id = operation;
    Ok(plan)
}

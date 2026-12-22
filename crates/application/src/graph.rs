//! Immutable input facts for indexing a Git history.

use crate::git::{Head, ObjectId, RepositoryLocation};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Eq, PartialEq)]
pub struct History {
    pub source: HistorySource,
    pub commits: Vec<Commit>,
    pub missing_parents: BTreeSet<ObjectId>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct HistorySource {
    pub location: RepositoryLocation,
    pub head: Head,
    pub tips: BTreeMap<String, RefTip>,
    pub shallow: BTreeSet<ObjectId>,
    pub replacements: ReplacementPolicy,
}

#[derive(Debug, Eq, PartialEq)]
pub struct RefTip {
    /// The ref's target before peeling an annotated tag.
    pub object: ObjectId,
    pub commit: ObjectId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplacementPolicy {
    Ignore,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Commit {
    pub id: ObjectId,
    /// Committer timestamp in seconds since the Unix epoch.
    pub time: i64,
    pub subject: String,
    /// Original object parent list, including parents beyond a history boundary.
    pub parents: Vec<ObjectId>,
}
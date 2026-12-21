//! Repository facts shared by command handlers and adapters.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepositoryLocation {
    pub git_dir: PathBuf,
    pub common_dir: PathBuf,
    pub worktree: Option<PathBuf>,
}

impl RepositoryLocation {
    pub fn command_directory(&self) -> &Path {
        self.worktree.as_deref().unwrap_or(&self.git_dir)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Head {
    Branch { name: String, commit: ObjectId },
    Detached { commit: ObjectId },
    Unborn { name: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObjectId(String);

impl ObjectId {
    pub fn from_hex(hex: &str) -> Option<Self> {
        (matches!(hex.len(), 40 | 64) && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| Self(hex.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IndexEntry {
    pub mode: u32,
    pub object: ObjectId,
    pub stage: u8,
    pub path: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Worktree {
    pub path: PathBuf,
    pub head: Option<ObjectId>,
    pub branch: Option<String>,
    pub bare: bool,
    pub locked: bool,
    pub prunable: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepositorySnapshot {
    pub location: RepositoryLocation,
    pub head: Head,
    pub index: Vec<IndexEntry>,
    pub worktrees: Vec<Worktree>,
    pub remotes: Vec<String>,
    pub upstream: Option<String>,
    pub shallow: bool,
}

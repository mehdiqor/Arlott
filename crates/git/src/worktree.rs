//! Guarded linked-worktree opening, cleanup preview and removal.

use crate::{CancellationToken, Git, GitError};
use arlott_application::git::{Head, ObjectId, RepositorySnapshot};
use std::{
    ffi::{OsStr, OsString},
    fs, io,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorktreeOpenPreview {
    pub path: PathBuf,
    pub branch: String,
    pub head: ObjectId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenedWorktree {
    pub path: PathBuf,
    pub branch: String,
    pub head: ObjectId,
    pub snapshot: RepositorySnapshot,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum WorktreeBlocker {
    NotRegistered,
    Bare,
    Locked,
    MissingDirectory,
    Replaced,
    HeadDrift,
    Dirty,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorktreeCleanup {
    pub path: PathBuf,
    pub tracked_head: ObjectId,
    pub observed_head: Option<ObjectId>,
    pub blockers: Vec<WorktreeBlocker>,
}

impl WorktreeCleanup {
    pub fn is_removable(&self) -> bool {
        self.blockers.is_empty()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WorktreeError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("worktree path must be absolute")]
    PathNotAbsolute,
    #[error("worktree path must be inside the managed root")]
    PathOutsideRoot,
    #[error("worktree path is unsafe: {0}")]
    UnsafePath(&'static str),
    #[error("the worktree destination is already occupied")]
    PathOccupied,
    #[error("branch {0} is already checked out in another worktree")]
    BranchOccupied(String),
    #[error("branch {0} already exists")]
    BranchExists(String),
    #[error("worktree is not registered")]
    NotRegistered,
    #[error("bare repositories do not have a removable worktree")]
    Bare,
    #[error("worktree is locked")]
    Locked,
    #[error("worktree head no longer matches the tracked revision")]
    HeadDrift,
    #[error("worktree has local changes or untracked files")]
    Dirty,
    #[error("worktree directory is missing; prune the stale registration instead")]
    MissingDirectory,
    #[error("worktree directory does not match the registered checkout")]
    Replaced,
    #[error("worktree filesystem check failed: {0}")]
    Io(#[from] io::Error),
    #[error("worktree removal left the directory behind")]
    RemovalIncomplete,
}

impl Git {
    /// Validate a linked worktree creation without changing refs or files.
    pub async fn preview_worktree_open(
        &self,
        expected: &RepositorySnapshot,
        root: &Path,
        destination: &Path,
        branch: &str,
        cancel: &CancellationToken,
    ) -> Result<WorktreeOpenPreview, WorktreeError> {
        let head = self
            .validate_worktree_open(expected, root, destination, branch, cancel)
            .await?;
        Ok(WorktreeOpenPreview {
            path: destination.to_path_buf(),
            branch: branch.to_owned(),
            head,
        })
    }

    /// Create a linked worktree and branch inside the managed root.
    ///
    /// The expected snapshot is re-inspected before mutation. Existing dirty
    /// sibling checkouts are never modified; the destination is validated for
    /// containment, symlinks and case collisions before Git creates anything.
    pub async fn open_worktree(
        &self,
        expected: &RepositorySnapshot,
        root: &Path,
        destination: &Path,
        branch: &str,
        cancel: &CancellationToken,
    ) -> Result<OpenedWorktree, WorktreeError> {
        let head = self
            .validate_worktree_open(expected, root, destination, branch, cancel)
            .await?;
        let cwd = expected.location.command_directory();
        let parent = destination.parent().ok_or(WorktreeError::PathNotAbsolute)?;
        let created = create_missing_dirs(parent)?;
        let result = self
            .worktree_add(cwd, destination, branch, head.as_str(), cancel)
            .await;
        if let Err(error) = result {
            let _ = fs::remove_dir(destination);
            cleanup_created_dirs(&created);
            return Err(error);
        }

        let opened = self.inspect(destination, cancel).await?;
        match &opened.head {
            Head::Branch {
                name,
                commit: observed,
            } if name == branch && observed == &head => {}
            _ => return Err(GitError::InvalidOutput("opened worktree branch").into()),
        }
        let snapshot = self.inspect(cwd, cancel).await?;
        Ok(OpenedWorktree {
            path: destination.to_path_buf(),
            branch: branch.to_owned(),
            head,
            snapshot,
        })
    }

    async fn validate_worktree_open(
        &self,
        expected: &RepositorySnapshot,
        root: &Path,
        destination: &Path,
        branch: &str,
        cancel: &CancellationToken,
    ) -> Result<ObjectId, WorktreeError> {
        let cwd = expected.location.command_directory();
        validate_destination(root, destination)?;
        let validated = self
            .checked(cwd, &["check-ref-format", "--branch", branch], cancel)
            .await?;
        if crate::snapshot::text_line(&validated, "branch name")? != branch {
            return Err(GitError::InvalidOutput("literal branch name").into());
        }
        let commit = match &expected.head {
            Head::Branch { commit, .. } | Head::Detached { commit } => commit.clone(),
            Head::Unborn { .. } => return Err(GitError::Unborn.into()),
        };
        if expected
            .worktrees
            .iter()
            .any(|worktree| worktree.branch.as_deref() == Some(branch))
        {
            return Err(WorktreeError::BranchOccupied(branch.to_owned()));
        }
        let reference = format!("refs/heads/{branch}");
        let exists = self
            .command(cwd, &["show-ref", "--exists", &reference], cancel)
            .await
            .map_err(GitError::from)?;
        match exists.status.code() {
            Some(0) => return Err(WorktreeError::BranchExists(branch.to_owned())),
            Some(2) => {}
            _ => return Err(GitError::from(exists.into_failure()).into()),
        }
        if self.inspect(cwd, cancel).await? != *expected {
            return Err(GitError::Changed.into());
        }
        Ok(commit)
    }

    /// Inspect whether a registered checkout may be removed without forcing it.
    pub async fn preview_worktree_cleanup(
        &self,
        expected: &RepositorySnapshot,
        path: &Path,
        tracked_head: &ObjectId,
        cancel: &CancellationToken,
    ) -> Result<WorktreeCleanup, WorktreeError> {
        let cwd = expected.location.command_directory();
        if self.inspect(cwd, cancel).await? != *expected {
            return Err(GitError::Changed.into());
        }
        let mut blockers = Vec::new();
        let mut observed_head = None;
        match expected
            .worktrees
            .iter()
            .find(|worktree| paths_match(&worktree.path, path))
        {
            None => blockers.push(WorktreeBlocker::NotRegistered),
            Some(worktree) => {
                observed_head = worktree.head.clone();
                if worktree.bare {
                    blockers.push(WorktreeBlocker::Bare);
                }
                if worktree.locked {
                    blockers.push(WorktreeBlocker::Locked);
                }
                if worktree.head.as_ref() != Some(tracked_head) {
                    blockers.push(WorktreeBlocker::HeadDrift);
                }
                if !path.exists() {
                    blockers.push(WorktreeBlocker::MissingDirectory);
                } else {
                    match self.inspect(path, cancel).await {
                        Ok(observed) => {
                            let same_repository = same_directory(
                                &observed.location.common_dir,
                                &expected.location.common_dir,
                            );
                            if !same_repository || observed.location.worktree.is_none() {
                                blockers.push(WorktreeBlocker::Replaced);
                            } else {
                                match &observed.head {
                                    Head::Branch { commit, .. } | Head::Detached { commit }
                                        if commit == tracked_head => {}
                                    _ => blockers.push(WorktreeBlocker::HeadDrift),
                                }
                                if self.worktree_dirty(path, cancel).await? {
                                    blockers.push(WorktreeBlocker::Dirty);
                                }
                            }
                        }
                        Err(GitError::OutsideRepository) => {
                            blockers.push(WorktreeBlocker::Replaced)
                        }
                        Err(error) => return Err(error.into()),
                    }
                }
            }
        }
        blockers.sort_unstable();
        blockers.dedup();
        Ok(WorktreeCleanup {
            path: path.to_path_buf(),
            tracked_head: tracked_head.clone(),
            observed_head,
            blockers,
        })
    }

    /// Remove a clean, unlocked worktree registered at its tracked tip.
    pub async fn remove_worktree(
        &self,
        expected: &RepositorySnapshot,
        path: &Path,
        tracked_head: &ObjectId,
        cancel: &CancellationToken,
    ) -> Result<RepositorySnapshot, WorktreeError> {
        let preview = self
            .preview_worktree_cleanup(expected, path, tracked_head, cancel)
            .await?;
        if let Some(blocker) = preview.blockers.first() {
            return Err(blocker_error(*blocker));
        }
        let registered = expected
            .worktrees
            .iter()
            .find(|worktree| paths_match(&worktree.path, path))
            .map(|worktree| worktree.path.clone())
            .ok_or(WorktreeError::NotRegistered)?;
        let cwd = expected.location.command_directory();
        if self.inspect(cwd, cancel).await? != *expected {
            return Err(GitError::Changed.into());
        }
        let owned = [
            OsString::from("-c"),
            OsString::from(format!("core.hooksPath={}", disabled_hooks())),
            OsString::from("-c"),
            OsString::from("core.fsmonitor=false"),
            OsString::from("worktree"),
            OsString::from("remove"),
            registered.as_os_str().to_owned(),
        ];
        let args: Vec<&OsStr> = owned.iter().map(OsString::as_os_str).collect();
        self.checked_os(cwd, &args, cancel).await?;
        if registered.exists() {
            return Err(WorktreeError::RemovalIncomplete);
        }
        let snapshot = self.inspect(cwd, cancel).await?;
        if snapshot
            .worktrees
            .iter()
            .any(|worktree| paths_match(&worktree.path, &registered))
        {
            return Err(WorktreeError::RemovalIncomplete);
        }
        Ok(snapshot)
    }

    /// Prune stale registration metadata without deleting any directory.
    pub async fn prune_stale_worktrees(
        &self,
        expected: &RepositorySnapshot,
        cancel: &CancellationToken,
    ) -> Result<RepositorySnapshot, WorktreeError> {
        let cwd = expected.location.command_directory();
        if self.inspect(cwd, cancel).await? != *expected {
            return Err(GitError::Changed.into());
        }
        let owned = [
            OsString::from("-c"),
            OsString::from(format!("core.hooksPath={}", disabled_hooks())),
            OsString::from("worktree"),
            OsString::from("prune"),
            OsString::from("--expire=now"),
        ];
        let args: Vec<&OsStr> = owned.iter().map(OsString::as_os_str).collect();
        self.checked_os(cwd, &args, cancel).await?;
        Ok(self.inspect(cwd, cancel).await?)
    }

    async fn worktree_add(
        &self,
        cwd: &Path,
        destination: &Path,
        branch: &str,
        commit: &str,
        cancel: &CancellationToken,
    ) -> Result<(), WorktreeError> {
        let owned = [
            OsString::from("-c"),
            OsString::from(format!("core.hooksPath={}", disabled_hooks())),
            OsString::from("-c"),
            OsString::from("core.fsmonitor=false"),
            OsString::from("worktree"),
            OsString::from("add"),
            OsString::from("-b"),
            OsString::from(branch),
            destination.as_os_str().to_owned(),
            OsString::from(commit),
        ];
        let args: Vec<&OsStr> = owned.iter().map(OsString::as_os_str).collect();
        self.checked_os(cwd, &args, cancel).await?;
        Ok(())
    }

    async fn worktree_dirty(
        &self,
        path: &Path,
        cancel: &CancellationToken,
    ) -> Result<bool, WorktreeError> {
        let owned = [
            "-c",
            "core.fsmonitor=false",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignored=matching",
            "--ignore-submodules=none",
        ];
        let args: Vec<&OsStr> = owned.iter().map(OsStr::new).collect();
        let output = self.checked_os(path, &args, cancel).await?;
        Ok(!output.is_empty())
    }
}

fn disabled_hooks() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

fn blocker_error(blocker: WorktreeBlocker) -> WorktreeError {
    match blocker {
        WorktreeBlocker::NotRegistered => WorktreeError::NotRegistered,
        WorktreeBlocker::Bare => WorktreeError::Bare,
        WorktreeBlocker::Locked => WorktreeError::Locked,
        WorktreeBlocker::MissingDirectory => WorktreeError::MissingDirectory,
        WorktreeBlocker::Replaced => WorktreeError::Replaced,
        WorktreeBlocker::HeadDrift => WorktreeError::HeadDrift,
        WorktreeBlocker::Dirty => WorktreeError::Dirty,
    }
}

fn validate_destination(root: &Path, destination: &Path) -> Result<(), WorktreeError> {
    if !root.is_absolute() || !destination.is_absolute() {
        return Err(WorktreeError::PathNotAbsolute);
    }
    let relative = destination
        .strip_prefix(root)
        .map_err(|_| WorktreeError::PathOutsideRoot)?;
    if relative.as_os_str().is_empty() {
        return Err(WorktreeError::PathOccupied);
    }
    let mut components = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(name) => components.push(name.to_os_string()),
            _ => {
                return Err(WorktreeError::UnsafePath(
                    "parent or non-normal path component",
                ));
            }
        }
    }
    let root_metadata = fs::symlink_metadata(root)?;
    if root_metadata.file_type().is_symlink() {
        return Err(WorktreeError::UnsafePath("managed root is a symlink"));
    }
    if !root_metadata.is_dir() {
        return Err(WorktreeError::UnsafePath("managed root is not a directory"));
    }
    let canonical_root = fs::canonicalize(root)?;
    let mut current = root.to_path_buf();
    for (index, name) in components.iter().enumerate() {
        let next = current.join(name);
        match fs::symlink_metadata(&next) {
            Ok(metadata) => {
                if index + 1 == components.len() {
                    return Err(WorktreeError::PathOccupied);
                }
                if metadata.file_type().is_symlink() {
                    return Err(WorktreeError::UnsafePath("symlink component"));
                }
                if !metadata.is_dir() {
                    return Err(WorktreeError::UnsafePath(
                        "path component is not a directory",
                    ));
                }
                check_case_collision(&current, name)?;
                current = next;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                check_case_collision(&current, name)?;
                let canonical_current = fs::canonicalize(&current)?;
                if !canonical_current.starts_with(&canonical_root) {
                    return Err(WorktreeError::PathOutsideRoot);
                }
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn check_case_collision(directory: &Path, name: &OsStr) -> Result<(), WorktreeError> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let requested = name.to_string_lossy().to_lowercase();
    for entry in entries {
        let entry = entry?;
        let existing = entry.file_name();
        if existing != name && existing.to_string_lossy().to_lowercase() == requested {
            return Err(WorktreeError::UnsafePath("case-insensitive path collision"));
        }
    }
    Ok(())
}

fn create_missing_dirs(parent: &Path) -> Result<Vec<PathBuf>, WorktreeError> {
    let mut missing = Vec::new();
    let mut current = parent.to_path_buf();
    while !current.exists() {
        missing.push(current.clone());
        let Some(next) = current.parent() else {
            break;
        };
        current = next.to_path_buf();
    }
    let mut created = Vec::new();
    for directory in missing.iter().rev() {
        match fs::create_dir(directory) {
            Ok(()) => created.push(directory.clone()),
            Err(error) => {
                cleanup_created_dirs(&created);
                return Err(error.into());
            }
        }
    }
    Ok(created)
}

fn cleanup_created_dirs(created: &[PathBuf]) {
    for directory in created.iter().rev() {
        let _ = fs::remove_dir(directory);
    }
}

fn paths_match(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => {
            #[cfg(windows)]
            {
                let left = left.to_string_lossy().replace('/', "\\").to_lowercase();
                let right = right.to_string_lossy().replace('/', "\\").to_lowercase();
                left == right
            }
            #[cfg(not(windows))]
            {
                false
            }
        }
    }
}

fn same_directory(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => paths_match(left, right),
    }
}

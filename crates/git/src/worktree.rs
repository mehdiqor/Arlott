//! Guarded linked-worktree opening, cleanup preview and removal.

use crate::{CancellationToken, Git, GitError};
use arlott_application::git::{Head, ObjectId, RepositorySnapshot};
use std::{
    ffi::{OsStr, OsString},
    fs, io,
    path::{Component, Path, PathBuf},
};

/// Minimum free bytes required by the default linked-worktree guard.
pub const DEFAULT_MINIMUM_FREE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorktreeSpace {
    pub available_bytes: u64,
    pub required_bytes: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorktreeOpenPreview {
    pub path: PathBuf,
    pub branch: String,
    pub head: ObjectId,
    pub space: WorktreeSpace,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenedWorktree {
    pub path: PathBuf,
    pub branch: String,
    pub head: ObjectId,
    pub space: WorktreeSpace,
    pub snapshot: RepositorySnapshot,
}

struct ValidatedWorktreeOpen {
    head: ObjectId,
    space: WorktreeSpace,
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
    #[error(
        "worktree destination has {available} bytes available; at least {required} bytes are required"
    )]
    InsufficientSpace { available: u64, required: u64 },
    #[error("worktree filesystem check failed: {0}")]
    Io(#[from] io::Error),
    #[error("another Arlott operation is updating the worktrees")]
    MutationBusy,
    #[error("worktree removal left the directory behind")]
    RemovalIncomplete,
}

/// Serialize Arlott mutations across checkouts of the same Git repository.
pub fn lock_worktree_mutation(common_directory: &Path) -> Result<fs::File, WorktreeError> {
    let path = common_directory.join("arlott-worktrees.lock");
    match fs::symlink_metadata(&path) {
        Ok(metadata) if !metadata.is_file() || is_link_or_reparse_point(&metadata) => {
            return Err(WorktreeError::UnsafePath(
                "worktree lock is not a regular file",
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(WorktreeError::MutationBusy),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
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
        self.preview_worktree_open_with_minimum(
            expected,
            root,
            destination,
            branch,
            DEFAULT_MINIMUM_FREE_BYTES,
            cancel,
        )
        .await
    }

    /// Validate a linked worktree creation against an explicit free-space floor.
    pub async fn preview_worktree_open_with_minimum(
        &self,
        expected: &RepositorySnapshot,
        root: &Path,
        destination: &Path,
        branch: &str,
        minimum_free_bytes: u64,
        cancel: &CancellationToken,
    ) -> Result<WorktreeOpenPreview, WorktreeError> {
        let validated = self
            .validate_worktree_open(
                expected,
                root,
                destination,
                branch,
                minimum_free_bytes,
                cancel,
            )
            .await?;
        Ok(WorktreeOpenPreview {
            path: destination.to_path_buf(),
            branch: branch.to_owned(),
            head: validated.head,
            space: validated.space,
        })
    }

    /// Create a linked worktree and branch inside the managed root.
    ///
    /// The expected snapshot is re-inspected before mutation. Existing dirty
    /// sibling checkouts are never modified; the destination is validated for
    /// containment, symlinks, case collisions and available space before Git
    /// creates anything.
    pub async fn open_worktree(
        &self,
        expected: &RepositorySnapshot,
        root: &Path,
        destination: &Path,
        branch: &str,
        cancel: &CancellationToken,
    ) -> Result<OpenedWorktree, WorktreeError> {
        self.open_worktree_with_minimum(
            expected,
            root,
            destination,
            branch,
            DEFAULT_MINIMUM_FREE_BYTES,
            cancel,
        )
        .await
    }

    /// Create a linked worktree after validating an explicit free-space floor.
    pub async fn open_worktree_with_minimum(
        &self,
        expected: &RepositorySnapshot,
        root: &Path,
        destination: &Path,
        branch: &str,
        minimum_free_bytes: u64,
        cancel: &CancellationToken,
    ) -> Result<OpenedWorktree, WorktreeError> {
        self.open_worktree_inner(
            expected,
            root,
            destination,
            branch,
            minimum_free_bytes,
            None,
            cancel,
        )
        .await
    }

    /// Keep a workflow ownership witness until the registry receipt is durable.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_workflow_worktree(
        &self,
        expected: &RepositorySnapshot,
        root: &Path,
        destination: &Path,
        branch: &str,
        minimum_free_bytes: u64,
        ownership: &str,
        cancel: &CancellationToken,
    ) -> Result<OpenedWorktree, WorktreeError> {
        self.open_worktree_inner(
            expected,
            root,
            destination,
            branch,
            minimum_free_bytes,
            Some(ownership),
            cancel,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn open_worktree_inner(
        &self,
        expected: &RepositorySnapshot,
        root: &Path,
        destination: &Path,
        branch: &str,
        minimum_free_bytes: u64,
        ownership: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<OpenedWorktree, WorktreeError> {
        let validated = self
            .validate_worktree_open(
                expected,
                root,
                destination,
                branch,
                minimum_free_bytes,
                cancel,
            )
            .await?;
        let cwd = expected.location.command_directory();
        let parent = destination.parent().ok_or(WorktreeError::PathNotAbsolute)?;
        let created = create_missing_dirs(parent)?;
        let result = self
            .worktree_add(
                cwd,
                destination,
                branch,
                validated.head.as_str(),
                ownership,
                cancel,
            )
            .await;
        if let Err(error) = result {
            cleanup_created_dirs(&created);
            return Err(error);
        }

        let opened = self.inspect(destination, cancel).await?;
        match &opened.head {
            Head::Branch {
                name,
                commit: observed,
            } if name == branch && observed == &validated.head => {}
            _ => return Err(GitError::InvalidOutput("opened worktree branch").into()),
        }
        let snapshot = self.inspect(cwd, cancel).await?;
        Ok(OpenedWorktree {
            path: destination.to_path_buf(),
            branch: branch.to_owned(),
            head: validated.head,
            space: validated.space,
            snapshot,
        })
    }

    async fn validate_worktree_open(
        &self,
        expected: &RepositorySnapshot,
        root: &Path,
        destination: &Path,
        branch: &str,
        minimum_free_bytes: u64,
        cancel: &CancellationToken,
    ) -> Result<ValidatedWorktreeOpen, WorktreeError> {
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
        let space = check_worktree_space(destination, minimum_free_bytes)?;
        Ok(ValidatedWorktreeOpen {
            head: commit,
            space,
        })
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
                match fs::symlink_metadata(&worktree.path) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        blockers.push(WorktreeBlocker::MissingDirectory);
                    }
                    Err(error) => return Err(error.into()),
                    Ok(metadata) if is_link_or_reparse_point(&metadata) => {
                        blockers.push(WorktreeBlocker::Replaced);
                    }
                    Ok(_) => match self.inspect(path, cancel).await {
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
                    },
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
            dunce::simplified(&registered).as_os_str().to_owned(),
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

    pub fn registered_worktree<'a>(
        &self,
        snapshot: &'a RepositorySnapshot,
        path: &Path,
    ) -> Option<&'a arlott_application::git::Worktree> {
        snapshot
            .worktrees
            .iter()
            .find(|worktree| paths_match(&worktree.path, path))
    }

    /// Verify that a registered checkout still carries the Git-owned effect marker.
    pub async fn has_worktree_ownership(
        &self,
        expected: &RepositorySnapshot,
        path: &Path,
        marker: &str,
        cancel: &CancellationToken,
    ) -> Result<bool, WorktreeError> {
        let Some(worktree) = self.registered_worktree(expected, path) else {
            return Ok(false);
        };
        if !worktree.locked || is_link_or_reparse_point(&fs::symlink_metadata(&worktree.path)?) {
            return Ok(false);
        }
        let observed = self.inspect(path, cancel).await?;
        if !same_directory(&observed.location.common_dir, &expected.location.common_dir)
            || !observed
                .location
                .worktree
                .as_deref()
                .is_some_and(|root| paths_match(root, path))
        {
            return Ok(false);
        }
        match fs::read(observed.location.git_dir.join("locked")) {
            Ok(content) => Ok(content.strip_suffix(b"\n").unwrap_or(&content) == marker.as_bytes()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    /// Release only the temporary lock installed by this effect.
    pub async fn release_worktree_ownership(
        &self,
        expected: &RepositorySnapshot,
        path: &Path,
        marker: &str,
        cancel: &CancellationToken,
    ) -> Result<(), WorktreeError> {
        if self
            .has_worktree_ownership(expected, path, marker, cancel)
            .await?
        {
            let args = [
                OsStr::new("worktree"),
                OsStr::new("unlock"),
                OsStr::new("--"),
                dunce::simplified(path).as_os_str(),
            ];
            self.checked_os(expected.location.command_directory(), &args, cancel)
                .await?;
        }
        Ok(())
    }

    async fn worktree_add(
        &self,
        cwd: &Path,
        destination: &Path,
        branch: &str,
        commit: &str,
        ownership: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<(), WorktreeError> {
        let mut owned = vec![
            OsString::from("-c"),
            OsString::from(format!("core.hooksPath={}", disabled_hooks())),
            OsString::from("-c"),
            OsString::from("core.fsmonitor=false"),
            OsString::from("worktree"),
            OsString::from("add"),
        ];
        if let Some(marker) = ownership {
            owned.extend([
                OsString::from("--lock"),
                OsString::from("--reason"),
                OsString::from(marker),
            ]);
        }
        owned.extend([
            OsString::from("-b"),
            OsString::from(branch),
            dunce::simplified(destination).as_os_str().to_owned(),
            OsString::from(commit),
        ]);
        let args: Vec<&OsStr> = owned.iter().map(OsString::as_os_str).collect();
        self.checked_os(cwd, &args, cancel).await?;
        Ok(())
    }

    pub(crate) async fn worktree_dirty(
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

fn check_worktree_space(
    destination: &Path,
    required_bytes: u64,
) -> Result<WorktreeSpace, WorktreeError> {
    let ancestor = existing_directory(destination)?;
    let available_bytes = available_bytes(&ancestor)?;
    if available_bytes < required_bytes {
        return Err(WorktreeError::InsufficientSpace {
            available: available_bytes,
            required: required_bytes,
        });
    }
    Ok(WorktreeSpace {
        available_bytes,
        required_bytes,
    })
}

fn existing_directory(path: &Path) -> Result<PathBuf, WorktreeError> {
    let mut current = path.to_path_buf();
    loop {
        match fs::metadata(&current) {
            Ok(metadata) if metadata.is_dir() => return Ok(current),
            Ok(_) => {
                return Err(WorktreeError::UnsafePath(
                    "path component is not a directory",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                current = current
                    .parent()
                    .ok_or(WorktreeError::PathNotAbsolute)?
                    .to_path_buf();
            }
            Err(error) => return Err(error.into()),
        }
    }
}

#[cfg(unix)]
fn available_bytes(path: &Path) -> Result<u64, WorktreeError> {
    let stats = rustix::fs::statvfs(path).map_err(io::Error::from)?;
    let unit = if stats.f_frsize == 0 {
        stats.f_bsize
    } else {
        stats.f_frsize
    };
    Ok(stats.f_bavail.saturating_mul(unit))
}

#[cfg(windows)]
fn available_bytes(path: &Path) -> Result<u64, WorktreeError> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            directory_name: *const u16,
            free_bytes_available: *mut u64,
            total_bytes: *mut u64,
            total_free_bytes: *mut u64,
        ) -> i32;
    }

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut available = 0u64;
    // SAFETY: `wide` is NUL-terminated and outlives the call; the available
    // output pointer is valid and the unused total pointers may be null.
    let success = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if success == 0 {
        Err(io::Error::last_os_error().into())
    } else {
        Ok(available)
    }
}

#[cfg(not(any(unix, windows)))]
fn available_bytes(_path: &Path) -> Result<u64, WorktreeError> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "disk availability probing is unsupported on this platform",
    )
    .into())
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
    if is_link_or_reparse_point(&root_metadata) {
        return Err(WorktreeError::UnsafePath(
            "managed root is a symlink or reparse point",
        ));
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
                if is_link_or_reparse_point(&metadata) {
                    return Err(WorktreeError::UnsafePath(
                        "symlink or reparse-point component",
                    ));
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

#[cfg(windows)]
fn is_link_or_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_link_or_reparse_point(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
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
    match (canonical_location(left), canonical_location(right)) {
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

/// Canonicalize the nearest existing parent of a missing registration.
fn canonical_location(path: &Path) -> io::Result<PathBuf> {
    match fs::canonicalize(path) {
        Ok(path) => Ok(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let Some((parent, name)) = path.parent().zip(path.file_name()) else {
                return Err(error);
            };
            Ok(canonical_location(parent)?.join(name))
        }
        Err(error) => Err(error),
    }
}

fn same_directory(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => paths_match(left, right),
    }
}

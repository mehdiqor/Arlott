//! Read-only repository inspection and guarded Git mutations.

pub mod advanced;
pub mod blame;
pub mod changes;
pub mod desktop;
mod graph;
mod graph_queries;
mod history;
pub mod history_ops;
mod hook_tasks;
mod hooks;
pub mod manifest_effect;
mod process;
mod release;
mod snapshot;
pub mod workflow_effect;
mod worktree;
pub mod worktree_effect;

use arlott_application::git::{
    Head, ObjectId, ReadError, RepositoryLocation, RepositoryReader, RepositorySnapshot,
};
pub use hook_tasks::{
    HookForwardOutcome, HookRunError, HookRunOutcome, HookTaskResult, HookTaskStatus,
    PrePushRecord, forward_hook, parse_pre_push_records, read_bounded_input, run_hook_tasks,
};
pub use hooks::{
    DetectedHookManager, GlobalHookConsent, GlobalHookInstallOutcome, GlobalHookInstallation,
    GlobalHookRemovalOutcome, HookError, HookFile, HookFinding, HookInstallOptions,
    HookInstallOutcome, HookInstallation, HookManager, HookRemovalOutcome, HookRepairChange,
    HookRepairPlan, HookScope, HookScopeStatus, HookSeverity, HookState, HookStatus,
    WorktreeHookInstallOutcome, WorktreeHookInstallation, WorktreeHookRemovalOutcome,
};
pub use process::ProcessError;
use std::{
    ffi::{OsStr, OsString},
    path::Path,
    time::Duration,
};
pub use tokio_util::sync::CancellationToken;
pub use worktree::{
    DEFAULT_MINIMUM_FREE_BYTES, OpenedWorktree, WorktreeBlocker, WorktreeCleanup, WorktreeError,
    WorktreeOpenPreview, WorktreeSpace, lock_worktree_mutation,
};

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("no Git repository was found at the requested location")]
    OutsideRepository,
    #[error(transparent)]
    Process(#[from] ProcessError),
    #[error("invalid or unsupported Git output for {0}")]
    InvalidOutput(&'static str),
    #[error("could not read a pinned Git object")]
    ObjectRead(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("repository state changed during the operation")]
    Changed,
    #[error("the required history is incomplete: {0}")]
    IncompleteHistory(&'static str),
    #[error("the graph history exceeded the backend memory budget")]
    GraphMemoryLimit,
    #[error("a branch mutation requires an existing commit")]
    Unborn,
}

#[derive(Clone, Debug)]
pub struct Git {
    executable: OsString,
    timeout: Duration,
}

impl Default for Git {
    fn default() -> Self {
        Self::new("git", Duration::from_secs(15))
    }
}

impl Git {
    pub fn new(executable: impl Into<OsString>, timeout: Duration) -> Self {
        Self {
            executable: executable.into(),
            timeout,
        }
    }

    pub async fn version(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<String, GitError> {
        snapshot::text_line(&self.checked(cwd, &["--version"], cancel).await?, "version")
    }

    pub async fn branches(
        &self,
        location: &RepositoryLocation,
        cancel: &CancellationToken,
    ) -> Result<std::collections::BTreeMap<String, ObjectId>, GitError> {
        let bytes = self
            .checked(
                location.command_directory(),
                &[
                    "for-each-ref",
                    "--format=%(refname)%00%(objectname)%00%(objecttype)",
                    "refs/heads/",
                ],
                cancel,
            )
            .await?;
        let text =
            std::str::from_utf8(&bytes).map_err(|_| GitError::InvalidOutput("branch list"))?;
        text.lines()
            .map(|row| {
                let mut fields = row.split('\0');
                let (Some(reference), Some(id), Some("commit"), None) =
                    (fields.next(), fields.next(), fields.next(), fields.next())
                else {
                    return Err(GitError::InvalidOutput("branch ref and commit object"));
                };
                let branch = reference
                    .strip_prefix("refs/heads/")
                    .ok_or(GitError::InvalidOutput("local branch ref"))?;
                let id =
                    ObjectId::from_hex(id).ok_or(GitError::InvalidOutput("branch object ID"))?;
                Ok((branch.to_owned(), id))
            })
            .collect()
    }

    // Rebase may check out the upstream tree before replaying local commits.
    async fn guard_ignored_paths(
        &self,
        worktree: &Path,
        upstream: &str,
        cancel: &CancellationToken,
    ) -> Result<(), GitError> {
        let ignored = self
            .checked(
                worktree,
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "ls-files",
                    "--others",
                    "--ignored",
                    "--exclude-standard",
                    "-z",
                ],
                cancel,
            )
            .await?;
        if ignored.is_empty() {
            return Ok(());
        }
        let tree = self
            .checked(
                worktree,
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "ls-tree",
                    "-r",
                    "-z",
                    "--name-only",
                    upstream,
                ],
                cancel,
            )
            .await?;
        let entries: std::collections::BTreeSet<_> = tree
            .split(|b| *b == 0)
            .filter(|name| !name.is_empty())
            .collect();
        for path in ignored.split(|b| *b == 0).filter(|name| !name.is_empty()) {
            if entries.contains(path)
                || path
                    .iter()
                    .enumerate()
                    .any(|(i, b)| *b == b'/' && entries.contains(&path[..i]))
            {
                return Err(GitError::Changed);
            }
            let mut prefix = path.to_vec();
            prefix.push(b'/');
            if entries
                .range::<[u8], _>((
                    std::ops::Bound::Included(prefix.as_slice()),
                    std::ops::Bound::Unbounded,
                ))
                .next()
                .is_some_and(|p| p.starts_with(&prefix))
            {
                return Err(GitError::Changed);
            }
        }
        Ok(())
    }

    pub async fn index_digest(
        &self,
        worktree: &Path,
        cancel: &CancellationToken,
    ) -> Result<String, GitError> {
        use sha2::{Digest, Sha256};
        let raw = self
            .checked(
                worktree,
                &["-c", "core.fsmonitor=false", "ls-files", "--stage", "-z"],
                cancel,
            )
            .await?;
        Ok(Sha256::digest(raw)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect())
    }

    pub async fn staged_paths(
        &self,
        location: &RepositoryLocation,
        cancel: &CancellationToken,
    ) -> Result<Vec<Vec<u8>>, GitError> {
        let Some(cwd) = &location.worktree else {
            return Ok(Vec::new());
        };
        let paths = self
            .checked(
                cwd,
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "diff",
                    "--cached",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-renames",
                    "--name-only",
                    "-z",
                    "--",
                ],
                cancel,
            )
            .await?;
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let paths = paths
            .strip_suffix(b"\0")
            .ok_or(GitError::InvalidOutput("staged path terminator"))?;
        Ok(paths.split(|byte| *byte == 0).map(<[u8]>::to_vec).collect())
    }

    /// Report whether the checkout has staged, unstaged or untracked changes.
    pub async fn repository_dirty(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<bool, GitError> {
        let output = self
            .checked(
                cwd,
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "status",
                    "--porcelain=v1",
                    "-z",
                    "--untracked-files=all",
                    "--ignore-submodules=none",
                ],
                cancel,
            )
            .await?;
        Ok(!output.is_empty())
    }

    pub async fn discover(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<RepositoryLocation, GitError> {
        let output = self
            .command(cwd, &["rev-parse", "--absolute-git-dir"], cancel)
            .await?;
        if !output.status.success()
            && output.status.code() == Some(128)
            && output.stderr.starts_with(b"fatal: not a git repository")
        {
            return Err(GitError::OutsideRepository);
        }
        let git_dir = snapshot::path_line(&output.checked()?)?;
        let common_dir = self.checked(
            cwd,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            cancel,
        );
        let bare = self.checked(cwd, &["rev-parse", "--is-bare-repository"], cancel);
        let (common_dir, bare) = tokio::try_join!(common_dir, bare)?;
        let worktree = match bare.as_slice() {
            b"true\n" => None,
            b"false\n" => Some(snapshot::path_line(
                &self
                    .checked(cwd, &["rev-parse", "--show-toplevel"], cancel)
                    .await?,
            )?),
            _ => return Err(GitError::InvalidOutput("bare repository indicator")),
        };
        Ok(RepositoryLocation {
            git_dir,
            common_dir: snapshot::path_line(&common_dir)?,
            worktree,
        })
    }

    pub async fn inspect(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<RepositorySnapshot, GitError> {
        let location = self.discover(cwd, cancel).await?;
        let before = self.observe(&location, cancel).await?;
        if self.discover(cwd, cancel).await? != location
            || self.observe(&location, cancel).await? != before
        {
            return Err(GitError::Changed);
        }
        Ok(before)
    }

    /// Create one local branch at the inspected HEAD, failing if the ref already exists.
    /// Callers must authorize the mutation and obtain a new snapshot after the attempt.
    pub async fn create_branch(
        &self,
        expected: &RepositorySnapshot,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<(), GitError> {
        let cwd = expected.location.command_directory();
        let validated = self
            .checked(cwd, &["check-ref-format", "--branch", name], cancel)
            .await?;
        if snapshot::text_line(&validated, "branch name")? != name {
            return Err(GitError::InvalidOutput("literal branch name"));
        }
        let reference = format!("refs/heads/{name}");
        let (Head::Branch { commit, .. } | Head::Detached { commit }) = &expected.head else {
            return Err(GitError::Unborn);
        };
        if self.inspect(cwd, cancel).await? != *expected {
            return Err(GitError::Changed);
        }
        let absent = "0".repeat(commit.as_str().len());
        let disabled_hooks = if cfg!(windows) {
            "core.hooksPath=NUL"
        } else {
            "core.hooksPath=/dev/null"
        };
        self.checked(
            cwd,
            &[
                "-c",
                disabled_hooks,
                "update-ref",
                "--no-deref",
                &reference,
                commit.as_str(),
                &absent,
            ],
            cancel,
        )
        .await?;
        Ok(())
    }

    async fn command(
        &self,
        cwd: &Path,
        args: &[&str],
        cancel: &CancellationToken,
    ) -> Result<process::Output, ProcessError> {
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        self.command_os(cwd, &args, cancel).await
    }

    async fn command_os(
        &self,
        cwd: &Path,
        args: &[&OsStr],
        cancel: &CancellationToken,
    ) -> Result<process::Output, ProcessError> {
        self.command_os_full(cwd, args, &[], None, cancel).await
    }

    async fn command_os_full(
        &self,
        cwd: &Path,
        args: &[&OsStr],
        env: &[(&str, &str)],
        input: Option<&[u8]>,
        cancel: &CancellationToken,
    ) -> Result<process::Output, ProcessError> {
        let env: Vec<(&OsStr, &OsStr)> = env
            .iter()
            .map(|(name, value)| (OsStr::new(name), OsStr::new(value)))
            .collect();
        process::run_env(
            &self.executable,
            cwd,
            args,
            &env,
            input,
            self.timeout,
            cancel,
        )
        .await
    }

    async fn checked(
        &self,
        cwd: &Path,
        args: &[&str],
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, GitError> {
        Ok(self.command(cwd, args, cancel).await?.checked()?)
    }

    async fn checked_os(
        &self,
        cwd: &Path,
        args: &[&OsStr],
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, GitError> {
        Ok(self.command_os(cwd, args, cancel).await?.checked()?)
    }

    async fn checked_full(
        &self,
        cwd: &Path,
        args: &[&str],
        env: &[(&str, &str)],
        input: Option<&[u8]>,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, GitError> {
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        Ok(self
            .command_os_full(cwd, &args, env, input, cancel)
            .await?
            .checked()?)
    }
}

/// Binds a command's cancellation token to the read-only application port.
pub struct Reader<'a> {
    git: &'a Git,
    cancellation: &'a CancellationToken,
}

impl Git {
    pub fn reader<'a>(&'a self, cancellation: &'a CancellationToken) -> Reader<'a> {
        Reader {
            git: self,
            cancellation,
        }
    }
}

impl RepositoryReader for Reader<'_> {
    async fn version(&self, directory: &Path) -> Result<String, ReadError> {
        self.git
            .version(directory, self.cancellation)
            .await
            .map_err(Into::into)
    }

    async fn inspect(&self, directory: &Path) -> Result<RepositorySnapshot, ReadError> {
        self.git
            .inspect(directory, self.cancellation)
            .await
            .map_err(Into::into)
    }
}

impl From<GitError> for ReadError {
    fn from(value: GitError) -> Self {
        match value {
            GitError::OutsideRepository => Self::OutsideRepository,
            GitError::Changed => Self::Changed,
            GitError::Process(ProcessError::Cancelled) => Self::Cancelled,
            GitError::Process(ProcessError::Spawn(_) | ProcessError::TimedOut) => {
                Self::DependencyUnavailable
            }
            _ => Self::Failed,
        }
    }
}

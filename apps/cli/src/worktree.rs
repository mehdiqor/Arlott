use crate::{
    commit,
    output::{Diagnostic, Report},
};
use arlott_application::git::{ObjectId, Worktree};
use arlott_git::{CancellationToken, Git, WorktreeBlocker, WorktreeCleanup};
use clap::{Args, Subcommand};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Args)]
pub(super) struct Options {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// List registered worktrees and their checkout state.
    List,
    /// Preview or create a linked worktree and branch inside a managed root.
    #[command(visible_alias = "add")]
    Open {
        /// Managed directory that may contain linked worktrees.
        #[arg(long, value_name = "PATH")]
        root: PathBuf,
        /// Absolute destination path for the new checkout.
        #[arg(long, value_name = "PATH")]
        path: PathBuf,
        /// New branch to create in the linked checkout.
        #[arg(long)]
        branch: String,
        /// Minimum free bytes required on the destination filesystem.
        #[arg(long, value_name = "BYTES", default_value_t = arlott_git::DEFAULT_MINIMUM_FREE_BYTES)]
        minimum_free_bytes: u64,
        /// Create the worktree after reviewing the preview.
        #[arg(long)]
        confirm: bool,
    },
    /// Preview or remove a clean registered worktree at its expected tip.
    Remove {
        /// Registered worktree path to remove.
        path: PathBuf,
        /// Expected worktree HEAD shown by arlott worktree list.
        #[arg(long, value_name = "OBJECT_ID")]
        head: String,
        /// Remove the worktree after reviewing the preview.
        #[arg(long)]
        confirm: bool,
    },
    /// Preview or prune stale registrations without deleting directories.
    Prune {
        /// Prune stale registration metadata after reviewing the preview.
        #[arg(long)]
        confirm: bool,
    },
}

impl Options {
    pub fn name(&self) -> &'static str {
        match self.action {
            Action::List => "worktree list",
            Action::Open { .. } => "worktree open",
            Action::Remove { .. } => "worktree remove",
            Action::Prune { .. } => "worktree prune",
        }
    }
}

pub(super) async fn run(
    options: Options,
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
) -> Report {
    let command = options.name();
    match execute(options.action, command, directory, git, cancel).await {
        Ok(report) => report,
        Err(error) => Report::error(Some(command), error),
    }
}

async fn execute(
    action: Action,
    command: &'static str,
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
) -> Result<Report, Diagnostic> {
    match action {
        Action::List => {
            let snapshot = git
                .inspect(directory, cancel)
                .await
                .map_err(commit::git_diagnostic)?;
            let data = json!({
                "worktrees": worktrees_data(&snapshot.worktrees),
            });
            Ok(Report::Worktree {
                command,
                data,
                exit: 0,
            })
        }
        Action::Open {
            root,
            path,
            branch,
            minimum_free_bytes,
            confirm,
        } => {
            let snapshot = git
                .inspect(directory, cancel)
                .await
                .map_err(commit::git_diagnostic)?;
            let preview = git
                .preview_worktree_open_with_minimum(
                    &snapshot,
                    &root,
                    &path,
                    &branch,
                    minimum_free_bytes,
                    cancel,
                )
                .await
                .map_err(Diagnostic::worktree)?;
            if !confirm {
                let data = json!({
                    "preview": true,
                    "changed": false,
                    "path": preview.path.to_string_lossy(),
                    "branch": preview.branch,
                    "head": preview.head.as_str(),
                    "space": space_data(preview.space),
                });
                return Ok(Report::Worktree {
                    command,
                    data,
                    exit: 0,
                });
            }
            let _lock = arlott_git::lock_worktree_mutation(&snapshot.location.common_dir)
                .map_err(Diagnostic::worktree)?;
            let opened = git
                .open_worktree_with_minimum(
                    &snapshot,
                    &root,
                    &path,
                    &branch,
                    minimum_free_bytes,
                    cancel,
                )
                .await
                .map_err(Diagnostic::worktree)?;
            let data = json!({
                "preview": false,
                "changed": true,
                "path": opened.path.to_string_lossy(),
                "branch": opened.branch,
                "head": opened.head.as_str(),
                "space": space_data(opened.space),
                "worktrees": worktrees_data(&opened.snapshot.worktrees),
            });
            Ok(Report::Worktree {
                command,
                data,
                exit: 0,
            })
        }
        Action::Remove {
            path,
            head,
            confirm,
        } => {
            let head = ObjectId::from_hex(&head).ok_or_else(|| {
                Diagnostic::invocation(
                    "Pass a full worktree HEAD object ID from arlott worktree list.".into(),
                )
            })?;
            let snapshot = git
                .inspect(directory, cancel)
                .await
                .map_err(commit::git_diagnostic)?;
            let preview = git
                .preview_worktree_cleanup(&snapshot, &path, &head, cancel)
                .await
                .map_err(Diagnostic::worktree)?;
            if !confirm {
                let data = cleanup_data(&preview, true, false);
                let exit = if preview.is_removable() { 0 } else { 6 };
                return Ok(Report::Worktree {
                    command,
                    data,
                    exit,
                });
            }
            let _lock = arlott_git::lock_worktree_mutation(&snapshot.location.common_dir)
                .map_err(Diagnostic::worktree)?;
            let updated = git
                .remove_worktree(&snapshot, &path, &head, cancel)
                .await
                .map_err(Diagnostic::worktree)?;
            let mut data = cleanup_data(&preview, false, true);
            data["worktrees"] = json!(worktrees_data(&updated.worktrees));
            Ok(Report::Worktree {
                command,
                data,
                exit: 0,
            })
        }
        Action::Prune { confirm } => {
            let snapshot = git
                .inspect(directory, cancel)
                .await
                .map_err(commit::git_diagnostic)?;
            if !confirm {
                let prunable: Vec<&Worktree> = snapshot
                    .worktrees
                    .iter()
                    .filter(|worktree| worktree.prunable)
                    .collect();
                let data = json!({
                    "preview": true,
                    "pruned": false,
                    "prunableRegistrations": prune_data(prunable),
                    "worktrees": worktrees_data(&snapshot.worktrees),
                });
                return Ok(Report::Worktree {
                    command,
                    data,
                    exit: 0,
                });
            }
            let _lock = arlott_git::lock_worktree_mutation(&snapshot.location.common_dir)
                .map_err(Diagnostic::worktree)?;
            let updated = git
                .prune_stale_worktrees(&snapshot, cancel)
                .await
                .map_err(Diagnostic::worktree)?;
            let pruned: Vec<&Worktree> = snapshot
                .worktrees
                .iter()
                .filter(|worktree| {
                    !updated
                        .worktrees
                        .iter()
                        .any(|remaining| remaining.path == worktree.path)
                })
                .collect();
            let data = json!({
                "preview": false,
                "pruned": true,
                "prunedRegistrations": prune_data(pruned),
                "worktrees": worktrees_data(&updated.worktrees),
            });
            Ok(Report::Worktree {
                command,
                data,
                exit: 0,
            })
        }
    }
}

fn space_data(space: arlott_git::WorktreeSpace) -> Value {
    json!({
        "availableBytes": space.available_bytes,
        "requiredBytes": space.required_bytes,
    })
}

fn worktrees_data(worktrees: &[Worktree]) -> Vec<Value> {
    worktrees.iter().map(worktree_data).collect()
}

fn worktree_data(worktree: &Worktree) -> Value {
    json!({
        "path": worktree.path.to_string_lossy(),
        "head": worktree.head.as_ref().map(ObjectId::as_str),
        "branch": &worktree.branch,
        "bare": worktree.bare,
        "locked": worktree.locked,
        "prunable": worktree.prunable,
    })
}

fn prune_data<'a>(worktrees: impl IntoIterator<Item = &'a Worktree>) -> Vec<Value> {
    worktrees.into_iter().map(worktree_data).collect()
}

fn cleanup_data(preview: &WorktreeCleanup, preview_flag: bool, removed: bool) -> Value {
    json!({
        "preview": preview_flag,
        "removed": removed,
        "path": preview.path.to_string_lossy(),
        "trackedHead": preview.tracked_head.as_str(),
        "observedHead": preview.observed_head.as_ref().map(ObjectId::as_str),
        "removable": preview.is_removable(),
        "blockers": preview
            .blockers
            .iter()
            .copied()
            .map(blocker_name)
            .collect::<Vec<_>>(),
    })
}

pub(super) fn blocker_name(blocker: WorktreeBlocker) -> &'static str {
    match blocker {
        WorktreeBlocker::NotRegistered => "not-registered",
        WorktreeBlocker::Bare => "bare",
        WorktreeBlocker::Locked => "locked",
        WorktreeBlocker::MissingDirectory => "missing-directory",
        WorktreeBlocker::Replaced => "replaced",
        WorktreeBlocker::HeadDrift => "head-drift",
        WorktreeBlocker::Dirty => "dirty",
    }
}

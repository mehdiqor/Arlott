//! Git worktree effects executed by the local operation coordinator.

use crate::{CancellationToken, Git, GitError, WorktreeError};
use arlott_application::{
    execution::{
        EffectDraft, EffectError, EffectIntent, EffectObservation, ExecutionPlan, ExecutionStep,
        LocalEffects,
    },
    git::{ObjectId, RepositorySnapshot},
    worktree::{NewWorktreeRecord, WorktreeChange, WorktreeRecord},
};
use std::{fs, io, path::PathBuf};
use tokio::runtime::Handle;

pub enum WorktreeEffect {
    Open {
        root: PathBuf,
        branch: String,
        head: ObjectId,
        minimum_free_bytes: u64,
        record: NewWorktreeRecord,
    },
    Remove {
        head: ObjectId,
        record: WorktreeRecord,
    },
}

/// Instantiate and execute on a blocking worker, with Git I/O on the calling runtime.
pub struct GitWorktreeEffects {
    pub git: Git,
    pub source: RepositorySnapshot,
    pub path: PathBuf,
    pub effect: WorktreeEffect,
    pub cancel: CancellationToken,
}

impl GitWorktreeEffects {
    pub fn marker(clone_id: &str, effect_key: &str) -> String {
        format!("arlott-worktree:{clone_id}:{effect_key}")
    }

    fn draft(&self) -> Result<EffectDraft, EffectError> {
        let target = self
            .path
            .to_str()
            .ok_or(EffectError::Unavailable)?
            .to_owned();
        let (expected_before, intended_after) = match &self.effect {
            WorktreeEffect::Open { head, .. } => (None, Some(head.as_str().to_owned())),
            WorktreeEffect::Remove { record, .. } => (
                Some(serde_json::to_string(record).map_err(|_| EffectError::Unavailable)?),
                None,
            ),
        };
        Ok(EffectDraft {
            target,
            expected_before,
            intended_after,
        })
    }

    fn verify_intent(&self, intent: &EffectIntent) -> Result<(), EffectError> {
        let draft = self.draft()?;
        if draft.target != intent.target
            || draft.expected_before != intent.expected_before
            || draft.intended_after != intent.intended_after
        {
            return Err(EffectError::Conflict);
        }
        Ok(())
    }

    async fn inspect_effect(
        &self,
        intent: &EffectIntent,
    ) -> Result<EffectObservation, EffectError> {
        let current = self
            .git
            .inspect(self.source.location.command_directory(), &self.cancel)
            .await
            .map_err(git_error)?;
        let registered = self.git.registered_worktree(&current, &self.path);
        let exists = match fs::symlink_metadata(&self.path) {
            Ok(_) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(_) => return Err(EffectError::Unavailable),
        };
        match &self.effect {
            WorktreeEffect::Open {
                branch,
                head,
                record,
                ..
            } => {
                if let Some(worktree) = registered {
                    let marker = Self::marker(&record.clone_id, &intent.effect_key);
                    if exists
                        && worktree.branch.as_deref() == Some(branch)
                        && worktree.head.as_ref() == Some(head)
                        && self
                            .git
                            .has_worktree_ownership(&current, &self.path, &marker, &self.cancel)
                            .await
                            .map_err(worktree_error)?
                        && !self
                            .git
                            .worktree_dirty(&self.path, &self.cancel)
                            .await
                            .map_err(worktree_error)?
                    {
                        return Ok(EffectObservation::Applied {
                            evidence: head.as_str().to_owned(),
                        });
                    }
                } else if !exists {
                    return Ok(EffectObservation::Absent);
                }
                Ok(EffectObservation::Conflict {
                    evidence: "checkout ownership or tip differs from the prepared effect"
                        .to_owned(),
                })
            }
            WorktreeEffect::Remove { head, .. } => {
                if registered.is_none() && !exists {
                    return Ok(EffectObservation::Applied {
                        evidence: intent
                            .expected_before
                            .clone()
                            .ok_or(EffectError::Conflict)?,
                    });
                }
                let preview = self
                    .git
                    .preview_worktree_cleanup(&current, &self.path, head, &self.cancel)
                    .await
                    .map_err(worktree_error)?;
                if preview.is_removable() {
                    Ok(EffectObservation::Absent)
                } else {
                    Ok(EffectObservation::Conflict {
                        evidence: format!("checkout cleanup blocked: {:?}", preview.blockers),
                    })
                }
            }
        }
    }

    async fn apply_effect(&self, intent: &EffectIntent) -> Result<String, EffectError> {
        // Once Git starts changing a checkout, finish and record its outcome.
        // On hard interruption the durable prepared intent drives reconciliation.
        let mutation = CancellationToken::new();
        match &self.effect {
            WorktreeEffect::Open {
                root,
                branch,
                head,
                minimum_free_bytes,
                record,
            } => {
                let marker = Self::marker(&record.clone_id, &intent.effect_key);
                let opened = self
                    .git
                    .open_workflow_worktree(
                        &self.source,
                        root,
                        &self.path,
                        branch,
                        *minimum_free_bytes,
                        &marker,
                        &mutation,
                    )
                    .await
                    .map_err(write_error)?;
                if &opened.head != head {
                    return Err(EffectError::Conflict);
                }
                Ok(opened.head.as_str().to_owned())
            }
            WorktreeEffect::Remove { head, .. } => {
                self.git
                    .remove_worktree(&self.source, &self.path, head, &mutation)
                    .await
                    .map_err(write_error)?;
                intent.expected_before.clone().ok_or(EffectError::Conflict)
            }
        }
    }
}

impl LocalEffects for GitWorktreeEffects {
    fn prepare(
        &mut self,
        _plan: &ExecutionPlan,
        _step: &ExecutionStep,
    ) -> Result<EffectDraft, EffectError> {
        self.draft()
    }

    fn observe(&mut self, intent: &EffectIntent) -> Result<EffectObservation, EffectError> {
        self.verify_intent(intent)?;
        Handle::current().block_on(self.inspect_effect(intent))
    }

    fn apply(&mut self, intent: &EffectIntent) -> Result<String, EffectError> {
        self.verify_intent(intent)?;
        Handle::current().block_on(self.apply_effect(intent))
    }

    fn worktree_change(&self, _intent: &EffectIntent) -> Option<WorktreeChange> {
        Some(match &self.effect {
            WorktreeEffect::Open { record, .. } => WorktreeChange::Register(record.clone()),
            WorktreeEffect::Remove { record, .. } => WorktreeChange::Remove(record.clone()),
        })
    }
}

fn git_error(error: GitError) -> EffectError {
    match arlott_application::git::ReadError::from(error) {
        arlott_application::git::ReadError::Cancelled => EffectError::Cancelled,
        arlott_application::git::ReadError::Changed => EffectError::Conflict,
        _ => EffectError::Unavailable,
    }
}

fn worktree_error(error: WorktreeError) -> EffectError {
    match error {
        WorktreeError::Git(error) => git_error(error),
        WorktreeError::Io(_) => EffectError::Unavailable,
        _ => EffectError::Conflict,
    }
}

fn write_error(error: WorktreeError) -> EffectError {
    match worktree_error(error) {
        EffectError::Unavailable => EffectError::Unconfirmed,
        error => error,
    }
}

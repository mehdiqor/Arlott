//! Guarded Git effects for local commit, sync and finish workflow steps.

use crate::{CancellationToken, Git, GitError, ProcessError, process};
use arlott_application::{
    execution::{
        EffectDraft, EffectError, EffectIntent, EffectObservation, ExecutionPlan, ExecutionStep,
        LocalEffects,
    },
    git::ReadError,
};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};
use tokio::runtime::Handle;

const FAST_FORWARD: &str = "fast-forward-only";
const MERGE_COMMIT: &str = "merge-commit";
const NO_FAST_FORWARD: &str = "no-fast-forward";
const SQUASH: &str = "squash";
const REBASE: &str = "rebase";

/// Execute one local Git workflow plan through the durable effect coordinator.
pub struct GitWorkflowEffects {
    pub git: Git,
    pub plan: ExecutionPlan,
    pub path: PathBuf,
    pub cancel: CancellationToken,
}

struct RepositoryState {
    git_dir: PathBuf,
    head: arlott_application::git::Head,
    branches: BTreeMap<String, arlott_application::git::ObjectId>,
    worktrees: Vec<arlott_application::git::Worktree>,
}

struct GitFlags {
    unmerged: bool,
    merge_head: bool,
    squash_msg: bool,
    rebase: bool,
}

struct CommitDetails {
    parents: Vec<String>,
    tree: String,
    message: String,
}

struct TargetCheckout {
    path: PathBuf,
    flags: GitFlags,
    clean: bool,
}

impl GitWorkflowEffects {
    pub fn new(git: Git, plan: ExecutionPlan, cancel: CancellationToken) -> Self {
        let path = PathBuf::from(&plan.worktree);
        Self {
            git,
            plan,
            path,
            cancel,
        }
    }

    fn pin(&self, branch: &str) -> Option<String> {
        self.plan
            .expected_refs
            .get(branch)
            .and_then(Option::as_deref)
            .map(str::to_owned)
    }

    fn step(&self, step_id: &str) -> Option<&ExecutionStep> {
        self.plan.steps.iter().find(|step| step.id == step_id)
    }

    async fn load_state(&self) -> Result<RepositoryState, EffectError> {
        self.load_state_at(&self.path).await
    }

    async fn load_state_at(&self, path: &std::path::Path) -> Result<RepositoryState, EffectError> {
        let snapshot = self
            .git
            .inspect(path, &self.cancel)
            .await
            .map_err(read_error)?;
        let branches = self
            .git
            .branches(&snapshot.location, &self.cancel)
            .await
            .map_err(read_error)?;
        Ok(RepositoryState {
            git_dir: snapshot.location.git_dir,
            head: snapshot.head,
            branches,
            worktrees: snapshot.worktrees,
        })
    }

    async fn run_raw(
        &self,
        args: &[OsString],
        env: &[(OsString, OsString)],
    ) -> Result<process::Output, ProcessError> {
        self.run_raw_in(&self.path, args, env).await
    }

    async fn run_raw_in(
        &self,
        cwd: &std::path::Path,
        args: &[OsString],
        env: &[(OsString, OsString)],
    ) -> Result<process::Output, ProcessError> {
        let mut owned = vec![
            OsString::from("-c"),
            OsString::from(format!("core.hooksPath={}", disabled_hooks())),
            OsString::from("-c"),
            OsString::from("core.fsmonitor=false"),
            OsString::from("-c"),
            OsString::from("rebase.updateRefs=false"),
        ];
        owned.extend(args.iter().cloned());
        let args: Vec<&OsStr> = owned.iter().map(OsString::as_os_str).collect();
        let env: Vec<(&OsStr, &OsStr)> = env
            .iter()
            .map(|(name, value)| (name.as_os_str(), value.as_os_str()))
            .collect();
        process::run_env(
            &self.git.executable,
            cwd,
            &args,
            &env,
            None,
            self.git.timeout,
            &self.cancel,
        )
        .await
    }

    async fn run_text(
        &self,
        args: &[OsString],
        env: &[(OsString, OsString)],
    ) -> Result<String, EffectError> {
        let output = self.run_raw(args, env).await?;
        if !output.status.success() {
            return Err(EffectError::Unavailable);
        }
        String::from_utf8(output.stdout)
            .map(|text| text.trim().to_owned())
            .map_err(|_| EffectError::Unavailable)
    }

    async fn flags(&self, state: &RepositoryState) -> Result<GitFlags, EffectError> {
        self.flags_at(&self.path, state).await
    }

    async fn flags_at(
        &self,
        cwd: &std::path::Path,
        state: &RepositoryState,
    ) -> Result<GitFlags, EffectError> {
        if ["CHERRY_PICK_HEAD", "REVERT_HEAD", "sequencer"]
            .iter()
            .any(|marker| state.git_dir.join(marker).exists())
        {
            return Err(EffectError::Conflict);
        }
        let unmerged = self
            .run_raw_in(cwd, &args(&["ls-files", "--unmerged", "-z"]), &[])
            .await?
            .checked()?;
        Ok(GitFlags {
            unmerged: !unmerged.is_empty(),
            merge_head: state.git_dir.join("MERGE_HEAD").exists(),
            squash_msg: state.git_dir.join("SQUASH_MSG").exists(),
            rebase: state.git_dir.join("rebase-merge").exists()
                || state.git_dir.join("rebase-apply").exists(),
        })
    }

    async fn head_branch(&self, state: &RepositoryState) -> Result<Option<String>, EffectError> {
        if let arlott_application::git::Head::Branch { name, .. } = &state.head {
            return Ok(Some(name.clone()));
        }
        Ok(None)
    }

    async fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Result<bool, EffectError> {
        let output = self
            .run_raw(
                &args(&["merge-base", "--is-ancestor", ancestor, descendant]),
                &[],
            )
            .await?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(EffectError::Unavailable),
        }
    }

    async fn resolve(&self, revision: &str) -> Result<Option<String>, EffectError> {
        self.resolve_in(&self.path, revision).await
    }

    async fn resolve_in(&self, cwd: &Path, revision: &str) -> Result<Option<String>, EffectError> {
        let output = self
            .run_raw_in(
                cwd,
                &args(&["rev-parse", "--verify", "--quiet", revision]),
                &[],
            )
            .await?;
        if output.status.success() {
            String::from_utf8(output.stdout)
                .map(|text| Some(text.trim().to_owned()))
                .map_err(|_| EffectError::Unavailable)
        } else if output.status.code() == Some(1) {
            Ok(None)
        } else {
            Err(EffectError::Unavailable)
        }
    }

    /// Verify that an active rebase belongs to the prepared transition rather
    /// than an unrelated operation already running in the checkout.
    fn rebase_matches(
        &self,
        state: &RepositoryState,
        branch: &str,
        onto: &str,
        orig_head: &str,
    ) -> bool {
        let directory = [
            state.git_dir.join("rebase-merge"),
            state.git_dir.join("rebase-apply"),
        ]
        .into_iter()
        .find(|path| path.is_dir());
        let Some(directory) = directory else {
            return false;
        };
        let read = |name: &str| {
            std::fs::read_to_string(directory.join(name))
                .ok()
                .map(|value| value.trim().to_owned())
        };
        read("head-name").as_deref() == Some(&format!("refs/heads/{branch}"))
            && read("onto").as_deref() == Some(onto)
            && read("orig-head").as_deref() == Some(orig_head)
    }

    /// A finished in-place rebase replaces the source tip with replayed commits.
    /// Accept that replacement only when ORIG_HEAD still names the pinned source,
    /// while an already-based source can simply fast-forward.
    async fn rebased_source(
        &self,
        old: &str,
        source_pin: &str,
        source_tip: &str,
    ) -> Result<bool, EffectError> {
        if source_tip == old || !self.is_ancestor(old, source_tip).await? {
            return Ok(false);
        }
        if self.is_ancestor(source_pin, source_tip).await? {
            return Ok(true);
        }
        Ok(self.resolve("ORIG_HEAD").await?.as_deref() == Some(source_pin))
    }

    fn merge_strategy(&self) -> Result<&str, EffectError> {
        self.plan
            .steps
            .iter()
            .find(|step| step.effect == "merge")
            .and_then(|step| step.strategy.as_deref())
            .or(self.plan.strategy.as_deref())
            .filter(|strategy| {
                matches!(
                    *strategy,
                    FAST_FORWARD | MERGE_COMMIT | NO_FAST_FORWARD | SQUASH | REBASE
                )
            })
            .ok_or(EffectError::Unavailable)
    }

    async fn commit_details(&self, revision: &str) -> Result<CommitDetails, EffectError> {
        let text = self
            .run_text(
                &args(&["show", "-s", "--format=%P%x00%T%x00%B", revision]),
                &[],
            )
            .await?;
        let mut fields = text.splitn(3, '\0');
        let parents = fields
            .next()
            .ok_or(EffectError::Unavailable)?
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let tree = fields.next().ok_or(EffectError::Unavailable)?.to_owned();
        let message = fields.next().ok_or(EffectError::Unavailable)?.to_owned();
        Ok(CommitDetails {
            parents,
            tree,
            message,
        })
    }

    async fn write_tree(&self) -> Result<String, EffectError> {
        let output = self.run_raw(&args(&["write-tree"]), &[]).await?;
        if output.status.success() {
            return String::from_utf8(output.stdout)
                .map(|text| text.trim().to_owned())
                .map_err(|_| EffectError::Unavailable);
        }
        let unmerged = self
            .run_raw(&args(&["ls-files", "--unmerged", "-z"]), &[])
            .await?
            .stdout;
        if !unmerged.is_empty() {
            Err(EffectError::Conflict)
        } else {
            Err(EffectError::Unavailable)
        }
    }

    async fn write_tree_in(&self, cwd: &std::path::Path) -> Result<String, EffectError> {
        let output = self.run_raw_in(cwd, &args(&["write-tree"]), &[]).await?;
        if output.status.success() {
            return String::from_utf8(output.stdout)
                .map(|text| text.trim().to_owned())
                .map_err(|_| EffectError::Unavailable);
        }
        let unmerged = self
            .run_raw_in(cwd, &args(&["ls-files", "--unmerged", "-z"]), &[])
            .await?
            .stdout;
        if !unmerged.is_empty() {
            Err(EffectError::Conflict)
        } else {
            Err(EffectError::Unavailable)
        }
    }

    async fn merge_tree(&self, target: &str, source: &str) -> Result<Option<String>, EffectError> {
        let output = self
            .run_raw(&args(&["merge-tree", "--write-tree", target, source]), &[])
            .await?;
        match output.status.code() {
            Some(0) => String::from_utf8(output.stdout)
                .ok()
                .and_then(|text| text.lines().next().map(str::to_owned))
                .filter(|tree| !tree.is_empty())
                .map(Some)
                .ok_or(EffectError::Unavailable),
            Some(1) => Ok(None),
            _ => Err(EffectError::Unavailable),
        }
    }

    async fn commit_tree(
        &self,
        tree: &str,
        parents: &[&str],
        message: &str,
    ) -> Result<String, EffectError> {
        let mut command = vec![OsString::from("commit-tree"), OsString::from(tree)];
        for parent in parents {
            command.push(OsString::from("-p"));
            command.push(OsString::from(parent));
        }
        command.push(OsString::from("-m"));
        command.push(OsString::from(message));
        let output = self.run_raw(&command, &[]).await?.checked()?;
        String::from_utf8(output)
            .map(|text| text.trim().to_owned())
            .map_err(|_| EffectError::Unavailable)
    }

    async fn update_branch(&self, branch: &str, new: &str, old: &str) -> Result<(), EffectError> {
        let reference = format!("refs/heads/{branch}");
        let output = self
            .run_raw(
                &args(&["update-ref", "--no-deref", &reference, new, old]),
                &[],
            )
            .await?;
        if output.status.success() {
            Ok(())
        } else {
            Err(EffectError::Conflict)
        }
    }

    async fn clean_worktree(&self) -> Result<bool, EffectError> {
        self.clean_worktree_at(&self.path).await
    }

    async fn clean_worktree_at(&self, path: &Path) -> Result<bool, EffectError> {
        self.git
            .repository_dirty(path, &self.cancel)
            .await
            .map(|dirty| !dirty)
            .map_err(read_error)
    }

    fn branch_checkout<'a>(
        &self,
        state: &'a RepositoryState,
        branch: &str,
    ) -> Result<Option<&'a Path>, EffectError> {
        let mut matches = state
            .worktrees
            .iter()
            .filter(|worktree| worktree.branch.as_deref() == Some(branch));
        let Some(worktree) = matches.next() else {
            return Ok(None);
        };
        if matches.next().is_some() {
            return Err(EffectError::Conflict);
        }
        Ok(Some(worktree.path.as_path()))
    }

    fn same_checkout(&self, left: &Path, right: &Path) -> bool {
        if left == right {
            return true;
        }
        match (dunce::canonicalize(left), dunce::canonicalize(right)) {
            (Ok(left), Ok(right)) => left == right,
            _ => false,
        }
    }

    async fn target_checkout(
        &self,
        state: &RepositoryState,
        branch: &str,
    ) -> Result<Option<TargetCheckout>, EffectError> {
        let Some(path) = self.branch_checkout(state, branch)? else {
            return Ok(None);
        };
        if self.same_checkout(path, &self.path) {
            return Err(EffectError::Conflict);
        }
        let checkout_state = self.load_state_at(path).await?;
        if self.head_branch(&checkout_state).await?.as_deref() != Some(branch)
            || checkout_state.branches.get(branch).map(|id| id.as_str())
                != state.branches.get(branch).map(|id| id.as_str())
        {
            return Err(EffectError::Conflict);
        }
        let flags = self.flags_at(path, &checkout_state).await?;
        let clean = self.clean_worktree_at(path).await?;
        Ok(Some(TargetCheckout {
            path: path.to_path_buf(),
            flags,
            clean,
        }))
    }

    async fn merge_checkout_conflict(
        &self,
        checkout: &TargetCheckout,
        target: &str,
        source_pin: &str,
    ) -> Result<Option<EffectObservation>, EffectError> {
        if checkout.flags.merge_head {
            let merge_head = self.resolve_in(&checkout.path, "MERGE_HEAD").await?;
            if merge_head.as_deref() != Some(source_pin) {
                return Ok(Some(EffectObservation::Conflict {
                    evidence: format!(
                        "target checkout for branch {target} has an unrelated merge in progress"
                    ),
                }));
            }
            if checkout.flags.unmerged {
                return Ok(Some(EffectObservation::Conflict {
                    evidence:
                        "merge has unresolved conflicts; resolve them, stage the files and resume"
                            .to_owned(),
                }));
            }
            return Ok(None);
        }
        if checkout.flags.rebase || checkout.flags.squash_msg || checkout.flags.unmerged {
            return Ok(Some(EffectObservation::Conflict {
                evidence: format!(
                    "target checkout for branch {target} has an active Git operation"
                ),
            }));
        }
        if !checkout.clean {
            return Ok(Some(EffectObservation::Conflict {
                evidence: format!(
                    "target checkout for branch {target} has uncommitted or untracked changes"
                ),
            }));
        }
        Ok(None)
    }

    async fn draft(
        &self,
        plan: &ExecutionPlan,
        step: &ExecutionStep,
    ) -> Result<EffectDraft, EffectError> {
        let target = step.branch.clone();
        let expected_before = plan.expected_refs.get(&step.branch).cloned().flatten();
        let intended_after = match step.effect.as_str() {
            "commit" => {
                let tree = self.write_tree().await?;
                let index = self
                    .git
                    .index_digest(&self.path, &self.cancel)
                    .await
                    .map_err(read_error)?;
                if plan.index_digest.as_ref() != Some(&index) {
                    return Err(EffectError::Conflict);
                }
                Some(tree)
            }
            "sync" | "merge" | "verify-landing" => {
                plan.expected_refs.get(&plan.source).cloned().flatten()
            }
            // A back-merge lands the target branch's post-finish tip, which is
            // created by the preceding merge step and is therefore read from
            // the repository instead of the pre-finish pins.
            "back-merge" => Some(self.current_branch_tip(&plan.target).await?),
            _ => return Err(EffectError::Unavailable),
        };
        Ok(EffectDraft {
            target,
            expected_before,
            intended_after,
        })
    }

    async fn intent_matches(&self, intent: &EffectIntent) -> Result<(), EffectError> {
        if intent.operation_id != self.plan.operation_id
            || intent.source != self.plan.source
            || intent.action
                != self
                    .step(&intent.step_id)
                    .map(|step| step.effect.clone())
                    .unwrap_or_default()
        {
            return Err(EffectError::Conflict);
        }
        let step = self.step(&intent.step_id).ok_or(EffectError::Conflict)?;
        if intent.effect_key != self.plan.effect_key(step)
            || intent.strategy != step.strategy
            || intent.protected_target != step.protected_target
            || intent.message != self.plan.message
        {
            return Err(EffectError::Conflict);
        }
        let draft = self.draft(&self.plan, step).await?;
        if draft.target != intent.target
            || draft.expected_before != intent.expected_before
            || draft.intended_after != intent.intended_after
        {
            return Err(EffectError::Conflict);
        }
        Ok(())
    }

    async fn observe_effect(
        &self,
        intent: &EffectIntent,
    ) -> Result<EffectObservation, EffectError> {
        if intent.protected_target {
            return Ok(EffectObservation::Conflict {
                evidence: "protected branch targets cannot be changed locally".to_owned(),
            });
        }
        self.intent_matches(intent).await?;
        match intent.action.as_str() {
            "commit" => self.observe_commit(intent).await,
            "sync" => self.observe_sync(intent).await,
            "merge" => self.observe_finish(intent).await,
            "verify-landing" => self.observe_verify_landing(intent).await,
            "back-merge" => self.observe_back_merge(intent).await,
            _ => Err(EffectError::Unavailable),
        }
    }

    async fn observe_commit(
        &self,
        intent: &EffectIntent,
    ) -> Result<EffectObservation, EffectError> {
        let state = self.load_state().await?;
        let branch = &intent.target;
        let Some(tip) = state.branches.get(branch).map(|id| id.as_str().to_owned()) else {
            return Ok(EffectObservation::Conflict {
                evidence: format!("branch {branch} does not exist"),
            });
        };
        let old = intent
            .expected_before
            .as_deref()
            .ok_or(EffectError::Conflict)?;
        if self.head_branch(&state).await?.as_deref() != Some(branch.as_str()) {
            return Ok(EffectObservation::Conflict {
                evidence: format!("checkout is not on branch {branch}"),
            });
        }
        let flags = self.flags(&state).await?;
        if flags.unmerged || flags.merge_head || flags.squash_msg || flags.rebase {
            return Ok(EffectObservation::Conflict {
                evidence: "finish the active merge, rebase or conflict before committing"
                    .to_owned(),
            });
        }
        if tip == old {
            return Ok(EffectObservation::Absent);
        }
        let details = self.commit_details(&tip).await?;
        let message = commit_message(intent, SQUASH, &intent.source);
        if details.parents == [old.to_owned()]
            && intent.intended_after.as_deref() == Some(details.tree.as_str())
            && details.message.trim_end() == message.trim_end()
        {
            Ok(EffectObservation::Applied { evidence: tip })
        } else {
            Ok(EffectObservation::Conflict {
                evidence: format!("branch {branch} moved to an unexpected commit"),
            })
        }
    }

    async fn observe_sync(&self, intent: &EffectIntent) -> Result<EffectObservation, EffectError> {
        let state = self.load_state().await?;
        let Some(old) = intent.expected_before.as_deref() else {
            return Err(EffectError::Conflict);
        };
        let Some(source_pin) = intent.intended_after.as_deref() else {
            return Err(EffectError::Conflict);
        };
        let Some(target_tip) = state
            .branches
            .get(&intent.target)
            .map(|id| id.as_str().to_owned())
        else {
            return Ok(EffectObservation::Conflict {
                evidence: format!("branch {} does not exist", intent.target),
            });
        };
        let Some(source_tip) = state
            .branches
            .get(&intent.source)
            .map(|id| id.as_str().to_owned())
        else {
            return Ok(EffectObservation::Conflict {
                evidence: format!("branch {} does not exist", intent.source),
            });
        };
        if source_tip != source_pin {
            return Ok(EffectObservation::Conflict {
                evidence: format!(
                    "source branch {} moved from the prepared revision",
                    intent.source
                ),
            });
        }
        let flags = self.flags(&state).await?;
        let strategy = strategy_name(intent)?;
        if flags.rebase {
            if strategy != REBASE || !self.rebase_matches(&state, &intent.target, source_pin, old) {
                return Ok(EffectObservation::Conflict {
                    evidence: "a different rebase is in progress in this checkout".to_owned(),
                });
            }
            if flags.unmerged {
                return Ok(EffectObservation::Conflict {
                    evidence:
                        "rebase has unresolved conflicts; resolve them, stage the files and resume"
                            .to_owned(),
                });
            }
            return Ok(EffectObservation::Absent);
        }
        if flags.merge_head {
            if !matches!(strategy, MERGE_COMMIT | NO_FAST_FORWARD)
                || self.resolve("MERGE_HEAD").await?.as_deref() != Some(source_pin)
            {
                return Ok(EffectObservation::Conflict {
                    evidence: "a different merge is in progress in this checkout".to_owned(),
                });
            }
            if flags.unmerged {
                return Ok(EffectObservation::Conflict {
                    evidence:
                        "merge has unresolved conflicts; resolve them, stage the files and resume"
                            .to_owned(),
                });
            }
            return Ok(EffectObservation::Absent);
        }
        if flags.squash_msg {
            if strategy != SQUASH {
                return Ok(EffectObservation::Conflict {
                    evidence: "a squash merge is in progress in this checkout".to_owned(),
                });
            }
            if flags.unmerged {
                return Ok(EffectObservation::Conflict {
                    evidence:
                        "squash merge has unresolved conflicts; resolve them, stage the files and resume"
                            .to_owned(),
                });
            }
            return Ok(EffectObservation::Absent);
        }
        if flags.unmerged {
            return Ok(EffectObservation::Conflict {
                evidence: "resolve the unmerged index entries before continuing".to_owned(),
            });
        }
        if target_tip == old {
            if self.head_branch(&state).await?.as_deref() != Some(intent.target.as_str()) {
                return Ok(EffectObservation::Conflict {
                    evidence: format!("checkout is not on branch {}", intent.target),
                });
            }
            if self.is_ancestor(source_pin, old).await? {
                return Ok(EffectObservation::Applied {
                    evidence: target_tip,
                });
            }
            if strategy == FAST_FORWARD && !self.is_ancestor(old, source_pin).await? {
                return Ok(EffectObservation::Conflict {
                    evidence: format!(
                        "branch {} cannot fast-forward to {}",
                        intent.target, intent.source
                    ),
                });
            }
            return Ok(EffectObservation::Absent);
        }
        let applied = match strategy {
            FAST_FORWARD => target_tip == source_pin,
            MERGE_COMMIT | NO_FAST_FORWARD => {
                let details = self.commit_details(&target_tip).await?;
                details.parents == [old.to_owned(), source_pin.to_owned()]
            }
            SQUASH => {
                let details = self.commit_details(&target_tip).await?;
                let message = commit_message(intent, strategy, &intent.source);
                details.parents == [old.to_owned()]
                    && details.message.trim_end() == message.trim_end()
                    && match self.merge_tree(old, source_pin).await? {
                        Some(tree) => details.tree == tree,
                        None => true,
                    }
            }
            REBASE => {
                target_tip != old
                    && self.is_ancestor(source_pin, &target_tip).await?
                    && self.resolve("ORIG_HEAD").await?.as_deref() == Some(old)
            }
            _ => return Err(EffectError::Unavailable),
        };
        if applied {
            Ok(EffectObservation::Applied {
                evidence: target_tip,
            })
        } else {
            Ok(EffectObservation::Conflict {
                evidence: format!(
                    "branch {} moved to an unexpected revision while syncing",
                    intent.target
                ),
            })
        }
    }

    async fn observe_finish(
        &self,
        intent: &EffectIntent,
    ) -> Result<EffectObservation, EffectError> {
        let state = self.load_state().await?;
        let Some(old) = intent.expected_before.as_deref() else {
            return Err(EffectError::Conflict);
        };
        let Some(source_pin) = intent.intended_after.as_deref() else {
            return Err(EffectError::Conflict);
        };
        let Some(target_tip) = state
            .branches
            .get(&intent.target)
            .map(|id| id.as_str().to_owned())
        else {
            return Ok(EffectObservation::Conflict {
                evidence: format!("target branch {} does not exist", intent.target),
            });
        };
        let Some(source_tip) = state
            .branches
            .get(&intent.source)
            .map(|id| id.as_str().to_owned())
        else {
            return Ok(EffectObservation::Conflict {
                evidence: format!("source branch {} does not exist", intent.source),
            });
        };
        let strategy = strategy_name(intent)?;
        let flags = self.flags(&state).await?;
        if flags.rebase {
            if strategy != REBASE || !self.rebase_matches(&state, &intent.source, old, source_pin) {
                return Ok(EffectObservation::Conflict {
                    evidence: "a different rebase is in progress in this checkout".to_owned(),
                });
            }
            if flags.unmerged {
                return Ok(EffectObservation::Conflict {
                    evidence:
                        "rebase has unresolved conflicts; resolve them, stage the files and resume"
                            .to_owned(),
                });
            }
            return Ok(EffectObservation::Absent);
        }
        if flags.merge_head || flags.squash_msg || flags.unmerged {
            return Ok(EffectObservation::Conflict {
                evidence: "resolve or finish the active Git merge before continuing".to_owned(),
            });
        }
        if strategy == REBASE {
            if target_tip == old {
                if self.head_branch(&state).await?.as_deref() != Some(intent.source.as_str()) {
                    return Ok(EffectObservation::Conflict {
                        evidence: format!("checkout is not on branch {}", intent.source),
                    });
                }
                if source_tip == source_pin {
                    return Ok(EffectObservation::Absent);
                }
                if self.rebased_source(old, source_pin, &source_tip).await? {
                    return Ok(EffectObservation::Absent);
                }
                return Ok(EffectObservation::Conflict {
                    evidence: format!(
                        "source branch {} moved from the prepared revision",
                        intent.source
                    ),
                });
            }
            if target_tip == source_tip
                && target_tip != old
                && self.rebased_source(old, source_pin, &target_tip).await?
            {
                return Ok(EffectObservation::Applied {
                    evidence: target_tip,
                });
            }
            return Ok(EffectObservation::Conflict {
                evidence: format!(
                    "target branch {} moved to an unexpected revision while finishing",
                    intent.target
                ),
            });
        }
        if source_tip != source_pin {
            return Ok(EffectObservation::Conflict {
                evidence: format!(
                    "source branch {} moved from the prepared revision",
                    intent.source
                ),
            });
        }
        if target_tip == old {
            if matches!(strategy, MERGE_COMMIT | NO_FAST_FORWARD)
                && let Some(checkout) = self.target_checkout(&state, &intent.target).await?
                && let Some(conflict) = self
                    .merge_checkout_conflict(&checkout, &intent.target, source_pin)
                    .await?
            {
                return Ok(conflict);
            }
            if self.is_ancestor(source_pin, old).await? {
                return Ok(EffectObservation::Applied {
                    evidence: target_tip,
                });
            }
            if strategy == FAST_FORWARD && !self.is_ancestor(old, source_pin).await? {
                return Ok(EffectObservation::Conflict {
                    evidence: format!(
                        "target branch {} cannot fast-forward to {}",
                        intent.target, intent.source
                    ),
                });
            }
            return Ok(EffectObservation::Absent);
        }
        let applied = match strategy {
            FAST_FORWARD => target_tip == source_pin,
            MERGE_COMMIT | NO_FAST_FORWARD => {
                let details = self.commit_details(&target_tip).await?;
                details.parents == [old.to_owned(), source_pin.to_owned()]
            }
            SQUASH => {
                let details = self.commit_details(&target_tip).await?;
                let message = commit_message(intent, strategy, &intent.source);
                details.parents == [old.to_owned()]
                    && details.message.trim_end() == message.trim_end()
                    && match self.merge_tree(old, source_pin).await? {
                        Some(tree) => details.tree == tree,
                        None => true,
                    }
            }
            _ => return Err(EffectError::Unavailable),
        };
        if applied {
            Ok(EffectObservation::Applied {
                evidence: target_tip,
            })
        } else {
            Ok(EffectObservation::Conflict {
                evidence: format!(
                    "target branch {} moved to an unexpected revision while finishing",
                    intent.target
                ),
            })
        }
    }

    async fn observe_back_merge(
        &self,
        intent: &EffectIntent,
    ) -> Result<EffectObservation, EffectError> {
        let source_branch = self.plan.target.clone();
        self.observe_ref_merge(intent, &source_branch).await
    }

    async fn observe_ref_merge(
        &self,
        intent: &EffectIntent,
        source_branch: &str,
    ) -> Result<EffectObservation, EffectError> {
        let state = self.load_state().await?;
        let Some(old) = intent.expected_before.as_deref() else {
            return Err(EffectError::Conflict);
        };
        let Some(source_pin) = intent.intended_after.as_deref() else {
            return Err(EffectError::Conflict);
        };
        let Some(target_tip) = state
            .branches
            .get(&intent.target)
            .map(|id| id.as_str().to_owned())
        else {
            return Ok(EffectObservation::Conflict {
                evidence: format!("target branch {} does not exist", intent.target),
            });
        };
        let Some(source_tip) = state
            .branches
            .get(source_branch)
            .map(|id| id.as_str().to_owned())
        else {
            return Ok(EffectObservation::Conflict {
                evidence: format!("source branch {source_branch} does not exist"),
            });
        };
        if source_tip != source_pin {
            return Ok(EffectObservation::Conflict {
                evidence: format!("source branch {source_branch} moved from the prepared revision"),
            });
        }
        let strategy = strategy_name(intent)?;
        if strategy == REBASE {
            return Ok(EffectObservation::Conflict {
                evidence: "rebase is not supported for a back-merge".to_owned(),
            });
        }
        let flags = self.flags(&state).await?;
        if flags.rebase || flags.merge_head || flags.squash_msg || flags.unmerged {
            return Ok(EffectObservation::Conflict {
                evidence: "resolve or finish the active Git operation before continuing".to_owned(),
            });
        }
        if target_tip == old {
            if matches!(strategy, MERGE_COMMIT | NO_FAST_FORWARD)
                && let Some(checkout) = self.target_checkout(&state, &intent.target).await?
                && let Some(conflict) = self
                    .merge_checkout_conflict(&checkout, &intent.target, source_pin)
                    .await?
            {
                return Ok(conflict);
            }
            if self.is_ancestor(source_pin, old).await? {
                return Ok(EffectObservation::Applied {
                    evidence: target_tip,
                });
            }
            if strategy == FAST_FORWARD && !self.is_ancestor(old, source_pin).await? {
                return Ok(EffectObservation::Conflict {
                    evidence: format!(
                        "branch {} cannot fast-forward to {source_branch}",
                        intent.target
                    ),
                });
            }
            return Ok(EffectObservation::Absent);
        }
        let applied = match strategy {
            FAST_FORWARD => target_tip == source_pin,
            MERGE_COMMIT | NO_FAST_FORWARD => {
                let details = self.commit_details(&target_tip).await?;
                details.parents == [old.to_owned(), source_pin.to_owned()]
            }
            SQUASH => {
                let details = self.commit_details(&target_tip).await?;
                let message = commit_message(intent, strategy, source_branch);
                details.parents == [old.to_owned()]
                    && details.message.trim_end() == message.trim_end()
                    && match self.merge_tree(old, source_pin).await? {
                        Some(tree) => details.tree == tree,
                        None => true,
                    }
            }
            _ => return Err(EffectError::Unavailable),
        };
        if applied {
            Ok(EffectObservation::Applied {
                evidence: target_tip,
            })
        } else {
            Ok(EffectObservation::Conflict {
                evidence: format!(
                    "branch {} moved to an unexpected revision while merging",
                    intent.target
                ),
            })
        }
    }

    async fn observe_verify_landing(
        &self,
        intent: &EffectIntent,
    ) -> Result<EffectObservation, EffectError> {
        let state = self.load_state().await?;
        let Some(target_tip) = state
            .branches
            .get(&intent.target)
            .map(|id| id.as_str().to_owned())
        else {
            return Ok(EffectObservation::Conflict {
                evidence: format!("target branch {} does not exist", intent.target),
            });
        };
        let Some(source_tip) = state
            .branches
            .get(&self.plan.source)
            .map(|id| id.as_str().to_owned())
        else {
            return Ok(EffectObservation::Conflict {
                evidence: format!("source branch {} does not exist", self.plan.source),
            });
        };
        let old = self.pin(&intent.target).ok_or(EffectError::Unavailable)?;
        let source_pin = self
            .pin(&self.plan.source)
            .ok_or(EffectError::Unavailable)?;
        let strategy = self.merge_strategy()?;
        let verified = match strategy {
            REBASE => {
                target_tip == source_tip
                    && target_tip != old
                    && self.rebased_source(&old, &source_pin, &target_tip).await?
            }
            SQUASH => {
                if target_tip != old {
                    let details = self.commit_details(&target_tip).await?;
                    let message = commit_message(intent, strategy, &self.plan.source);
                    details.parents == [old.clone()]
                        && details.message.trim_end() == message.trim_end()
                        && match self.merge_tree(&old, &source_pin).await? {
                            Some(tree) => details.tree == tree,
                            None => true,
                        }
                } else {
                    self.is_ancestor(&source_pin, &target_tip).await?
                }
            }
            FAST_FORWARD | MERGE_COMMIT | NO_FAST_FORWARD => {
                self.is_ancestor(&source_pin, &target_tip).await?
            }
            _ => false,
        };
        if verified {
            Ok(EffectObservation::Applied {
                evidence: format!("verified:{target_tip}"),
            })
        } else {
            Ok(EffectObservation::Conflict {
                evidence: format!(
                    "target branch {} does not contain the landed change",
                    intent.target
                ),
            })
        }
    }

    async fn apply_effect(&self, intent: &EffectIntent) -> Result<String, EffectError> {
        if intent.protected_target {
            return Err(EffectError::Conflict);
        }
        match self.intent_matches(intent).await {
            Ok(()) => {}
            Err(EffectError::Conflict) => return Err(EffectError::Conflict),
            Err(error) => return Err(write_error(error)),
        }
        match intent.action.as_str() {
            "commit" => self.apply_commit(intent).await,
            "sync" => self.apply_sync(intent).await,
            "merge" => self.apply_finish(intent).await,
            "back-merge" => {
                let source_branch = self.plan.target.clone();
                self.apply_ref_merge(intent, &source_branch).await
            }
            _ => Err(EffectError::Unavailable),
        }
    }

    async fn apply_commit(&self, intent: &EffectIntent) -> Result<String, EffectError> {
        let state = self.load_state().await?;
        let old = intent
            .expected_before
            .as_deref()
            .ok_or(EffectError::Conflict)?;
        let Some(tip) = state
            .branches
            .get(&intent.target)
            .map(|id| id.as_str().to_owned())
        else {
            return Err(EffectError::Conflict);
        };
        if tip != old || self.head_branch(&state).await?.as_deref() != Some(intent.target.as_str())
        {
            return Err(EffectError::Conflict);
        }
        let flags = self.flags(&state).await?;
        if flags.unmerged || flags.merge_head || flags.squash_msg || flags.rebase {
            return Err(EffectError::Conflict);
        }
        let tree = self.write_tree().await?;
        if intent.intended_after.as_deref() != Some(tree.as_str()) {
            return Err(EffectError::Conflict);
        }
        let old_details = self.commit_details(old).await?;
        if old_details.tree == tree {
            return Err(EffectError::Conflict);
        }
        let message = commit_message(intent, SQUASH, &intent.source);
        let output = self
            .run_raw(&args(&["commit", "--no-verify", "-m", &message]), &[])
            .await
            .map_err(write_process)?;
        if !output.status.success() {
            return Err(EffectError::Failed);
        }
        self.current_branch_tip(&intent.target).await
    }

    async fn apply_sync(&self, intent: &EffectIntent) -> Result<String, EffectError> {
        let state = self.load_state().await?;
        let old = intent
            .expected_before
            .as_deref()
            .ok_or(EffectError::Conflict)?;
        let source_pin = intent
            .intended_after
            .as_deref()
            .ok_or(EffectError::Conflict)?;
        let Some(source_tip) = state
            .branches
            .get(&intent.source)
            .map(|id| id.as_str().to_owned())
        else {
            return Err(EffectError::Conflict);
        };
        if source_tip != source_pin {
            return Err(EffectError::Conflict);
        }
        let strategy = strategy_name(intent)?;
        let flags = self.flags(&state).await?;
        let editor = editor_env();
        if flags.rebase {
            if strategy != REBASE
                || flags.unmerged
                || !self.rebase_matches(&state, &intent.target, source_pin, old)
            {
                return Err(EffectError::Conflict);
            }
            let output = self
                .run_raw(&args(&["rebase", "--continue"]), &editor)
                .await
                .map_err(write_process)?;
            if !output.status.success() {
                return Err(self.command_conflict_or_failed().await);
            }
            return self.current_branch_tip(&intent.target).await;
        }
        if flags.merge_head {
            if !matches!(strategy, MERGE_COMMIT | NO_FAST_FORWARD)
                || flags.unmerged
                || self.resolve("MERGE_HEAD").await?.as_deref() != Some(source_pin)
            {
                return Err(EffectError::Conflict);
            }
            let Some(target_tip) = state
                .branches
                .get(&intent.target)
                .map(|id| id.as_str().to_owned())
            else {
                return Err(EffectError::Conflict);
            };
            if target_tip != old
                || self.head_branch(&state).await?.as_deref() != Some(intent.target.as_str())
            {
                return Err(EffectError::Conflict);
            }
            let message = commit_message(intent, strategy, &intent.source);
            let output = self
                .run_raw(&args(&["commit", "--no-verify", "-m", &message]), &[])
                .await
                .map_err(write_process)?;
            if !output.status.success() {
                return Err(self.command_conflict_or_failed().await);
            }
            return self.current_branch_tip(&intent.target).await;
        }
        if flags.squash_msg {
            if strategy != SQUASH || flags.unmerged {
                return Err(EffectError::Conflict);
            }
            let Some(target_tip) = state
                .branches
                .get(&intent.target)
                .map(|id| id.as_str().to_owned())
            else {
                return Err(EffectError::Conflict);
            };
            if target_tip != old
                || self.head_branch(&state).await?.as_deref() != Some(intent.target.as_str())
            {
                return Err(EffectError::Conflict);
            }
            let message = commit_message(intent, strategy, &intent.source);
            let output = self
                .run_raw(&args(&["commit", "--no-verify", "-m", &message]), &[])
                .await
                .map_err(write_process)?;
            if !output.status.success() {
                return Err(self.command_conflict_or_failed().await);
            }
            return self.current_branch_tip(&intent.target).await;
        }
        if flags.unmerged {
            return Err(EffectError::Conflict);
        }
        let Some(target_tip) = state
            .branches
            .get(&intent.target)
            .map(|id| id.as_str().to_owned())
        else {
            return Err(EffectError::Conflict);
        };
        if target_tip != old
            || self.head_branch(&state).await?.as_deref() != Some(intent.target.as_str())
        {
            return Err(EffectError::Conflict);
        }
        if !self.clean_worktree().await? {
            return Err(EffectError::Conflict);
        }
        if strategy == FAST_FORWARD && !self.is_ancestor(old, source_pin).await? {
            return Err(EffectError::Conflict);
        }
        self.git
            .guard_ignored_paths(&self.path, source_pin, &self.cancel)
            .await
            .map_err(read_error)?;
        match strategy {
            FAST_FORWARD => {
                let output = self
                    .run_raw(
                        &args(&[
                            "merge",
                            "--no-overwrite-ignore",
                            "--ff-only",
                            "--no-verify",
                            "--no-stat",
                            source_pin,
                        ]),
                        &[],
                    )
                    .await
                    .map_err(write_process)?;
                if !output.status.success() {
                    return Err(self.command_conflict_or_failed().await);
                }
            }
            MERGE_COMMIT | NO_FAST_FORWARD => {
                let message = commit_message(intent, strategy, &intent.source);
                let output = self
                    .run_raw(
                        &args(&[
                            "merge",
                            "--no-overwrite-ignore",
                            "--no-ff",
                            "--no-verify",
                            "--no-edit",
                            "--no-stat",
                            "-m",
                            &message,
                            source_pin,
                        ]),
                        &[],
                    )
                    .await
                    .map_err(write_process)?;
                if !output.status.success() {
                    return Err(self.command_conflict_or_failed().await);
                }
            }
            SQUASH => {
                let output = self
                    .run_raw(
                        &args(&[
                            "merge",
                            "--no-overwrite-ignore",
                            "--squash",
                            "--no-verify",
                            "--no-stat",
                            source_pin,
                        ]),
                        &[],
                    )
                    .await
                    .map_err(write_process)?;
                if !output.status.success() {
                    return Err(self.command_conflict_or_failed().await);
                }
                let message = commit_message(intent, strategy, &intent.source);
                let output = self
                    .run_raw(&args(&["commit", "--no-verify", "-m", &message]), &[])
                    .await
                    .map_err(write_process)?;
                if !output.status.success() {
                    return Err(self.command_conflict_or_failed().await);
                }
            }
            REBASE => {
                let output = self
                    .run_raw(&args(&["rebase", "--no-verify", "-q", source_pin]), &editor)
                    .await
                    .map_err(write_process)?;
                if !output.status.success() {
                    return Err(self.command_conflict_or_failed().await);
                }
            }
            _ => return Err(EffectError::Unavailable),
        }
        self.current_branch_tip(&intent.target).await
    }

    async fn apply_finish(&self, intent: &EffectIntent) -> Result<String, EffectError> {
        let state = self.load_state().await?;
        let old = intent
            .expected_before
            .as_deref()
            .ok_or(EffectError::Conflict)?;
        let source_pin = intent
            .intended_after
            .as_deref()
            .ok_or(EffectError::Conflict)?;
        let strategy = strategy_name(intent)?;
        if strategy != REBASE {
            return self.apply_ref_merge(intent, &intent.source).await;
        }
        let target_checkout = self.target_checkout(&state, &intent.target).await?;
        if let Some(checkout) = &target_checkout
            && (checkout.flags.rebase
                || checkout.flags.merge_head
                || checkout.flags.squash_msg
                || checkout.flags.unmerged)
        {
            return Err(EffectError::Conflict);
        }
        let editor = editor_env();
        let flags = self.flags(&state).await?;
        if flags.rebase {
            if flags.unmerged || !self.rebase_matches(&state, &intent.source, old, source_pin) {
                return Err(EffectError::Conflict);
            }
            if let Some(checkout) = &target_checkout
                && !checkout.clean
            {
                return Err(EffectError::Conflict);
            }
            let output = self
                .run_raw(&args(&["rebase", "--continue"]), &editor)
                .await
                .map_err(write_process)?;
            if !output.status.success() {
                return Err(self.command_conflict_or_failed().await);
            }
        } else {
            if flags.merge_head || flags.squash_msg || flags.unmerged {
                return Err(EffectError::Conflict);
            }
            let Some(target_tip) = state
                .branches
                .get(&intent.target)
                .map(|id| id.as_str().to_owned())
            else {
                return Err(EffectError::Conflict);
            };
            let Some(source_tip) = state
                .branches
                .get(&intent.source)
                .map(|id| id.as_str().to_owned())
            else {
                return Err(EffectError::Conflict);
            };
            if target_tip != old
                || self.head_branch(&state).await?.as_deref() != Some(intent.source.as_str())
            {
                return Err(EffectError::Conflict);
            }
            if source_tip == source_pin {
                if !self.clean_worktree().await? {
                    return Err(EffectError::Conflict);
                }
                if let Some(checkout) = &target_checkout
                    && !checkout.clean
                {
                    return Err(EffectError::Conflict);
                }
                self.git
                    .guard_ignored_paths(&self.path, old, &self.cancel)
                    .await
                    .map_err(read_error)?;
                let output = self
                    .run_raw(&args(&["rebase", "--no-verify", "-q", old]), &editor)
                    .await
                    .map_err(write_process)?;
                if !output.status.success() {
                    return Err(self.command_conflict_or_failed().await);
                }
            } else if !self.rebased_source(old, source_pin, &source_tip).await? {
                return Err(EffectError::Conflict);
            }
        }
        let new_source = self.current_branch_tip(&intent.source).await?;
        let tree = self.commit_details(&new_source).await?.tree;
        if let Some(checkout) = &target_checkout {
            self.transition_target_checkout(
                &checkout.path,
                &intent.target,
                old,
                &new_source,
                &tree,
            )
            .await?;
        } else {
            self.update_branch(&intent.target, &new_source, old).await?;
        }
        Ok(new_source)
    }

    async fn apply_ref_merge(
        &self,
        intent: &EffectIntent,
        source_branch: &str,
    ) -> Result<String, EffectError> {
        let state = self.load_state().await?;
        let old = intent
            .expected_before
            .as_deref()
            .ok_or(EffectError::Conflict)?;
        let source_pin = intent
            .intended_after
            .as_deref()
            .ok_or(EffectError::Conflict)?;
        let Some(target_tip) = state
            .branches
            .get(&intent.target)
            .map(|id| id.as_str().to_owned())
        else {
            return Err(EffectError::Conflict);
        };
        let Some(source_tip) = state
            .branches
            .get(source_branch)
            .map(|id| id.as_str().to_owned())
        else {
            return Err(EffectError::Conflict);
        };
        if source_tip != source_pin || target_tip != old {
            return Err(EffectError::Conflict);
        }
        let strategy = strategy_name(intent)?;
        if strategy == REBASE {
            return Err(EffectError::Conflict);
        }
        let flags = self.flags(&state).await?;
        if flags.rebase || flags.merge_head || flags.squash_msg || flags.unmerged {
            return Err(EffectError::Conflict);
        }
        let target_checkout = self.target_checkout(&state, &intent.target).await?;
        if let Some(checkout) = &target_checkout
            && matches!(strategy, MERGE_COMMIT | NO_FAST_FORWARD)
        {
            return self
                .apply_merge_in_checkout(intent, checkout, old, source_pin, source_branch)
                .await;
        }
        if let Some(checkout) = &target_checkout
            && (checkout.flags.rebase
                || checkout.flags.merge_head
                || checkout.flags.squash_msg
                || checkout.flags.unmerged)
        {
            return Err(EffectError::Conflict);
        }
        let (new, desired_tree) = match strategy {
            FAST_FORWARD => {
                if !self.is_ancestor(old, source_pin).await? {
                    return Err(EffectError::Conflict);
                }
                let tree = self.commit_details(source_pin).await?.tree;
                (source_pin.to_owned(), tree)
            }
            MERGE_COMMIT | NO_FAST_FORWARD => {
                let Some(tree) = self.merge_tree(old, source_pin).await? else {
                    return Err(EffectError::Conflict);
                };
                let message = commit_message(intent, strategy, source_branch);
                let commit = self
                    .commit_tree(&tree, &[old, source_pin], &message)
                    .await?;
                (commit, tree)
            }
            SQUASH => {
                let Some(tree) = self.merge_tree(old, source_pin).await? else {
                    return Err(EffectError::Conflict);
                };
                let message = commit_message(intent, strategy, source_branch);
                let commit = self.commit_tree(&tree, &[old], &message).await?;
                (commit, tree)
            }
            _ => return Err(EffectError::Unavailable),
        };
        if let Some(checkout) = &target_checkout {
            self.transition_target_checkout(
                &checkout.path,
                &intent.target,
                old,
                &new,
                &desired_tree,
            )
            .await?;
        } else {
            self.update_branch(&intent.target, &new, old).await?;
        }
        Ok(new)
    }

    async fn apply_merge_in_checkout(
        &self,
        intent: &EffectIntent,
        checkout: &TargetCheckout,
        old: &str,
        source_pin: &str,
        source_branch: &str,
    ) -> Result<String, EffectError> {
        let strategy = strategy_name(intent)?;
        let message = commit_message(intent, strategy, source_branch);
        if checkout.flags.merge_head {
            if self
                .resolve_in(&checkout.path, "MERGE_HEAD")
                .await?
                .as_deref()
                != Some(source_pin)
                || checkout.flags.unmerged
            {
                return Err(EffectError::Conflict);
            }
            let output = self
                .run_raw_in(
                    &checkout.path,
                    &args(&["commit", "--no-verify", "-m", &message]),
                    &[],
                )
                .await
                .map_err(write_process)?;
            if !output.status.success() {
                return Err(self.command_conflict_or_failed_at(&checkout.path).await);
            }
            let tip = self.current_branch_tip(&intent.target).await?;
            return if tip == old {
                Err(EffectError::Conflict)
            } else {
                Ok(tip)
            };
        }
        if checkout.flags.rebase
            || checkout.flags.squash_msg
            || checkout.flags.unmerged
            || !checkout.clean
        {
            return Err(EffectError::Conflict);
        }
        let output = self
            .run_raw_in(
                &checkout.path,
                &args(&[
                    "merge",
                    "--no-overwrite-ignore",
                    "--no-ff",
                    "--no-verify",
                    "--no-edit",
                    "--no-stat",
                    "-m",
                    &message,
                    source_pin,
                ]),
                &editor_env(),
            )
            .await
            .map_err(write_process)?;
        if !output.status.success() {
            return Err(self.command_conflict_or_failed_at(&checkout.path).await);
        }
        let tip = self.current_branch_tip(&intent.target).await?;
        if tip == old {
            return Err(EffectError::Conflict);
        }
        Ok(tip)
    }

    async fn target_transition_pending(
        &self,
        path: &std::path::Path,
        desired_tree: &str,
    ) -> Result<bool, EffectError> {
        if self.write_tree_in(path).await? != desired_tree {
            return Ok(false);
        }
        let diff = self
            .run_raw_in(
                path,
                &args(&[
                    "diff",
                    "--quiet",
                    "--no-ext-diff",
                    "--ignore-submodules=none",
                    "--",
                ]),
                &[],
            )
            .await?;
        if diff.status.code() != Some(0) {
            return Ok(false);
        }
        let untracked = self
            .run_raw_in(
                path,
                &args(&["ls-files", "--others", "--exclude-standard", "-z"]),
                &[],
            )
            .await?;
        Ok(untracked.status.success() && untracked.stdout.is_empty())
    }

    async fn transition_target_checkout(
        &self,
        path: &std::path::Path,
        branch: &str,
        old: &str,
        new: &str,
        desired_tree: &str,
    ) -> Result<(), EffectError> {
        let state = self.load_state_at(path).await?;
        if self.head_branch(&state).await?.as_deref() != Some(branch)
            || state.branches.get(branch).map(|id| id.as_str()) != Some(old)
        {
            return Err(EffectError::Conflict);
        }
        let flags = self.flags_at(path, &state).await?;
        if flags.rebase || flags.merge_head || flags.squash_msg || flags.unmerged {
            return Err(EffectError::Conflict);
        }
        let pending = self.target_transition_pending(path, desired_tree).await?;
        if !self.clean_worktree_at(path).await? {
            if !pending {
                return Err(EffectError::Conflict);
            }
            if new != old {
                self.update_branch(branch, new, old).await?;
            }
            return Ok(());
        }
        if new == old {
            return Ok(());
        }
        let output = self
            .run_raw_in(path, &args(&["read-tree", "-m", "-u", old, new]), &[])
            .await?;
        if !output.status.success() {
            return Err(EffectError::Conflict);
        }
        match self.update_branch(branch, new, old).await {
            Ok(()) => Ok(()),
            Err(error) => {
                let rollback = self
                    .run_raw_in(path, &args(&["read-tree", "-m", "-u", new, old]), &[])
                    .await;
                match rollback {
                    Ok(output) if output.status.success() => Err(error),
                    _ => Err(EffectError::Unconfirmed),
                }
            }
        }
    }

    async fn current_branch_tip(&self, branch: &str) -> Result<String, EffectError> {
        let location = self
            .git
            .discover(&self.path, &self.cancel)
            .await
            .map_err(read_error)?;
        let branches = self
            .git
            .branches(&location, &self.cancel)
            .await
            .map_err(read_error)?;
        branches
            .get(branch)
            .map(|id| id.as_str().to_owned())
            .ok_or(EffectError::Conflict)
    }

    async fn command_conflict_or_failed(&self) -> EffectError {
        self.command_conflict_or_failed_at(&self.path).await
    }

    async fn command_conflict_or_failed_at(&self, cwd: &std::path::Path) -> EffectError {
        match self.load_state_at(cwd).await {
            Ok(state) => match self.flags_at(cwd, &state).await {
                Ok(flags)
                    if flags.unmerged || flags.rebase || flags.merge_head || flags.squash_msg =>
                {
                    EffectError::Conflict
                }
                Ok(_) => match self.git.repository_dirty(cwd, &self.cancel).await {
                    Ok(true) => EffectError::Conflict,
                    _ => EffectError::Failed,
                },
                Err(_) => EffectError::Failed,
            },
            Err(_) => EffectError::Failed,
        }
    }
}

impl LocalEffects for GitWorkflowEffects {
    fn prepare(
        &mut self,
        plan: &ExecutionPlan,
        step: &ExecutionStep,
    ) -> Result<EffectDraft, EffectError> {
        if step.protected_target {
            return Err(EffectError::Conflict);
        }
        Handle::current().block_on(self.draft(plan, step))
    }

    fn observe(&mut self, intent: &EffectIntent) -> Result<EffectObservation, EffectError> {
        match Handle::current().block_on(self.observe_effect(intent)) {
            Ok(observation) => Ok(observation),
            Err(EffectError::Conflict) => Ok(EffectObservation::Conflict {
                evidence: "prepared effect no longer matches the repository state".to_owned(),
            }),
            Err(error) => Err(error),
        }
    }

    fn apply(&mut self, intent: &EffectIntent) -> Result<String, EffectError> {
        Handle::current().block_on(self.apply_effect(intent))
    }
}

fn strategy_name(intent: &EffectIntent) -> Result<&str, EffectError> {
    intent
        .strategy
        .as_deref()
        .filter(|strategy| {
            matches!(
                *strategy,
                FAST_FORWARD | MERGE_COMMIT | NO_FAST_FORWARD | SQUASH | REBASE
            )
        })
        .ok_or(EffectError::Unavailable)
}

fn commit_message(intent: &EffectIntent, strategy: &str, merge_source: &str) -> String {
    if let Some(message) = intent
        .message
        .as_deref()
        .map(str::trim)
        .filter(|message| !message.is_empty())
    {
        return message.to_owned();
    }
    match intent.action.as_str() {
        "commit" => "Commit staged changes".to_owned(),
        _ if strategy == SQUASH => format!("Squash '{merge_source}' into '{}'", intent.target),
        _ => format!("Merge branch '{merge_source}' into '{}'", intent.target),
    }
}

fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

fn editor_env() -> Vec<(OsString, OsString)> {
    vec![
        (OsString::from("GIT_EDITOR"), OsString::from("true")),
        (
            OsString::from("GIT_SEQUENCE_EDITOR"),
            OsString::from("true"),
        ),
        (OsString::from("GIT_MERGE_AUTOEDIT"), OsString::from("no")),
    ]
}

fn disabled_hooks() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

impl From<ProcessError> for EffectError {
    fn from(error: ProcessError) -> Self {
        match error {
            ProcessError::Cancelled => Self::Cancelled,
            _ => Self::Unavailable,
        }
    }
}

fn write_process(error: ProcessError) -> EffectError {
    write_error(error.into())
}

fn write_error(error: EffectError) -> EffectError {
    match error {
        EffectError::Unavailable => EffectError::Unconfirmed,
        error => error,
    }
}

fn read_error(error: GitError) -> EffectError {
    match ReadError::from(error) {
        ReadError::Cancelled => EffectError::Cancelled,
        ReadError::Changed => EffectError::Conflict,
        _ => EffectError::Unavailable,
    }
}

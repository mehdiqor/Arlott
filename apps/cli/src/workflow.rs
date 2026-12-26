#[path = "workflow_worktree.rs"]
mod worktree;

use crate::{
    commit::{self, Settings},
    output::{Diagnostic, Report},
};
use arlott_application::workflow::{self, Facts, Plan, PlannedStep};
use arlott_domain::workflow::Route;
use arlott_git::{CancellationToken, Git, GitError};
use clap::{Args, Subcommand};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Args)]
pub(super) struct Options {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// List routes from the selected workflow configuration.
    List {
        #[command(flatten)]
        settings: Settings,
    },
    /// Preview or approve an isolated local branch start.
    Start {
        #[command(flatten)]
        options: worktree::StartOptions,
        #[command(flatten)]
        settings: Settings,
    },
    /// Preview or approve removal of a tracked workflow checkout.
    Cleanup {
        #[command(flatten)]
        options: worktree::CleanupOptions,
        #[command(flatten)]
        settings: Settings,
    },
    /// Render a read-only plan against the selected checkout.
    Plan {
        action: String,
        #[arg(long)]
        target: Option<String>,
        #[arg(long)]
        remote: Option<String>,
        #[command(flatten)]
        settings: Settings,
    },
}

impl Options {
    pub fn name(&self) -> &'static str {
        match self.action {
            Action::List { .. } => "workflow list",
            Action::Plan { .. } => "workflow plan",
            Action::Start { .. } => "workflow start",
            Action::Cleanup { .. } => "workflow cleanup",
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
    let result = async {
        let settings = match &options.action {
            Action::List { settings }
            | Action::Plan { settings, .. }
            | Action::Start { settings, .. }
            | Action::Cleanup { settings, .. } => settings,
        };
        let resolved = commit::policy(settings, directory, git, cancel).await?;
        let effective = resolved.config.ok_or_else(|| {
            Diagnostic::invocation(
                "Select a repository configuration or pass --config PATH for a workflow preview."
                    .into(),
            )
        })?;
        let graph = effective
            .workflow()
            .map_err(|error| Diagnostic::config(&error))?;
        match options.action {
            Action::Start { options, .. } => {
                worktree::start(options, directory, git, cancel, &graph, &effective.digest).await
            }
            Action::Cleanup { options, .. } => {
                worktree::cleanup(options, directory, git, cancel, &effective.digest).await
            }
            Action::List { .. } => {
                let routes: Vec<_> = graph.routes().map(route_data).collect();
                Ok(json!({ "profile": graph.profile().name(), "routes": routes }))
            }
            Action::Plan {
                action,
                target,
                remote,
                ..
            } => {
                let first = git
                    .inspect(directory, cancel)
                    .await
                    .map_err(commit::git_diagnostic)?;
                let (branches, staged) = tokio::try_join!(
                    git.branches(&first.location, cancel),
                    git.staged_paths(&first.location, cancel),
                )
                .map_err(commit::git_diagnostic)?;
                let plan = workflow::plan(
                    &graph,
                    &action,
                    target.as_deref(),
                    Facts {
                        snapshot: &first,
                        branches: &branches,
                        staged_changes: !staged.is_empty(),
                        remote: remote.as_deref(),
                        policy_digest: &effective.digest,
                    },
                )
                .map_err(Diagnostic::workflow)?;
                if git
                    .inspect(directory, cancel)
                    .await
                    .map_err(commit::git_diagnostic)?
                    != first
                    || git
                        .branches(&first.location, cancel)
                        .await
                        .map_err(commit::git_diagnostic)?
                        != branches
                {
                    return Err(commit::git_diagnostic(GitError::Changed));
                }
                Ok(plan_data(&plan))
            }
        }
    }
    .await;
    match result {
        Ok(data) => Report::Structured { command, data },
        Err(error) => Report::error(Some(command), error),
    }
}

fn route_data(route: &Route) -> Value {
    json!({
        "action": route.action,
        "sourceRole": route.source,
        "targetRole": route.target,
        "guards": route.guards.iter().map(|guard| guard.name()).collect::<Vec<_>>(),
        "steps": route.steps.iter().map(|step| step.name()).collect::<Vec<_>>(),
        "mode": route.merge.as_ref().map(|merge| merge.mode.name()),
        "strategy": route.merge.as_ref().map(|merge| merge.strategy.name()),
    })
}

fn plan_data(plan: &Plan) -> Value {
    let refs: Vec<_> = plan
        .expected_refs
        .iter()
        .map(|reference| {
            json!({
                "ref": format!("refs/heads/{}", reference.branch),
                "current": reference.current.as_ref().map(|id| id.as_str()),
            })
        })
        .collect();
    let steps: Vec<_> = plan.steps.iter().map(step_data).collect();
    let merge = plan.merge.as_ref().map(|merge| {
        json!({
            "mode": merge.mode.name(),
            "strategy": merge.strategy.name(),
            "approvalThreshold": merge.approval_threshold,
            "requiredChecks": merge.required_checks,
            "cleanup": merge.cleanup,
        })
    });
    json!({
        "profile": plan.profile.name(),
        "action": plan.action,
        "source": plan.source,
        "target": plan.target,
        "repository": plan.repository.to_string_lossy(),
        "worktree": plan.worktree.to_string_lossy(),
        "remote": plan.remote,
        "policyDigest": plan.policy_digest,
        "guards": plan.guards.iter().map(|guard| guard.name()).collect::<Vec<_>>(),
        "expectedRefs": refs,
        "steps": steps,
        "merge": merge,
        "preview": true,
    })
}

fn step_data(step: &PlannedStep) -> Value {
    let (writes, risk, compensation) = step.impact();
    json!({
        "id": step.id,
        "action": step.effect.name(),
        "branch": step.branch,
        "dependsOn": step.depends_on.as_ref().into_iter().collect::<Vec<_>>(),
        "guards": step.guards.iter().map(|guard| guard.name()).collect::<Vec<_>>(),
        "writes": writes,
        "risk": risk,
        "compensation": compensation,
    })
}

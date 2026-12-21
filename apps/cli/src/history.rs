use crate::{
    commit::{self, Settings},
    output::{Diagnostic, Report},
};
use arlott_application::history::{self, Review, Validation};
use arlott_config::time_now;
use arlott_domain::commit::Severity;
use arlott_git::{CancellationToken, Git};
use clap::Args;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Args)]
pub(super) struct History {
    /// Base revision to exclude.
    #[arg(long)]
    base: String,
    /// Head revision to validate.
    #[arg(long)]
    head: String,
    /// Require the base revision to be an ancestor of head for push validation.
    #[arg(long)]
    require_ancestor: bool,
    /// Reject selected commits reachable from this other revision outside the base.
    #[arg(long)]
    forbid_from: Vec<String>,
    #[command(flatten)]
    settings: Settings,
}

#[derive(Args)]
pub(super) struct PullRequest {
    /// Source branch from trusted review metadata.
    #[arg(long)]
    source: String,
    /// Actual target branch from trusted review metadata.
    #[arg(long)]
    target: String,
    /// Reviewed title.
    #[arg(long)]
    title: String,
    /// File containing the review description.
    #[arg(long)]
    body_file: Option<PathBuf>,
    /// Workflow action used to select a configured target.
    #[arg(long, default_value = "feature")]
    action: String,
    /// Explicit target from the calling policy if the configuration has no target.
    #[arg(long)]
    expected_target: Option<String>,
    #[command(flatten)]
    settings: Settings,
}

pub(super) async fn range(
    options: History,
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
) -> Report {
    let result = async {
        let location = git
            .discover(directory, cancel)
            .await
            .map_err(commit::git_diagnostic)?;
        let policy = commit::policy(&options.settings, directory, git, cancel).await?;
        let range = git
            .history(
                &location,
                &options.base,
                &options.head,
                options.require_ancestor,
                &options.forbid_from,
                cancel,
            )
            .await
            .map_err(commit::git_diagnostic)?;
        let mut data = json!({
            "base": range.base.as_str(),
            "head": range.head.as_str(),
            "commitsChecked": range.commits.len(),
            "emptyRange": range.commits.is_empty(),
        });
        let report =
            history::validate_range(&range, &policy.policy, &policy.exceptions, time_now());
        data["appliedExceptions"] = applied(&report);
        Ok::<_, Diagnostic>(Report::History {
            command: "validate history",
            data,
            findings: report.findings,
        })
    }
    .await;
    result.unwrap_or_else(|error| Report::error(Some("validate history"), error))
}

pub(super) async fn review(
    options: PullRequest,
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
) -> Report {
    let result = async {
        let policy = commit::policy(&options.settings, directory, git, cancel).await?;
        let configured = policy
            .config
            .as_ref()
            .and_then(|config| config.value()["merge"][&options.action]["target"].as_str());
        if let (Some(configured), Some(requested)) =
            (configured, options.expected_target.as_deref())
            && configured != requested
        {
            return Err(Diagnostic::invocation(
                "The explicit expected target differs from the configured workflow target.".into(),
            ));
        }
        let target = configured
            .or(options.expected_target.as_deref())
            .ok_or_else(|| {
                Diagnostic::invocation(
                    "Set a workflow merge target or pass --expected-target from trusted policy."
                        .into(),
                )
            })?;
        let body = options
            .body_file
            .as_deref()
            .map(commit::read_message)
            .transpose()?
            .unwrap_or_default();
        let review = Review {
            title: &options.title,
            body: &body,
            source: &options.source,
            target: &options.target,
            expected_target: target,
            source_severity: policy
                .config
                .as_ref()
                .map_or(Severity::Error, |config| config.branch_severity()),
        };
        let report =
            history::validate_review(&review, &policy.policy, &policy.exceptions, time_now());
        let data = json!({
            "source": review.source,
            "target": review.target,
            "expectedTarget": review.expected_target,
            "appliedExceptions": applied(&report),
        });
        Ok::<_, Diagnostic>(Report::History {
            command: "validate pr",
            data,
            findings: report.findings,
        })
    }
    .await;
    result.unwrap_or_else(|error| Report::error(Some("validate pr"), error))
}

fn applied(report: &Validation) -> Value {
    let records: Vec<_> = report
        .applied
        .iter()
        .map(|entry| {
            json!({
                "ruleId": entry.rule,
                "reason": entry.reason,
                "expiresAtUnix": entry.expires_at,
                "commit": entry.commit.as_ref().map(|commit| commit.as_str()),
            })
        })
        .collect();
    json!(records)
}

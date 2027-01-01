use crate::{
    commit::{self, Settings},
    output::{Diagnostic, Report},
};
use arlott_application::release::{self, Baseline, Issue, Plan};
use arlott_domain::release::{Channel, Date, Error, Line, Scheme, Section};
use arlott_git::{CancellationToken, Git};
use arlott_security::Redactor;
use clap::{Args, Subcommand};
use serde_json::{Value, json};
use std::{fmt::Write, path::Path};

#[derive(Args)]
pub(super) struct Release {
    #[command(subcommand)]
    action: ReleaseAction,
}

#[derive(Subcommand)]
enum ReleaseAction {
    /// Compute the next version, tag and changelog without publishing.
    Preview(Options),
    /// Preview or approve transactional manifest edits for a monorepo release.
    Edit(EditOptions),
}

impl Release {
    pub(super) fn name(&self) -> &'static str {
        match self.action {
            ReleaseAction::Preview(_) => "release preview",
            ReleaseAction::Edit(_) => "release edit",
        }
    }
}

#[derive(Args)]
pub(super) struct EditOptions {
    /// Revision whose manifests are edited.
    #[arg(long, default_value = "HEAD")]
    pub(super) head: String,
    /// Seed version changes from these named monorepo projects.
    #[arg(long)]
    pub(super) project: Vec<String>,
    /// Apply the exact plan returned by a preceding preview.
    #[arg(long, value_name = "DIGEST")]
    pub(super) approve: Option<String>,
    #[command(flatten)]
    pub(super) settings: Settings,
}

#[derive(Args)]
pub(super) struct Changelog {
    #[command(subcommand)]
    action: ChangelogAction,
}

#[derive(Subcommand)]
enum ChangelogAction {
    /// Render the changelog for a pinned release preview.
    Generate(Options),
}

#[derive(Args)]
struct Options {
    /// Revision to inspect.
    #[arg(long, default_value = "HEAD")]
    head: String,
    /// Restrict version selection to a semantic major or major.minor line.
    #[arg(long)]
    line: Option<String>,
    /// Select a prerelease channel, such as alpha, beta or rc.
    #[arg(long)]
    channel: Option<String>,
    /// Specify the first version when there is no eligible baseline tag.
    #[arg(long)]
    initial_version: Option<String>,
    /// Specify a proposed version explicitly.
    #[arg(long)]
    version: Option<String>,
    /// Seed version changes from these named monorepo projects.
    #[arg(long)]
    project: Vec<String>,
    /// Override the date used by a calendar policy.
    #[arg(long, value_name = "YYYY-MM-DD")]
    date: Option<String>,
    #[command(flatten)]
    settings: Settings,
}

pub(super) async fn run(
    options: Release,
    cwd: &Path,
    git: &Git,
    cancel: &CancellationToken,
) -> Report {
    match options.action {
        ReleaseAction::Preview(options) => {
            let result = preview_data(options, cwd, git, cancel).await;
            match result {
                Ok(data) => Report::Release {
                    command: "release preview",
                    data,
                },
                Err(error) => Report::error(Some("release preview"), error),
            }
        }
        ReleaseAction::Edit(options) => crate::release_edit::run(options, cwd, git, cancel).await,
    }
}

async fn preview_data(
    raw: Options,
    cwd: &Path,
    git: &Git,
    cancel: &CancellationToken,
) -> Result<Value, Diagnostic> {
    let resolved = commit::policy(&raw.settings, cwd, git, cancel).await?;
    let policy = resolved
        .config
        .as_ref()
        .map(|config| config.release_policy())
        .transpose()
        .map_err(|error| Diagnostic::config(&error))?
        .unwrap_or_default();
    let channel = raw
        .channel
        .as_deref()
        .map(Channel::create)
        .transpose()
        .map_err(Diagnostic::release)?;
    let line = raw
        .line
        .as_deref()
        .map(Line::create)
        .transpose()
        .map_err(Diagnostic::release)?;
    let specification = resolved
        .config
        .as_ref()
        .map(|config| config.monorepo())
        .transpose()
        .map_err(|error| Diagnostic::config(&error))?
        .flatten();
    if let Some(specification) = specification {
        if policy.scheme != Scheme::Semver
            || channel.is_some()
            || line.is_some()
            || raw.date.is_some()
            || raw.initial_version.is_some()
            || raw.version.is_some()
        {
            return Err(Diagnostic::invocation(
                "Use stable semantic project versions and configured tag patterns for a monorepo preview.".into(),
            ));
        }
        let location = git
            .discover(cwd, cancel)
            .await
            .map_err(commit::git_diagnostic)?;
        let tags = git
            .release_tags(&location, &raw.head, cancel)
            .await
            .map_err(commit::git_diagnostic)?;
        return crate::monorepo::plan(
            crate::monorepo::Request {
                specification,
                policy: &policy,
                messages: &resolved.policy,
                selected: &raw.project,
                digest: resolved
                    .config
                    .as_ref()
                    .map(|config| config.digest.as_str()),
                tags: &tags,
                location: &location,
            },
            git,
            cancel,
        )
        .await;
    }
    if !raw.project.is_empty() {
        return Err(Diagnostic::invocation(
            "Use --project with a configured monorepo.".into(),
        ));
    }
    let date = match (policy.scheme, raw.date.as_deref()) {
        (Scheme::Calendar, Some(date)) => Some(
            date.parse::<Date>()
                .map_err(|_| Diagnostic::release(Error::MissingCalendarDate))?,
        ),
        (Scheme::Calendar, None) => arlott_config::calendar_today(&policy.calendar_zone),
        (_, Some(_)) => {
            return Err(Diagnostic::invocation(
                "Use --date with a calendar version policy.".into(),
            ));
        }
        (_, None) => None,
    };
    let options = release::Options {
        channel: channel.as_ref(),
        line,
        initial: raw.initial_version.as_deref(),
        explicit: raw.version.as_deref(),
        date,
    };
    let location = git
        .discover(cwd, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    let tags = git
        .release_tags(&location, &raw.head, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    let baselines =
        release::baselines(&tags.reachable, &policy, &options).map_err(Diagnostic::release)?;
    let commits = git
        .release_commits(&location, baselines.change_base(), &tags.head, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    let plan = release::plan(
        tags.head.clone(),
        baselines,
        &commits,
        &policy,
        &resolved.policy,
        &options,
    )
    .map_err(|issue| match issue {
        Issue::Rule(error) => Diagnostic::release(error),
        Issue::Message { commit } => Diagnostic::release_message(&commit),
    })?;
    if let Some(tag) = &plan.tag
        && git
            .tag_exists(&location, tag, cancel)
            .await
            .map_err(commit::git_diagnostic)?
    {
        return Err(Diagnostic::release(Error::ExistingTag));
    }
    let current_tags = git
        .release_tags(&location, plan.head.as_str(), cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    if current_tags != tags {
        return Err(commit::git_diagnostic(arlott_git::GitError::Changed));
    }
    let digest = resolved
        .config
        .as_ref()
        .map(|config| config.digest.as_str());
    Ok(plan_data(&plan, digest, &options))
}

pub(super) async fn changelog(
    options: Changelog,
    cwd: &Path,
    git: &Git,
    cancel: &CancellationToken,
) -> Report {
    let ChangelogAction::Generate(options) = options.action;
    match preview_data(options, cwd, git, cancel).await {
        Ok(data) => Report::Release {
            command: "changelog generate",
            data,
        },
        Err(error) => Report::error(Some("changelog generate"), error),
    }
}

fn baseline_data(baseline: &Baseline<'_>) -> Value {
    json!({
        "tag": baseline.tag.name,
        "version": baseline.version.to_string(),
        "commit": baseline.tag.commit.as_str(),
        "annotation": baseline.tag.annotation.as_ref().map(|id| id.as_str()),
    })
}

fn plan_data(
    plan: &Plan<'_>,
    policy_digest: Option<&str>,
    options: &release::Options<'_>,
) -> Value {
    json!({
        "head": plan.head.as_str(),
        "baseline": plan.baselines.current.as_ref().map(baseline_data),
        "stableBaseline": plan.baselines.stable.as_ref().map(baseline_data),
        "policyDigest": policy_digest,
        "channel": options.channel.map(Channel::name),
        "date": options.date.map(|date| date.to_string()),
        "bump": plan.bump.name(),
        "version": plan.version.as_ref().map(ToString::to_string),
        "tag": plan.tag,
        "releaseRequired": plan.version.is_some(),
        "changes": plan.changes.iter().map(|change| json!({
            "commit": change.commit.as_str(),
            "section": change.section.name(),
            "bump": change.bump.name(),
            "subject": Redactor::default().text(&change.subject),
        })).collect::<Vec<_>>(),
        "changelog": markdown(plan),
        "preview": true,
    })
}

fn markdown(plan: &Plan<'_>) -> String {
    let Some(version) = &plan.version else {
        return String::new();
    };
    let mut body = format!("## {version}");
    for section in [
        Section::Breaking,
        Section::Features,
        Section::Fixes,
        Section::Other,
    ] {
        let mut changes = plan
            .changes
            .iter()
            .filter(|change| change.section == section)
            .peekable();
        if changes.peek().is_none() {
            continue;
        }
        let _ = write!(body, "\n\n### {}\n", section.name());
        for change in changes {
            let title = markdown_text(&change.subject);
            let _ = write!(body, "\n- {} (`{}`)", title, change.commit.as_str());
        }
    }
    body
}

pub(super) fn markdown_text(value: &str) -> String {
    Redactor::default()
        .text(value)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('`', "\\`")
}

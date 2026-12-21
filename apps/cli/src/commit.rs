use crate::output::{Diagnostic, Report};
use arlott_application::inspection::{self, InspectionError};
use arlott_config::ConfigError;
use arlott_domain::commit::{Policy, Template};
use arlott_git::{CancellationToken, Git, GitError, ProcessError};
use clap::Args;
use serde_json::json;
use std::{
    fs::File,
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
};

const MESSAGE_LIMIT: u64 = 256 * 1024;

#[derive(Args)]
pub(super) struct Validate {
    /// Read a commit message file.
    #[arg(long, value_name = "PATH")]
    file: PathBuf,
    #[command(flatten)]
    settings: Settings,
}

#[derive(Args)]
pub(super) struct Preview {
    /// Render the template and evaluate it without creating a commit.
    #[arg(long, visible_alias = "dry-run", required = true)]
    preview: bool,
    /// Set the commit type or Gitmoji intention.
    #[arg(long = "type")]
    kind: Option<String>,
    #[arg(long)]
    scope: Option<String>,
    #[arg(long)]
    subject: Option<String>,
    #[arg(long)]
    body: Option<String>,
    #[arg(long)]
    issue: Option<String>,
    #[arg(long, value_name = "DESCRIPTION")]
    breaking: Option<String>,
    #[command(flatten)]
    settings: Settings,
}

#[derive(Args)]
pub(super) struct Settings {
    /// Select a commit policy file.
    #[arg(long, value_name = "PATH")]
    pub(super) config: Option<PathBuf>,
    /// Enforce mandatory rules from a trusted policy file.
    #[arg(long, value_name = "PATH")]
    pub(super) trusted: Option<PathBuf>,
}

impl Preview {
    pub fn fill_interactive(&mut self, non_interactive: bool) -> Result<(), Diagnostic> {
        if self.kind.is_some() && self.subject.is_some() {
            return Ok(());
        }
        if non_interactive || !io::stdin().is_terminal() || !io::stderr().is_terminal() {
            return Err(Diagnostic::invocation(
                "Supply --type and --subject for a non-interactive preview.".into(),
            ));
        }
        if self.kind.is_none() {
            self.kind = Some(prompt("Type or Gitmoji")?);
        }
        if self.scope.is_none() {
            self.scope = Some(prompt("Scope (optional)")?).filter(|scope| !scope.is_empty());
        }
        if self.subject.is_none() {
            self.subject = Some(prompt("Subject")?);
        }
        if self.body.is_none() {
            self.body = Some(prompt("Body (optional)")?).filter(|body| !body.is_empty());
        }
        if self.issue.is_none() {
            self.issue =
                Some(prompt("Issue reference (optional)")?).filter(|issue| !issue.is_empty());
        }
        Ok(())
    }
}

fn prompt(label: &str) -> Result<String, Diagnostic> {
    let failure = || Diagnostic::invocation("Could not read the commit template input.".into());
    let mut stderr = io::stderr().lock();
    write!(stderr, "{label}> ")
        .and_then(|()| stderr.flush())
        .map_err(|_| failure())?;
    let mut value = String::new();
    if io::stdin().read_line(&mut value).map_err(|_| failure())? == 0 {
        return Err(failure());
    }
    Ok(value.trim_end_matches(['\r', '\n']).to_owned())
}

pub(super) async fn validate(
    options: Validate,
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
) -> Report {
    let result = async {
        let policy = policy(&options.settings, directory, git, cancel)
            .await?
            .policy;
        let message = read_message(&options.file)?;
        Ok::<_, Diagnostic>(commit_report("validate commit", &message, &policy, false))
    }
    .await;
    result.unwrap_or_else(|error| Report::error(Some("validate commit"), error))
}

pub(super) async fn preview(
    mut options: Preview,
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
) -> Report {
    let result = async {
        let policy = policy(&options.settings, directory, git, cancel)
            .await?
            .policy;
        if options.scope.is_none() && policy.infer_scope {
            let git_location = git
                .discover(directory, cancel)
                .await
                .map_err(git_diagnostic)?;
            let paths = git
                .staged_paths(&git_location, cancel)
                .await
                .map_err(git_diagnostic)?;
            options.scope = infer_scope(&paths);
        }
        let template = Template {
            kind: options.kind.unwrap_or_default(),
            scope: options.scope,
            subject: options.subject.unwrap_or_default(),
            issue: options.issue.filter(|issue| !issue.is_empty()),
            body: options.body.filter(|body| !body.is_empty()),
            breaking: options.breaking.filter(|breaking| !breaking.is_empty()),
        };
        if [&template.kind, &template.subject]
            .into_iter()
            .map(String::as_str)
            .chain(template.scope.as_deref())
            .any(|field| field.contains(['\n', '\r', '\0']))
        {
            return Err(Diagnostic::invocation(
                "Use a single line for the type, scope and subject.".into(),
            ));
        }
        let message = inspection::preview_commit(&template, &policy);
        Ok::<_, Diagnostic>(commit_report("commit", &message, &policy, true))
    }
    .await;
    result.unwrap_or_else(|error| Report::error(Some("commit"), error))
}

fn infer_scope(paths: &[Vec<u8>]) -> Option<String> {
    fn root(path: &[u8]) -> Option<&str> {
        let slash = path.iter().position(|byte| *byte == b'/')?;
        std::str::from_utf8(&path[..slash]).ok().filter(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
        })
    }
    let first = root(paths.first()?)?;
    paths
        .iter()
        .all(|path| root(path) == Some(first))
        .then(|| first.to_owned())
}

pub(super) fn read_message(path: &Path) -> Result<String, Diagnostic> {
    let failure = || {
        Diagnostic::invocation(format!(
            "Could not read a UTF-8 commit message from {}.",
            path.display()
        ))
    };
    if !std::fs::metadata(path).map_err(|_| failure())?.is_file() {
        return Err(failure());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MESSAGE_LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|_| failure())?;
    if bytes.len() > MESSAGE_LIMIT as usize {
        return Err(Diagnostic::invocation(
            "Keep the commit message under 256 KiB.".into(),
        ));
    }
    String::from_utf8(bytes).map_err(|_| failure())
}

pub(super) struct ResolvedPolicy {
    pub policy: Policy,
    pub config: Option<arlott_config::EffectiveConfig>,
    pub exceptions: Vec<arlott_application::history::Exception>,
}

pub(super) async fn policy(
    settings: &Settings,
    directory: &Path,
    git: &Git,
    cancel: &CancellationToken,
) -> Result<ResolvedPolicy, Diagnostic> {
    let path = match &settings.config {
        Some(path) => Some(path.clone()),
        None => match git.discover(directory, cancel).await {
            Ok(location) => match location.worktree {
                Some(worktree) => match arlott_config::discover(&worktree) {
                    Ok(file) => Some(file),
                    Err(ConfigError::Missing(_)) => None,
                    Err(error) => return Err(Diagnostic::config(&error)),
                },
                None => None,
            },
            Err(GitError::OutsideRepository) => None,
            Err(GitError::Process(ProcessError::Spawn(error)))
                if error.kind() == io::ErrorKind::NotFound
                    && !directory.ancestors().any(|path| path.join(".git").exists()) =>
            {
                None
            }
            Err(error) => return Err(git_diagnostic(error)),
        },
    };
    let Some(path) = path.as_deref().or(settings.trusted.as_deref()) else {
        return Ok(ResolvedPolicy {
            policy: Policy::default(),
            config: None,
            exceptions: Vec::new(),
        });
    };
    let project = arlott_config::read(path).map_err(|error| Diagnostic::config(&error))?;
    let trusted = settings
        .trusted
        .as_deref()
        .map(arlott_config::read)
        .transpose()
        .map_err(|error| Diagnostic::config(&error))?;
    let effective = arlott_config::resolve(&project, None, &[], trusted.as_ref())
        .map_err(|error| Diagnostic::config(&error))?;
    let policy = effective
        .commit_policy()
        .map_err(|error| Diagnostic::config(&error))?;
    let exceptions = match trusted {
        Some(trusted) => arlott_config::resolve(&trusted, None, &[], None)
            .and_then(|config| config.exceptions())
            .map_err(|error| Diagnostic::config(&error))?,
        None => Vec::new(),
    };
    Ok(ResolvedPolicy {
        policy,
        config: Some(effective),
        exceptions,
    })
}

pub(super) fn git_diagnostic(error: GitError) -> Diagnostic {
    match error {
        GitError::IncompleteHistory(reason) => Diagnostic::incomplete_history(reason),
        _ => Diagnostic::inspection(InspectionError::Git(error.into())),
    }
}

fn commit_report(command: &'static str, text: &str, policy: &Policy, preview: bool) -> Report {
    let report = inspection::validate_commit(text, policy);
    let mut data = json!({ "preview": preview });
    if let Some(message) = report.message {
        data["type"] = json!(message.kind);
        data["scopes"] = json!(message.scopes);
        data["breaking"] = json!(message.breaking());
        data["breakingHeader"] = json!(message.breaking_header);
        data["breakingFooter"] = json!(message.breaking_footer());
    }
    if preview {
        data["message"] = json!(text);
    }
    Report::Commit {
        command,
        data,
        findings: report.findings,
    }
}

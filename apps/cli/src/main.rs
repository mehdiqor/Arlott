mod commit;
mod config;
mod history;
mod hooks;
mod monorepo;
mod output;
mod release;
mod release_edit;
mod trust;
mod workflow;
mod worktree;

use arlott_application::inspection;
use arlott_git::{CancellationToken, Git};
use clap::{ColorChoice, CommandFactory, Parser, Subcommand, error::ErrorKind};
use output::{Diagnostic, Report};
use std::{env, ffi::OsString, path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(version, about = "Offline Git workflow checks", color = ColorChoice::Never)]
struct Cli {
    #[arg(
        long,
        global = true,
        value_name = "PATH",
        help = "Select a repository directory"
    )]
    repo: Option<PathBuf>,
    #[arg(long, global = true, help = "Write a JSON result")]
    json: bool,
    #[arg(long, global = true, help = "Use plain text without color")]
    no_color: bool,
    #[arg(long, global = true, help = "Disable interactive prompts")]
    non_interactive: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Check the installed Git executable.
    Doctor,
    /// Show the selected repository and checkout state.
    Status,
    /// Validate, inspect or preview migration of configuration.
    Config(config::Options),
    /// Build and check a commit message template.
    Commit(commit::Preview),
    /// List and preview guarded workflow transitions.
    Workflow(workflow::Options),
    /// Inspect and manage content-bound trust grants.
    Trust(trust::Options),
    /// Install, inspect and repair owned Git hook dispatchers.
    Hooks(hooks::Options),
    /// List, create, remove and prune worktrees.
    Worktree(worktree::Options),
    /// Preview a versioned release.
    Release(release::Release),
    /// Generate a release changelog preview.
    Changelog(release::Changelog),
    /// Run offline checks.
    Validate {
        #[command(subcommand)]
        check: Check,
    },
}

#[derive(Subcommand)]
enum Check {
    /// Validate the current branch or an explicit branch name from CI.
    Branch { name: Option<String> },
    /// Validate a commit message file.
    Commit(commit::Validate),
    /// Validate the commits in a pinned range.
    History(history::History),
    /// Validate supplied pull request text and branch metadata offline.
    Pr(history::PullRequest),
}

impl Command {
    fn name(&self) -> &'static str {
        match self {
            Self::Doctor => "doctor",
            Self::Status => "status",
            Self::Commit(_) => "commit",
            Self::Config(options) => options.name(),
            Self::Trust(options) => options.name(),
            Self::Hooks(options) => options.name(),
            Self::Worktree(options) => options.name(),
            Self::Release(options) => options.name(),
            Self::Changelog(_) => "changelog generate",
            Self::Workflow(options) => options.name(),
            Self::Validate {
                check: Check::Branch { .. },
            } => "validate branch",
            Self::Validate {
                check: Check::Commit(_),
            } => "validate commit",
            Self::Validate {
                check: Check::History(_),
            } => "validate history",
            Self::Validate {
                check: Check::Pr(_),
            } => "validate pr",
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().collect();
    let json = args
        .iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "--json");
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            return print_result(error.print(), 0);
        }
        Err(error) => {
            if json {
                return report_exit(
                    Report::error(None, Diagnostic::invocation(error.to_string())),
                    true,
                );
            }
            return print_result(error.print(), 2);
        }
    };

    let Some(mut command) = cli.command else {
        let mut help = Cli::command();
        return print_result(help.print_help(), 0);
    };

    if let Command::Commit(options) = &mut command
        && let Err(error) = options.fill_interactive(cli.non_interactive || cli.json)
    {
        return report_exit(Report::error(Some("commit"), error), cli.json);
    }
    let cancellation = CancellationToken::new();
    let work = execute(command, cli.repo, &cancellation);
    tokio::pin!(work);
    let report = tokio::select! {
        result = &mut work => result,
        signal = tokio::signal::ctrl_c() => {
            if signal.is_ok() {
                cancellation.cancel();
            }
            work.await
        }
    };
    report_exit(report, cli.json)
}

async fn execute(
    command: Command,
    repository: Option<PathBuf>,
    cancel: &CancellationToken,
) -> Report {
    let name = command.name();
    let directory = match repository.map_or_else(env::current_dir, Ok) {
        Ok(directory) if directory.is_dir() => directory,
        _ => {
            return Report::error(
                Some(name),
                Diagnostic::invocation("Select an existing directory with --repo PATH.".into()),
            );
        }
    };

    let git = Git::default();
    let reader = git.reader(cancel);
    let result = match command {
        Command::Doctor => inspection::doctor(&reader, &directory)
            .await
            .map(Report::Doctor),
        Command::Config(options) => return config::run(options, &directory, &git, cancel).await,
        Command::Commit(options) => {
            return commit::preview(options, &directory, &git, cancel).await;
        }
        Command::Validate {
            check: Check::Commit(options),
        } => return commit::validate(options, &directory, &git, cancel).await,
        Command::Validate {
            check: Check::History(options),
        } => return history::range(options, &directory, &git, cancel).await,
        Command::Validate {
            check: Check::Pr(options),
        } => return history::review(options, &directory, &git, cancel).await,
        Command::Workflow(options) => {
            return workflow::run(options, &directory, &git, cancel).await;
        }
        Command::Trust(options) => return trust::run(options, &directory, &git, cancel).await,
        Command::Hooks(options) => return hooks::run(options, &directory, &git, cancel).await,
        Command::Worktree(options) => {
            return worktree::run(options, &directory, &git, cancel).await;
        }
        Command::Release(options) => {
            return release::run(options, &directory, &git, cancel).await;
        }
        Command::Changelog(options) => {
            return release::changelog(options, &directory, &git, cancel).await;
        }
        Command::Status => inspection::status(&reader, &directory)
            .await
            .map(Report::Status),
        Command::Validate {
            check: Check::Branch { name },
        } => inspection::validate_branch(&reader, &directory, name)
            .await
            .map(Report::Branch),
    };
    result.unwrap_or_else(|error| Report::error(Some(name), Diagnostic::inspection(error)))
}

fn report_exit(report: Report, json: bool) -> ExitCode {
    print_result(report.write(json), report.exit_code())
}

fn print_result(result: std::io::Result<()>, exit: u8) -> ExitCode {
    ExitCode::from(if result.is_ok() { exit } else { 7 })
}

use crate::output::{Diagnostic, Report};
use arlott_config::{ConfigError, EffectiveConfig, Migration};
use arlott_git::{CancellationToken, Git};
use clap::{Args, Subcommand};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Args)]
pub(super) struct Options {
    /// Select a configuration file for read-only inspection.
    #[arg(long, global = true, value_name = "PATH")]
    file: Option<PathBuf>,
    /// Apply global preferences before project configuration.
    #[arg(long, global = true, value_name = "PATH")]
    global_preferences: Option<PathBuf>,
    /// Apply an additional preferences file in argument order.
    #[arg(long, global = true, value_name = "PATH")]
    overlay: Vec<PathBuf>,
    /// Enforce the policy of a configuration supplied from a trusted source.
    #[arg(long, global = true, value_name = "PATH")]
    trusted: Option<PathBuf>,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Validate a configuration and its trusted constraints.
    Validate,
    /// Show normalized configuration.
    Show {
        /// Include the winning source for each field.
        #[arg(long)]
        explain: bool,
    },
    /// Preview a field-level schema migration.
    Migrate,
}

impl Options {
    pub fn name(&self) -> &'static str {
        match self.action {
            Action::Validate => "config validate",
            Action::Show { .. } => "config show",
            Action::Migrate => "config migrate",
        }
    }
}

pub(super) async fn run(
    options: Options,
    directory: &Path,
    git: &Git,
    cancellation: &CancellationToken,
) -> Report {
    let command = options.name();
    if matches!(options.action, Action::Migrate)
        && (!options.overlay.is_empty()
            || options.trusted.is_some()
            || options.global_preferences.is_some())
    {
        return Report::error(
            Some(command),
            Diagnostic::invocation(
                "Migration previews take one file. Omit the preference and trusted policy options."
                    .into(),
            ),
        );
    }
    let path = match &options.file {
        Some(file) => file.clone(),
        None => {
            let worktree = match git.discover(directory, cancellation).await {
                Ok(location) => location.worktree,
                Err(error) => {
                    return Report::error(
                        Some(command),
                        Diagnostic::inspection(
                            arlott_application::inspection::InspectionError::Git(error.into()),
                        ),
                    );
                }
            };
            let Some(worktree) = worktree else {
                return Report::error(
                    Some(command),
                    Diagnostic::invocation("Select a worktree or pass --file PATH.".into()),
                );
            };
            match arlott_config::discover(&worktree) {
                Ok(file) => file,
                Err(error) => return Report::error(Some(command), Diagnostic::config(&error)),
            }
        }
    };
    let operation = tokio::task::spawn_blocking(move || evaluate(options, &path));
    tokio::select! {
        biased;
        () = cancellation.cancelled() => Report::error(Some(command), Diagnostic::inspection(
            arlott_application::inspection::InspectionError::Git(arlott_application::git::ReadError::Cancelled),
        )),
        result = operation => result.unwrap_or_else(|_| Report::error(Some(command), Diagnostic::config(&ConfigError::Schema))),
    }
}

fn evaluate(options: Options, path: &Path) -> Report {
    let command = options.name();
    match report(options, path) {
        Ok(data) => Report::Config { command, data },
        Err(error) => Report::error(Some(command), Diagnostic::config(&error)),
    }
}

fn report(options: Options, path: &Path) -> Result<Value, ConfigError> {
    let document = arlott_config::read(path)?;
    let explain = match options.action {
        Action::Migrate => return arlott_config::migration_preview(&document).map(migration_data),
        Action::Validate => None,
        Action::Show { explain } => Some(explain),
    };
    let overlays: Result<Vec<_>, _> = options
        .overlay
        .iter()
        .map(|path| arlott_config::read(path))
        .collect();
    let trusted = options
        .trusted
        .as_deref()
        .map(arlott_config::read)
        .transpose()?;
    let global = options
        .global_preferences
        .as_deref()
        .map(arlott_config::read)
        .transpose()?;
    let resolved =
        arlott_config::resolve(&document, global.as_ref(), &overlays?, trusted.as_ref())?;
    match explain {
        Some(explain) => Ok(show_data(resolved, explain)),
        None => Ok(json!({ "digest": resolved.digest })),
    }
}

fn show_data(resolved: EffectiveConfig, explain: bool) -> Value {
    let mut data = json!({ "digest": resolved.digest, "policy": resolved.redacted() });
    if explain {
        let provenance: serde_json::Map<String, Value> = resolved.provenance.iter().map(|(path, source)| {
            (path.clone(), json!({ "file": source.file.to_string_lossy(), "line": source.line, "column": source.column }))
        }).collect();
        data["provenance"] = Value::Object(provenance);
    }
    data
}

fn migration_data(migration: Migration) -> Value {
    let changes: Vec<_> = migration.changes.into_iter().map(|change| {
        json!({ "field": change.field, "previous": change.previous, "proposed": change.proposed })
    }).collect();
    json!({ "from": migration.from, "to": migration.to, "changes": changes, "preview": true })
}

use crate::{
    commit,
    output::{Diagnostic, Report},
};
use arlott_git::{CancellationToken, Git};
use arlott_security::{Capability, ManifestInput, OsStore, Redactor, SecurityError};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Args)]
pub(super) struct Options {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Show the current content manifest without writing a grant.
    Inspect(Inputs),
    /// Recompute the manifest and check its external grant.
    Status(Inputs),
    /// Store an expiring grant for a reviewed manifest digest.
    Grant {
        #[command(flatten)]
        inputs: Inputs,
        #[arg(long)]
        digest: String,
        #[arg(long)]
        expires_in_seconds: u64,
    },
    /// Remove an external grant for this repository and task.
    Revoke {
        #[arg(long)]
        task: String,
        #[arg(long, default_value = "local")]
        principal: String,
    },
}

#[derive(Args)]
struct Inputs {
    /// Stable task name under the selected repository.
    #[arg(long)]
    task: String,
    #[arg(long, default_value = "local")]
    principal: String,
    /// Executable path or name resolved through the user PATH.
    #[arg(long, value_name = "PATH")]
    executable: PathBuf,
    /// Worktree-relative working directory.
    #[arg(long, default_value = ".")]
    working_directory: PathBuf,
    /// Bind the effective policy digest reported by config validate.
    #[arg(long)]
    policy_digest: String,
    #[arg(long, allow_hyphen_values = true)]
    argument: Vec<String>,
    /// Bind the name of an allowed environment variable.
    #[arg(long, value_name = "NAME")]
    allow_env: Vec<String>,
    /// Bind one worktree-relative script.
    #[arg(long, value_name = "PATH")]
    script: Vec<PathBuf>,
    /// Bind one worktree-relative dependency.
    #[arg(long, value_name = "PATH")]
    dependency: Vec<PathBuf>,
    #[arg(long, value_enum, default_value = "native-process")]
    capability: Vec<RequestedCapability>,
}

#[derive(Clone, Copy, ValueEnum)]
enum RequestedCapability {
    NativeProcess,
    ReadWorktree,
    WriteWorktree,
    Network,
    Credential,
}

impl From<RequestedCapability> for Capability {
    fn from(value: RequestedCapability) -> Self {
        match value {
            RequestedCapability::NativeProcess => Self::NativeProcess,
            RequestedCapability::ReadWorktree => Self::ReadWorktree,
            RequestedCapability::WriteWorktree => Self::WriteWorktree,
            RequestedCapability::Network => Self::Network,
            RequestedCapability::Credential => Self::Credential,
        }
    }
}

impl Options {
    pub fn name(&self) -> &'static str {
        match &self.action {
            Action::Inspect(_) => "trust inspect",
            Action::Status(_) => "trust status",
            Action::Grant { .. } => "trust grant",
            Action::Revoke { .. } => "trust revoke",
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
    let location = match git.discover(directory, cancel).await {
        Ok(location) => location,
        Err(error) => return Report::error(Some(command), commit::git_diagnostic(error)),
    };
    let cancellation = cancel.clone();
    let operation =
        tokio::task::spawn_blocking(move || evaluate(options.action, location, &cancellation));
    let result = operation
        .await
        .unwrap_or(Err(SecurityError::StoreUnavailable));
    match result {
        Ok(data) => Report::Structured { command, data },
        Err(error) => Report::error(Some(command), Diagnostic::security(error)),
    }
}

fn evaluate(
    action: Action,
    repository: arlott_application::git::RepositoryLocation,
    cancel: &CancellationToken,
) -> Result<Value, SecurityError> {
    if cancel.is_cancelled() {
        return Err(SecurityError::Cancelled);
    }
    let store = OsStore;
    let (inputs, purpose) = match action {
        Action::Inspect(inputs) => (inputs, Purpose::Inspect),
        Action::Status(inputs) => (inputs, Purpose::Status),
        Action::Grant {
            inputs,
            digest,
            expires_in_seconds,
        } => (
            inputs,
            Purpose::Grant {
                digest,
                expires_in_seconds,
            },
        ),
        Action::Revoke { task, principal } => {
            arlott_security::revoke(&store, &repository.common_dir, &principal, &task)?;
            return Ok(json!({ "revoked": true }));
        }
    };
    let worktree = repository.worktree.ok_or(SecurityError::InvalidManifest)?;
    let redactor = Redactor::for_environment(&inputs.allow_env)?;
    let mut capabilities: Vec<Capability> = inputs
        .capability
        .into_iter()
        .map(Capability::from)
        .collect();
    capabilities.push(Capability::NativeProcess);
    let input = ManifestInput {
        repository: repository.common_dir,
        worktree,
        working_directory: inputs.working_directory,
        principal: inputs.principal,
        task: inputs.task,
        policy_digest: inputs.policy_digest,
        executable: inputs.executable,
        arguments: inputs.argument,
        environment_names: inputs.allow_env,
        scripts: inputs.script,
        dependencies: inputs.dependency,
        capabilities,
    };
    match purpose {
        Purpose::Inspect => {
            let manifest = arlott_security::capture(&input, &redactor)?;
            Ok(json!({ "manifest": manifest.presentation() }))
        }
        Purpose::Status => {
            let now = UNIX_EPOCH
                .elapsed()
                .map_err(|_| SecurityError::InvalidManifest)?
                .as_secs();
            let verified = arlott_security::authorize(&store, &input, &redactor, now)?;
            Ok(json!({ "granted": true, "manifest": verified.presentation() }))
        }
        Purpose::Grant {
            digest,
            expires_in_seconds,
        } => {
            let now = UNIX_EPOCH
                .elapsed()
                .map_err(|_| SecurityError::InvalidManifest)?
                .as_secs();
            let expires = now
                .checked_add(expires_in_seconds)
                .ok_or(SecurityError::InvalidManifest)?;
            let verified =
                arlott_security::grant(&store, &input, &redactor, &digest, expires, now, || {
                    cancel.is_cancelled()
                })?;
            Ok(
                json!({ "granted": true, "expiresAtUnix": expires, "manifest": verified.presentation() }),
            )
        }
    }
}

enum Purpose {
    Inspect,
    Status,
    Grant {
        digest: String,
        expires_in_seconds: u64,
    },
}

//! Owned Git hook dispatchers with ownership-checked restoration.
//!
//! This is the T12 local foundation: it chains existing hooks, detects other
//! hook managers, installs repository- or global-scope dispatchers only with
//! the required consent and reports or repairs owned installations without
//! guessing about external changes.

use crate::{CancellationToken, Git, GitError};
use arlott_application::git::RepositorySnapshot;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const DISPATCHER_VERSION: u32 = 2;
const STATE_LIMIT: u64 = 64 * 1024;
const MANAGER_SCAN_LIMIT: u64 = 64 * 1024;
const REPAIR_STATE_LIMIT: u64 = 1024 * 1024;
const REPAIR_PENDING_FILE: &str = "arlott-hook-repair.json";
const INSTALL_PENDING_FILE: &str = "hook-installing.json";
const STATE_FILE_NAME: &str = "hook-installation.json";
const REMOVAL_FILE_NAME: &str = "hook-removal.json";
const DEFAULT_HOOK_EVENTS: &[&str] = &[
    "commit-msg",
    "post-checkout",
    "post-commit",
    "post-merge",
    "post-rewrite",
    "pre-commit",
    "pre-merge-commit",
    "pre-push",
    "pre-rebase",
    "prepare-commit-msg",
];
const LEFTHOOK_CONFIG_FILES: &[&str] = &[
    ".lefthook-local.yml",
    ".lefthook-local.yaml",
    ".lefthook.yaml",
    ".lefthook.yml",
    "lefthook-local.yaml",
    "lefthook-local.yml",
    "lefthook.yaml",
    "lefthook.yml",
];
const PRE_COMMIT_CONFIG_FILES: &[&str] = &[".pre-commit-config.yaml", ".pre-commit-config.yml"];

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HookFile {
    pub event: String,
    pub sha256: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HookInstallation {
    pub version: u32,
    pub configured_hooks_path: String,
    pub previous_local_hooks_path: Option<String>,
    pub chained_hooks_directory: String,
    pub dispatcher_directory: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_path: Option<String>,
    pub files: Vec<HookFile>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorktreeHookInstallation {
    pub version: u32,
    pub configured_hooks_path: String,
    pub previous_worktree_hooks_path: Option<String>,
    pub chained_hooks_directory: String,
    pub dispatcher_directory: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_path: Option<String>,
    pub files: Vec<HookFile>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GlobalHookInstallation {
    pub version: u32,
    pub configured_hooks_path: String,
    pub previous_global_hooks_path: Option<String>,
    pub dispatcher_directory: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_path: Option<String>,
    pub files: Vec<HookFile>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookInstallOutcome {
    pub installation: HookInstallation,
    pub changed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorktreeHookInstallOutcome {
    pub installation: WorktreeHookInstallation,
    pub changed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GlobalHookInstallOutcome {
    pub installation: GlobalHookInstallation,
    pub changed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookRemovalOutcome {
    pub removed: bool,
    pub restored_local_hooks_path: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorktreeHookRemovalOutcome {
    pub removed: bool,
    pub restored_worktree_hooks_path: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GlobalHookRemovalOutcome {
    pub removed: bool,
    pub restored_global_hooks_path: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HookManager {
    Husky,
    Lefthook,
    PreCommit,
}

impl HookManager {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Husky => "husky",
            Self::Lefthook => "lefthook",
            Self::PreCommit => "pre-commit",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "husky" => Some(Self::Husky),
            "lefthook" => Some(Self::Lefthook),
            "pre-commit" | "precommit" => Some(Self::PreCommit),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DetectedHookManager {
    pub manager: HookManager,
    pub evidence: Vec<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HookInstallOptions {
    pub chain_managers: BTreeSet<HookManager>,
    pub tool_path: Option<PathBuf>,
}

impl HookInstallOptions {
    pub fn chain(managers: impl IntoIterator<Item = HookManager>) -> Self {
        Self {
            chain_managers: managers.into_iter().collect(),
            tool_path: None,
        }
    }

    pub fn with_tool_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.tool_path = Some(path.into());
        self
    }
}

/// Proof that the caller obtained explicit user consent for global scope.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GlobalHookConsent {
    confirmed: bool,
}

impl GlobalHookConsent {
    pub const fn explicit_user_consent() -> Self {
        Self { confirmed: true }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HookScope {
    Local,
    Worktree,
    Global,
}

impl HookScope {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Worktree => "worktree",
            Self::Global => "global",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HookState {
    NotInstalled,
    Installed,
    OwnershipConflict,
    MissingState,
    InvalidState,
    AmbiguousConfig,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HookSeverity {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HookFinding {
    pub scope: HookScope,
    pub code: String,
    pub severity: HookSeverity,
    pub message: String,
    pub path: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HookScopeStatus {
    pub scope: HookScope,
    pub state: HookState,
    pub configured_hooks_path: Option<String>,
    pub effective_hooks_directory: Option<String>,
    pub chained_hooks_directory: Option<String>,
    pub dispatcher_directory: String,
    pub tool_path: Option<String>,
    pub managed_files: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HookRepairChange {
    pub scope: HookScope,
    pub action: String,
    pub path: String,
    pub event: String,
    pub diff: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HookRepairPlan {
    pub digest: String,
    pub changes: Vec<HookRepairChange>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HookStatus {
    pub local: HookScopeStatus,
    pub worktree: HookScopeStatus,
    pub global: HookScopeStatus,
    pub managers: Vec<DetectedHookManager>,
    pub existing_hooks: Vec<String>,
    pub findings: Vec<HookFinding>,
    pub repair: Option<HookRepairPlan>,
}

impl HookStatus {
    pub fn has_errors(&self) -> bool {
        self.findings
            .iter()
            .any(|finding| finding.severity == HookSeverity::Error)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HookError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("hook installation I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("core.hooksPath has multiple values; refusing to guess which one to restore")]
    AmbiguousConfig,
    #[error("an unowned dispatcher path already exists at {0}")]
    DispatcherExists(PathBuf),
    #[error("the hook installation state is invalid: {0}")]
    InvalidState(String),
    #[error("the hook installation was changed outside Arlott: {0}")]
    OwnershipConflict(String),
    #[error("core.hooksPath still points to the Arlott dispatcher without installation state")]
    MissingState,
    #[error("the hook path is not valid UTF-8")]
    NonUtf8,
    #[error("existing hook managers require explicit chaining consent: {0}")]
    ExistingManagerConflict(String),
    #[error("worktree hook installation requires extensions.worktreeConfig to be enabled")]
    WorktreeConfigRequired,
    #[error("global hook installation requires explicit consent")]
    GlobalConsentRequired,
    #[error("the hook repair plan is stale; inspect the current state again")]
    StaleRepairPlan,
    #[error("the hook installation cannot be repaired automatically: {0}")]
    RepairUnavailable(String),
    #[error("the Arlott tool path is missing or not executable: {0}")]
    ToolUnavailable(PathBuf),
}

struct ManagedLayout {
    base: PathBuf,
    hooks: PathBuf,
    state: PathBuf,
    removal: PathBuf,
    installing: PathBuf,
}

impl ManagedLayout {
    fn install_pending(&self) -> Result<bool, HookError> {
        let pending =
            check_not_symlink(&self.installing, "pending installation is a symbolic link")?;
        if let Some(metadata) = pending {
            if !metadata.is_file() || self.state.try_exists()? || self.removal.try_exists()? {
                return Err(HookError::InvalidState(
                    "pending installation is not a regular file or overlaps other ownership state"
                        .into(),
                ));
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn require_no_pending_install(&self) -> Result<(), HookError> {
        if self.install_pending()? {
            return Err(HookError::OwnershipConflict(
                "an installation is pending; rerun hooks install for this scope".into(),
            ));
        }
        Ok(())
    }

    fn removal_pending(&self) -> Result<bool, HookError> {
        let pending = check_not_symlink(&self.removal, "removal state is a symbolic link")?;
        if let Some(metadata) = pending {
            if !metadata.is_file() || self.state.try_exists()? {
                return Err(HookError::InvalidState(
                    "removal state is not a regular file or overlaps installation state".into(),
                ));
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn require_no_pending_removal(&self) -> Result<(), HookError> {
        if self.removal_pending()? {
            return Err(HookError::OwnershipConflict(
                "a removal is pending; rerun hooks uninstall for this scope".into(),
            ));
        }
        Ok(())
    }

    fn lock_removal(&self, scope: HookScope) -> Result<Option<File>, HookError> {
        if self.state.try_exists()?
            || self.install_pending()?
            || check_not_symlink(&self.removal, "removal state is a symbolic link")?.is_some()
        {
            return self.lock_mutation(scope).map(Some);
        }
        Ok(None)
    }

    fn lock_mutation(&self, scope: HookScope) -> Result<File, HookError> {
        let path = match scope {
            HookScope::Local | HookScope::Global => self.base.with_file_name("arlott-hooks.lock"),
            HookScope::Worktree => self
                .base
                .parent()
                .ok_or_else(|| HookError::InvalidState("worktree hook base has no parent".into()))?
                .with_file_name("arlott-worktree-hooks.lock"),
        };
        lock_hook_file(&path)
    }
}

struct DispatcherInstall<'a> {
    configured: &'a str,
    previous: Option<&'a str>,
    chain: Option<&'a str>,
    tool_path: Option<&'a str>,
    files: &'a [HookFile],
}

struct PendingHookRemoval<'a> {
    layout: &'a ManagedLayout,
    configured: &'a str,
    previous: Option<&'a str>,
    files: &'a [HookFile],
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct WrapperFingerprint {
    sha256: String,
    executable: bool,
    mode: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct RepairEntry {
    scope: HookScope,
    path_sha256: String,
    event: String,
    before: Option<WrapperFingerprint>,
    after: String,
}

struct RepairCandidate {
    change: HookRepairChange,
    entry: RepairEntry,
    content: Vec<u8>,
}

struct DispatcherObservation {
    missing: Vec<String>,
    modified: Vec<(String, Vec<u8>, WrapperFingerprint)>,
    unexpected: Vec<String>,
}

struct LocalInspection {
    status: HookScopeStatus,
    findings: Vec<HookFinding>,
    existing_hooks: Vec<String>,
    repairs: Vec<RepairCandidate>,
}

struct WorktreeInspection {
    status: HookScopeStatus,
    findings: Vec<HookFinding>,
    repairs: Vec<RepairCandidate>,
}

struct GlobalInspection {
    status: HookScopeStatus,
    findings: Vec<HookFinding>,
    repairs: Vec<RepairCandidate>,
}

impl Git {
    /// Install or verify an owned repository-local hook dispatcher.
    ///
    /// Detected third-party hook managers require explicit chaining consent.
    /// A repeated install is a no-op only while every recorded file and the
    /// local configuration match.
    pub async fn install_hooks(
        &self,
        expected: &RepositorySnapshot,
        cancel: &CancellationToken,
    ) -> Result<HookInstallOutcome, HookError> {
        self.install_hooks_with_options(expected, &HookInstallOptions::default(), cancel)
            .await
    }

    /// Install or verify an owned repository-local hook dispatcher with options.
    pub async fn install_hooks_with_options(
        &self,
        expected: &RepositorySnapshot,
        options: &HookInstallOptions,
        cancel: &CancellationToken,
    ) -> Result<HookInstallOutcome, HookError> {
        let cwd = expected.location.command_directory();
        if self.inspect(cwd, cancel).await? != *expected {
            return Err(GitError::Changed.into());
        }
        let tool_path = resolve_tool_path(options.tool_path.as_deref())?;
        let layout = managed_layout(&expected.location.common_dir)?;
        let _lock = layout.lock_mutation(HookScope::Local)?;
        layout.require_no_pending_removal()?;
        if let Some(installation) = read_installation(&layout.state)? {
            validate_installation(&installation, &layout)?;
            self.verify_installed(cwd, cancel, &layout, &installation)
                .await?;
            return Ok(HookInstallOutcome {
                installation,
                changed: false,
            });
        }
        self.require_local_hooks_scope(cwd, cancel).await?;
        if layout.install_pending()? {
            let installation = read_installation(&layout.installing)?.ok_or_else(|| {
                HookError::InvalidState("pending installation disappeared".into())
            })?;
            validate_installation(&installation, &layout)?;
            require_hook_manager_consent(
                expected,
                Path::new(&installation.chained_hooks_directory),
                options,
            )?;
            self.finish_hook_install(
                cwd,
                HookScope::Local,
                &layout,
                DispatcherInstall {
                    configured: &installation.configured_hooks_path,
                    previous: installation.previous_local_hooks_path.as_deref(),
                    chain: Some(&installation.chained_hooks_directory),
                    tool_path: installation.tool_path.as_deref(),
                    files: &installation.files,
                },
                None,
                cancel,
            )
            .await?;
            return Ok(HookInstallOutcome {
                installation,
                changed: true,
            });
        }
        match check_not_symlink(&layout.hooks, "dispatcher directory is a symbolic link")? {
            Some(metadata) if metadata.is_dir() => {
                return Err(HookError::DispatcherExists(layout.hooks));
            }
            Some(_) => {
                return Err(HookError::InvalidState(
                    "dispatcher directory path is not a directory".into(),
                ));
            }
            None => {}
        }

        let previous_local_values = self.local_config_values(cwd, cancel).await?;
        if previous_local_values.len() > 1 {
            return Err(HookError::AmbiguousConfig);
        }
        let previous_local = previous_local_values.first().cloned();
        let previous_effective = self.effective_hooks_directory(cwd, cancel).await?;
        if paths_equivalent(&previous_effective, &layout.hooks) {
            return Err(HookError::OwnershipConflict(
                "the existing hooks path already points at the Arlott dispatcher directory".into(),
            ));
        }
        require_hook_manager_consent(expected, &previous_effective, options)?;

        let mut events = DEFAULT_HOOK_EVENTS
            .iter()
            .map(|event| (*event).to_owned())
            .collect::<BTreeSet<_>>();
        for event in existing_hook_events(&previous_effective)? {
            events.insert(event);
        }
        let chained_hooks_directory = path_to_string(&previous_effective)?;
        let configured_hooks_path = path_to_string(&layout.hooks)?;
        let mut files = Vec::new();
        for event in &events {
            let content = wrapper_script(&chained_hooks_directory, event, tool_path.as_deref());
            files.push(HookFile {
                event: event.clone(),
                sha256: digest_hex(&content),
            });
        }
        let installation = HookInstallation {
            version: DISPATCHER_VERSION,
            configured_hooks_path: configured_hooks_path.clone(),
            previous_local_hooks_path: previous_local.clone(),
            chained_hooks_directory,
            dispatcher_directory: configured_hooks_path.clone(),
            tool_path: tool_path.clone(),
            files,
        };
        validate_installation(&installation, &layout)?;
        let state_bytes = encode_hook_state(&installation, STATE_LIMIT)?;
        self.finish_hook_install(
            cwd,
            HookScope::Local,
            &layout,
            DispatcherInstall {
                configured: &installation.configured_hooks_path,
                previous: installation.previous_local_hooks_path.as_deref(),
                chain: Some(&installation.chained_hooks_directory),
                tool_path: installation.tool_path.as_deref(),
                files: &installation.files,
            },
            Some(&state_bytes),
            cancel,
        )
        .await?;
        Ok(HookInstallOutcome {
            installation,
            changed: true,
        })
    }

    /// Remove an owned dispatcher and restore the recorded local setting.
    ///
    /// Unowned or externally changed configuration, files or state are
    /// preserved and reported instead of being overwritten or deleted.
    pub async fn uninstall_hooks(
        &self,
        expected: &RepositorySnapshot,
        cancel: &CancellationToken,
    ) -> Result<HookRemovalOutcome, HookError> {
        let cwd = expected.location.command_directory();
        if self.inspect(cwd, cancel).await? != *expected {
            return Err(GitError::Changed.into());
        }
        let layout = managed_layout(&expected.location.common_dir)?;
        let lock = layout.lock_removal(HookScope::Local)?;
        if lock.is_some() {
            layout.require_no_pending_install()?;
        }
        let (installation, pending) = if lock.is_some() {
            let pending = layout.removal_pending()?;
            let state = if pending {
                &layout.removal
            } else {
                &layout.state
            };
            (read_installation(state)?, pending)
        } else {
            (None, false)
        };
        let Some(installation) = installation else {
            let configured = path_to_string(&layout.hooks)?;
            let values = self.local_config_values(cwd, cancel).await?;
            if values.iter().any(|value| value == &configured) {
                return Err(HookError::MissingState);
            }
            return Ok(HookRemovalOutcome {
                removed: false,
                restored_local_hooks_path: None,
            });
        };
        validate_installation(&installation, &layout)?;
        self.finish_hook_removal(
            cwd,
            HookScope::Local,
            PendingHookRemoval {
                layout: &layout,
                configured: &installation.configured_hooks_path,
                previous: installation.previous_local_hooks_path.as_deref(),
                files: &installation.files,
            },
            pending,
            cancel,
        )
        .await?;
        Ok(HookRemovalOutcome {
            removed: true,
            restored_local_hooks_path: installation.previous_local_hooks_path,
        })
    }

    /// Install or verify an owned per-worktree hook dispatcher.
    ///
    /// The repository must enable `extensions.worktreeConfig`. Detected
    /// third-party hook managers require explicit chaining consent, and a
    /// repeated install is a no-op only while every recorded file and the
    /// worktree configuration match.
    pub async fn install_worktree_hooks(
        &self,
        expected: &RepositorySnapshot,
        options: &HookInstallOptions,
        cancel: &CancellationToken,
    ) -> Result<WorktreeHookInstallOutcome, HookError> {
        let cwd = expected.location.command_directory();
        if self.inspect(cwd, cancel).await? != *expected {
            return Err(GitError::Changed.into());
        }
        if !self.worktree_config_enabled(cwd, cancel).await? {
            return Err(HookError::WorktreeConfigRequired);
        }
        let tool_path = resolve_tool_path(options.tool_path.as_deref())?;
        let layout = worktree_managed_layout(&expected.location.git_dir)?;
        let _lock = layout.lock_mutation(HookScope::Worktree)?;
        layout.require_no_pending_removal()?;
        if let Some(installation) = read_worktree_installation(&layout.state)? {
            validate_worktree_installation(&installation, &layout)?;
            self.verify_worktree_installed(cwd, cancel, &layout, &installation)
                .await?;
            return Ok(WorktreeHookInstallOutcome {
                installation,
                changed: false,
            });
        }
        if layout.install_pending()? {
            let installation =
                read_worktree_installation(&layout.installing)?.ok_or_else(|| {
                    HookError::InvalidState("pending installation disappeared".into())
                })?;
            validate_worktree_installation(&installation, &layout)?;
            require_hook_manager_consent(
                expected,
                Path::new(&installation.chained_hooks_directory),
                options,
            )?;
            self.finish_hook_install(
                cwd,
                HookScope::Worktree,
                &layout,
                DispatcherInstall {
                    configured: &installation.configured_hooks_path,
                    previous: installation.previous_worktree_hooks_path.as_deref(),
                    chain: Some(&installation.chained_hooks_directory),
                    tool_path: installation.tool_path.as_deref(),
                    files: &installation.files,
                },
                None,
                cancel,
            )
            .await?;
            return Ok(WorktreeHookInstallOutcome {
                installation,
                changed: true,
            });
        }
        match check_not_symlink(
            &layout.hooks,
            "worktree dispatcher directory is a symbolic link",
        )? {
            Some(metadata) if metadata.is_dir() => {
                return Err(HookError::DispatcherExists(layout.hooks));
            }
            Some(_) => {
                return Err(HookError::InvalidState(
                    "worktree dispatcher directory path is not a directory".into(),
                ));
            }
            None => {}
        }

        let previous_worktree_values = self.worktree_config_values(cwd, cancel).await?;
        if previous_worktree_values.len() > 1 {
            return Err(HookError::AmbiguousConfig);
        }
        let previous_worktree = previous_worktree_values.first().cloned();
        let previous_effective = self.effective_hooks_directory(cwd, cancel).await?;
        if paths_equivalent(&previous_effective, &layout.hooks) {
            return Err(HookError::OwnershipConflict(
                "the existing worktree hooks path already points at the Arlott dispatcher directory"
                    .into(),
            ));
        }
        require_hook_manager_consent(expected, &previous_effective, options)?;

        let mut events = DEFAULT_HOOK_EVENTS
            .iter()
            .map(|event| (*event).to_owned())
            .collect::<BTreeSet<_>>();
        for event in existing_hook_events(&previous_effective)? {
            events.insert(event);
        }
        let chained_hooks_directory = path_to_string(&previous_effective)?;
        let configured_hooks_path = path_to_string(&layout.hooks)?;
        let mut files = Vec::new();
        for event in &events {
            let content = wrapper_script(&chained_hooks_directory, event, tool_path.as_deref());
            files.push(HookFile {
                event: event.clone(),
                sha256: digest_hex(&content),
            });
        }
        let installation = WorktreeHookInstallation {
            version: DISPATCHER_VERSION,
            configured_hooks_path: configured_hooks_path.clone(),
            previous_worktree_hooks_path: previous_worktree.clone(),
            chained_hooks_directory,
            dispatcher_directory: configured_hooks_path.clone(),
            tool_path: tool_path.clone(),
            files,
        };
        validate_worktree_installation(&installation, &layout)?;
        let state_bytes = encode_hook_state(&installation, STATE_LIMIT)?;
        self.finish_hook_install(
            cwd,
            HookScope::Worktree,
            &layout,
            DispatcherInstall {
                configured: &installation.configured_hooks_path,
                previous: installation.previous_worktree_hooks_path.as_deref(),
                chain: Some(&installation.chained_hooks_directory),
                tool_path: installation.tool_path.as_deref(),
                files: &installation.files,
            },
            Some(&state_bytes),
            cancel,
        )
        .await?;
        Ok(WorktreeHookInstallOutcome {
            installation,
            changed: true,
        })
    }

    /// Remove an owned per-worktree dispatcher and restore its worktree setting.
    pub async fn uninstall_worktree_hooks(
        &self,
        expected: &RepositorySnapshot,
        cancel: &CancellationToken,
    ) -> Result<WorktreeHookRemovalOutcome, HookError> {
        let cwd = expected.location.command_directory();
        if self.inspect(cwd, cancel).await? != *expected {
            return Err(GitError::Changed.into());
        }
        let layout = worktree_managed_layout(&expected.location.git_dir)?;
        let lock = layout.lock_removal(HookScope::Worktree)?;
        if lock.is_some() {
            layout.require_no_pending_install()?;
        }
        let (installation, pending) = if lock.is_some() {
            let pending = layout.removal_pending()?;
            let state = if pending {
                &layout.removal
            } else {
                &layout.state
            };
            (read_worktree_installation(state)?, pending)
        } else {
            (None, false)
        };
        if !self.worktree_config_enabled(cwd, cancel).await? {
            if installation.is_some() {
                return Err(HookError::OwnershipConflict(
                    "extensions.worktreeConfig is disabled for an existing worktree hook dispatcher"
                        .into(),
                ));
            }
            return Ok(WorktreeHookRemovalOutcome {
                removed: false,
                restored_worktree_hooks_path: None,
            });
        }
        let Some(installation) = installation else {
            let configured = path_to_string(&layout.hooks)?;
            let values = self.worktree_config_values(cwd, cancel).await?;
            if values.iter().any(|value| value == &configured) {
                return Err(HookError::MissingState);
            }
            return Ok(WorktreeHookRemovalOutcome {
                removed: false,
                restored_worktree_hooks_path: None,
            });
        };
        validate_worktree_installation(&installation, &layout)?;
        self.finish_hook_removal(
            cwd,
            HookScope::Worktree,
            PendingHookRemoval {
                layout: &layout,
                configured: &installation.configured_hooks_path,
                previous: installation.previous_worktree_hooks_path.as_deref(),
                files: &installation.files,
            },
            pending,
            cancel,
        )
        .await?;
        if let Some(parent) = layout.base.parent() {
            let _ = fs::remove_dir(parent);
        }
        Ok(WorktreeHookRemovalOutcome {
            removed: true,
            restored_worktree_hooks_path: installation.previous_worktree_hooks_path,
        })
    }

    /// Install or verify an owned user-global hook dispatcher.
    ///
    /// Global installation requires explicit consent and forwards each
    /// repository to its previous global hooks directory or default hooks.
    pub async fn install_global_hooks(
        &self,
        cwd: &Path,
        consent: GlobalHookConsent,
        cancel: &CancellationToken,
    ) -> Result<GlobalHookInstallOutcome, HookError> {
        self.install_global_hooks_with_options(cwd, consent, &HookInstallOptions::default(), cancel)
            .await
    }

    /// Install or verify an owned user-global hook dispatcher with options.
    pub async fn install_global_hooks_with_options(
        &self,
        cwd: &Path,
        consent: GlobalHookConsent,
        options: &HookInstallOptions,
        cancel: &CancellationToken,
    ) -> Result<GlobalHookInstallOutcome, HookError> {
        if !consent.confirmed {
            return Err(HookError::GlobalConsentRequired);
        }
        let tool_path = resolve_tool_path(options.tool_path.as_deref())?;
        let layout = global_layout()?;
        let parent = layout
            .base
            .parent()
            .ok_or_else(|| HookError::InvalidState("global hook base has no parent".into()))?;
        ensure_directory(parent, &mut Vec::new())?;
        let _lock = layout.lock_mutation(HookScope::Global)?;
        layout.require_no_pending_removal()?;
        if let Some(installation) = read_global_installation(&layout.state)? {
            validate_global_installation(&installation, &layout)?;
            self.verify_global_installed(cwd, cancel, &layout, &installation)
                .await?;
            return Ok(GlobalHookInstallOutcome {
                installation,
                changed: false,
            });
        }
        if layout.install_pending()? {
            let installation = read_global_installation(&layout.installing)?.ok_or_else(|| {
                HookError::InvalidState("pending installation disappeared".into())
            })?;
            validate_global_installation(&installation, &layout)?;
            self.finish_hook_install(
                cwd,
                HookScope::Global,
                &layout,
                DispatcherInstall {
                    configured: &installation.configured_hooks_path,
                    previous: installation.previous_global_hooks_path.as_deref(),
                    chain: None,
                    tool_path: installation.tool_path.as_deref(),
                    files: &installation.files,
                },
                None,
                cancel,
            )
            .await?;
            return Ok(GlobalHookInstallOutcome {
                installation,
                changed: true,
            });
        }
        match check_not_symlink(
            &layout.hooks,
            "global dispatcher directory is a symbolic link",
        )? {
            Some(metadata) if metadata.is_dir() => {
                return Err(HookError::DispatcherExists(layout.hooks));
            }
            Some(_) => {
                return Err(HookError::InvalidState(
                    "global dispatcher directory path is not a directory".into(),
                ));
            }
            None => {}
        }
        let previous_values = self.global_config_values(cwd, cancel).await?;
        if previous_values.len() > 1 {
            return Err(HookError::AmbiguousConfig);
        }
        let previous_global = previous_values.first().cloned();
        if previous_global
            .as_deref()
            .is_some_and(|value| paths_equivalent(Path::new(value), &layout.hooks))
        {
            return Err(HookError::OwnershipConflict(
                "global core.hooksPath already points at the Arlott dispatcher directory".into(),
            ));
        }
        let configured_hooks_path = path_to_string(&layout.hooks)?;
        let mut files = Vec::new();
        for event in DEFAULT_HOOK_EVENTS {
            let content =
                global_wrapper_script(previous_global.as_deref(), event, tool_path.as_deref());
            files.push(HookFile {
                event: (*event).to_owned(),
                sha256: digest_hex(&content),
            });
        }
        let installation = GlobalHookInstallation {
            version: DISPATCHER_VERSION,
            configured_hooks_path: configured_hooks_path.clone(),
            previous_global_hooks_path: previous_global.clone(),
            dispatcher_directory: configured_hooks_path.clone(),
            tool_path: tool_path.clone(),
            files,
        };
        validate_global_installation(&installation, &layout)?;
        let state_bytes = encode_hook_state(&installation, STATE_LIMIT)?;
        self.finish_hook_install(
            cwd,
            HookScope::Global,
            &layout,
            DispatcherInstall {
                configured: &installation.configured_hooks_path,
                previous: installation.previous_global_hooks_path.as_deref(),
                chain: None,
                tool_path: installation.tool_path.as_deref(),
                files: &installation.files,
            },
            Some(&state_bytes),
            cancel,
        )
        .await?;
        Ok(GlobalHookInstallOutcome {
            installation,
            changed: true,
        })
    }

    /// Remove an owned user-global dispatcher and restore global configuration.
    pub async fn uninstall_global_hooks(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<GlobalHookRemovalOutcome, HookError> {
        let layout = global_layout()?;
        let lock = layout.lock_removal(HookScope::Global)?;
        if lock.is_some() {
            layout.require_no_pending_install()?;
        }
        let (installation, pending) = if lock.is_some() {
            let pending = layout.removal_pending()?;
            let state = if pending {
                &layout.removal
            } else {
                &layout.state
            };
            (read_global_installation(state)?, pending)
        } else {
            (None, false)
        };
        let Some(installation) = installation else {
            let configured = path_to_string(&layout.hooks)?;
            let values = self.global_config_values(cwd, cancel).await?;
            if values.iter().any(|value| value == &configured) {
                return Err(HookError::MissingState);
            }
            return Ok(GlobalHookRemovalOutcome {
                removed: false,
                restored_global_hooks_path: None,
            });
        };
        validate_global_installation(&installation, &layout)?;
        self.finish_hook_removal(
            cwd,
            HookScope::Global,
            PendingHookRemoval {
                layout: &layout,
                configured: &installation.configured_hooks_path,
                previous: installation.previous_global_hooks_path.as_deref(),
                files: &installation.files,
            },
            pending,
            cancel,
        )
        .await?;
        Ok(GlobalHookRemovalOutcome {
            removed: true,
            restored_global_hooks_path: installation.previous_global_hooks_path,
        })
    }

    async fn require_local_hooks_scope(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<(), HookError> {
        if self.worktree_config_enabled(cwd, cancel).await?
            && !self.worktree_config_values(cwd, cancel).await?.is_empty()
        {
            return Err(HookError::OwnershipConflict(
                "a higher-scope core.hooksPath overrides the Arlott dispatcher".into(),
            ));
        }
        Ok(())
    }

    async fn verify_dispatcher_config(
        &self,
        cwd: &Path,
        scope: HookScope,
        value: Option<&str>,
        effective: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<(), HookError> {
        if scope == HookScope::Worktree && !self.worktree_config_enabled(cwd, cancel).await? {
            return Err(HookError::WorktreeConfigRequired);
        }
        if !self
            .hooks_path_values(cwd, scope, cancel)
            .await?
            .iter()
            .map(String::as_str)
            .eq(value)
        {
            return Err(HookError::OwnershipConflict(
                "core.hooksPath changed during the hook operation".into(),
            ));
        }
        if let Some(effective) = effective
            && !paths_equivalent(
                &self.effective_hooks_directory(cwd, cancel).await?,
                Path::new(effective),
            )
        {
            return Err(HookError::OwnershipConflict(
                "the effective hooks directory changed during the hook operation".into(),
            ));
        }
        Ok(())
    }

    async fn finish_hook_install(
        &self,
        cwd: &Path,
        scope: HookScope,
        layout: &ManagedLayout,
        install: DispatcherInstall<'_>,
        new_state: Option<&[u8]>,
        cancel: &CancellationToken,
    ) -> Result<(), HookError> {
        let DispatcherInstall {
            configured,
            previous,
            chain,
            tool_path,
            files,
        } = install;
        if let Some(tool_path) = tool_path {
            validate_tool_path(Path::new(tool_path))?;
        }
        let active = new_state.is_none()
            && self.hooks_path_values(cwd, scope, cancel).await?.as_slice() == [configured];
        let wrappers = files
            .iter()
            .map(|file| {
                let bytes = match chain {
                    Some(chain) => wrapper_script(chain, &file.event, tool_path),
                    None => global_wrapper_script(previous, &file.event, tool_path),
                };
                if digest_hex(&bytes) != file.sha256 {
                    return Err(HookError::InvalidState(
                        "pending installation wrapper does not match the recorded fingerprint"
                            .into(),
                    ));
                }
                Ok((file, bytes))
            })
            .collect::<Result<Vec<_>, HookError>>()?;

        if !active {
            self.verify_dispatcher_config(cwd, scope, previous, chain, cancel)
                .await?;
            if let Some(state) = new_state {
                ensure_directory(&layout.base, &mut Vec::new())?;
                publish_hook_file(&layout.base, &layout.installing, state, 0o600, false)?;
            }
            verify_dispatcher_files(layout, files, true)?;
            ensure_dispatcher_directory(layout)?;
            for (file, bytes) in wrappers {
                check_hook_cancellation(cancel)?;
                let path = layout.hooks.join(&file.event);
                if !path.try_exists()? {
                    publish_hook_file(&layout.base, &path, &bytes, 0o755, false)?;
                }
            }
            verify_dispatcher_files(layout, files, false)?;
            self.verify_dispatcher_config(cwd, scope, previous, chain, cancel)
                .await?;
            self.replace_hook_config(cwd, scope, layout, previous, Some(configured), cancel)
                .await?;
        }
        self.verify_dispatcher_config(
            cwd,
            scope,
            Some(configured),
            chain.map(|_| configured),
            cancel,
        )
        .await?;
        verify_dispatcher_files(layout, files, false)?;
        check_hook_cancellation(cancel)?;
        fs::rename(&layout.installing, &layout.state)?;
        Ok(())
    }

    async fn finish_hook_removal(
        &self,
        cwd: &Path,
        scope: HookScope,
        removal: PendingHookRemoval<'_>,
        pending: bool,
        cancel: &CancellationToken,
    ) -> Result<(), HookError> {
        let PendingHookRemoval {
            layout,
            configured,
            previous,
            files,
        } = removal;
        let values = self.hooks_path_values(cwd, scope, cancel).await?;
        let active = values.as_slice() == [configured];
        let restored = values.iter().map(String::as_str).eq(previous);
        if !(active || pending && restored) {
            return Err(HookError::OwnershipConflict(
                "core.hooksPath was changed outside Arlott".into(),
            ));
        }

        if active {
            if scope != HookScope::Global
                && !paths_equivalent(
                    &self.effective_hooks_directory(cwd, cancel).await?,
                    &layout.hooks,
                )
            {
                return Err(HookError::OwnershipConflict(
                    "the effective hooks directory does not match the Arlott dispatcher".into(),
                ));
            }
            verify_dispatcher_files(layout, files, false)?;
            if !pending {
                fs::rename(&layout.state, &layout.removal)?;
            }
            if self.hooks_path_values(cwd, scope, cancel).await?.as_slice() != [configured] {
                return Err(HookError::OwnershipConflict(
                    "core.hooksPath changed while verifying the dispatcher".into(),
                ));
            }
            self.replace_hook_config(cwd, scope, layout, Some(configured), previous, cancel)
                .await?;
        }

        let values = self.hooks_path_values(cwd, scope, cancel).await?;
        if !values.iter().map(String::as_str).eq(previous)
            || (scope != HookScope::Global
                && paths_equivalent(
                    &self.effective_hooks_directory(cwd, cancel).await?,
                    &layout.hooks,
                ))
        {
            return Err(HookError::OwnershipConflict(
                "the dispatcher configuration changed while removing hooks".into(),
            ));
        }
        verify_dispatcher_files(layout, files, true)?;
        for file in files {
            if cancel.is_cancelled() {
                return Err(GitError::from(crate::ProcessError::Cancelled).into());
            }
            ignore_missing(fs::remove_file(layout.hooks.join(&file.event)))?;
        }
        if cancel.is_cancelled() {
            return Err(GitError::from(crate::ProcessError::Cancelled).into());
        }
        ignore_missing(fs::remove_dir(&layout.hooks))?;
        fs::remove_file(&layout.removal)?;
        let _ = fs::remove_dir(&layout.base);
        Ok(())
    }

    async fn replace_hook_config(
        &self,
        cwd: &Path,
        scope: HookScope,
        layout: &ManagedLayout,
        expected: Option<&str>,
        replacement: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<(), HookError> {
        let target = hook_config_target(scope, layout, cwd)?;
        let target = canonical_git_config_path(&target)?;
        let snapshot = read_git_config_bytes(&target)?;
        let current = self.hooks_path_values(cwd, scope, cancel).await?;
        if !current.iter().map(String::as_str).eq(expected) {
            return Err(HookError::OwnershipConflict(
                "core.hooksPath was changed outside Arlott".into(),
            ));
        }
        if expected.is_none() && replacement.is_none() {
            return Ok(());
        }
        let original_permissions = match fs::metadata(&target) {
            Ok(metadata) => {
                if !metadata.is_file() {
                    return Err(HookError::InvalidState(
                        "the Git configuration path is not a regular file".into(),
                    ));
                }
                Some(metadata.permissions())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let parent = target.parent().ok_or_else(|| {
            HookError::InvalidState("the Git configuration path has no parent directory".into())
        })?;
        check_hook_cancellation(cancel)?;
        let mut builder = tempfile::Builder::new();
        builder.prefix(".arlott-hook-config-");
        if original_permissions.is_none() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                builder.permissions(fs::Permissions::from_mode(0o666));
            }
        }
        let temporary = builder.tempfile_in(parent)?;
        let temporary = temporary.into_temp_path();
        let temporary_ref: &Path = temporary.as_ref();
        if let Some(bytes) = &snapshot {
            fs::write(temporary_ref, bytes)?;
        }
        let temporary_path = path_to_string(temporary_ref)?;
        let mut args = vec!["config", "--file", temporary_path.as_str()];
        match replacement {
            Some(value) => args.extend(["core.hooksPath", value]),
            None => {
                let expected = expected.ok_or_else(|| {
                    HookError::InvalidState(
                        "cannot remove an absent hook configuration value".into(),
                    )
                })?;
                args.extend(["--fixed-value", "--unset-all", "core.hooksPath", expected]);
            }
        }
        self.checked(cwd, &args, cancel).await?;
        if let Some(permissions) = original_permissions.as_ref() {
            fs::set_permissions(temporary_ref, permissions.clone())?;
        }
        OpenOptions::new()
            .read(true)
            .write(true)
            .open(temporary_ref)?
            .sync_all()?;
        check_hook_cancellation(cancel)?;
        let _lock = lock_git_config(&target)?;
        if read_git_config_bytes(&target)? != snapshot {
            return Err(HookError::OwnershipConflict(
                "core.hooksPath was changed outside Arlott".into(),
            ));
        }
        temporary
            .persist(&target)
            .map_err(|error| HookError::Io(error.error))?;
        Ok(())
    }

    async fn hooks_path_values(
        &self,
        cwd: &Path,
        scope: HookScope,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, HookError> {
        match scope {
            HookScope::Local => self.local_config_values(cwd, cancel).await,
            HookScope::Worktree => self.worktree_config_values(cwd, cancel).await,
            HookScope::Global => self.global_config_values(cwd, cancel).await,
        }
    }

    /// Inspect hook ownership, detected managers, existing hooks and repairs.
    ///
    /// This operation is read-only and never changes configuration or files.
    pub async fn inspect_hooks(
        &self,
        expected: &RepositorySnapshot,
        cancel: &CancellationToken,
    ) -> Result<HookStatus, HookError> {
        let (mut status, candidates) = self.inspect_hook_candidates(expected, cancel).await?;
        let journal = expected.location.git_dir.join(REPAIR_PENDING_FILE);
        if let Some(entries) = read_repair_entries(&journal)? {
            let (approved, resuming) = select_repair_entries(&status, &candidates, Some(&entries))?;
            let digest = repair_digest(&approved)?;
            let (code, message) = if resuming {
                (
                    "hook.repair_pending",
                    format!("a repair is pending; rerun hooks repair --digest {digest}"),
                )
            } else {
                ("hook.repair_stale", "a pending repair no longer matches; review the current repair plan before replacing the approval".into())
            };
            status.findings.push(finding(
                entries[0].scope,
                code,
                HookSeverity::Error,
                message,
                Some(path_to_string(&journal)?),
            ));
            status.repair = Some(HookRepairPlan {
                digest,
                changes: candidates
                    .into_iter()
                    .filter(|candidate| approved.contains(&candidate.entry))
                    .map(|candidate| candidate.change)
                    .collect(),
            });
        }
        Ok(status)
    }

    async fn inspect_hook_candidates(
        &self,
        expected: &RepositorySnapshot,
        cancel: &CancellationToken,
    ) -> Result<(HookStatus, Vec<RepairCandidate>), HookError> {
        let cwd = expected.location.command_directory();
        if self.inspect(cwd, cancel).await? != *expected {
            return Err(GitError::Changed.into());
        }
        let global = self.inspect_global(cwd, cancel).await?;
        let global_dispatcher = (!global.status.dispatcher_directory.is_empty())
            .then(|| PathBuf::from(&global.status.dispatcher_directory));
        let worktree = self.inspect_worktree(expected, cancel).await?;
        let local = self
            .inspect_local(expected, cancel, global_dispatcher.as_deref())
            .await?;
        let managers = detect_hook_managers(
            expected,
            &self.effective_hooks_directory(cwd, cancel).await?,
        )?;
        let mut findings = global.findings;
        findings.extend(worktree.findings);
        findings.extend(local.findings);
        for manager in &managers {
            findings.push(HookFinding {
                scope: HookScope::Local,
                code: "hook.manager_detected".into(),
                severity: HookSeverity::Warning,
                message: format!(
                    "existing {} hook manager detected; chaining requires explicit consent",
                    manager.manager.name()
                ),
                path: manager.evidence.first().cloned(),
            });
        }
        let mut repairs = local.repairs;
        repairs.extend(worktree.repairs);
        repairs.extend(global.repairs);
        let repair = if repairs.is_empty() {
            None
        } else {
            let entries = repairs
                .iter()
                .map(|candidate| candidate.entry.clone())
                .collect::<Vec<_>>();
            Some(HookRepairPlan {
                digest: repair_digest(&entries)?,
                changes: repairs
                    .iter()
                    .map(|candidate| candidate.change.clone())
                    .collect(),
            })
        };
        Ok((
            HookStatus {
                local: local.status,
                worktree: worktree.status,
                global: global.status,
                managers,
                existing_hooks: local.existing_hooks,
                findings,
                repair,
            },
            repairs,
        ))
    }

    /// Apply a previously previewed repair plan after verifying it is current.
    pub async fn apply_hook_repair(
        &self,
        expected: &RepositorySnapshot,
        plan: &HookRepairPlan,
        cancel: &CancellationToken,
    ) -> Result<HookStatus, HookError> {
        let journal = expected.location.git_dir.join(REPAIR_PENDING_FILE);
        let pending = read_repair_entries(&journal)?;
        let (status, candidates) = self.inspect_hook_candidates(expected, cancel).await?;
        if pending.is_none() && candidates.is_empty() {
            if status.has_errors() {
                return Err(HookError::RepairUnavailable(
                    "resolve the reported ownership or configuration conflict manually".into(),
                ));
            }
            return Ok(status);
        }
        let (entries, resuming) = select_repair_entries(&status, &candidates, pending.as_deref())?;
        if repair_digest(&entries)? != plan.digest {
            return Err(HookError::StaleRepairPlan);
        }
        let local = managed_layout(&expected.location.common_dir)?;
        let worktree = worktree_managed_layout(&expected.location.git_dir)?;
        let global = global_layout()?;
        let layout_for = |scope| match scope {
            HookScope::Local => &local,
            HookScope::Worktree => &worktree,
            HookScope::Global => &global,
        };

        // One checkout can approve a plan that spans several scope locks.
        let _journal_lock = lock_hook_file(&journal.with_extension("lock"))?;
        let mut locks = Vec::new();
        for scope in [HookScope::Local, HookScope::Worktree, HookScope::Global] {
            let touches_scope = |entry: &RepairEntry| entry.scope == scope;
            if entries.iter().any(touches_scope)
                || pending
                    .as_deref()
                    .is_some_and(|prior| prior.iter().any(touches_scope))
            {
                let layout = layout_for(scope);
                if scope != HookScope::Global || layout.base.parent().is_some_and(Path::is_dir) {
                    locks.push(layout.lock_mutation(scope)?);
                }
            }
        }
        if read_repair_entries(&journal)? != pending {
            return Err(HookError::StaleRepairPlan);
        }
        let (verified, candidates) = self.inspect_hook_candidates(expected, cancel).await?;
        if select_repair_entries(&verified, &candidates, pending.as_deref())?
            != (entries.clone(), resuming)
        {
            return Err(HookError::StaleRepairPlan);
        }
        if entries.is_empty() {
            check_hook_cancellation(cancel)?;
            fs::remove_file(journal)?;
            return Ok(verified);
        }
        if !resuming {
            let bytes = encode_hook_state(&entries, REPAIR_STATE_LIMIT)?;
            publish_hook_file(
                &expected.location.git_dir,
                &journal,
                &bytes,
                0o600,
                pending.is_some(),
            )?;
        }
        let cwd = expected.location.command_directory();
        for candidate in candidates
            .iter()
            .filter(|candidate| entries.contains(&candidate.entry))
        {
            check_hook_cancellation(cancel)?;
            let scope = candidate.entry.scope;
            let layout = layout_for(scope);
            let path = layout.hooks.join(&candidate.entry.event);
            let configured = path_to_string(&layout.hooks)?;
            self.verify_dispatcher_config(
                cwd,
                scope,
                Some(&configured),
                (scope != HookScope::Global).then_some(&configured),
                cancel,
            )
            .await?;
            ensure_dispatcher_directory(layout)?;
            if wrapper_fingerprint(&path)? != candidate.entry.before {
                return Err(HookError::StaleRepairPlan);
            }
            publish_hook_file(
                &layout.base,
                &path,
                &candidate.content,
                0o755,
                candidate.entry.before.is_some(),
            )?;
        }
        let (status, _) = self.inspect_hook_candidates(expected, cancel).await?;
        for entry in &entries {
            let scope = match entry.scope {
                HookScope::Local => &status.local,
                HookScope::Worktree => &status.worktree,
                HookScope::Global => &status.global,
            };
            if scope.state != HookState::Installed
                || !repair_target_matches(&layout_for(entry.scope).hooks.join(&entry.event), entry)?
            {
                return Err(HookError::StaleRepairPlan);
            }
        }
        check_hook_cancellation(cancel)?;
        fs::remove_file(journal)?;
        Ok(status)
    }

    async fn verify_installed(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
        layout: &ManagedLayout,
        installation: &HookInstallation,
    ) -> Result<(), HookError> {
        let local = self.local_config_values(cwd, cancel).await?;
        if local.as_slice() != [installation.configured_hooks_path.as_str()] {
            return Err(HookError::OwnershipConflict(
                "core.hooksPath was changed outside Arlott".into(),
            ));
        }
        let effective = self.effective_hooks_directory(cwd, cancel).await?;
        if !paths_equivalent(&effective, &layout.hooks) {
            return Err(HookError::OwnershipConflict(
                "a higher-scope core.hooksPath overrides the Arlott dispatcher".into(),
            ));
        }
        if let Some(tool) = installation.tool_path.as_deref() {
            validate_tool_path(Path::new(tool))?;
        }
        verify_dispatcher_files(layout, &installation.files, false)
    }

    async fn verify_worktree_installed(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
        layout: &ManagedLayout,
        installation: &WorktreeHookInstallation,
    ) -> Result<(), HookError> {
        let worktree = self.worktree_config_values(cwd, cancel).await?;
        if worktree.as_slice() != [installation.configured_hooks_path.as_str()] {
            return Err(HookError::OwnershipConflict(
                "worktree core.hooksPath was changed outside Arlott".into(),
            ));
        }
        let effective = self.effective_hooks_directory(cwd, cancel).await?;
        if !paths_equivalent(&effective, &layout.hooks) {
            return Err(HookError::OwnershipConflict(
                "the effective hooks directory does not match the Arlott worktree dispatcher"
                    .into(),
            ));
        }
        if let Some(tool) = installation.tool_path.as_deref() {
            validate_tool_path(Path::new(tool))?;
        }
        verify_dispatcher_files(layout, &installation.files, false)
    }

    async fn verify_global_installed(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
        layout: &ManagedLayout,
        installation: &GlobalHookInstallation,
    ) -> Result<(), HookError> {
        let global = self.global_config_values(cwd, cancel).await?;
        if global.as_slice() != [installation.configured_hooks_path.as_str()] {
            return Err(HookError::OwnershipConflict(
                "global core.hooksPath was changed outside Arlott".into(),
            ));
        }
        if let Some(tool) = installation.tool_path.as_deref() {
            validate_tool_path(Path::new(tool))?;
        }
        verify_dispatcher_files(layout, &installation.files, false)
    }

    async fn inspect_local(
        &self,
        expected: &RepositorySnapshot,
        cancel: &CancellationToken,
        global_dispatcher: Option<&Path>,
    ) -> Result<LocalInspection, HookError> {
        let cwd = expected.location.command_directory();
        let dispatcher_path = expected.location.common_dir.join("arlott").join("hooks");
        let dispatcher_string = path_to_string(&dispatcher_path)?;
        let mut status = HookScopeStatus {
            scope: HookScope::Local,
            state: HookState::NotInstalled,
            configured_hooks_path: None,
            effective_hooks_directory: None,
            chained_hooks_directory: None,
            dispatcher_directory: dispatcher_string.clone(),
            tool_path: None,
            managed_files: Vec::new(),
        };
        let mut findings = Vec::new();
        let mut repairs = Vec::new();
        let layout = match managed_layout(&expected.location.common_dir) {
            Ok(layout) => layout,
            Err(HookError::InvalidState(message)) => {
                status.state = HookState::InvalidState;
                findings.push(finding(
                    HookScope::Local,
                    "hook.invalid_state",
                    HookSeverity::Error,
                    message,
                    Some(dispatcher_string),
                ));
                return Ok(LocalInspection {
                    status,
                    findings,
                    existing_hooks: Vec::new(),
                    repairs,
                });
            }
            Err(error) => return Err(error),
        };
        let local_values = self.local_config_values(cwd, cancel).await?;
        let effective = self.effective_hooks_directory(cwd, cancel).await?;
        let effective_string = path_to_string(&effective)?;
        status.effective_hooks_directory = Some(effective_string.clone());
        let existing_hooks = if global_dispatcher
            .is_some_and(|dispatcher| paths_equivalent(&effective, dispatcher))
        {
            let mut hooks = existing_hook_events(&expected.location.common_dir.join("hooks"))?;
            hooks.sort();
            hooks.dedup();
            hooks
        } else {
            let mut hooks = existing_hook_events(&effective)?;
            hooks.sort();
            hooks.dedup();
            hooks
        };
        if local_values.len() > 1 {
            status.state = HookState::AmbiguousConfig;
            findings.push(finding(
                HookScope::Local,
                "hook.ambiguous_config",
                HookSeverity::Error,
                "core.hooksPath has multiple local values; refusing to guess which one to restore",
                None,
            ));
            return Ok(LocalInspection {
                status,
                findings,
                existing_hooks,
                repairs,
            });
        }
        status.configured_hooks_path = local_values.first().cloned();
        if report_pending_hook_change(&layout, &mut status, &mut findings)? {
            return Ok(LocalInspection {
                status,
                findings,
                existing_hooks,
                repairs,
            });
        }
        let installation = read_installation(&layout.state)?;
        match installation {
            None => {
                let points_at_dispatcher = local_values.iter().any(|value| {
                    value == &dispatcher_string || paths_equivalent(Path::new(value), &layout.hooks)
                });
                if points_at_dispatcher {
                    status.state = HookState::MissingState;
                    findings.push(finding(
                        HookScope::Local,
                        "hook.missing_state",
                        HookSeverity::Error,
                        "core.hooksPath points to the Arlott dispatcher without installation state",
                        Some(dispatcher_string),
                    ));
                } else if check_not_symlink(
                    &layout.hooks,
                    "dispatcher directory is a symbolic link",
                )?
                .is_some()
                {
                    status.state = HookState::OwnershipConflict;
                    findings.push(finding(
                        HookScope::Local,
                        "hook.dispatcher_exists",
                        HookSeverity::Error,
                        "an unowned dispatcher path already exists",
                        Some(dispatcher_string),
                    ));
                } else {
                    status.state = HookState::NotInstalled;
                    if status.configured_hooks_path.is_some() && !effective.is_dir() {
                        findings.push(finding(
                            HookScope::Local,
                            "hook.chained_directory_missing",
                            HookSeverity::Error,
                            "the configured hooks directory does not exist",
                            Some(effective_string),
                        ));
                    }
                }
            }
            Some(installation) => {
                status.chained_hooks_directory = Some(installation.chained_hooks_directory.clone());
                status.tool_path = installation.tool_path.clone();
                status.managed_files = installation
                    .files
                    .iter()
                    .map(|file| file.event.clone())
                    .collect();
                if installation.version != DISPATCHER_VERSION {
                    status.state = HookState::InvalidState;
                    findings.push(finding(
                        HookScope::Local,
                        "hook.stale_version",
                        HookSeverity::Error,
                        format!(
                            "installation state version {} is not supported; reinstall the dispatcher",
                            installation.version
                        ),
                        None,
                    ));
                    return Ok(LocalInspection {
                        status,
                        findings,
                        existing_hooks,
                        repairs,
                    });
                }
                if let Err(error) = validate_installation(&installation, &layout) {
                    status.state = HookState::InvalidState;
                    findings.push(finding(
                        HookScope::Local,
                        "hook.invalid_state",
                        HookSeverity::Error,
                        error.to_string(),
                        None,
                    ));
                    return Ok(LocalInspection {
                        status,
                        findings,
                        existing_hooks,
                        repairs,
                    });
                }
                status.state = HookState::Installed;
                report_tool_availability(
                    HookScope::Local,
                    installation.tool_path.as_deref(),
                    &mut findings,
                );
                let mut config_conflict = false;
                if local_values.as_slice() != [installation.configured_hooks_path.as_str()] {
                    status.state = HookState::OwnershipConflict;
                    config_conflict = true;
                    findings.push(finding(
                        HookScope::Local,
                        "hook.config_changed",
                        HookSeverity::Error,
                        "core.hooksPath was changed outside Arlott",
                        Some(installation.configured_hooks_path.clone()),
                    ));
                }
                if !paths_equivalent(&effective, &layout.hooks) {
                    status.state = HookState::OwnershipConflict;
                    config_conflict = true;
                    findings.push(finding(
                        HookScope::Local,
                        "hook.higher_scope_override",
                        HookSeverity::Error,
                        "a higher-scope core.hooksPath overrides the Arlott dispatcher",
                        Some(effective_string.clone()),
                    ));
                }
                let observation = observe_dispatcher_files(&layout, &installation.files)?;
                let mut files_changed = false;
                for event in &observation.missing {
                    files_changed = true;
                    let path = layout.hooks.join(event);
                    let path_string = path_to_string(&path)?;
                    findings.push(finding(
                        HookScope::Local,
                        "hook.dispatcher_missing",
                        HookSeverity::Error,
                        "a managed hook dispatcher file is missing",
                        Some(path_string.clone()),
                    ));
                    let content = wrapper_script(
                        &installation.chained_hooks_directory,
                        event,
                        installation.tool_path.as_deref(),
                    );
                    repairs.push(repair_candidate(
                        HookScope::Local,
                        path_string,
                        event.clone(),
                        None,
                        content,
                    ));
                }
                for (event, observed, fingerprint) in &observation.modified {
                    files_changed = true;
                    let path = layout.hooks.join(event);
                    let path_string = path_to_string(&path)?;
                    findings.push(finding(
                        HookScope::Local,
                        "hook.dispatcher_modified",
                        HookSeverity::Error,
                        "a managed hook dispatcher file was modified",
                        Some(path_string.clone()),
                    ));
                    let content = wrapper_script(
                        &installation.chained_hooks_directory,
                        event,
                        installation.tool_path.as_deref(),
                    );
                    repairs.push(repair_candidate(
                        HookScope::Local,
                        path_string,
                        event.clone(),
                        Some((observed, fingerprint)),
                        content,
                    ));
                }
                for entry in &observation.unexpected {
                    files_changed = true;
                    status.state = HookState::OwnershipConflict;
                    findings.push(finding(
                        HookScope::Local,
                        "hook.dispatcher_unexpected",
                        HookSeverity::Error,
                        "the dispatcher directory contains an unexpected entry",
                        Some(entry.clone()),
                    ));
                }
                if files_changed && status.state == HookState::Installed {
                    status.state = HookState::OwnershipConflict;
                }
                if config_conflict || !observation.unexpected.is_empty() {
                    repairs.clear();
                }
                let chained = Path::new(&installation.chained_hooks_directory);
                if !chained.is_dir() {
                    findings.push(finding(
                        HookScope::Local,
                        "hook.chained_directory_missing",
                        HookSeverity::Error,
                        "the chained hooks directory does not exist",
                        Some(installation.chained_hooks_directory.clone()),
                    ));
                }
            }
        }
        Ok(LocalInspection {
            status,
            findings,
            existing_hooks,
            repairs,
        })
    }

    async fn inspect_worktree(
        &self,
        expected: &RepositorySnapshot,
        cancel: &CancellationToken,
    ) -> Result<WorktreeInspection, HookError> {
        let cwd = expected.location.command_directory();
        let dispatcher_path = expected
            .location
            .git_dir
            .join("arlott")
            .join("worktree")
            .join("hooks");
        let dispatcher_string = path_to_string(&dispatcher_path)?;
        let mut status = HookScopeStatus {
            scope: HookScope::Worktree,
            state: HookState::NotInstalled,
            configured_hooks_path: None,
            effective_hooks_directory: None,
            chained_hooks_directory: None,
            dispatcher_directory: dispatcher_string.clone(),
            tool_path: None,
            managed_files: Vec::new(),
        };
        let mut findings = Vec::new();
        let mut repairs = Vec::new();
        let layout = match worktree_managed_layout(&expected.location.git_dir) {
            Ok(layout) => layout,
            Err(HookError::InvalidState(message)) => {
                status.state = HookState::InvalidState;
                findings.push(finding(
                    HookScope::Worktree,
                    "hook.invalid_state",
                    HookSeverity::Error,
                    message,
                    Some(dispatcher_string),
                ));
                return Ok(WorktreeInspection {
                    status,
                    findings,
                    repairs,
                });
            }
            Err(error) => return Err(error),
        };
        let effective = self.effective_hooks_directory(cwd, cancel).await?;
        let effective_string = path_to_string(&effective)?;
        status.effective_hooks_directory = Some(effective_string.clone());
        if !self.worktree_config_enabled(cwd, cancel).await? {
            if layout.install_pending()?
                || layout.removal_pending()?
                || read_worktree_installation(&layout.state)?.is_some()
            {
                status.state = HookState::InvalidState;
                findings.push(finding(
                    HookScope::Worktree,
                    "hook.worktree_config_disabled",
                    HookSeverity::Error,
                    "extensions.worktreeConfig is disabled for an existing worktree hook dispatcher",
                    Some(dispatcher_string),
                ));
            } else if check_not_symlink(
                &layout.hooks,
                "worktree dispatcher directory is a symbolic link",
            )?
            .is_some()
            {
                status.state = HookState::OwnershipConflict;
                findings.push(finding(
                    HookScope::Worktree,
                    "hook.dispatcher_exists",
                    HookSeverity::Error,
                    "an unowned worktree dispatcher path already exists",
                    Some(dispatcher_string),
                ));
            }
            return Ok(WorktreeInspection {
                status,
                findings,
                repairs,
            });
        }
        let values = self.worktree_config_values(cwd, cancel).await?;
        if values.len() > 1 {
            status.state = HookState::AmbiguousConfig;
            findings.push(finding(
                HookScope::Worktree,
                "hook.ambiguous_config",
                HookSeverity::Error,
                "core.hooksPath has multiple worktree values; refusing to guess which one to restore",
                None,
            ));
            return Ok(WorktreeInspection {
                status,
                findings,
                repairs,
            });
        }
        status.configured_hooks_path = values.first().cloned();
        if report_pending_hook_change(&layout, &mut status, &mut findings)? {
            return Ok(WorktreeInspection {
                status,
                findings,
                repairs,
            });
        }
        let installation = read_worktree_installation(&layout.state)?;
        match installation {
            None => {
                let points_at_dispatcher = values.iter().any(|value| {
                    value == &dispatcher_string || paths_equivalent(Path::new(value), &layout.hooks)
                });
                if points_at_dispatcher {
                    status.state = HookState::MissingState;
                    findings.push(finding(
                        HookScope::Worktree,
                        "hook.missing_state",
                        HookSeverity::Error,
                        "worktree core.hooksPath points to the Arlott dispatcher without installation state",
                        Some(dispatcher_string),
                    ));
                } else if check_not_symlink(
                    &layout.hooks,
                    "worktree dispatcher directory is a symbolic link",
                )?
                .is_some()
                {
                    status.state = HookState::OwnershipConflict;
                    findings.push(finding(
                        HookScope::Worktree,
                        "hook.dispatcher_exists",
                        HookSeverity::Error,
                        "an unowned worktree dispatcher path already exists",
                        Some(dispatcher_string),
                    ));
                } else {
                    status.state = HookState::NotInstalled;
                    if status.configured_hooks_path.is_some() && !effective.is_dir() {
                        findings.push(finding(
                            HookScope::Worktree,
                            "hook.chained_directory_missing",
                            HookSeverity::Error,
                            "the configured worktree hooks directory does not exist",
                            Some(effective_string),
                        ));
                    }
                }
            }
            Some(installation) => {
                status.chained_hooks_directory = Some(installation.chained_hooks_directory.clone());
                status.tool_path = installation.tool_path.clone();
                status.managed_files = installation
                    .files
                    .iter()
                    .map(|file| file.event.clone())
                    .collect();
                if installation.version != DISPATCHER_VERSION {
                    status.state = HookState::InvalidState;
                    findings.push(finding(
                        HookScope::Worktree,
                        "hook.stale_version",
                        HookSeverity::Error,
                        format!(
                            "worktree installation state version {} is not supported; reinstall the dispatcher",
                            installation.version
                        ),
                        None,
                    ));
                    return Ok(WorktreeInspection {
                        status,
                        findings,
                        repairs,
                    });
                }
                if let Err(error) = validate_worktree_installation(&installation, &layout) {
                    status.state = HookState::InvalidState;
                    findings.push(finding(
                        HookScope::Worktree,
                        "hook.invalid_state",
                        HookSeverity::Error,
                        error.to_string(),
                        None,
                    ));
                    return Ok(WorktreeInspection {
                        status,
                        findings,
                        repairs,
                    });
                }
                status.state = HookState::Installed;
                report_tool_availability(
                    HookScope::Worktree,
                    installation.tool_path.as_deref(),
                    &mut findings,
                );
                let mut config_conflict = false;
                if values.as_slice() != [installation.configured_hooks_path.as_str()] {
                    status.state = HookState::OwnershipConflict;
                    config_conflict = true;
                    findings.push(finding(
                        HookScope::Worktree,
                        "hook.config_changed",
                        HookSeverity::Error,
                        "worktree core.hooksPath was changed outside Arlott",
                        Some(installation.configured_hooks_path.clone()),
                    ));
                }
                if !paths_equivalent(&effective, &layout.hooks) {
                    status.state = HookState::OwnershipConflict;
                    config_conflict = true;
                    findings.push(finding(
                        HookScope::Worktree,
                        "hook.effective_changed",
                        HookSeverity::Error,
                        "the effective hooks directory does not match the Arlott worktree dispatcher",
                        Some(effective_string.clone()),
                    ));
                }
                let observation = observe_dispatcher_files(&layout, &installation.files)?;
                let mut files_changed = false;
                for event in &observation.missing {
                    files_changed = true;
                    let path = layout.hooks.join(event);
                    let path_string = path_to_string(&path)?;
                    findings.push(finding(
                        HookScope::Worktree,
                        "hook.dispatcher_missing",
                        HookSeverity::Error,
                        "a managed worktree hook dispatcher file is missing",
                        Some(path_string.clone()),
                    ));
                    let content = wrapper_script(
                        &installation.chained_hooks_directory,
                        event,
                        installation.tool_path.as_deref(),
                    );
                    repairs.push(repair_candidate(
                        HookScope::Worktree,
                        path_string,
                        event.clone(),
                        None,
                        content,
                    ));
                }
                for (event, observed, fingerprint) in &observation.modified {
                    files_changed = true;
                    let path = layout.hooks.join(event);
                    let path_string = path_to_string(&path)?;
                    findings.push(finding(
                        HookScope::Worktree,
                        "hook.dispatcher_modified",
                        HookSeverity::Error,
                        "a managed worktree hook dispatcher file was modified",
                        Some(path_string.clone()),
                    ));
                    let content = wrapper_script(
                        &installation.chained_hooks_directory,
                        event,
                        installation.tool_path.as_deref(),
                    );
                    repairs.push(repair_candidate(
                        HookScope::Worktree,
                        path_string,
                        event.clone(),
                        Some((observed, fingerprint)),
                        content,
                    ));
                }
                for entry in &observation.unexpected {
                    files_changed = true;
                    status.state = HookState::OwnershipConflict;
                    findings.push(finding(
                        HookScope::Worktree,
                        "hook.dispatcher_unexpected",
                        HookSeverity::Error,
                        "the worktree dispatcher directory contains an unexpected entry",
                        Some(entry.clone()),
                    ));
                }
                if files_changed && status.state == HookState::Installed {
                    status.state = HookState::OwnershipConflict;
                }
                if config_conflict || !observation.unexpected.is_empty() {
                    repairs.clear();
                }
                let chained = Path::new(&installation.chained_hooks_directory);
                if !chained.is_dir() {
                    findings.push(finding(
                        HookScope::Worktree,
                        "hook.chained_directory_missing",
                        HookSeverity::Error,
                        "the chained worktree hooks directory does not exist",
                        Some(installation.chained_hooks_directory.clone()),
                    ));
                }
            }
        }
        Ok(WorktreeInspection {
            status,
            findings,
            repairs,
        })
    }

    async fn inspect_global(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<GlobalInspection, HookError> {
        let base = match global_arlott_base() {
            Ok(base) => base,
            Err(HookError::InvalidState(message)) => {
                let findings = vec![finding(
                    HookScope::Global,
                    "hook.invalid_state",
                    HookSeverity::Error,
                    message,
                    None,
                )];
                return Ok(GlobalInspection {
                    status: HookScopeStatus {
                        scope: HookScope::Global,
                        state: HookState::InvalidState,
                        configured_hooks_path: None,
                        effective_hooks_directory: None,
                        chained_hooks_directory: None,
                        dispatcher_directory: String::new(),
                        tool_path: None,
                        managed_files: Vec::new(),
                    },
                    findings,
                    repairs: Vec::new(),
                });
            }
            Err(error) => return Err(error),
        };
        let dispatcher_path = base.join("hooks");
        let dispatcher_string = path_to_string(&dispatcher_path)?;
        let mut status = HookScopeStatus {
            scope: HookScope::Global,
            state: HookState::NotInstalled,
            configured_hooks_path: None,
            effective_hooks_directory: None,
            chained_hooks_directory: None,
            dispatcher_directory: dispatcher_string.clone(),
            tool_path: None,
            managed_files: Vec::new(),
        };
        let mut findings = Vec::new();
        let mut repairs = Vec::new();
        let layout = match managed_layout_from_base(base) {
            Ok(layout) => layout,
            Err(HookError::InvalidState(message)) => {
                status.state = HookState::InvalidState;
                findings.push(finding(
                    HookScope::Global,
                    "hook.invalid_state",
                    HookSeverity::Error,
                    message,
                    Some(dispatcher_string),
                ));
                return Ok(GlobalInspection {
                    status,
                    findings,
                    repairs,
                });
            }
            Err(error) => return Err(error),
        };
        let values = self.global_config_values(cwd, cancel).await?;
        if values.len() > 1 {
            status.state = HookState::AmbiguousConfig;
            findings.push(finding(
                HookScope::Global,
                "hook.ambiguous_config",
                HookSeverity::Error,
                "core.hooksPath has multiple global values; refusing to guess which one to restore",
                None,
            ));
            return Ok(GlobalInspection {
                status,
                findings,
                repairs,
            });
        }
        status.configured_hooks_path = values.first().cloned();
        if report_pending_hook_change(&layout, &mut status, &mut findings)? {
            return Ok(GlobalInspection {
                status,
                findings,
                repairs,
            });
        }
        match read_global_installation(&layout.state)? {
            None => {
                let points_at_dispatcher = values.iter().any(|value| {
                    value == &dispatcher_string || paths_equivalent(Path::new(value), &layout.hooks)
                });
                if points_at_dispatcher {
                    status.state = HookState::MissingState;
                    findings.push(finding(
                        HookScope::Global,
                        "hook.missing_state",
                        HookSeverity::Error,
                        "global core.hooksPath points to the Arlott dispatcher without installation state",
                        Some(dispatcher_string),
                    ));
                } else if check_not_symlink(
                    &layout.hooks,
                    "global dispatcher directory is a symbolic link",
                )?
                .is_some()
                {
                    status.state = HookState::OwnershipConflict;
                    findings.push(finding(
                        HookScope::Global,
                        "hook.dispatcher_exists",
                        HookSeverity::Error,
                        "an unowned global dispatcher path already exists",
                        Some(dispatcher_string),
                    ));
                }
            }
            Some(installation) => {
                status.chained_hooks_directory = installation.previous_global_hooks_path.clone();
                status.tool_path = installation.tool_path.clone();
                status.managed_files = installation
                    .files
                    .iter()
                    .map(|file| file.event.clone())
                    .collect();
                if installation.version != DISPATCHER_VERSION {
                    status.state = HookState::InvalidState;
                    findings.push(finding(
                        HookScope::Global,
                        "hook.stale_version",
                        HookSeverity::Error,
                        format!(
                            "global installation state version {} is not supported; reinstall the dispatcher",
                            installation.version
                        ),
                        None,
                    ));
                    return Ok(GlobalInspection {
                        status,
                        findings,
                        repairs,
                    });
                }
                if let Err(error) = validate_global_installation(&installation, &layout) {
                    status.state = HookState::InvalidState;
                    findings.push(finding(
                        HookScope::Global,
                        "hook.invalid_state",
                        HookSeverity::Error,
                        error.to_string(),
                        None,
                    ));
                    return Ok(GlobalInspection {
                        status,
                        findings,
                        repairs,
                    });
                }
                status.state = HookState::Installed;
                report_tool_availability(
                    HookScope::Global,
                    installation.tool_path.as_deref(),
                    &mut findings,
                );
                let mut config_conflict = false;
                if values.as_slice() != [installation.configured_hooks_path.as_str()] {
                    status.state = HookState::OwnershipConflict;
                    config_conflict = true;
                    findings.push(finding(
                        HookScope::Global,
                        "hook.config_changed",
                        HookSeverity::Error,
                        "global core.hooksPath was changed outside Arlott",
                        Some(installation.configured_hooks_path.clone()),
                    ));
                }
                let observation = observe_dispatcher_files(&layout, &installation.files)?;
                let mut files_changed = false;
                for event in &observation.missing {
                    files_changed = true;
                    let path = layout.hooks.join(event);
                    let path_string = path_to_string(&path)?;
                    findings.push(finding(
                        HookScope::Global,
                        "hook.dispatcher_missing",
                        HookSeverity::Error,
                        "a managed global hook dispatcher file is missing",
                        Some(path_string.clone()),
                    ));
                    let content = global_wrapper_script(
                        installation.previous_global_hooks_path.as_deref(),
                        event,
                        installation.tool_path.as_deref(),
                    );
                    repairs.push(repair_candidate(
                        HookScope::Global,
                        path_string,
                        event.clone(),
                        None,
                        content,
                    ));
                }
                for (event, observed, fingerprint) in &observation.modified {
                    files_changed = true;
                    let path = layout.hooks.join(event);
                    let path_string = path_to_string(&path)?;
                    findings.push(finding(
                        HookScope::Global,
                        "hook.dispatcher_modified",
                        HookSeverity::Error,
                        "a managed global hook dispatcher file was modified",
                        Some(path_string.clone()),
                    ));
                    let content = global_wrapper_script(
                        installation.previous_global_hooks_path.as_deref(),
                        event,
                        installation.tool_path.as_deref(),
                    );
                    repairs.push(repair_candidate(
                        HookScope::Global,
                        path_string,
                        event.clone(),
                        Some((observed, fingerprint)),
                        content,
                    ));
                }
                for entry in &observation.unexpected {
                    files_changed = true;
                    status.state = HookState::OwnershipConflict;
                    findings.push(finding(
                        HookScope::Global,
                        "hook.dispatcher_unexpected",
                        HookSeverity::Error,
                        "the global dispatcher directory contains an unexpected entry",
                        Some(entry.clone()),
                    ));
                }
                if files_changed && status.state == HookState::Installed {
                    status.state = HookState::OwnershipConflict;
                }
                if config_conflict || !observation.unexpected.is_empty() {
                    repairs.clear();
                }
            }
        }
        Ok(GlobalInspection {
            status,
            findings,
            repairs,
        })
    }

    async fn local_config_values(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, HookError> {
        let output = self
            .command(
                cwd,
                &["config", "--local", "--get-all", "core.hooksPath"],
                cancel,
            )
            .await
            .map_err(GitError::from)?;
        match output.status.code() {
            Some(0) => parse_config_lines(&output.stdout),
            Some(1) if output.stderr.is_empty() => Ok(Vec::new()),
            _ => Err(GitError::Process(output.into_failure()).into()),
        }
    }

    async fn global_config_values(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, HookError> {
        let output = self
            .command(
                cwd,
                &["config", "--global", "--get-all", "core.hooksPath"],
                cancel,
            )
            .await
            .map_err(GitError::from)?;
        match output.status.code() {
            Some(0) => parse_config_lines(&output.stdout),
            Some(1) if output.stderr.is_empty() => Ok(Vec::new()),
            _ => Err(GitError::Process(output.into_failure()).into()),
        }
    }

    async fn worktree_config_enabled(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<bool, HookError> {
        let output = self
            .command(
                cwd,
                &[
                    "config",
                    "--local",
                    "--type=bool",
                    "--get",
                    "extensions.worktreeConfig",
                ],
                cancel,
            )
            .await
            .map_err(GitError::from)?;
        match output.status.code() {
            Some(0) => match parse_config_lines(&output.stdout)?.as_slice() {
                [value] if value == "true" => Ok(true),
                [value] if value == "false" => Ok(false),
                _ => Err(HookError::InvalidState(
                    "extensions.worktreeConfig is not a boolean value".into(),
                )),
            },
            Some(1) if output.stderr.is_empty() => Ok(false),
            _ => Err(GitError::Process(output.into_failure()).into()),
        }
    }

    async fn worktree_config_values(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, HookError> {
        let output = self
            .command(
                cwd,
                &["config", "--worktree", "--get-all", "core.hooksPath"],
                cancel,
            )
            .await
            .map_err(GitError::from)?;
        match output.status.code() {
            Some(0) => parse_config_lines(&output.stdout),
            Some(1) if output.stderr.is_empty() => Ok(Vec::new()),
            _ => Err(GitError::Process(output.into_failure()).into()),
        }
    }

    async fn effective_hooks_directory(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<PathBuf, HookError> {
        let output = self
            .checked(
                cwd,
                &["rev-parse", "--path-format=absolute", "--git-path", "hooks"],
                cancel,
            )
            .await?;
        let line = decode_line(&output, "hooks directory")?;
        Ok(PathBuf::from(line))
    }
}

fn lock_hook_file(path: &Path) -> Result<File, HookError> {
    if let Some(metadata) = check_not_symlink(path, "hook lock is a symbolic link")?
        && !metadata.is_file()
    {
        return Err(HookError::InvalidState(
            "hook lock is not a regular file".into(),
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => Err(HookError::OwnershipConflict(
            "another Arlott process is updating hooks for this scope".into(),
        )),
        Err(fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

fn check_hook_cancellation(cancel: &CancellationToken) -> Result<(), HookError> {
    if cancel.is_cancelled() {
        return Err(GitError::from(crate::ProcessError::Cancelled).into());
    }
    Ok(())
}

struct GitConfigLock {
    path: PathBuf,
}

impl Drop for GitConfigLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn lock_git_config(target: &Path) -> Result<GitConfigLock, HookError> {
    let mut lock_name = target.as_os_str().to_os_string();
    lock_name.push(".lock");
    let path = PathBuf::from(lock_name);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(&path) {
        Ok(_) => Ok(GitConfigLock { path }),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(
            HookError::OwnershipConflict("Git configuration is locked by another process".into()),
        ),
        Err(error) => Err(error.into()),
    }
}

fn hook_config_target(
    scope: HookScope,
    layout: &ManagedLayout,
    cwd: &Path,
) -> Result<PathBuf, HookError> {
    match scope {
        HookScope::Local => Ok(layout
            .base
            .parent()
            .ok_or_else(|| HookError::InvalidState("local hook base has no parent".into()))?
            .join("config")),
        HookScope::Worktree => {
            let git_dir = layout.base.ancestors().nth(2).ok_or_else(|| {
                HookError::InvalidState("worktree hook base has no Git directory".into())
            })?;
            Ok(git_dir.join("config.worktree"))
        }
        HookScope::Global => global_git_config_path(cwd),
    }
}

fn global_git_config_path(cwd: &Path) -> Result<PathBuf, HookError> {
    if let Some(configured) = nonempty_env("GIT_CONFIG_GLOBAL") {
        let path = PathBuf::from(configured);
        return Ok(if path.is_absolute() {
            path
        } else {
            cwd.join(path)
        });
    }
    let home = nonempty_env("HOME")
        .or_else(|| nonempty_env("USERPROFILE"))
        .ok_or_else(|| {
            HookError::InvalidState(
                "cannot determine the user home directory for global Git configuration".into(),
            )
        })?;
    let home = PathBuf::from(home);
    if !home.is_absolute() {
        return Err(HookError::InvalidState(
            "the user home directory is not absolute".into(),
        ));
    }
    let home_config = home.join(".gitconfig");
    let xdg_config = nonempty_env("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"))
        .join("git")
        .join("config");
    if home_config.try_exists()? || !xdg_config.try_exists()? {
        Ok(home_config)
    } else {
        Ok(xdg_config)
    }
}

fn canonical_git_config_path(path: &Path) -> Result<PathBuf, HookError> {
    match fs::symlink_metadata(path) {
        Ok(_) => {
            let resolved = dunce::canonicalize(path).map_err(|_| {
                HookError::InvalidState("the Git configuration path cannot be resolved".into())
            })?;
            if fs::metadata(&resolved).is_ok_and(|metadata| !metadata.is_file()) {
                return Err(HookError::InvalidState(
                    "the Git configuration path is not a regular file".into(),
                ));
            }
            Ok(resolved)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let parent = path.parent().ok_or_else(|| {
                HookError::InvalidState("the Git configuration path has no parent".into())
            })?;
            let parent = dunce::canonicalize(parent)?;
            let name = path.file_name().ok_or_else(|| {
                HookError::InvalidState("the Git configuration path has no file name".into())
            })?;
            Ok(parent.join(name))
        }
        Err(error) => Err(error.into()),
    }
}

fn read_git_config_bytes(path: &Path) -> Result<Option<Vec<u8>>, HookError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn require_hook_manager_consent(
    expected: &RepositorySnapshot,
    effective: &Path,
    options: &HookInstallOptions,
) -> Result<(), HookError> {
    let detected = detect_hook_managers(expected, effective)?;
    let unconsented: Vec<&str> = detected
        .iter()
        .map(|manager| manager.manager)
        .filter(|manager| !options.chain_managers.contains(manager))
        .map(HookManager::name)
        .collect();
    if !unconsented.is_empty() {
        return Err(HookError::ExistingManagerConflict(unconsented.join(", ")));
    }
    Ok(())
}

fn encode_hook_state<T: Serialize>(state: &T, limit: u64) -> Result<Vec<u8>, HookError> {
    let mut bytes = serde_json::to_vec_pretty(state)
        .map_err(|_| HookError::InvalidState("could not encode hook state".into()))?;
    bytes.push(b'\n');
    if bytes.len() as u64 > limit {
        return Err(HookError::InvalidState(
            "hook state exceeds the input limit".into(),
        ));
    }
    Ok(bytes)
}

fn publish_hook_file(
    scratch: &Path,
    path: &Path,
    bytes: &[u8],
    mode: u32,
    replace: bool,
) -> Result<(), HookError> {
    let mut temporary = tempfile::Builder::new()
        .prefix(".arlott-hook-")
        .tempfile_in(scratch)?;
    temporary.write_all(bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    temporary.as_file().sync_all()?;
    if replace {
        temporary.persist(path).map_err(|error| error.error)?;
    } else {
        temporary
            .persist_noclobber(path)
            .map_err(|error| error.error)?;
    }
    Ok(())
}

fn report_pending_hook_change(
    layout: &ManagedLayout,
    status: &mut HookScopeStatus,
    findings: &mut Vec<HookFinding>,
) -> Result<bool, HookError> {
    let (path, code, message) = if layout.install_pending()? {
        (
            &layout.installing,
            "hook.install_pending",
            "an installation is pending; rerun hooks install for this scope",
        )
    } else if layout.removal_pending()? {
        (
            &layout.removal,
            "hook.removal_pending",
            "a removal is pending; rerun hooks uninstall for this scope",
        )
    } else {
        return Ok(false);
    };
    status.state = HookState::OwnershipConflict;
    findings.push(finding(
        status.scope,
        code,
        HookSeverity::Error,
        message,
        Some(path_to_string(path)?),
    ));
    Ok(true)
}

fn finding(
    scope: HookScope,
    code: &str,
    severity: HookSeverity,
    message: impl Into<String>,
    path: Option<String>,
) -> HookFinding {
    HookFinding {
        scope,
        code: code.into(),
        severity,
        message: message.into(),
        path,
    }
}

fn global_arlott_base() -> Result<PathBuf, HookError> {
    let config = if let Some(xdg) = nonempty_env("XDG_CONFIG_HOME") {
        PathBuf::from(xdg)
    } else if cfg!(windows)
        && let Some(appdata) = nonempty_env("APPDATA")
    {
        PathBuf::from(appdata)
    } else if let Some(home) = nonempty_env("HOME").or_else(|| nonempty_env("USERPROFILE")) {
        PathBuf::from(home).join(".config")
    } else {
        return Err(HookError::InvalidState(
            "cannot determine the user configuration directory for global hooks".into(),
        ));
    };
    if !config.is_absolute() {
        return Err(HookError::InvalidState(
            "the user configuration directory is not absolute".into(),
        ));
    }
    Ok(config.join("arlott"))
}

fn nonempty_env(name: &str) -> Option<OsString> {
    env::var_os(name).filter(|value| !value.is_empty())
}

fn global_layout() -> Result<ManagedLayout, HookError> {
    managed_layout_from_base(global_arlott_base()?)
}

fn managed_layout(common_dir: &Path) -> Result<ManagedLayout, HookError> {
    if !common_dir.is_absolute() {
        return Err(HookError::InvalidState(
            "repository common directory is not absolute".into(),
        ));
    }
    managed_layout_from_base(common_dir.join("arlott"))
}

fn worktree_managed_layout(git_dir: &Path) -> Result<ManagedLayout, HookError> {
    if !git_dir.is_absolute() {
        return Err(HookError::InvalidState(
            "worktree git directory is not absolute".into(),
        ));
    }
    managed_layout_from_base(git_dir.join("arlott").join("worktree"))
}

fn managed_layout_from_base(base: PathBuf) -> Result<ManagedLayout, HookError> {
    if !base.is_absolute() {
        return Err(HookError::InvalidState(
            "dispatcher base directory is not absolute".into(),
        ));
    }
    let hooks = base.join("hooks");
    let state = base.join(STATE_FILE_NAME);
    if let Some(metadata) = check_not_symlink(&base, "dispatcher parent is a symbolic link")?
        && !metadata.is_dir()
    {
        return Err(HookError::InvalidState(
            "dispatcher parent is not a directory".into(),
        ));
    }
    if let Some(metadata) = check_not_symlink(&hooks, "dispatcher directory is a symbolic link")?
        && !metadata.is_dir()
    {
        return Err(HookError::InvalidState(
            "dispatcher directory path is not a directory".into(),
        ));
    }
    if let Some(metadata) = check_not_symlink(&state, "installation state is a symbolic link")?
        && !metadata.is_file()
    {
        return Err(HookError::InvalidState(
            "installation state is not a regular file".into(),
        ));
    }
    let removal = base.join(REMOVAL_FILE_NAME);
    let installing = base.join(INSTALL_PENDING_FILE);
    Ok(ManagedLayout {
        base,
        hooks,
        state,
        removal,
        installing,
    })
}

fn check_not_symlink(
    path: &Path,
    message: &'static str,
) -> Result<Option<fs::Metadata>, HookError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(HookError::InvalidState(message.into()));
            }
            Ok(Some(metadata))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn read_installation(state_path: &Path) -> Result<Option<HookInstallation>, HookError> {
    read_json_state(state_path, "installation state", STATE_LIMIT)
}

fn read_worktree_installation(
    state_path: &Path,
) -> Result<Option<WorktreeHookInstallation>, HookError> {
    read_json_state(state_path, "worktree installation state", STATE_LIMIT)
}

fn read_global_installation(
    state_path: &Path,
) -> Result<Option<GlobalHookInstallation>, HookError> {
    read_json_state(state_path, "global installation state", STATE_LIMIT)
}

fn read_json_state<T: DeserializeOwned>(
    state_path: &Path,
    label: &'static str,
    limit: u64,
) -> Result<Option<T>, HookError> {
    let Some(metadata) = check_not_symlink(state_path, "installation state is a symbolic link")?
    else {
        return Ok(None);
    };
    if !metadata.is_file() {
        return Err(HookError::InvalidState(format!(
            "{label} is not a regular file"
        )));
    }
    if metadata.len() > limit {
        return Err(HookError::InvalidState(format!(
            "{label} exceeds the input limit"
        )));
    }
    let mut bytes = Vec::new();
    Read::take(File::open(state_path)?, limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(HookError::InvalidState(format!(
            "{label} exceeds the input limit"
        )));
    }
    let installation = serde_json::from_slice(&bytes)
        .map_err(|_| HookError::InvalidState(format!("{label} is not valid JSON")))?;
    Ok(Some(installation))
}

fn validate_installation(
    installation: &HookInstallation,
    layout: &ManagedLayout,
) -> Result<(), HookError> {
    if installation.version != DISPATCHER_VERSION {
        return Err(HookError::InvalidState(
            "unsupported hook dispatcher version".into(),
        ));
    }
    let configured = path_to_string(&layout.hooks)?;
    if installation.dispatcher_directory != configured
        || installation.configured_hooks_path != configured
    {
        return Err(HookError::InvalidState(
            "installation state belongs to a different dispatcher directory".into(),
        ));
    }
    if installation.chained_hooks_directory.trim().is_empty() {
        return Err(HookError::InvalidState(
            "installation state has no chained hooks directory".into(),
        ));
    }
    validate_recorded_tool_path(installation.tool_path.as_deref())?;
    validate_installation_files(&installation.files)
}

fn validate_worktree_installation(
    installation: &WorktreeHookInstallation,
    layout: &ManagedLayout,
) -> Result<(), HookError> {
    if installation.version != DISPATCHER_VERSION {
        return Err(HookError::InvalidState(
            "unsupported worktree hook dispatcher version".into(),
        ));
    }
    let configured = path_to_string(&layout.hooks)?;
    if installation.dispatcher_directory != configured
        || installation.configured_hooks_path != configured
    {
        return Err(HookError::InvalidState(
            "worktree installation state belongs to a different dispatcher directory".into(),
        ));
    }
    if installation.chained_hooks_directory.trim().is_empty() {
        return Err(HookError::InvalidState(
            "worktree installation state has no chained hooks directory".into(),
        ));
    }
    validate_recorded_tool_path(installation.tool_path.as_deref())?;
    validate_installation_files(&installation.files)
}

fn validate_global_installation(
    installation: &GlobalHookInstallation,
    layout: &ManagedLayout,
) -> Result<(), HookError> {
    if installation.version != DISPATCHER_VERSION {
        return Err(HookError::InvalidState(
            "unsupported global hook dispatcher version".into(),
        ));
    }
    let configured = path_to_string(&layout.hooks)?;
    if installation.dispatcher_directory != configured
        || installation.configured_hooks_path != configured
    {
        return Err(HookError::InvalidState(
            "global installation state belongs to a different dispatcher directory".into(),
        ));
    }
    validate_recorded_tool_path(installation.tool_path.as_deref())?;
    validate_installation_files(&installation.files)
}

fn validate_recorded_tool_path(tool_path: Option<&str>) -> Result<(), HookError> {
    if let Some(tool_path) = tool_path
        && (tool_path.trim().is_empty()
            || !Path::new(tool_path).is_absolute()
            || tool_path.contains(['\n', '\r', '\0']))
    {
        return Err(HookError::InvalidState(
            "installation state has an invalid Arlott tool path".into(),
        ));
    }
    Ok(())
}

fn validate_installation_files(files: &[HookFile]) -> Result<(), HookError> {
    if files.is_empty() {
        return Err(HookError::InvalidState(
            "installation state lists no dispatcher files".into(),
        ));
    }
    let mut previous: Option<&str> = None;
    for file in files {
        if !valid_hook_name(&file.event) {
            return Err(HookError::InvalidState(
                "installation state has an invalid hook event".into(),
            ));
        }
        if !valid_sha256(&file.sha256) {
            return Err(HookError::InvalidState(
                "installation state has an invalid file digest".into(),
            ));
        }
        if previous.is_some_and(|previous| previous >= file.event.as_str()) {
            return Err(HookError::InvalidState(
                "installation state hook files are unsorted or duplicated".into(),
            ));
        }
        previous = Some(&file.event);
    }
    Ok(())
}

fn observe_dispatcher_files(
    layout: &ManagedLayout,
    files: &[HookFile],
) -> Result<DispatcherObservation, HookError> {
    let entries = match fs::read_dir(&layout.hooks) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(DispatcherObservation {
                missing: files.iter().map(|file| file.event.clone()).collect(),
                modified: Vec::new(),
                unexpected: Vec::new(),
            });
        }
        Err(error) => return Err(error.into()),
    };
    let mut observed = BTreeMap::new();
    let mut unexpected = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            unexpected.push("<non-utf-8>".into());
            continue;
        };
        if !entry.file_type()?.is_file() {
            unexpected.push(path_to_string(&entry.path())?);
            continue;
        }
        observed.insert(name.to_owned(), entry.path());
    }
    let mut missing = Vec::new();
    let mut modified = Vec::new();
    for file in files {
        match observed.remove(&file.event) {
            Some(path) => {
                let metadata = fs::symlink_metadata(&path)?;
                let bytes = fs::read(&path)?;
                let fingerprint = fingerprint_wrapper_bytes(&bytes, &metadata);
                if fingerprint.sha256 != file.sha256 || !fingerprint.executable {
                    modified.push((file.event.clone(), bytes, fingerprint));
                }
            }
            None => missing.push(file.event.clone()),
        }
    }
    for path in observed.into_values() {
        unexpected.push(path_to_string(&path)?);
    }
    unexpected.sort();
    Ok(DispatcherObservation {
        missing,
        modified,
        unexpected,
    })
}

fn verify_dispatcher_files(
    layout: &ManagedLayout,
    files: &[HookFile],
    allow_missing: bool,
) -> Result<(), HookError> {
    if let Some(metadata) =
        check_not_symlink(&layout.hooks, "dispatcher directory is a symbolic link")?
        && !metadata.is_dir()
    {
        return Err(HookError::InvalidState(
            "dispatcher path is not a directory".into(),
        ));
    }
    let entries = match fs::read_dir(&layout.hooks) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound && allow_missing => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(HookError::OwnershipConflict(
                "dispatcher directory is missing".into(),
            ));
        }
        Err(error) => return Err(error.into()),
    };
    let mut observed = BTreeMap::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return Err(HookError::OwnershipConflict(
                "dispatcher directory contains an unexpected entry".into(),
            ));
        };
        if !entry.file_type()?.is_file() {
            return Err(HookError::OwnershipConflict(
                "dispatcher directory contains an unexpected entry".into(),
            ));
        }
        observed.insert(name.to_owned(), entry.path());
    }
    if !allow_missing && observed.len() != files.len() {
        return Err(HookError::OwnershipConflict(
            "dispatcher files do not match the installation state".into(),
        ));
    }
    for file in files {
        let Some(path) = observed.remove(&file.event) else {
            if allow_missing {
                continue;
            }
            return Err(HookError::OwnershipConflict(
                "a managed hook dispatcher file is missing".into(),
            ));
        };
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.is_file()
            || !is_executable(&metadata)
            || digest_hex(&fs::read(path)?) != file.sha256
        {
            return Err(HookError::OwnershipConflict(
                "a managed hook dispatcher file was modified".into(),
            ));
        }
    }
    if !observed.is_empty() {
        return Err(HookError::OwnershipConflict(
            "dispatcher directory contains an unexpected entry".into(),
        ));
    }
    Ok(())
}

fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn ensure_dispatcher_directory(layout: &ManagedLayout) -> Result<(), HookError> {
    match fs::symlink_metadata(&layout.hooks) {
        Ok(metadata) if !metadata.file_type().is_symlink() && metadata.is_dir() => Ok(()),
        Ok(_) => Err(HookError::OwnershipConflict(
            "a managed hook dispatcher directory was replaced".into(),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(&layout.hooks)?;
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

fn is_executable(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}

fn detect_hook_managers(
    expected: &RepositorySnapshot,
    effective_hooks: &Path,
) -> Result<Vec<DetectedHookManager>, HookError> {
    let root = expected
        .location
        .worktree
        .as_deref()
        .unwrap_or(&expected.location.common_dir);
    let mut evidence: BTreeMap<HookManager, BTreeSet<String>> = BTreeMap::new();
    if exists_any(&root.join(".husky")) {
        evidence
            .entry(HookManager::Husky)
            .or_default()
            .insert(".husky".into());
    }
    for name in LEFTHOOK_CONFIG_FILES {
        if exists_non_directory(&root.join(name)) {
            evidence
                .entry(HookManager::Lefthook)
                .or_default()
                .insert((*name).into());
        }
    }
    for name in PRE_COMMIT_CONFIG_FILES {
        if exists_non_directory(&root.join(name)) {
            evidence
                .entry(HookManager::PreCommit)
                .or_default()
                .insert((*name).into());
        }
    }
    let effective_name = effective_hooks.to_string_lossy().replace('\\', "/");
    if effective_name
        .split('/')
        .any(|component| component.eq_ignore_ascii_case(".husky"))
    {
        evidence
            .entry(HookManager::Husky)
            .or_default()
            .insert(effective_display(root, effective_hooks));
    }
    for event in existing_hook_events(effective_hooks)? {
        let path = effective_hooks.join(&event);
        let Some(content) = read_bounded_regular_file(&path)? else {
            continue;
        };
        let lower = String::from_utf8_lossy(&content).to_ascii_lowercase();
        if lower.contains("lefthook") {
            evidence
                .entry(HookManager::Lefthook)
                .or_default()
                .insert(format!("hook:{event}"));
        }
        if lower.contains("file generated by pre-commit")
            || lower.contains("pre-commit.com")
            || lower.contains("pre-commit install")
        {
            evidence
                .entry(HookManager::PreCommit)
                .or_default()
                .insert(format!("hook:{event}"));
        }
        if lower.contains("husky.sh") || lower.contains("# husky") {
            evidence
                .entry(HookManager::Husky)
                .or_default()
                .insert(format!("hook:{event}"));
        }
    }
    Ok(evidence
        .into_iter()
        .map(|(manager, values)| DetectedHookManager {
            manager,
            evidence: values.into_iter().collect(),
        })
        .collect())
}

fn exists_any(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn exists_non_directory(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(metadata) => metadata.is_file() || metadata.file_type().is_symlink(),
        Err(_) => false,
    }
}

fn read_bounded_regular_file(path: &Path) -> Result<Option<Vec<u8>>, HookError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_file() || metadata.len() > MANAGER_SCAN_LIMIT {
        return Ok(None);
    }
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    Read::take(file, MANAGER_SCAN_LIMIT).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

fn effective_display(root: &Path, path: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(relative) => relative.to_string_lossy().replace('\\', "/"),
        Err(_) => path.to_string_lossy().replace('\\', "/"),
    }
}

fn script_diff(path: &str, observed: Option<&[u8]>, expected: &[u8]) -> String {
    let mut diff = format!("--- a/{path}\n+++ b/{path}\n");
    if let Some(observed) = observed {
        for line in String::from_utf8_lossy(observed).lines() {
            diff.push('-');
            diff.push_str(line);
            diff.push('\n');
        }
    }
    for line in String::from_utf8_lossy(expected).lines() {
        diff.push('+');
        diff.push_str(line);
        diff.push('\n');
    }
    diff
}

fn select_repair_entries(
    status: &HookStatus,
    candidates: &[RepairCandidate],
    pending: Option<&[RepairEntry]>,
) -> Result<(Vec<RepairEntry>, bool), HookError> {
    if let Some(entries) = pending
        && repair_replay_is_current(status, candidates, entries)?
    {
        return Ok((entries.to_vec(), true));
    }
    Ok((
        candidates
            .iter()
            .map(|candidate| candidate.entry.clone())
            .collect(),
        false,
    ))
}

fn repair_replay_is_current(
    status: &HookStatus,
    candidates: &[RepairCandidate],
    entries: &[RepairEntry],
) -> Result<bool, HookError> {
    for entry in entries {
        let scope = match entry.scope {
            HookScope::Local => &status.local,
            HookScope::Worktree => &status.worktree,
            HookScope::Global => &status.global,
        };
        let path = Path::new(&scope.dispatcher_directory).join(&entry.event);
        let scope_repairs = candidates
            .iter()
            .filter(|candidate| candidate.entry.scope == entry.scope);
        if digest_hex(path_to_string(&path)?.as_bytes()) != entry.path_sha256
            || !scope.managed_files.contains(&entry.event)
            || (scope.state != HookState::Installed && scope_repairs.clone().next().is_none())
            || scope_repairs
                .clone()
                .any(|candidate| !entries.contains(&candidate.entry))
        {
            return Ok(false);
        }
        if !scope_repairs
            .clone()
            .any(|candidate| &candidate.entry == entry)
            && !repair_target_matches(&path, entry)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn repair_candidate(
    scope: HookScope,
    path: String,
    event: String,
    before: Option<(&[u8], &WrapperFingerprint)>,
    content: Vec<u8>,
) -> RepairCandidate {
    RepairCandidate {
        change: HookRepairChange {
            scope,
            action: "restore".into(),
            diff: script_diff(&path, before.map(|(bytes, _)| bytes), &content),
            path: path.clone(),
            event: event.clone(),
        },
        entry: RepairEntry {
            scope,
            path_sha256: digest_hex(path.as_bytes()),
            event,
            before: before.map(|(_, fingerprint)| fingerprint.clone()),
            after: digest_hex(&content),
        },
        content,
    }
}

fn repair_digest(entries: &[RepairEntry]) -> Result<String, HookError> {
    let encoded = serde_json::to_vec(entries)
        .map_err(|_| HookError::InvalidState("could not encode hook repair approval".into()))?;
    Ok(digest_hex(&encoded))
}

fn read_repair_entries(path: &Path) -> Result<Option<Vec<RepairEntry>>, HookError> {
    let Some(entries) =
        read_json_state::<Vec<RepairEntry>>(path, "pending hook repair", REPAIR_STATE_LIMIT)?
    else {
        return Ok(None);
    };
    let mut keys = BTreeSet::new();
    if entries.is_empty()
        || entries.iter().any(|entry| {
            !valid_hook_name(&entry.event)
                || !valid_sha256(&entry.after)
                || !valid_sha256(&entry.path_sha256)
                || entry
                    .before
                    .as_ref()
                    .is_some_and(|before| !valid_sha256(&before.sha256))
                || !keys.insert((entry.scope.as_str(), &entry.event))
        })
    {
        return Err(HookError::InvalidState(
            "pending hook repair has invalid entries".into(),
        ));
    }
    Ok(Some(entries))
}

fn wrapper_fingerprint(path: &Path) -> Result<Option<WrapperFingerprint>, HookError> {
    let Some(metadata) = check_not_symlink(path, "managed wrapper is a symbolic link")? else {
        return Ok(None);
    };
    if !metadata.is_file() {
        return Err(HookError::OwnershipConflict(
            "a managed dispatcher wrapper is not a regular file".into(),
        ));
    }
    let bytes = fs::read(path)?;
    Ok(Some(fingerprint_wrapper_bytes(&bytes, &metadata)))
}

fn fingerprint_wrapper_bytes(bytes: &[u8], metadata: &fs::Metadata) -> WrapperFingerprint {
    let permissions = metadata.permissions();
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        permissions.mode() & 0o7777
    };
    #[cfg(not(unix))]
    let mode = u32::from(permissions.readonly());
    WrapperFingerprint {
        sha256: digest_hex(bytes),
        executable: is_executable(metadata),
        mode,
    }
}

fn repair_target_matches(path: &Path, entry: &RepairEntry) -> Result<bool, HookError> {
    Ok(wrapper_fingerprint(path)?
        .is_some_and(|wrapper| wrapper.executable && wrapper.sha256 == entry.after))
}

fn existing_hook_events(directory: &Path) -> Result<Vec<String>, HookError> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut events = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.ends_with(".sample") || !valid_hook_name(name) {
            continue;
        }
        if entry.file_type()?.is_file() {
            events.push(name.to_owned());
        }
    }
    events.sort();
    events.dedup();
    Ok(events)
}

fn valid_hook_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name.len() <= 128
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn wrapper_script(previous_directory: &str, event: &str, tool_path: Option<&str>) -> Vec<u8> {
    let original = if previous_directory.ends_with('/') {
        format!("{previous_directory}{event}")
    } else {
        format!("{previous_directory}/{event}")
    };
    let original = shell_single_quote(&original);
    let dispatch = match tool_path {
        Some(tool) => dispatcher_invocation(tool, event, "$original"),
        None => {
            "if [ -x \"$original\" ]; then\n  exec \"$original\" \"$@\"\nfi\nexit 0\n".to_owned()
        }
    };
    format!(
        "#!/bin/sh\n# Arlott owned hook dispatcher v2. Do not edit.\n# Event: {event}\noriginal='{original}'\n{dispatch}"
    )
    .into_bytes()
}

fn global_wrapper_script(
    previous_global: Option<&str>,
    event: &str,
    tool_path: Option<&str>,
) -> Vec<u8> {
    let resolve = match previous_global {
        Some(previous) if Path::new(previous).is_absolute() => {
            let original = if previous.ends_with('/') {
                format!("{previous}{event}")
            } else {
                format!("{previous}/{event}")
            };
            let original = shell_single_quote(&original);
            format!("original='{original}'\n")
        }
        Some(previous) => {
            let previous = shell_single_quote(previous);
            format!(
                "previous='{previous}'\nroot=$(git rev-parse --show-toplevel 2>/dev/null) || exit 0\noriginal=\"$root/$previous/{event}\"\n"
            )
        }
        None => format!(
            "common=$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || exit 0\noriginal=\"$common/hooks/{event}\"\n"
        ),
    };
    let body = match tool_path {
        Some(tool) => dispatcher_invocation(tool, event, "$original"),
        None => "if [ -x \"$original\" ]; then\n  exec \"$original\" \"$@\"\nfi\nexit 0\n".into(),
    };
    format!(
        "#!/bin/sh\n# Arlott owned global hook dispatcher v2. Do not edit.\n# Event: {event}\n{resolve}{body}"
    )
    .into_bytes()
}

fn dispatcher_invocation(tool: &str, event: &str, original: &str) -> String {
    let tool = shell_single_quote(tool);
    format!(
        "tool='{tool}'\nif [ -n \"${{ARLOTT_HOOK_ACTIVE:-}}\" ]; then\n  exit 0\nfi\nif [ ! -x \"$tool\" ]; then\n  printf 'Arlott hook dispatcher: tool %s is unavailable\\n' \"$tool\" >&2\n  exit 3\nfi\nexec \"$tool\" hooks run {event} --forward \"{original}\" -- \"$@\"\n"
    )
}

fn resolve_tool_path(path: Option<&Path>) -> Result<Option<String>, HookError> {
    let Some(path) = path else {
        return Ok(None);
    };
    validate_tool_path(path)?;
    let canonical =
        dunce::canonicalize(path).map_err(|_| HookError::ToolUnavailable(path.to_path_buf()))?;
    Ok(Some(path_to_string(&canonical)?))
}

fn validate_tool_path(path: &Path) -> Result<(), HookError> {
    let metadata =
        fs::metadata(path).map_err(|_| HookError::ToolUnavailable(path.to_path_buf()))?;
    if !metadata.is_file() || !is_executable(&metadata) {
        return Err(HookError::ToolUnavailable(path.to_path_buf()));
    }
    Ok(())
}

fn tool_path_available(tool: &str) -> bool {
    validate_tool_path(Path::new(tool)).is_ok()
}

fn report_tool_availability(
    scope: HookScope,
    tool_path: Option<&str>,
    findings: &mut Vec<HookFinding>,
) {
    if let Some(tool) = tool_path
        && !tool_path_available(tool)
    {
        findings.push(finding(
            scope,
            "hook.tool_unavailable",
            HookSeverity::Error,
            "the recorded Arlott tool path is missing or not executable",
            Some(tool.to_owned()),
        ));
    }
}

fn shell_single_quote(value: &str) -> String {
    value.replace('\'', "'\\''")
}

fn ensure_directory(path: &Path, created: &mut Vec<PathBuf>) -> Result<(), HookError> {
    match check_not_symlink(path, "dispatcher parent is a symbolic link")? {
        Some(metadata) if metadata.is_dir() => Ok(()),
        Some(_) => Err(HookError::InvalidState(
            "dispatcher parent is not a directory".into(),
        )),
        None => {
            if let Some(parent) = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                ensure_directory(parent, created)?;
            }
            match fs::create_dir(path) {
                Ok(()) => {
                    created.push(path.to_path_buf());
                    Ok(())
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    match check_not_symlink(path, "dispatcher parent is a symbolic link")? {
                        Some(metadata) if metadata.is_dir() => Ok(()),
                        Some(_) => Err(HookError::InvalidState(
                            "dispatcher parent is not a directory".into(),
                        )),
                        None => Err(error.into()),
                    }
                }
                Err(error) => Err(error.into()),
            }
        }
    }
}

fn parse_config_lines(bytes: &[u8]) -> Result<Vec<String>, HookError> {
    let mut slice = bytes;
    if let Some(rest) = slice.strip_suffix(b"\n") {
        slice = rest;
    }
    slice
        .split(|byte| *byte == b'\n')
        .map(|line| {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            std::str::from_utf8(line)
                .map(str::to_owned)
                .map_err(|_| HookError::NonUtf8)
        })
        .collect()
}

fn decode_line(bytes: &[u8], context: &'static str) -> Result<String, HookError> {
    let mut slice = bytes;
    if let Some(rest) = slice.strip_suffix(b"\n") {
        slice = rest;
    }
    let slice = slice.strip_suffix(b"\r").unwrap_or(slice);
    if slice.is_empty() {
        return Err(GitError::InvalidOutput(context).into());
    }
    std::str::from_utf8(slice)
        .map(str::to_owned)
        .map_err(|_| HookError::NonUtf8)
}

fn path_to_string(path: &Path) -> Result<String, HookError> {
    dunce::simplified(path)
        .to_str()
        .map(|value| value.replace('\\', "/"))
        .ok_or(HookError::NonUtf8)
}

fn paths_equivalent(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => normalize_for_comparison(left) == normalize_for_comparison(right),
    }
}

fn normalize_for_comparison(path: &Path) -> String {
    let value = dunce::simplified(path).to_string_lossy().replace('\\', "/");
    #[cfg(windows)]
    {
        value.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        value
    }
}

fn digest_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut output, "{byte:02x}");
    }
    output
}

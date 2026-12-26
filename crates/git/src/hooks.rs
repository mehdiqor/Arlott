//! Owned local Git hook dispatchers with ownership-checked restoration.
//!
//! This is the T12 local foundation: it chains existing hooks and restores a
//! repository-local `core.hooksPath` only while the installed files and
//! configuration still match the recorded ownership state.

use crate::{CancellationToken, Git, GitError};
use arlott_application::git::RepositorySnapshot;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const DISPATCHER_VERSION: u32 = 1;
const STATE_LIMIT: u64 = 64 * 1024;
const STATE_FILE_NAME: &str = "hook-installation.json";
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
    pub files: Vec<HookFile>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookInstallOutcome {
    pub installation: HookInstallation,
    pub changed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookRemovalOutcome {
    pub removed: bool,
    pub restored_local_hooks_path: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum HookError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("hook installation I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("core.hooksPath has multiple local values; refusing to guess which one to restore")]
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
}

struct ManagedLayout {
    base: PathBuf,
    hooks: PathBuf,
    state: PathBuf,
}

impl Git {
    /// Install or verify an owned repository-local hook dispatcher.
    ///
    /// The dispatcher chains the previously effective hooks directory. A
    /// repeated install is a no-op only while every recorded file and the
    /// local configuration match.
    pub async fn install_hooks(
        &self,
        expected: &RepositorySnapshot,
        cancel: &CancellationToken,
    ) -> Result<HookInstallOutcome, HookError> {
        let cwd = expected.location.command_directory();
        if self.inspect(cwd, cancel).await? != *expected {
            return Err(GitError::Changed.into());
        }
        let layout = managed_layout(&expected.location.common_dir)?;
        if let Some(installation) = read_installation(&layout.state)? {
            validate_installation(&installation, &layout)?;
            self.verify_installed(cwd, cancel, &layout, &installation)
                .await?;
            return Ok(HookInstallOutcome {
                installation,
                changed: false,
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
        let mut writes = Vec::new();
        for event in &events {
            let content = wrapper_script(&chained_hooks_directory, event);
            files.push(HookFile {
                event: event.clone(),
                sha256: digest_hex(&content),
            });
            writes.push((event.clone(), content));
        }
        let installation = HookInstallation {
            version: DISPATCHER_VERSION,
            configured_hooks_path: configured_hooks_path.clone(),
            previous_local_hooks_path: previous_local.clone(),
            chained_hooks_directory,
            dispatcher_directory: configured_hooks_path.clone(),
            files,
        };
        validate_installation(&installation, &layout)?;
        let mut state_bytes = serde_json::to_vec_pretty(&installation).map_err(|_| {
            HookError::InvalidState("could not encode hook installation state".into())
        })?;
        state_bytes.push(b'\n');

        let current_local = self.local_config_values(cwd, cancel).await?;
        if current_local != previous_local_values {
            return Err(HookError::OwnershipConflict(
                "core.hooksPath changed while preparing the installation".into(),
            ));
        }
        let current_effective = self.effective_hooks_directory(cwd, cancel).await?;
        if !paths_equivalent(&current_effective, &previous_effective) {
            return Err(HookError::OwnershipConflict(
                "the effective hooks directory changed while preparing the installation".into(),
            ));
        }

        let mut created_dirs = Vec::new();
        if let Err(error) = ensure_directory(&layout.base, &mut created_dirs) {
            cleanup_created_dirs(&created_dirs);
            return Err(error);
        }
        if let Err(error) = fs::create_dir(&layout.hooks) {
            cleanup_created_dirs(&created_dirs);
            return Err(error.into());
        }
        created_dirs.push(layout.hooks.clone());

        let mut written = Vec::new();
        for (event, content) in &writes {
            let path = layout.hooks.join(event);
            if let Err(error) = atomic_write(&path, content, 0o755) {
                cleanup_install_files(&written, &layout.state, &created_dirs);
                return Err(error);
            }
            written.push(path);
        }
        if let Err(error) = atomic_write(&layout.state, &state_bytes, 0o600) {
            cleanup_install_files(&written, &layout.state, &created_dirs);
            return Err(error);
        }
        if let Err(error) = self
            .set_local_hooks_path(cwd, &configured_hooks_path, cancel)
            .await
        {
            cleanup_install_files(&written, &layout.state, &created_dirs);
            return Err(error);
        }
        if let Err(error) = self
            .verify_installed(cwd, cancel, &layout, &installation)
            .await
        {
            self.rollback_config(cwd, cancel, previous_local.as_deref())
                .await;
            cleanup_install_files(&written, &layout.state, &created_dirs);
            return Err(error);
        }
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
        let Some(installation) = read_installation(&layout.state)? else {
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
        self.verify_installed(cwd, cancel, &layout, &installation)
            .await?;

        let all_events = installation
            .files
            .iter()
            .map(|file| file.event.clone())
            .collect::<Vec<_>>();
        let mut removed = Vec::new();
        for event in &all_events {
            if let Err(error) = fs::remove_file(layout.hooks.join(event)) {
                let _ = restore_dispatcher(&layout, &installation, &removed);
                return Err(error.into());
            }
            removed.push(event.clone());
        }
        if let Err(error) = fs::remove_dir(&layout.hooks) {
            let _ = restore_dispatcher(&layout, &installation, &removed);
            return Err(error.into());
        }
        let restored = match &installation.previous_local_hooks_path {
            Some(value) => self.set_local_hooks_path(cwd, value, cancel).await,
            None => self.unset_local_hooks_path(cwd, cancel).await,
        };
        if let Err(error) = restored {
            let _ = restore_dispatcher(&layout, &installation, &removed);
            return Err(error);
        }
        if let Err(error) = fs::remove_file(&layout.state) {
            let _ = self
                .set_local_hooks_path(cwd, &installation.configured_hooks_path, cancel)
                .await;
            let _ = restore_dispatcher(&layout, &installation, &removed);
            return Err(error.into());
        }
        let _ = fs::remove_dir(&layout.base);
        Ok(HookRemovalOutcome {
            removed: true,
            restored_local_hooks_path: installation.previous_local_hooks_path,
        })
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
        verify_dispatcher_files(layout, installation)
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

    async fn set_local_hooks_path(
        &self,
        cwd: &Path,
        value: &str,
        cancel: &CancellationToken,
    ) -> Result<(), HookError> {
        self.checked(cwd, &["config", "--local", "core.hooksPath", value], cancel)
            .await?;
        Ok(())
    }

    async fn unset_local_hooks_path(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<(), HookError> {
        self.checked(
            cwd,
            &["config", "--local", "--unset-all", "core.hooksPath"],
            cancel,
        )
        .await?;
        Ok(())
    }

    async fn rollback_config(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
        previous_local: Option<&str>,
    ) {
        match previous_local {
            Some(value) => {
                let _ = self.set_local_hooks_path(cwd, value, cancel).await;
            }
            None => {
                let _ = self.unset_local_hooks_path(cwd, cancel).await;
            }
        }
    }
}

fn managed_layout(common_dir: &Path) -> Result<ManagedLayout, HookError> {
    if !common_dir.is_absolute() {
        return Err(HookError::InvalidState(
            "repository common directory is not absolute".into(),
        ));
    }
    let base = common_dir.join("arlott");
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
    Ok(ManagedLayout { base, hooks, state })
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
    let Some(metadata) = check_not_symlink(state_path, "installation state is a symbolic link")?
    else {
        return Ok(None);
    };
    if !metadata.is_file() {
        return Err(HookError::InvalidState(
            "installation state is not a regular file".into(),
        ));
    }
    if metadata.len() > STATE_LIMIT {
        return Err(HookError::InvalidState(
            "installation state exceeds the input limit".into(),
        ));
    }
    let bytes = fs::read(state_path)?;
    let installation = serde_json::from_slice(&bytes)
        .map_err(|_| HookError::InvalidState("installation state is not valid JSON".into()))?;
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
    if installation.files.is_empty() {
        return Err(HookError::InvalidState(
            "installation state lists no dispatcher files".into(),
        ));
    }
    let mut previous: Option<&str> = None;
    for file in &installation.files {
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

fn verify_dispatcher_files(
    layout: &ManagedLayout,
    installation: &HookInstallation,
) -> Result<(), HookError> {
    let entries = match fs::read_dir(&layout.hooks) {
        Ok(entries) => entries,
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
    if observed.len() != installation.files.len() {
        return Err(HookError::OwnershipConflict(
            "dispatcher files do not match the installation state".into(),
        ));
    }
    for file in &installation.files {
        let Some(path) = observed.remove(&file.event) else {
            return Err(HookError::OwnershipConflict(
                "a managed hook dispatcher file is missing".into(),
            ));
        };
        if digest_hex(&fs::read(path)?) != file.sha256 {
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

fn restore_dispatcher(
    layout: &ManagedLayout,
    installation: &HookInstallation,
    events: &[String],
) -> Result<(), HookError> {
    match fs::symlink_metadata(&layout.hooks) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(HookError::OwnershipConflict(
                "dispatcher directory was replaced during rollback".into(),
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(&layout.hooks)?;
        }
        Err(error) => return Err(error.into()),
    }
    for event in events {
        let content = wrapper_script(&installation.chained_hooks_directory, event);
        atomic_write(&layout.hooks.join(event), &content, 0o755)?;
    }
    Ok(())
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

fn wrapper_script(previous_directory: &str, event: &str) -> Vec<u8> {
    let original = if previous_directory.ends_with('/') {
        format!("{previous_directory}{event}")
    } else {
        format!("{previous_directory}/{event}")
    };
    let original = shell_single_quote(&original);
    format!(
        "#!/bin/sh\n# Arlott owned hook dispatcher v1. Do not edit.\n# Event: {event}\noriginal='{original}'\nif [ -x \"$original\" ]; then\n  exec \"$original\" \"$@\"\nfi\nexit 0\n"
    )
    .into_bytes()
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
            fs::create_dir(path)?;
            created.push(path.to_path_buf());
            Ok(())
        }
    }
}

fn cleanup_created_dirs(created: &[PathBuf]) {
    for directory in created.iter().rev() {
        let _ = fs::remove_dir(directory);
    }
}

fn cleanup_install_files(files: &[PathBuf], state: &Path, created_dirs: &[PathBuf]) {
    for file in files.iter().rev() {
        let _ = fs::remove_file(file);
    }
    let _ = fs::remove_file(state);
    cleanup_created_dirs(created_dirs);
}

fn atomic_write(path: &Path, bytes: &[u8], mode: u32) -> Result<(), HookError> {
    let parent = path
        .parent()
        .ok_or_else(|| HookError::InvalidState("hook file path has no parent".into()))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    for attempt in 0..100_u32 {
        let temporary = parent.join(format!(
            ".arlott-tmp-{}-{stamp}-{attempt}",
            std::process::id()
        ));
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        };
        let mut failure = file.write_all(bytes).err();
        if failure.is_none() {
            failure = file.sync_all().err();
        }
        #[cfg(unix)]
        if failure.is_none() {
            use std::os::unix::fs::PermissionsExt;
            if let Err(error) = file.set_permissions(fs::Permissions::from_mode(mode)) {
                failure = Some(error);
            }
        }
        #[cfg(not(unix))]
        let _ = mode;
        drop(file);
        if let Some(error) = failure {
            let _ = fs::remove_file(&temporary);
            return Err(error.into());
        }
        if let Err(error) = fs::rename(&temporary, path) {
            let _ = fs::remove_file(&temporary);
            return Err(error.into());
        }
        return Ok(());
    }
    Err(HookError::Io(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a temporary hook file",
    )))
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
    path.to_str()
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
    let value = path.to_string_lossy().replace('\\', "/");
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

use crate::{Redactor, SecurityError, digest, env_name, hex, opaque_key, valid_digest};
use arlott_application::security::{Namespace, ProtectedStore};
use secrecy::{ExposeSecret, SecretString};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{File, Metadata},
    io::Read,
    path::{Component, Path, PathBuf},
};

const MAX_FILE: u64 = 64 * 1024 * 1024;
const MAX_MANIFEST_FILES: usize = 256;
const MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Capability {
    NativeProcess,
    ReadWorktree,
    WriteWorktree,
    Network,
    Credential,
}

pub struct ManifestInput {
    pub repository: PathBuf,
    pub worktree: PathBuf,
    pub working_directory: PathBuf,
    pub principal: String,
    pub task: String,
    pub policy_digest: String,
    pub executable: PathBuf,
    pub arguments: Vec<String>,
    pub environment_names: Vec<String>,
    pub scripts: Vec<PathBuf>,
    pub dependencies: Vec<PathBuf>,
    pub capabilities: Vec<Capability>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservedFile {
    pub path: PathBuf,
    pub resolved_path: PathBuf,
    pub digest: String,
    pub executable: bool,
    pub unix_permissions: Option<u32>,
    pub bytes: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ObservedManifest<'a> {
    version: u32,
    repository: &'a Path,
    repository_identity: &'a str,
    worktree: &'a Path,
    working_directory: &'a Path,
    requested_working_directory: &'a Path,
    principal: &'a str,
    task: &'a str,
    policy_digest: &'a str,
    executable: &'a ObservedFile,
    arguments: &'a [String],
    environment_names: &'a BTreeSet<&'a str>,
    scripts: &'a [ObservedFile],
    dependencies: &'a [ObservedFile],
    capabilities: &'a BTreeSet<Capability>,
}

pub struct Manifest {
    digest: String,
    key: String,
    presentation: serde_json::Value,
}

impl Manifest {
    pub fn digest(&self) -> &str {
        &self.digest
    }

    pub fn presentation(&self) -> &serde_json::Value {
        &self.presentation
    }
}

pub struct VerifiedManifest(Manifest);

impl VerifiedManifest {
    pub fn digest(&self) -> &str {
        self.0.digest()
    }

    pub fn presentation(&self) -> &serde_json::Value {
        self.0.presentation()
    }
}

pub fn capture(input: &ManifestInput, redactor: &Redactor) -> Result<Manifest, SecurityError> {
    if !valid_digest(&input.policy_digest)
        || [&input.principal, &input.task].into_iter().any(|field| {
            field.trim().is_empty() || field.len() > 512 || field.contains(char::is_control)
        })
        || input.arguments.iter().any(|arg| arg.contains('\0'))
        || input.arguments.iter().map(String::len).sum::<usize>() > 64 * 1024
        || input.environment_names.iter().any(|name| !env_name(name))
        || input.scripts.len() + input.dependencies.len() >= MAX_MANIFEST_FILES
        || !input.capabilities.contains(&Capability::NativeProcess)
        || redactor.arguments(&input.arguments) != input.arguments
    {
        return Err(SecurityError::InvalidManifest);
    }

    let repository = directory(&input.repository)?;
    let identity = repository_identity(&repository)?;
    let worktree = directory(&input.worktree)?;
    let requested_working_directory = local_path(&worktree, &input.working_directory)?;
    let working_directory = directory(&requested_working_directory)?;
    if !working_directory.starts_with(&worktree) {
        return Err(SecurityError::OutsideWorktree);
    }

    let executable = executable_path(&input.executable, &worktree)?;
    let mut size = 0;
    let executable = observe(&executable, None, true, &mut size)?;
    let scripts = observe_all(&input.scripts, &worktree, &mut size)?;
    let dependencies = observe_all(&input.dependencies, &worktree, &mut size)?;
    let environment_names = input.environment_names.iter().map(String::as_str).collect();
    let capabilities = input.capabilities.iter().copied().collect();
    let data = ObservedManifest {
        version: 1,
        repository: &repository,
        repository_identity: &identity,
        worktree: &worktree,
        working_directory: &working_directory,
        requested_working_directory: &requested_working_directory,
        principal: &input.principal,
        task: &input.task,
        policy_digest: &input.policy_digest,
        executable: &executable,
        arguments: &input.arguments,
        environment_names: &environment_names,
        scripts: &scripts,
        dependencies: &dependencies,
        capabilities: &capabilities,
    };
    let bytes = serde_json::to_vec(&data).map_err(|_| SecurityError::InvalidManifest)?;
    let mut presentation =
        serde_json::to_value(data).map_err(|_| SecurityError::InvalidManifest)?;
    let digest = digest(&bytes);
    presentation["digest"] = serde_json::json!(digest);
    redact_value(&mut presentation, redactor);
    if identity != repository_identity(&repository)? {
        return Err(SecurityError::ChangedInput);
    }
    let key = opaque_key(&[
        repository.to_str().ok_or(SecurityError::InvalidManifest)?,
        &identity,
        &input.principal,
        &input.task,
    ]);
    Ok(Manifest {
        digest,
        key,
        presentation,
    })
}

pub fn grant(
    store: &impl ProtectedStore,
    input: &ManifestInput,
    redactor: &Redactor,
    approved_digest: &str,
    expires: u64,
    now: u64,
    cancelled: impl FnOnce() -> bool,
) -> Result<Manifest, SecurityError> {
    let manifest = capture(input, redactor)?;
    if manifest.digest != approved_digest {
        return Err(SecurityError::DigestMismatch);
    }
    if expires <= now {
        return Err(SecurityError::ExpiredGrant);
    }
    if cancelled() {
        return Err(SecurityError::Cancelled);
    }
    let record = SecretString::from(format!("v1:{}:{expires}", manifest.digest));
    store.write(Namespace::TrustGrant, &manifest.key, &record)?;
    Ok(manifest)
}

pub fn authorize(
    store: &impl ProtectedStore,
    input: &ManifestInput,
    redactor: &Redactor,
    now: u64,
) -> Result<VerifiedManifest, SecurityError> {
    let manifest = capture(input, redactor)?;
    let grant = store
        .read(Namespace::TrustGrant, &manifest.key)?
        .ok_or(SecurityError::MissingGrant)?;
    let fields: Vec<&str> = grant.expose_secret().split(':').collect();
    let ["v1", approved, expires] = fields.as_slice() else {
        return Err(SecurityError::InvalidStorage);
    };
    let expires = expires
        .parse::<u64>()
        .map_err(|_| SecurityError::InvalidStorage)?;
    if !valid_digest(approved) {
        return Err(SecurityError::InvalidStorage);
    }
    if expires <= now {
        return Err(SecurityError::ExpiredGrant);
    }
    if *approved != manifest.digest {
        return Err(SecurityError::DigestMismatch);
    }
    Ok(VerifiedManifest(manifest))
}

pub fn revoke(
    store: &impl ProtectedStore,
    repository: &Path,
    principal: &str,
    task: &str,
) -> Result<(), SecurityError> {
    let repository = directory(repository)?;
    let identity = repository_identity(&repository)?;
    let repository = repository.to_str().ok_or(SecurityError::InvalidManifest)?;
    store.delete(
        Namespace::TrustGrant,
        &opaque_key(&[repository, &identity, principal, task]),
    )?;
    Ok(())
}

fn redact_value(value: &mut serde_json::Value, redactor: &Redactor) {
    match value {
        serde_json::Value::String(text) => *text = redactor.text(text),
        serde_json::Value::Array(items) => items
            .iter_mut()
            .for_each(|item| redact_value(item, redactor)),
        serde_json::Value::Object(items) => items
            .values_mut()
            .for_each(|item| redact_value(item, redactor)),
        _ => {}
    }
}

fn repository_identity(path: &Path) -> Result<String, SecurityError> {
    let metadata = path.metadata().map_err(|_| SecurityError::ReadInput)?;
    if !metadata.is_dir() {
        return Err(SecurityError::InvalidManifest);
    }
    let created = metadata
        .created()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let created = created.map(|time| time.as_nanos()).unwrap_or(0);
        Ok(format!("{}:{}:{created}", metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    {
        created
            .map(|time| time.as_nanos().to_string())
            .ok_or(SecurityError::InvalidManifest)
    }
}

fn unix_permissions(metadata: &Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(metadata.mode() & 0o7777)
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        None
    }
}

fn directory(path: &Path) -> Result<PathBuf, SecurityError> {
    let resolved = path.canonicalize().map_err(|_| SecurityError::ReadInput)?;
    if !resolved.is_dir() {
        return Err(SecurityError::InvalidManifest);
    }
    Ok(resolved)
}

fn local_path(root: &Path, relative: &Path) -> Result<PathBuf, SecurityError> {
    if relative.as_os_str().is_empty()
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err(SecurityError::OutsideWorktree);
    }
    Ok(root.join(relative))
}

fn executable_path(command: &Path, worktree: &Path) -> Result<PathBuf, SecurityError> {
    if command.is_absolute() {
        return Ok(command.into());
    }
    if command.components().count() > 1 {
        let path = local_path(worktree, command)?;
        let resolved = path.canonicalize().map_err(|_| SecurityError::ReadInput)?;
        if !resolved.starts_with(worktree) {
            return Err(SecurityError::OutsideWorktree);
        }
        return Ok(path);
    }
    let path = std::env::var_os("PATH").ok_or(SecurityError::ReadInput)?;
    std::env::split_paths(&path)
        .filter(|directory| directory.is_absolute())
        .find_map(|directory| {
            let candidate = directory.join(command);
            #[cfg(target_os = "windows")]
            let candidate = if candidate.extension().is_none() {
                candidate.with_extension("exe")
            } else {
                candidate
            };
            candidate
                .metadata()
                .ok()
                .filter(is_executable)
                .map(|_| candidate)
        })
        .ok_or(SecurityError::ReadInput)
}

fn observe_all(
    paths: &[PathBuf],
    root: &Path,
    total: &mut u64,
) -> Result<Vec<ObservedFile>, SecurityError> {
    let mut files = Vec::new();
    for path in paths {
        let logical_path = local_path(root, path)?;
        files.push(observe(&logical_path, Some(root), false, total)?);
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    files.dedup_by(|left, right| left.path == right.path);
    Ok(files)
}

fn observe(
    path: &Path,
    root: Option<&Path>,
    must_be_executable: bool,
    total: &mut u64,
) -> Result<ObservedFile, SecurityError> {
    let resolved = path.canonicalize().map_err(|_| SecurityError::ReadInput)?;
    if root.is_some_and(|root| !resolved.starts_with(root)) {
        return Err(SecurityError::OutsideWorktree);
    }
    let metadata = resolved.metadata().map_err(|_| SecurityError::ReadInput)?;
    if !metadata.is_file() || metadata.len() > MAX_FILE {
        return Err(SecurityError::ReadInput);
    }
    if must_be_executable && !is_executable(&metadata) {
        return Err(SecurityError::InvalidManifest);
    }

    let file = open_file(&resolved)?;
    let open = file.metadata().map_err(|_| SecurityError::ReadInput)?;
    if !same_file(&metadata, &open) {
        return Err(SecurityError::ChangedInput);
    }
    let mut reader = file.take(MAX_FILE + 1);
    let mut hasher = Sha256::new();
    let mut buffer = [0; 32 * 1024];
    let mut size = 0;
    loop {
        let count = reader
            .read(&mut buffer)
            .map_err(|_| SecurityError::ReadInput)?;
        if count == 0 {
            break;
        }
        size += count as u64;
        *total += count as u64;
        if size > MAX_FILE || *total > MAX_TOTAL_BYTES {
            return Err(SecurityError::ReadInput);
        }
        hasher.update(&buffer[..count]);
    }
    if size != metadata.len()
        || path
            .canonicalize()
            .map_err(|_| SecurityError::ChangedInput)?
            != resolved
        || !same_file(
            &metadata,
            &resolved
                .metadata()
                .map_err(|_| SecurityError::ChangedInput)?,
        )
    {
        return Err(SecurityError::ChangedInput);
    }
    Ok(ObservedFile {
        path: path.into(),
        resolved_path: resolved,
        digest: hex(&hasher.finalize()),
        executable: is_executable(&metadata),
        unix_permissions: unix_permissions(&metadata),
        bytes: size,
    })
}

fn open_file(path: &Path) -> Result<File, SecurityError> {
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags, open};
        open(
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map(File::from)
        .map_err(|_| SecurityError::ReadInput)
    }
    #[cfg(not(unix))]
    {
        File::open(path).map_err(|_| SecurityError::ReadInput)
    }
}

fn same_file(before: &Metadata, after: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if before.dev() != after.dev()
            || before.ino() != after.ino()
            || before.mode() != after.mode()
            || before.ctime() != after.ctime()
            || before.ctime_nsec() != after.ctime_nsec()
        {
            return false;
        }
    }
    before.is_file()
        && after.is_file()
        && before.len() == after.len()
        && before.modified().ok() == after.modified().ok()
}

fn is_executable(metadata: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    metadata.is_file()
}

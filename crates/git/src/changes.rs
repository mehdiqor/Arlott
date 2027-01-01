//! Working-tree status, unified diffs and index writes for desktop editing.

use crate::{CancellationToken, Git, GitError, ProcessError};
use arlott_application::{
    changes::{DiffHunk, ParsedPatch, parse_patch},
    git::RepositoryLocation,
};
use serde::Serialize;
use sha2::Digest;
use std::{
    ffi::OsString,
    fs::{self, File},
    io::Read,
    path::Path,
};

/// Diffs larger than this are reported as truncated instead of parsed.
pub const MAX_DIFF_BYTES: usize = 256 * 1024;
/// Files larger than this cannot be edited line by line through the desktop.
pub const MAX_EDIT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusEntry {
    pub path: String,
    pub status: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum OperationKind {
    None,
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkingChanges {
    pub staged: Vec<StatusEntry>,
    pub unstaged: Vec<StatusEntry>,
    pub untracked: Vec<String>,
    pub conflicted: Vec<String>,
    pub operation: OperationKind,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiffView {
    pub path: String,
    pub staged: bool,
    pub binary: bool,
    pub large: bool,
    pub hunks: Vec<DiffHunk>,
    pub digest: String,
    pub index_oid: Option<String>,
    pub base_oid: Option<String>,
    pub mode: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct DiffContext {
    pub path: String,
    pub staged: bool,
    pub binary: bool,
    pub large: bool,
    pub patch: ParsedPatch,
    pub index_oid: Option<String>,
    pub base_oid: Option<String>,
    pub mode: Option<u32>,
    pub digest: String,
}

impl DiffContext {
    pub fn view(&self) -> FileDiffView {
        FileDiffView {
            path: self.path.clone(),
            staged: self.staged,
            binary: self.binary,
            large: self.large,
            hunks: self
                .patch
                .hunks
                .iter()
                .map(arlott_application::changes::Hunk::to_view)
                .collect(),
            digest: self.digest.clone(),
            index_oid: self.index_oid.clone(),
            base_oid: self.base_oid.clone(),
            mode: self.mode,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexStage {
    pub mode: u32,
    pub oid: String,
    pub stage: u8,
}

fn parse_index_stages(raw: &[u8]) -> Result<Vec<IndexStage>, GitError> {
    let mut stages = Vec::new();
    if raw.is_empty() {
        return Ok(stages);
    }
    let raw = raw
        .strip_suffix(b"\0")
        .ok_or(GitError::InvalidOutput("index stage terminator"))?;
    for record in raw.split(|byte| *byte == 0) {
        let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
            return Err(GitError::InvalidOutput("index stage"));
        };
        let meta = std::str::from_utf8(&record[..tab])
            .map_err(|_| GitError::InvalidOutput("index stage"))?;
        let fields: Vec<_> = meta.split(' ').collect();
        let [mode, oid, stage] = fields.as_slice() else {
            return Err(GitError::InvalidOutput("index stage fields"));
        };
        let mode =
            u32::from_str_radix(mode, 8).map_err(|_| GitError::InvalidOutput("index mode"))?;
        let oid = arlott_application::git::ObjectId::from_hex(oid)
            .ok_or(GitError::InvalidOutput("index object"))?
            .as_str()
            .to_owned();
        let stage: u8 = stage
            .parse()
            .map_err(|_| GitError::InvalidOutput("index stage number"))?;
        stages.push(IndexStage { mode, oid, stage });
    }
    Ok(stages)
}

pub fn validate_relative_path(path: &str) -> Result<(), GitError> {
    if path.is_empty()
        || path.contains('\0')
        || path.starts_with('/')
        || path.starts_with('\\')
        || path.split(['/', '\\']).any(|part| {
            part.is_empty() || part == "." || part == ".." || part.eq_ignore_ascii_case(".git")
        })
        || (path.len() >= 2 && path.as_bytes()[1] == b':')
    {
        return Err(GitError::InvalidOutput("relative repository path"));
    }
    Ok(())
}

pub(crate) fn checked_path(root: &Path, path: &str) -> Result<std::path::PathBuf, GitError> {
    validate_relative_path(path)?;
    let full = root.join(path);
    let mut current = root.to_path_buf();
    for component in Path::new(path).components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.is_symlink() || (!meta.is_dir() && !meta.is_file()) => {
                return Err(GitError::InvalidOutput("unsafe worktree path"));
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(GitError::Process(e.into())),
        }
    }
    Ok(full)
}

impl Git {
    pub async fn working_changes(
        &self,
        location: &RepositoryLocation,
        cancel: &CancellationToken,
    ) -> Result<WorkingChanges, GitError> {
        let cwd = location.command_directory();
        let snapshot = self.inspect(cwd, cancel).await?;
        let (staged, unstaged, untracked) = tokio::try_join!(
            self.checked(
                cwd,
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "diff",
                    "--cached",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-renames",
                    "--name-status",
                    "-z",
                    "--",
                ],
                cancel,
            ),
            self.checked(
                cwd,
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-renames",
                    "--name-status",
                    "-z",
                    "--",
                ],
                cancel,
            ),
            self.checked(
                cwd,
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "ls-files",
                    "--others",
                    "--exclude-standard",
                    "-z",
                ],
                cancel,
            ),
        )?;
        let mut conflicted: Vec<String> = snapshot
            .index
            .iter()
            .filter(|entry| entry.stage > 0)
            .map(|entry| String::from_utf8_lossy(&entry.path).into_owned())
            .collect();
        conflicted.sort();
        conflicted.dedup();
        Ok(WorkingChanges {
            staged: parse_name_status(&staged)?,
            unstaged: parse_name_status(&unstaged)?,
            untracked: parse_path_list(&untracked)?,
            conflicted,
            operation: detect_operation(&location.git_dir),
        })
    }

    pub async fn diff_context(
        &self,
        location: &RepositoryLocation,
        path: &str,
        staged: bool,
        cancel: &CancellationToken,
    ) -> Result<DiffContext, GitError> {
        validate_relative_path(path)?;
        let Some(worktree) = location.worktree.as_deref() else {
            return Err(GitError::InvalidOutput("working tree checkout"));
        };
        let snapshot = self.inspect(worktree, cancel).await?;
        let path_bytes = path.as_bytes();
        let entry = snapshot
            .index
            .iter()
            .find(|entry| entry.stage == 0 && entry.path == path_bytes);
        let index_oid = entry.map(|entry| entry.object.as_str().to_owned());
        let mode = entry.map(|entry| entry.mode);
        let base_oid = if staged {
            self.head_entry(worktree, path, cancel)
                .await?
                .map(|(_, oid)| oid)
        } else {
            index_oid.clone()
        };
        let mut arguments: Vec<OsString> =
            ["--literal-pathspecs", "-c", "core.fsmonitor=false", "diff"]
                .into_iter()
                .map(OsString::from)
                .collect();
        if staged {
            arguments.push(OsString::from("--cached"));
        }
        for flag in [
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--unified=3",
            "--",
        ] {
            arguments.push(OsString::from(flag));
        }
        arguments.push(OsString::from(path));
        let refs: Vec<&std::ffi::OsStr> = arguments.iter().map(OsString::as_os_str).collect();
        let output = self
            .command_os_full(worktree, &refs, &[], None, cancel)
            .await?;
        let raw = output.checked()?;
        let mut large = raw.len() > MAX_DIFF_BYTES;
        let binary_marker = raw
            .split(|byte| *byte == b'\n')
            .any(|line| line.starts_with(b"Binary files ") || line == b"GIT binary patch");
        let patch = if large {
            ParsedPatch {
                binary: binary_marker,
                hunks: Vec::new(),
            }
        } else {
            parse_patch(&raw).map_err(|_| GitError::InvalidOutput("unified diff"))?
        };
        let mut binary = binary_marker || patch.binary;
        if raw.is_empty() && !staged && base_oid.is_none() {
            let full = checked_path(worktree, path)?;
            if let Ok(metadata) = fs::metadata(&full)
                && metadata.is_file()
            {
                if metadata.len() > MAX_DIFF_BYTES as u64 {
                    large = true;
                }
                if let Ok(mut file) = File::open(&full) {
                    let mut sample = [0u8; 8000];
                    let read = file.read(&mut sample).unwrap_or(0);
                    let bytes = &sample[..read];
                    let invalid_utf8 = matches!(
                        std::str::from_utf8(bytes),
                        Err(error) if error.error_len().is_some()
                    );
                    binary = bytes.contains(&0) || invalid_utf8;
                }
            }
        }
        let digest = sha2::Sha256::digest(&raw)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        Ok(DiffContext {
            path: path.to_owned(),
            staged,
            binary,
            large,
            patch,
            index_oid,
            base_oid,
            mode,
            digest,
        })
    }

    /// Read the index entry for one path, including unmerged stages.
    pub async fn index_state(
        &self,
        worktree: &Path,
        path: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<IndexStage>, GitError> {
        validate_relative_path(path)?;
        let raw = self
            .checked(
                worktree,
                &[
                    "--literal-pathspecs",
                    "ls-files",
                    "--stage",
                    "-z",
                    "--",
                    path,
                ],
                cancel,
            )
            .await?;
        parse_index_stages(&raw)
    }

    pub async fn head_entry(
        &self,
        cwd: &Path,
        path: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<(u32, String)>, GitError> {
        validate_relative_path(path)?;
        let output = self
            .command(
                cwd,
                &["--literal-pathspecs", "ls-tree", "-z", "HEAD", "--", path],
                cancel,
            )
            .await?;
        if !output.status.success() || output.stdout.is_empty() {
            return Ok(None);
        }
        let raw = output
            .stdout
            .strip_suffix(b"\0")
            .ok_or(GitError::InvalidOutput("tree entry terminator"))?;
        let record = raw.split(|byte| *byte == 0).next().unwrap_or(raw);
        let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
            return Err(GitError::InvalidOutput("tree entry"));
        };
        let header = std::str::from_utf8(&record[..tab])
            .map_err(|_| GitError::InvalidOutput("tree entry metadata"))?;
        let fields: Vec<_> = header.split(' ').collect();
        let [mode, kind, oid] = fields.as_slice() else {
            return Err(GitError::InvalidOutput("tree entry fields"));
        };
        if *kind != "blob" {
            return Err(GitError::InvalidOutput("blob tree entry"));
        }
        let mode =
            u32::from_str_radix(mode, 8).map_err(|_| GitError::InvalidOutput("tree mode"))?;
        let oid = arlott_application::git::ObjectId::from_hex(oid)
            .ok_or(GitError::InvalidOutput("tree object id"))?;
        Ok(Some((mode, oid.as_str().to_owned())))
    }

    pub async fn read_blob(
        &self,
        cwd: &Path,
        oid: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, GitError> {
        let object = arlott_application::git::ObjectId::from_hex(oid)
            .ok_or(GitError::InvalidOutput("blob object id"))?;
        let output = self
            .command(cwd, &["cat-file", "blob", object.as_str()], cancel)
            .await?;
        let content = output.checked()?;
        if content.len() > MAX_EDIT_BYTES {
            return Err(ProcessError::OutputLimit.into());
        }
        Ok(content)
    }

    pub async fn hash_blob(
        &self,
        cwd: &Path,
        content: &[u8],
        cancel: &CancellationToken,
    ) -> Result<String, GitError> {
        let output = self
            .checked_full(cwd, &["hash-object", "--stdin"], &[], Some(content), cancel)
            .await?;
        let text = std::str::from_utf8(&output)
            .map_err(|_| GitError::InvalidOutput("blob hash"))?
            .trim();
        let oid = arlott_application::git::ObjectId::from_hex(text)
            .ok_or(GitError::InvalidOutput("blob hash"))?;
        Ok(oid.as_str().to_owned())
    }

    pub async fn write_blob(
        &self,
        cwd: &Path,
        content: &[u8],
        cancel: &CancellationToken,
    ) -> Result<String, GitError> {
        let output = self
            .checked_full(
                cwd,
                &["hash-object", "-w", "--stdin"],
                &[],
                Some(content),
                cancel,
            )
            .await?;
        let text = std::str::from_utf8(&output)
            .map_err(|_| GitError::InvalidOutput("blob write"))?
            .trim();
        let oid = arlott_application::git::ObjectId::from_hex(text)
            .ok_or(GitError::InvalidOutput("blob write"))?;
        Ok(oid.as_str().to_owned())
    }

    pub async fn worktree_blob_oid(
        &self,
        worktree: &Path,
        path: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, GitError> {
        validate_relative_path(path)?;
        if !checked_path(worktree, path)?.is_file() {
            return Ok(None);
        }
        let argument = format!("--path={path}");
        let output = self
            .checked(worktree, &["hash-object", &argument, "--", path], cancel)
            .await?;
        let text = std::str::from_utf8(&output)
            .map_err(|_| GitError::InvalidOutput("worktree blob hash"))?
            .trim();
        let oid = arlott_application::git::ObjectId::from_hex(text)
            .ok_or(GitError::InvalidOutput("worktree blob hash"))?;
        Ok(Some(oid.as_str().to_owned()))
    }

    pub async fn set_index_entry(
        &self,
        worktree: &Path,
        mode: u32,
        oid: &str,
        path: &str,
        cancel: &CancellationToken,
    ) -> Result<(), GitError> {
        validate_relative_path(path)?;
        let object = arlott_application::git::ObjectId::from_hex(oid)
            .ok_or(GitError::InvalidOutput("index object id"))?;
        let mut input = format!("{mode:o} {}\t", object.as_str()).into_bytes();
        input.extend_from_slice(path.as_bytes());
        input.push(0);
        self.checked_full(
            worktree,
            &["update-index", "-z", "--index-info"],
            &[],
            Some(&input),
            cancel,
        )
        .await?;
        Ok(())
    }

    pub async fn remove_index_entry(
        &self,
        worktree: &Path,
        path: &str,
        cancel: &CancellationToken,
    ) -> Result<(), GitError> {
        validate_relative_path(path)?;
        let format = self
            .checked(worktree, &["rev-parse", "--show-object-format"], cancel)
            .await?;
        let length = match format.as_slice() {
            b"sha256\n" => 64,
            b"sha1\n" | b"\n" => 40,
            _ => return Err(GitError::InvalidOutput("object format")),
        };
        let mut input = format!("0 {}\t", "0".repeat(length)).into_bytes();
        input.extend_from_slice(path.as_bytes());
        input.push(0);
        self.checked_full(
            worktree,
            &["update-index", "-z", "--index-info"],
            &[],
            Some(&input),
            cancel,
        )
        .await?;
        Ok(())
    }
}

pub(crate) fn detect_operation(git_dir: &Path) -> OperationKind {
    if git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists() {
        OperationKind::Rebase
    } else if git_dir.join("MERGE_HEAD").exists() {
        OperationKind::Merge
    } else if git_dir.join("CHERRY_PICK_HEAD").exists() {
        OperationKind::CherryPick
    } else if git_dir.join("REVERT_HEAD").exists() {
        OperationKind::Revert
    } else {
        OperationKind::None
    }
}

fn parse_name_status(raw: &[u8]) -> Result<Vec<StatusEntry>, GitError> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let raw = raw
        .strip_suffix(b"\0")
        .ok_or(GitError::InvalidOutput("diff name status terminator"))?;
    let mut fields = raw.split(|byte| *byte == 0);
    let mut entries = Vec::new();
    while let Some(status) = fields.next() {
        let path = fields
            .next()
            .ok_or(GitError::InvalidOutput("diff name status path"))?;
        let status = match status.first() {
            Some(b'A') => "added",
            Some(b'M') => "modified",
            Some(b'D') => "deleted",
            Some(b'T') => "typechange",
            Some(b'U') => "unmerged",
            Some(b'C') => "copied",
            Some(b'R') => "renamed",
            _ => return Err(GitError::InvalidOutput("diff name status code")),
        };
        entries.push(StatusEntry {
            path: String::from_utf8_lossy(path).into_owned(),
            status: status.to_owned(),
        });
    }
    Ok(entries)
}

fn parse_path_list(raw: &[u8]) -> Result<Vec<String>, GitError> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let raw = raw
        .strip_suffix(b"\0")
        .ok_or(GitError::InvalidOutput("path list terminator"))?;
    Ok(raw
        .split(|byte| *byte == 0)
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect())
}

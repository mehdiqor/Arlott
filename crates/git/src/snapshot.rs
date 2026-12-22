use crate::{CancellationToken, Git, GitError};
use arlott_application::git::{
    Head, IndexEntry, ObjectId, RepositoryLocation, RepositorySnapshot, Worktree,
};
use std::{
    path::{Path, PathBuf},
    str,
};

impl Git {
    pub(super) async fn observe(
        &self,
        location: &RepositoryLocation,
        cancel: &CancellationToken,
    ) -> Result<RepositorySnapshot, GitError> {
        let cwd = location.command_directory();
        let index = async {
            if location.worktree.is_none() {
                return Ok(Vec::new());
            }
            let raw = self
                .checked(
                    cwd,
                    &[
                        "-c",
                        "core.fsmonitor=false",
                        "ls-files",
                        "--stage",
                        "--full-name",
                        "-z",
                    ],
                    cancel,
                )
                .await?;
            index_entries(&raw)
        };
        let (head, index, worktrees, remotes, shallow) = tokio::try_join!(
            self.head(location, cancel),
            index,
            self.checked(cwd, &["worktree", "list", "--porcelain", "-z"], cancel),
            self.checked(cwd, &["remote"], cancel),
            self.checked(cwd, &["rev-parse", "--is-shallow-repository"], cancel),
        )?;
        let upstream = if let Head::Branch { name, .. } = &head {
            let reference = format!("refs/heads/{name}");
            let value = self
                .checked(
                    cwd,
                    &[
                        "for-each-ref",
                        "--format=%(upstream)",
                        "--count=1",
                        &reference,
                    ],
                    cancel,
                )
                .await?;
            if value == b"\n" || value.is_empty() {
                None
            } else {
                Some(text_line(&value, "upstream")?)
            }
        } else {
            None
        };
        let remotes =
            str::from_utf8(&remotes).map_err(|_| GitError::InvalidOutput("remote names"))?;
        let shallow = match shallow.as_slice() {
            b"true\n" => true,
            b"false\n" => false,
            _ => return Err(GitError::InvalidOutput("shallow repository indicator")),
        };

        Ok(RepositorySnapshot {
            location: location.clone(),
            head,
            index,
            worktrees: worktree_list(&worktrees)?,
            remotes: remotes.lines().map(str::to_owned).collect(),
            upstream,
            shallow,
        })
    }

    async fn head(
        &self,
        location: &RepositoryLocation,
        cancel: &CancellationToken,
    ) -> Result<Head, GitError> {
        let cwd = location.command_directory();
        let storage = self
            .checked(cwd, &["rev-parse", "--show-ref-format"], cancel)
            .await?;
        match storage.as_slice() {
            b"reftable\n" => {
                let head = self.cli_head(cwd, cancel).await?;
                if let Head::Branch { commit, .. } | Head::Detached { commit } = &head {
                    let kind = self
                        .checked(cwd, &["cat-file", "-t", commit.as_str()], cancel)
                        .await?;
                    if kind != b"commit\n" {
                        return Err(GitError::InvalidOutput("pinned commit type"));
                    }
                    let raw = self
                        .checked(cwd, &["cat-file", "commit", commit.as_str()], cancel)
                        .await?;
                    let id = gix::ObjectId::from_hex(commit.as_str().as_bytes())
                        .map_err(|_| GitError::InvalidOutput("pinned commit ID"))?;
                    gix::objs::CommitRef::from_bytes(&raw, id.kind())
                        .map_err(|_| GitError::InvalidOutput("pinned commit content"))?;
                }
                Ok(head)
            }
            b"files\n" | b"--show-ref-format\n" => {
                let directory = location.git_dir.clone();
                let worker = tokio::task::spawn_blocking(move || gix_head(&directory));
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => Err(crate::ProcessError::Cancelled.into()),
                    () = tokio::time::sleep(self.timeout) => Err(crate::ProcessError::TimedOut.into()),
                    result = worker => result.map_err(|error| GitError::ObjectRead(Box::new(error)))?,
                }
            }
            _ => Err(GitError::InvalidOutput("reference storage format")),
        }
    }

    pub(super) async fn cli_head(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<Head, GitError> {
        let symbolic = self
            .command(cwd, &["symbolic-ref", "--quiet", "HEAD"], cancel)
            .await?;
        let reference = match symbolic.status.code() {
            Some(0) => text_line(&symbolic.stdout, "symbolic HEAD")?,
            Some(1) => {
                let raw = self
                    .checked(cwd, &["rev-parse", "--verify", "HEAD"], cancel)
                    .await?;
                let commit = object_id(&text_line(&raw, "detached HEAD")?)?;
                return Ok(Head::Detached { commit });
            }
            _ => return Err(symbolic.into_failure().into()),
        };
        let name = branch_name(&reference)?.to_owned();
        let exists = self
            .command(cwd, &["show-ref", "--exists", &reference], cancel)
            .await?;
        match exists.status.code() {
            Some(2) => Ok(Head::Unborn { name }),
            Some(0) => {
                let raw = self
                    .checked(
                        cwd,
                        &["rev-parse", "--verify", "--end-of-options", &reference],
                        cancel,
                    )
                    .await?;
                let commit = object_id(&text_line(&raw, "branch HEAD")?)?;
                Ok(Head::Branch { name, commit })
            }
            _ => Err(exists.into_failure().into()),
        }
    }
}

fn gix_head(directory: &Path) -> Result<Head, GitError> {
    let repository = gix::open(directory).map_err(|error| GitError::ObjectRead(Box::new(error)))?;
    let head = repository
        .head()
        .map_err(|error| GitError::ObjectRead(Box::new(error)))?;
    let name = head
        .referent_name()
        .map(|name| {
            let reference =
                str::from_utf8(name.as_bstr()).map_err(|_| GitError::InvalidOutput("HEAD ref"))?;
            Ok::<_, GitError>(branch_name(reference)?.to_owned())
        })
        .transpose()?;

    if head.is_unborn() {
        let name = name.ok_or(GitError::InvalidOutput("unborn branch"))?;
        return Ok(Head::Unborn { name });
    }

    let id = match head.id() {
        Some(id) => id,
        None => head
            .into_peeled_id()
            .map_err(|error| GitError::ObjectRead(Box::new(error)))?,
    };
    let object = repository
        .find_commit(id)
        .map_err(|error| GitError::ObjectRead(Box::new(error)))?;
    object
        .decode()
        .map_err(|error| GitError::ObjectRead(Box::new(error)))?;
    let commit = object_id(&id.to_string())?;

    match name {
        Some(name) => Ok(Head::Branch { name, commit }),
        None => Ok(Head::Detached { commit }),
    }
}

fn branch_name(reference: &str) -> Result<&str, GitError> {
    reference
        .strip_prefix("refs/heads/")
        .filter(|name| !name.is_empty())
        .ok_or(GitError::InvalidOutput("branch ref"))
}

fn object_id(raw: &str) -> Result<ObjectId, GitError> {
    ObjectId::from_hex(raw).ok_or(GitError::InvalidOutput("object ID"))
}

fn line(raw: &[u8]) -> Option<&[u8]> {
    raw.strip_suffix(b"\n")
}

pub(super) fn text_line(raw: &[u8], context: &'static str) -> Result<String, GitError> {
    line(raw)
        .and_then(|raw| str::from_utf8(raw).ok())
        .filter(|value| !value.contains('\n'))
        .map(str::to_owned)
        .ok_or(GitError::InvalidOutput(context))
}

pub(super) fn path_line(raw: &[u8]) -> Result<PathBuf, GitError> {
    path_bytes(line(raw).ok_or(GitError::InvalidOutput("repository path"))?)
}

fn path_bytes(raw: &[u8]) -> Result<PathBuf, GitError> {
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(raw))
    };
    #[cfg(not(unix))]
    let path =
        PathBuf::from(str::from_utf8(raw).map_err(|_| GitError::InvalidOutput("repository path"))?);
    if !path.is_absolute() {
        return Err(GitError::InvalidOutput("absolute repository path"));
    }
    Ok(path)
}

fn index_entries(raw: &[u8]) -> Result<Vec<IndexEntry>, GitError> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let raw = raw
        .strip_suffix(b"\0")
        .ok_or(GitError::InvalidOutput("index terminator"))?;
    raw.split(|byte| *byte == 0)
        .map(|record| {
            let split = record
                .iter()
                .position(|byte| *byte == b'\t')
                .ok_or(GitError::InvalidOutput("index entry"))?;
            let header = str::from_utf8(&record[..split])
                .map_err(|_| GitError::InvalidOutput("index metadata"))?;
            let fields: Vec<_> = header.split(' ').collect();
            let [mode, object, stage] = fields.as_slice() else {
                return Err(GitError::InvalidOutput("index entry"));
            };
            let mode =
                u32::from_str_radix(mode, 8).map_err(|_| GitError::InvalidOutput("index mode"))?;
            let stage = stage
                .parse::<u8>()
                .ok()
                .filter(|value| *value <= 3)
                .ok_or(GitError::InvalidOutput("index stage"))?;
            let path = record[split + 1..].to_vec();
            if path.is_empty() {
                return Err(GitError::InvalidOutput("index path"));
            }
            Ok(IndexEntry {
                mode,
                object: object_id(object)?,
                stage,
                path,
            })
        })
        .collect()
}

fn worktree_list(raw: &[u8]) -> Result<Vec<Worktree>, GitError> {
    let raw = raw
        .strip_suffix(b"\0\0")
        .ok_or(GitError::InvalidOutput("worktree terminator"))?;
    let fields: Vec<_> = raw.split(|byte| *byte == 0).collect();
    fields
        .split(|field| field.is_empty())
        .map(|record| {
            let Some((path, attributes)) = record.split_first() else {
                return Err(GitError::InvalidOutput("worktree record"));
            };
            let path = path
                .strip_prefix(b"worktree ")
                .ok_or(GitError::InvalidOutput("worktree path"))?;
            let mut worktree = Worktree {
                path: path_bytes(path)?,
                head: None,
                branch: None,
                bare: false,
                locked: false,
                prunable: false,
            };
            for attribute in attributes {
                let key_end = attribute
                    .iter()
                    .position(|byte| *byte == b' ')
                    .unwrap_or(attribute.len());
                match &attribute[..key_end] {
                    b"HEAD" => {
                        let bytes = attribute
                            .get(key_end + 1..)
                            .ok_or(GitError::InvalidOutput("worktree HEAD"))?;
                        let id = object_id(
                            str::from_utf8(bytes)
                                .map_err(|_| GitError::InvalidOutput("worktree HEAD"))?,
                        )?;
                        if id.as_str().bytes().any(|byte| byte != b'0') {
                            worktree.head = Some(id);
                        }
                    }
                    b"branch" => {
                        let bytes = attribute
                            .get(key_end + 1..)
                            .ok_or(GitError::InvalidOutput("worktree branch"))?;
                        let reference = str::from_utf8(bytes)
                            .map_err(|_| GitError::InvalidOutput("worktree branch"))?;
                        worktree.branch = Some(branch_name(reference)?.to_owned());
                    }
                    b"bare" => worktree.bare = true,
                    b"locked" => worktree.locked = true,
                    b"prunable" => worktree.prunable = true,
                    _ => {}
                }
            }
            Ok(worktree)
        })
        .collect()
}
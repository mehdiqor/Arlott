//! Read-only inspection of Git LFS state, submodules and commit signing.

use crate::{CancellationToken, Git, GitError};
use arlott_application::git::RepositoryLocation;
use serde::Serialize;
use sha2::Digest;
use std::{fs, io::Read, path::Path};

const LFS_POINTER_PREFIX: &str = "version https://git-lfs.github.com/spec/v1";
const MAX_POINTER_BYTES: u64 = 1024;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LfsStatus {
    pub available: bool,
    pub files: Vec<LfsFile>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LfsFile {
    pub path: String,
    pub kind: String,
    pub oid: Option<String>,
    pub size: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleView {
    pub path: String,
    pub recorded: Option<String>,
    pub checked_out: Option<String>,
    pub state: String,
    pub dirty: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SigningStatus {
    pub configured: bool,
    pub sign_commit: bool,
    pub format: Option<String>,
    pub key: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdvancedView {
    pub lfs: LfsStatus,
    pub submodules: Vec<SubmoduleView>,
    pub signing: SigningStatus,
}

impl Git {
    pub async fn advanced_view(
        &self,
        location: &RepositoryLocation,
        cancel: &CancellationToken,
    ) -> Result<AdvancedView, GitError> {
        let worktree = location
            .worktree
            .as_deref()
            .ok_or(GitError::InvalidOutput("working tree"))?;
        let lfs_available = self
            .command(worktree, &["lfs", "version"], cancel)
            .await
            .is_ok_and(|output| output.status.success());
        let files = self.lfs_files(worktree, cancel).await?;
        let submodules = self.submodule_views(worktree, cancel).await?;
        let signing = self.signing_status(worktree, cancel).await?;
        Ok(AdvancedView {
            lfs: LfsStatus {
                available: lfs_available,
                files,
            },
            submodules,
            signing,
        })
    }

    async fn lfs_files(
        &self,
        worktree: &Path,
        cancel: &CancellationToken,
    ) -> Result<Vec<LfsFile>, GitError> {
        let tracked = self
            .checked(
                worktree,
                &[
                    "ls-files",
                    "--cached",
                    "--others",
                    "--exclude-standard",
                    "-z",
                ],
                cancel,
            )
            .await?;
        if tracked.is_empty() {
            return Ok(Vec::new());
        }
        let mut paths = std::collections::BTreeSet::new();
        let attributes = self
            .checked_full(
                worktree,
                &["check-attr", "-z", "--stdin", "filter"],
                &[],
                Some(&tracked),
                cancel,
            )
            .await?;
        let mut fields = attributes.split(|byte| *byte == 0);
        while let (Some(path), Some(_attribute), Some(value)) =
            (fields.next(), fields.next(), fields.next())
        {
            if value == b"lfs" && !path.is_empty() {
                paths.insert(String::from_utf8_lossy(path).into_owned());
            }
        }
        let mut candidates = paths.clone();
        let grep = self
            .command(
                worktree,
                &[
                    "grep",
                    "--untracked",
                    "-l",
                    "-z",
                    "-F",
                    "version https://git-lfs.github.com/spec/v1",
                    "--",
                    ".",
                ],
                cancel,
            )
            .await?;
        if grep.status.success() {
            for path in grep.stdout.split(|byte| *byte == 0) {
                if !path.is_empty() {
                    candidates.insert(String::from_utf8_lossy(path).into_owned());
                }
            }
        }
        Ok(candidates
            .into_iter()
            .map(|path| classify_lfs_file(worktree, path))
            .filter(|file| file.kind == "pointer" || paths.contains(&file.path))
            .collect())
    }

    pub async fn submodule_signature(
        &self,
        location: &RepositoryLocation,
        cancel: &CancellationToken,
    ) -> Result<(String, bool), GitError> {
        let worktree = location
            .worktree
            .as_deref()
            .ok_or(GitError::InvalidOutput("working tree"))?;
        let submodules = self.submodule_views(worktree, cancel).await?;
        let clean = submodules.iter().all(|module| module.state == "clean");
        let index = self
            .checked(worktree, &["ls-files", "--stage", "-z"], cancel)
            .await?;
        let config = self
            .checked(worktree, &["config", "--null", "--list"], cancel)
            .await?;
        let modules = crate::desktop::file_digest(worktree, ".gitmodules")?;
        let encoded = serde_json::to_vec(&(
            submodules,
            modules,
            crate::desktop::hex_bytes_digest(&config),
            crate::desktop::hex_bytes_digest(&index),
        ))
        .map_err(|_| GitError::InvalidOutput("submodule state"))?;
        let digest = sha2::Sha256::digest(&encoded)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        Ok((digest, clean))
    }

    async fn submodule_views(
        &self,
        worktree: &Path,
        cancel: &CancellationToken,
    ) -> Result<Vec<SubmoduleView>, GitError> {
        if !crate::changes::checked_path(worktree, ".gitmodules")?.is_file() {
            return Ok(Vec::new());
        }
        let configured = self
            .checked(
                worktree,
                &[
                    "config",
                    "-f",
                    ".gitmodules",
                    "--get-regexp",
                    r"^submodule\..*\.path$",
                ],
                cancel,
            )
            .await?;
        let mut paths = Vec::new();
        for line in configured.split(|byte| *byte == b'\n') {
            if line.is_empty() {
                continue;
            }
            let text = String::from_utf8_lossy(line);
            if let Some((_, path)) = text.split_once(' ') {
                paths.push(path.trim().to_owned());
            }
        }
        let mut submodules = Vec::with_capacity(paths.len());
        for path in paths {
            crate::changes::validate_relative_path(&path)?;
            let recorded = self
                .checked(
                    worktree,
                    &["--literal-pathspecs", "ls-files", "--stage", "--", &path],
                    cancel,
                )
                .await?;
            let recorded = String::from_utf8_lossy(&recorded)
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .map(str::to_owned)
                .filter(|oid| arlott_application::git::ObjectId::from_hex(oid).is_some());
            let sub_path = crate::changes::checked_path(worktree, &path)?;
            let mut checked_out = None;
            let mut dirty = false;
            if sub_path.is_dir() && sub_path.join(".git").exists() {
                let head = self
                    .command(&sub_path, &["rev-parse", "--verify", "HEAD"], cancel)
                    .await?;
                if head.status.success() {
                    let text = String::from_utf8_lossy(&head.stdout).trim().to_owned();
                    if arlott_application::git::ObjectId::from_hex(&text).is_some() {
                        checked_out = Some(text);
                    }
                }
                let status = self
                    .checked(
                        &sub_path,
                        &[
                            "-c",
                            "core.fsmonitor=false",
                            "status",
                            "--porcelain",
                            "--untracked-files=no",
                        ],
                        cancel,
                    )
                    .await?;
                dirty = !status.is_empty();
            }
            let state = match (&recorded, &checked_out) {
                (_, None) => "uninitialized",
                (Some(recorded), Some(checked_out)) if recorded != checked_out => {
                    "revision-mismatch"
                }
                _ if dirty => "dirty",
                _ => "clean",
            };
            submodules.push(SubmoduleView {
                path,
                recorded,
                checked_out,
                state: state.to_owned(),
                dirty,
            });
        }
        Ok(submodules)
    }

    async fn signing_status(
        &self,
        worktree: &Path,
        cancel: &CancellationToken,
    ) -> Result<SigningStatus, GitError> {
        let format = self.config_value(worktree, "gpg.format", cancel).await?;
        let key = self
            .config_value(worktree, "user.signingkey", cancel)
            .await?;
        let sign_commit = self
            .config_value(worktree, "commit.gpgsign", cancel)
            .await?
            .is_some_and(|value| {
                matches!(
                    value.to_ascii_lowercase().as_str(),
                    "true" | "yes" | "on" | "1"
                )
            });
        let format = format.unwrap_or_else(|| "openpgp".to_owned());
        let configured = key.is_some() || format == "openpgp";
        Ok(SigningStatus {
            configured,
            sign_commit,
            format: Some(format),
            key,
        })
    }

    async fn config_value(
        &self,
        worktree: &Path,
        key: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, GitError> {
        let output = self
            .command(worktree, &["config", "--get", key], cancel)
            .await?;
        if !output.status.success() {
            return Ok(None);
        }
        let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Ok((!value.is_empty()).then_some(value))
    }
}

/// Classify one worktree file as an LFS pointer, content or missing.
pub fn classify_lfs_file(worktree: &Path, path: String) -> LfsFile {
    let file = match crate::changes::checked_path(worktree, &path)
        .and_then(|full| fs::File::open(full).map_err(|e| GitError::Process(e.into())))
    {
        Ok(file) => file,
        Err(_) => {
            return LfsFile {
                path,
                kind: "missing".to_owned(),
                oid: None,
                size: None,
            };
        }
    };
    let size = file.metadata().ok().map(|metadata| metadata.len());
    let mut buffer = Vec::new();
    let _ = file.take(MAX_POINTER_BYTES).read_to_end(&mut buffer);
    let text = String::from_utf8_lossy(&buffer);
    if size.is_some_and(|len| len <= MAX_POINTER_BYTES)
        && text.lines().next() == Some(LFS_POINTER_PREFIX)
    {
        let oid = text.lines().find_map(|line| {
            line.strip_prefix("oid sha256:")
                .filter(|oid| oid.len() == 64 && oid.bytes().all(|byte| byte.is_ascii_hexdigit()))
                .map(str::to_owned)
        });
        let size = text.lines().find_map(|line| {
            line.strip_prefix("size ")
                .and_then(|value| value.parse().ok())
        });
        if oid.is_some() && size.is_some() {
            return LfsFile {
                path,
                kind: "pointer".to_owned(),
                oid,
                size,
            };
        }
    }
    LfsFile {
        path,
        kind: "content".to_owned(),
        oid: None,
        size,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_pointer_and_content() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let pointer = "version https://git-lfs.github.com/spec/v1\noid sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nsize 12\n";
        fs::write(directory.path().join("pointer.bin"), pointer).expect("write pointer");
        fs::write(directory.path().join("content.bin"), b"actual content").expect("write content");
        let pointer = classify_lfs_file(directory.path(), "pointer.bin".into());
        assert_eq!(pointer.kind, "pointer");
        assert_eq!(pointer.size, Some(12));
        assert_eq!(pointer.oid.as_deref().map(str::len), Some(64));
        let content = classify_lfs_file(directory.path(), "content.bin".into());
        assert_eq!(content.kind, "content");
        assert_eq!(
            classify_lfs_file(directory.path(), "gone.bin".into()).kind,
            "missing"
        );
    }

    #[test]
    fn rejects_header_only_and_oversized_pointers() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let content = format!("{LFS_POINTER_PREFIX}\nnot a pointer because of a header\n");
        fs::write(directory.path().join("file.txt"), content).expect("write");
        assert_eq!(
            classify_lfs_file(directory.path(), "file.txt".into()).kind,
            "content"
        );
        let oversized = format!(
            "{LFS_POINTER_PREFIX}\noid sha256:{}\nsize 12\n{}",
            "a".repeat(64),
            "x".repeat(1024)
        );
        fs::write(directory.path().join("file.txt"), oversized).unwrap();
        assert_eq!(
            classify_lfs_file(directory.path(), "file.txt".into()).kind,
            "content"
        );
    }
}

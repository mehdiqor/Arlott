//! Guarded Git mutations and desktop workflow effects.

use crate::{
    CancellationToken, Git, GitError,
    changes::{self, DiffContext, IndexStage, MAX_EDIT_BYTES},
    process,
};
use arlott_application::{
    changes::{PatchError, Selection, apply_selection, complement},
    execution::{
        EffectDraft, EffectError, EffectIntent, EffectObservation, ExecutionPlan, ExecutionStep,
        LocalEffects,
    },
    git::{ObjectId, RepositoryLocation},
};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};
use tokio::runtime::Handle;

const CONFLICT_MARKER_OURS: &str = "<<<<<<<";
const CONFLICT_MARKER_BASE: &str = "|||||||";
const CONFLICT_MARKER_SEPARATOR: &str = "=======";
const CONFLICT_MARKER_THEIRS: &str = ">>>>>>>";

mod selection_fields {
    use super::{BTreeSet, Selection};
    use serde::Serializer;
    use serde::de::{Error, MapAccess, Visitor};
    use std::fmt;

    pub fn serialize<S: Serializer>(value: &Selection, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(value.len()))?;
        for (hunk, lines) in value {
            map.serialize_entry(&hunk.to_string(), lines)?;
        }
        map.end()
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Selection, D::Error> {
        struct SelectionVisitor;
        impl<'de> Visitor<'de> for SelectionVisitor {
            type Value = Selection;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map of hunk indexes to changed line indexes")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut selection = Selection::new();
                while let Some(key) = map.next_key::<String>()? {
                    let hunk = key.parse::<usize>().map_err(A::Error::custom)?;
                    let lines = map.next_value::<BTreeSet<usize>>()?;
                    if selection.insert(hunk, lines).is_some() {
                        return Err(A::Error::custom("duplicate hunk selection"));
                    }
                }
                Ok(selection)
            }
        }
        deserializer.deserialize_map(SelectionVisitor)
    }
}

mod stage_map {
    use super::BTreeMap;
    use serde::Serializer;
    use serde::de::{Error, MapAccess, Visitor};
    use std::fmt;

    pub fn serialize<S: Serializer>(
        value: &BTreeMap<u8, String>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(value.len()))?;
        for (stage, oid) in value {
            map.serialize_entry(&stage.to_string(), oid)?;
        }
        map.end()
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<u8, String>, D::Error> {
        struct StageVisitor;
        impl<'de> Visitor<'de> for StageVisitor {
            type Value = BTreeMap<u8, String>;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map of conflict stage numbers to object ids")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut stages = BTreeMap::new();
                while let Some(key) = map.next_key::<String>()? {
                    let stage = key.parse::<u8>().map_err(A::Error::custom)?;
                    let oid = map.next_value::<String>()?;
                    if stages.insert(stage, oid).is_some() {
                        return Err(A::Error::custom("duplicate conflict stage"));
                    }
                }
                Ok(stages)
            }
        }
        deserializer.deserialize_map(StageVisitor)
    }
}

mod hunk_choices {
    use super::BTreeMap;
    use serde::Serializer;
    use serde::de::{Error, MapAccess, Visitor};
    use std::fmt;

    pub fn serialize<S: Serializer>(
        value: &BTreeMap<usize, String>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(value.len()))?;
        for (hunk, choice) in value {
            map.serialize_entry(&hunk.to_string(), choice)?;
        }
        map.end()
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<usize, String>, D::Error> {
        struct ChoiceVisitor;
        impl<'de> Visitor<'de> for ChoiceVisitor {
            type Value = BTreeMap<usize, String>;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map of conflict marker indexes to choices")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut choices = BTreeMap::new();
                while let Some(key) = map.next_key::<String>()? {
                    let hunk = key.parse::<usize>().map_err(A::Error::custom)?;
                    let choice = map.next_value::<String>()?;
                    if choices.insert(hunk, choice).is_some() {
                        return Err(A::Error::custom("duplicate hunk choice"));
                    }
                }
                Ok(choices)
            }
        }
        deserializer.deserialize_map(ChoiceVisitor)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPayload {
    pub branch: Option<String>,
    pub target: String,
    pub expected_before: Option<String>,
    pub intended_after: Option<String>,
    pub detail: DesktopDetail,
}

impl DesktopPayload {
    pub fn encode(&self) -> Result<String, GitError> {
        serde_json::to_string(self).map_err(|_| GitError::InvalidOutput("desktop payload"))
    }

    pub fn decode(message: Option<&str>) -> Result<Self, GitError> {
        let message = message.ok_or(GitError::InvalidOutput("desktop payload"))?;
        serde_json::from_str(message).map_err(|_| GitError::InvalidOutput("desktop payload"))
    }

    fn draft(&self) -> EffectDraft {
        EffectDraft {
            target: self.target.clone(),
            expected_before: self.expected_before.clone(),
            intended_after: self.intended_after.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DesktopDetail {
    StageSelection {
        path: String,
        staged_source: bool,
        patch_digest: String,
        index_oid: Option<String>,
        base_oid: Option<String>,
        mode: Option<u32>,
        #[serde(with = "selection_fields")]
        selection: Selection,
    },
    StageFile {
        path: String,
        expected_index: Option<String>,
        intended_index: Option<String>,
    },
    UnstageFile {
        path: String,
        expected_index: Option<String>,
        intended_index: Option<String>,
    },
    Commit {
        message: String,
        sign: bool,
        head_oid: Option<String>,
        staged_digest: String,
    },
    CherryPick {
        commit: String,
    },
    Revert {
        commit: String,
    },
    StashApply {
        selector: String,
        oid: String,
        expected_status: String,
        expected_head: Option<String>,
    },
    Rebase {
        base: String,
        todo: String,
        expected_head: String,
    },
    ConflictResolve {
        path: String,
        #[serde(with = "stage_map")]
        stages: BTreeMap<u8, String>,
        file_digest: Option<String>,
        #[serde(with = "hunk_choices")]
        hunks: BTreeMap<usize, String>,
        whole: Option<String>,
        confirm_binary: bool,
    },
    OperationContinue {
        expected_kind: String,
    },
    OperationAbort {
        expected_kind: String,
    },
    TagCreate {
        name: String,
        target: String,
        message: Option<String>,
    },
    TagDelete {
        name: String,
        target: String,
    },
    RemoteAdd {
        name: String,
        url: String,
    },
    RemoteRemove {
        name: String,
        url: String,
    },
    SubmoduleUpdate {
        recursive: bool,
        expected_signature: String,
    },
    Undo {
        from: String,
        to: String,
    },
    Redo {
        from: String,
        to: String,
    },
}

impl DesktopDetail {
    pub fn action(&self) -> &'static str {
        match self {
            Self::StageSelection {
                staged_source: false,
                ..
            } => "desktop.stage-selection",
            Self::StageSelection {
                staged_source: true,
                ..
            } => "desktop.unstage-selection",
            Self::StageFile { .. } => "desktop.stage-file",
            Self::UnstageFile { .. } => "desktop.unstage-file",
            Self::Commit { .. } => "desktop.commit",
            Self::CherryPick { .. } => "desktop.cherry-pick",
            Self::Revert { .. } => "desktop.revert",
            Self::StashApply { .. } => "desktop.stash-apply",
            Self::Rebase { .. } => "desktop.rebase",
            Self::ConflictResolve { .. } => "desktop.conflict-resolve",
            Self::OperationContinue { .. } => "desktop.operation-continue",
            Self::OperationAbort { .. } => "desktop.operation-abort",
            Self::TagCreate { .. } => "desktop.tag-create",
            Self::TagDelete { .. } => "desktop.tag-delete",
            Self::RemoteAdd { .. } => "desktop.remote-add",
            Self::RemoteRemove { .. } => "desktop.remote-remove",
            Self::SubmoduleUpdate { .. } => "desktop.submodule-update",
            Self::Undo { .. } => "desktop.undo",
            Self::Redo { .. } => "desktop.redo",
        }
    }
}

/// A conflict file with its stages and marker hunks for the desktop editor.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictView {
    pub path: String,
    pub kind: String,
    pub binary: bool,
    pub stages: BTreeMap<String, StageContentView>,
    pub markers: Vec<ConflictMarker>,
    pub file_digest: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StageContentView {
    pub oid: String,
    pub mode: u32,
    pub text: Option<String>,
    pub size: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictMarker {
    pub index: usize,
    pub ours: String,
    pub theirs: String,
    pub ours_label: String,
    pub theirs_label: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictResolutionPreview {
    #[serde(with = "stage_map")]
    pub stages: BTreeMap<u8, String>,
    pub file_digest: Option<String>,
    pub binary: bool,
    pub needs_confirmation: bool,
    pub intended_after: Option<String>,
    pub resolved_preview: Option<String>,
}

#[derive(Clone, Debug)]
struct MarkerLine {
    ours: String,
    theirs: String,
    ours_label: String,
    theirs_label: String,
}

impl Git {
    async fn run_desktop(
        &self,
        cwd: &Path,
        args: &[OsString],
        env: &[(&str, &str)],
        cancel: &CancellationToken,
    ) -> Result<process::Output, GitError> {
        let refs: Vec<_> = ["--literal-pathspecs", "-c", "rebase.updateRefs=false"]
            .into_iter()
            .map(std::ffi::OsStr::new)
            .chain(args.iter().map(OsString::as_os_str))
            .collect();
        self.command_os_full(cwd, &refs, env, None, cancel)
            .await
            .map_err(Into::into)
    }

    pub async fn symbolic_head(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, GitError> {
        let output = self
            .command(cwd, &["symbolic-ref", "-q", "HEAD"], cancel)
            .await?;
        if output.status.code() == Some(1) {
            return Ok(None);
        }
        let name = String::from_utf8(output.checked()?)
            .map_err(|_| GitError::InvalidOutput("symbolic HEAD"))?;
        Ok(Some(name.trim_end().to_owned()))
    }

    pub async fn head_oid(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, GitError> {
        let output = self
            .run_desktop(
                cwd,
                &[
                    OsString::from("rev-parse"),
                    OsString::from("--verify"),
                    OsString::from("HEAD"),
                ],
                &[],
                cancel,
            )
            .await?;
        if !output.status.success() {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Ok(ObjectId::from_hex(&text).map(|oid| oid.as_str().to_owned()))
    }

    pub async fn status_digest(
        &self,
        worktree: &Path,
        cancel: &CancellationToken,
    ) -> Result<String, GitError> {
        let raw = self
            .checked(
                worktree,
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "status",
                    "--porcelain=v1",
                    "-z",
                    "--untracked-files=all",
                    "--ignore-submodules=none",
                ],
                cancel,
            )
            .await?;
        Ok(hex_digest(&raw))
    }

    pub async fn staged_digest(
        &self,
        worktree: &Path,
        cancel: &CancellationToken,
    ) -> Result<(bool, String), GitError> {
        let raw = self
            .checked(
                worktree,
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "diff",
                    "--cached",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-color",
                    "--binary",
                    "--",
                ],
                cancel,
            )
            .await?;
        Ok((!raw.is_empty(), hex_digest(&raw)))
    }

    pub async fn resolve_commit(
        &self,
        cwd: &Path,
        revision: &str,
        cancel: &CancellationToken,
    ) -> Result<String, GitError> {
        if revision.len() < 4
            || revision.len() > 64
            || !revision.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(GitError::InvalidOutput("commit revision"));
        }
        let output = self
            .run_desktop(
                cwd,
                &[
                    OsString::from("rev-parse"),
                    OsString::from("--verify"),
                    OsString::from(format!("{revision}^{{commit}}")),
                ],
                &[],
                cancel,
            )
            .await?;
        if !output.status.success() {
            return Err(GitError::InvalidOutput("commit revision"));
        }
        let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        ObjectId::from_hex(&text)
            .map(|oid| oid.as_str().to_owned())
            .ok_or(GitError::InvalidOutput("commit revision"))
    }

    pub async fn commit_subject(
        &self,
        cwd: &Path,
        oid: &str,
        cancel: &CancellationToken,
    ) -> Result<String, GitError> {
        let raw = self
            .checked(cwd, &["log", "-1", "--format=%s", oid], cancel)
            .await?;
        Ok(String::from_utf8_lossy(&raw)
            .trim_end_matches(['\r', '\n'])
            .to_owned())
    }

    pub async fn tag_commit(
        &self,
        cwd: &Path,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, GitError> {
        let output = self
            .run_desktop(
                cwd,
                &[
                    OsString::from("rev-parse"),
                    OsString::from("--verify"),
                    OsString::from("--quiet"),
                    OsString::from(format!("refs/tags/{name}^{{commit}}")),
                ],
                &[],
                cancel,
            )
            .await?;
        if !output.status.success() {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Ok(ObjectId::from_hex(&text).map(|oid| oid.as_str().to_owned()))
    }

    pub async fn valid_tag_name(
        &self,
        cwd: &Path,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<bool, GitError> {
        if name.is_empty() || name.len() > 255 || name.starts_with('-') {
            return Ok(false);
        }
        let reference = format!("refs/tags/{name}");
        let output = self
            .run_desktop(
                cwd,
                &[
                    OsString::from("check-ref-format"),
                    OsString::from(reference),
                ],
                &[],
                cancel,
            )
            .await?;
        Ok(output.status.success())
    }

    pub async fn valid_remote_name(
        &self,
        cwd: &Path,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<bool, GitError> {
        if name.is_empty()
            || name.len() > 255
            || name.starts_with('-')
            || name
                .chars()
                .any(|character| character.is_control() || character.is_whitespace())
        {
            return Ok(false);
        }
        let reference = format!("refs/remotes/{name}/HEAD");
        let output = self
            .run_desktop(
                cwd,
                &[
                    OsString::from("check-ref-format"),
                    OsString::from(reference),
                ],
                &[],
                cancel,
            )
            .await?;
        Ok(output.status.success())
    }

    pub async fn commits_between(
        &self,
        cwd: &Path,
        base: &str,
        head: &str,
        cancel: &CancellationToken,
        limit: usize,
    ) -> Result<Vec<(String, String)>, GitError> {
        let range = format!("{base}..{head}");
        let raw = self
            .checked(
                cwd,
                &[
                    "rev-list",
                    "--reverse",
                    "--format=%H%x00%s%x00",
                    "--no-commit-header",
                    &format!("--max-count={limit}"),
                    range.as_str(),
                ],
                cancel,
            )
            .await?;
        let mut tokens = raw.split(|byte| *byte == b'\0');
        let mut commits = Vec::new();
        while let Some(id) = tokens.next() {
            let id = String::from_utf8_lossy(id)
                .trim_matches('\n')
                .trim()
                .to_owned();
            if id.is_empty() {
                continue;
            }
            let subject = tokens
                .next()
                .ok_or(GitError::InvalidOutput("rebase commits"))?;
            let id = ObjectId::from_hex(&id)
                .ok_or(GitError::InvalidOutput("rebase commit id"))?
                .as_str()
                .to_owned();
            commits.push((id, String::from_utf8_lossy(subject).into_owned()));
        }
        Ok(commits)
    }

    pub async fn remote_url(
        &self,
        cwd: &Path,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, GitError> {
        let output = self
            .run_desktop(
                cwd,
                &[
                    OsString::from("remote"),
                    OsString::from("get-url"),
                    OsString::from(name),
                ],
                &[],
                cancel,
            )
            .await?;
        if !output.status.success() {
            return Ok(None);
        }
        let raw = String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_owned();
        Ok(Some(raw))
    }

    pub async fn worktree_clean(
        &self,
        worktree: &Path,
        cancel: &CancellationToken,
    ) -> Result<bool, GitError> {
        let raw = self
            .checked(
                worktree,
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "status",
                    "--porcelain=v1",
                    "--untracked-files=all",
                    "--ignore-submodules=none",
                ],
                cancel,
            )
            .await?;
        Ok(raw.is_empty())
    }

    pub async fn conflict_view(
        &self,
        location: &RepositoryLocation,
        path: &str,
        cancel: &CancellationToken,
    ) -> Result<ConflictView, GitError> {
        changes::validate_relative_path(path)?;
        let worktree = location
            .worktree
            .as_deref()
            .ok_or(GitError::InvalidOutput("working tree"))?;
        let stages = self.index_state(worktree, path, cancel).await?;
        if !stages.iter().any(|entry| entry.stage > 0) {
            return Err(GitError::InvalidOutput("conflict stages"));
        }
        let mut stage_views = BTreeMap::new();
        let mut contents: BTreeMap<u8, Vec<u8>> = BTreeMap::new();
        for stage in &stages {
            if stage.stage == 0 {
                continue;
            }
            let blob = self.read_blob(worktree, &stage.oid, cancel).await?;
            let text = String::from_utf8(blob.clone()).ok();
            stage_views.insert(
                stage.stage.to_string(),
                StageContentView {
                    oid: stage.oid.clone(),
                    mode: stage.mode,
                    text,
                    size: blob.len(),
                },
            );
            contents.insert(stage.stage, blob);
        }
        let kind = conflict_kind(&stages);
        let binary = contents.values().any(|blob| is_binary(blob));
        let file_path = changes::checked_path(worktree, path)?;
        let (file_digest, worktree_bytes) = match fs::metadata(&file_path) {
            Ok(metadata) => {
                if metadata.len() > MAX_EDIT_BYTES as u64 {
                    return Err(GitError::InvalidOutput("conflict file size"));
                }
                let bytes =
                    fs::read(&file_path).map_err(|error| GitError::Process(error.into()))?;
                (Some(hex_bytes_digest(&bytes)), Some(bytes))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (None, None),
            Err(error) => return Err(GitError::Process(error.into())),
        };
        let markers = match worktree_bytes.as_deref() {
            Some(bytes) if !binary => parse_markers(bytes)?
                .into_iter()
                .enumerate()
                .map(|(index, marker)| ConflictMarker {
                    index,
                    ours: marker.ours,
                    theirs: marker.theirs,
                    ours_label: marker.ours_label,
                    theirs_label: marker.theirs_label,
                })
                .collect(),
            _ => Vec::new(),
        };
        Ok(ConflictView {
            path: path.to_owned(),
            kind: kind.to_owned(),
            binary,
            stages: stage_views,
            markers,
            file_digest,
        })
    }

    pub async fn preview_conflict_resolution(
        &self,
        location: &RepositoryLocation,
        path: &str,
        hunks: &BTreeMap<usize, String>,
        whole: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<ConflictResolutionPreview, GitError> {
        changes::validate_relative_path(path)?;
        let worktree = location
            .worktree
            .as_deref()
            .ok_or(GitError::InvalidOutput("working tree"))?;
        let stages = self.conflict_stage_oids(worktree, path, cancel).await?;
        if stages.is_empty() {
            return Err(GitError::InvalidOutput("conflict stages"));
        }
        let mut blobs: BTreeMap<u8, Vec<u8>> = BTreeMap::new();
        for (stage, oid) in &stages {
            let blob = self.read_blob(worktree, oid, cancel).await?;
            blobs.insert(*stage, blob);
        }
        let binary = blobs.values().any(|blob| is_binary(blob));
        let file_path = changes::checked_path(worktree, path)?;
        let file_digest = file_digest(worktree, path)?;
        let file_bytes = match &file_digest {
            Some(_) => {
                let metadata =
                    fs::metadata(&file_path).map_err(|error| GitError::Process(error.into()))?;
                if metadata.len() > MAX_EDIT_BYTES as u64 {
                    return Err(GitError::InvalidOutput("conflict file size"));
                }
                fs::read(&file_path).map_err(|error| GitError::Process(error.into()))?
            }
            None => Vec::new(),
        };
        let has_markers = !binary
            && !parse_markers(&file_bytes)
                .map_err(|_| GitError::InvalidOutput("conflict markers"))?
                .is_empty();
        let resolved: Option<Vec<u8>> = if has_markers && whole.is_none() {
            Some(
                resolve_markers(&file_bytes, hunks)
                    .map_err(|()| GitError::InvalidOutput("conflict hunks"))?,
            )
        } else {
            let choice = whole.ok_or(GitError::InvalidOutput("conflict choice"))?;
            match choice {
                "delete" => None,
                "current" => blobs.get(&2).cloned(),
                "incoming" => blobs.get(&3).cloned(),
                "both" => match (blobs.get(&2), blobs.get(&3)) {
                    (Some(current), Some(incoming)) => {
                        let mut combined = current.clone();
                        if !combined.ends_with(b"\n") {
                            combined.push(b'\n');
                        }
                        combined.extend_from_slice(incoming);
                        Some(combined)
                    }
                    (Some(only), None) | (None, Some(only)) => Some(only.clone()),
                    (None, None) => None,
                },
                _ => return Err(GitError::InvalidOutput("conflict choice")),
            }
        };
        let intended_after = match &resolved {
            Some(bytes) => Some(self.hash_blob(worktree, bytes, cancel).await?),
            None => None,
        };
        Ok(ConflictResolutionPreview {
            stages,
            file_digest,
            binary,
            needs_confirmation: binary,
            intended_after,
            resolved_preview: resolved
                .as_ref()
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned()),
        })
    }

    pub async fn conflict_stage_oids(
        &self,
        worktree: &Path,
        path: &str,
        cancel: &CancellationToken,
    ) -> Result<BTreeMap<u8, String>, GitError> {
        let stages = self.index_state(worktree, path, cancel).await?;
        Ok(stages
            .into_iter()
            .filter(|stage| stage.stage > 0)
            .map(|stage| (stage.stage, stage.oid))
            .collect())
    }

    pub async fn unresolved_paths(
        &self,
        worktree: &Path,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, GitError> {
        let raw = self
            .checked(worktree, &["ls-files", "--unmerged", "-z"], cancel)
            .await?;
        let mut paths = BTreeSet::new();
        for record in raw.split(|byte| *byte == b'\0') {
            if record.is_empty() {
                continue;
            }
            let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
                return Err(GitError::InvalidOutput("unmerged entry"));
            };
            paths.insert(String::from_utf8_lossy(&record[tab + 1..]).into_owned());
        }
        Ok(paths.into_iter().collect())
    }

    pub async fn operation_kind(
        &self,
        location: &RepositoryLocation,
        cancel: &CancellationToken,
    ) -> Result<String, GitError> {
        let _ = cancel;
        Ok(match changes::detect_operation(&location.git_dir) {
            changes::OperationKind::None => "none",
            changes::OperationKind::Merge => "merge",
            changes::OperationKind::Rebase => "rebase",
            changes::OperationKind::CherryPick => "cherry-pick",
            changes::OperationKind::Revert => "revert",
        }
        .to_owned())
    }

    async fn set_index_blob(
        &self,
        worktree: &Path,
        mode: u32,
        content: &[u8],
        path: &str,
        cancel: &CancellationToken,
    ) -> Result<String, GitError> {
        let oid = self.write_blob(worktree, content, cancel).await?;
        self.set_index_entry(worktree, mode, &oid, path, cancel)
            .await?;
        Ok(oid)
    }

    async fn apply_stage_selection(
        &self,
        worktree: &Path,
        payload: &DesktopPayload,
        detail: &DesktopDetail,
    ) -> Result<String, EffectError> {
        let DesktopDetail::StageSelection {
            path,
            staged_source,
            patch_digest,
            index_oid,
            base_oid,
            mode,
            selection,
        } = detail
        else {
            return Err(EffectError::Unavailable);
        };
        let cancel = CancellationToken::new();
        let context = self
            .diff_context_for(worktree, path, *staged_source, &cancel)
            .await
            .map_err(effect_git_error)?;
        if context.digest != *patch_digest
            || context.index_oid != *index_oid
            || context.base_oid != *base_oid
            || context.binary
            || context.large
        {
            return Err(EffectError::Conflict);
        }
        let base_content = match base_oid {
            Some(oid) => self
                .read_blob(worktree, oid, &cancel)
                .await
                .map_err(effect_git_error)?,
            None => Vec::new(),
        };
        let selection = if *staged_source {
            complement(&context.patch.hunks, selection)
        } else {
            selection.clone()
        };
        let content = match apply_selection(&base_content, &context.patch.hunks, &selection) {
            Ok(content) => content,
            Err(PatchError::EmptySelection) => base_content,
            Err(PatchError::StaleContext) => return Err(EffectError::Conflict),
            Err(_) => return Err(EffectError::Unavailable),
        };
        let intended = payload.intended_after.clone();
        if intended.is_none() {
            self.remove_index_entry(worktree, path, &cancel)
                .await
                .map_err(effect_git_error)?;
            return Ok("absent".to_owned());
        }
        let oid = self
            .set_index_blob(worktree, mode.unwrap_or(0o100644), &content, path, &cancel)
            .await
            .map_err(effect_git_error)?;
        if Some(&oid) != intended.as_ref() {
            return Err(EffectError::Conflict);
        }
        Ok(oid)
    }

    async fn diff_context_for(
        &self,
        worktree: &Path,
        path: &str,
        staged: bool,
        cancel: &CancellationToken,
    ) -> Result<DiffContext, GitError> {
        let location = self.discover(worktree, cancel).await?;
        if location.worktree.as_deref() != Some(worktree) {
            return Err(GitError::Changed);
        }
        self.diff_context(&location, path, staged, cancel).await
    }

    async fn apply_stage_file(
        &self,
        worktree: &Path,
        detail: &DesktopDetail,
    ) -> Result<String, EffectError> {
        let DesktopDetail::StageFile {
            path,
            expected_index,
            intended_index,
        } = detail
        else {
            return Err(EffectError::Unavailable);
        };
        let cancel = CancellationToken::new();
        let current = self
            .index_state(worktree, path, &cancel)
            .await
            .map_err(effect_git_error)?
            .into_iter()
            .find(|stage| stage.stage == 0)
            .map(|stage| stage.oid);
        if current != *expected_index {
            return Err(EffectError::Conflict);
        }
        if self
            .worktree_blob_oid(worktree, path, &cancel)
            .await
            .map_err(effect_git_error)?
            != *intended_index
        {
            return Err(EffectError::Conflict);
        }
        if intended_index.is_some() {
            let output = self
                .run_desktop(
                    worktree,
                    &[
                        OsString::from("-c"),
                        OsString::from("core.fsmonitor=false"),
                        OsString::from("add"),
                        OsString::from("-A"),
                        OsString::from("--"),
                        OsString::from(path),
                    ],
                    &[],
                    &cancel,
                )
                .await
                .map_err(effect_git_error)?;
            if !output.status.success() {
                return Err(EffectError::Failed);
            }
        } else {
            let output = self
                .run_desktop(
                    worktree,
                    &[
                        OsString::from("-c"),
                        OsString::from("core.fsmonitor=false"),
                        OsString::from("add"),
                        OsString::from("-A"),
                        OsString::from("--"),
                        OsString::from(path),
                    ],
                    &[],
                    &cancel,
                )
                .await
                .map_err(effect_git_error)?;
            if !output.status.success() {
                let removed = self
                    .run_desktop(
                        worktree,
                        &[
                            OsString::from("update-index"),
                            OsString::from("--force-remove"),
                            OsString::from("--"),
                            OsString::from(path),
                        ],
                        &[],
                        &cancel,
                    )
                    .await
                    .map_err(effect_git_error)?;
                if !removed.status.success() {
                    return Err(EffectError::Failed);
                }
            }
        }
        let current = self
            .index_state(worktree, path, &cancel)
            .await
            .map_err(effect_git_error)?
            .into_iter()
            .find(|stage| stage.stage == 0)
            .map(|stage| stage.oid);
        if current != *intended_index {
            return Err(EffectError::Conflict);
        }
        Ok(intended_index
            .clone()
            .unwrap_or_else(|| "absent".to_owned()))
    }

    async fn apply_unstage_file(
        &self,
        worktree: &Path,
        detail: &DesktopDetail,
    ) -> Result<String, EffectError> {
        let DesktopDetail::UnstageFile {
            path,
            expected_index,
            intended_index,
        } = detail
        else {
            return Err(EffectError::Unavailable);
        };
        let cancel = CancellationToken::new();
        let head = self
            .head_oid(worktree, &cancel)
            .await
            .map_err(effect_git_error)?;
        let current = self
            .index_state(worktree, path, &cancel)
            .await
            .map_err(effect_git_error)?
            .into_iter()
            .find(|stage| stage.stage == 0)
            .map(|stage| stage.oid);
        if current != *expected_index {
            return Err(EffectError::Conflict);
        }
        let args = if head.is_some() {
            vec![
                OsString::from("restore"),
                OsString::from("--staged"),
                OsString::from("--"),
                OsString::from(path),
            ]
        } else {
            vec![
                OsString::from("rm"),
                OsString::from("--cached"),
                OsString::from("--ignore-unmatch"),
                OsString::from("-q"),
                OsString::from("--"),
                OsString::from(path),
            ]
        };
        let output = self
            .run_desktop(worktree, &args, &[], &cancel)
            .await
            .map_err(effect_git_error)?;
        if !output.status.success() {
            return Err(EffectError::Failed);
        }
        let current = self
            .index_state(worktree, path, &cancel)
            .await
            .map_err(effect_git_error)?
            .into_iter()
            .find(|stage| stage.stage == 0)
            .map(|stage| stage.oid);
        if current != *intended_index {
            return Err(EffectError::Conflict);
        }
        Ok(intended_index
            .clone()
            .unwrap_or_else(|| "absent".to_owned()))
    }

    async fn apply_commit(
        &self,
        worktree: &Path,
        detail: &DesktopDetail,
    ) -> Result<String, EffectError> {
        let DesktopDetail::Commit {
            message,
            sign,
            head_oid,
            staged_digest,
        } = detail
        else {
            return Err(EffectError::Unavailable);
        };
        let cancel = CancellationToken::new();
        let head = self
            .head_oid(worktree, &cancel)
            .await
            .map_err(effect_git_error)?;
        let (staged, digest) = self
            .staged_digest(worktree, &cancel)
            .await
            .map_err(effect_git_error)?;
        if head != *head_oid || !staged || digest != *staged_digest || message.trim().is_empty() {
            return Err(EffectError::Conflict);
        }
        let mut args = vec![
            OsString::from("-c"),
            OsString::from("core.hooksPath="),
            OsString::from("commit"),
            OsString::from("--no-verify"),
            OsString::from("-m"),
            OsString::from(message),
        ];
        if *sign {
            args.insert(4, OsString::from("-S"));
        }
        let output = self
            .run_desktop(worktree, &args, &[], &cancel)
            .await
            .map_err(effect_git_error)?;
        if !output.status.success() {
            return Err(EffectError::Failed);
        }
        let new_head = self
            .head_oid(worktree, &cancel)
            .await
            .map_err(effect_git_error)?
            .ok_or(EffectError::Failed)?;
        Ok(new_head)
    }

    async fn apply_sequence_operation(
        &self,
        worktree: &Path,
        detail: &DesktopDetail,
    ) -> Result<String, EffectError> {
        let cancel = CancellationToken::new();
        let (args, head_arg) = match detail {
            DesktopDetail::CherryPick { commit } => (
                vec![
                    OsString::from("-c"),
                    OsString::from("core.hooksPath="),
                    OsString::from("cherry-pick"),
                    OsString::from(commit),
                ],
                Some(commit),
            ),
            DesktopDetail::Revert { commit } => (
                vec![
                    OsString::from("-c"),
                    OsString::from("core.hooksPath="),
                    OsString::from("revert"),
                    OsString::from("--no-edit"),
                    OsString::from(commit),
                ],
                Some(commit),
            ),
            _ => return Err(EffectError::Unavailable),
        };
        if let Some(commit) = head_arg {
            let resolved = self
                .resolve_commit(worktree, commit, &cancel)
                .await
                .map_err(effect_git_error)?;
            if resolved != *commit {
                return Err(EffectError::Conflict);
            }
        }
        let output = self
            .run_desktop(worktree, &args, &[("GIT_EDITOR", "true")], &cancel)
            .await
            .map_err(effect_git_error)?;
        if output.status.success() {
            return self
                .head_oid(worktree, &cancel)
                .await
                .map_err(effect_git_error)?
                .ok_or(EffectError::Failed);
        }
        let kind = self
            .operation_kind(
                &self
                    .discover(worktree, &cancel)
                    .await
                    .map_err(effect_git_error)?,
                &cancel,
            )
            .await
            .map_err(effect_git_error)?;
        let unmerged = self
            .unresolved_paths(worktree, &cancel)
            .await
            .map_err(effect_git_error)?;
        if kind != "none" || !unmerged.is_empty() {
            Ok("paused".to_owned())
        } else {
            Err(EffectError::Failed)
        }
    }

    async fn apply_stash(
        &self,
        worktree: &Path,
        detail: &DesktopDetail,
    ) -> Result<String, EffectError> {
        let DesktopDetail::StashApply {
            selector,
            oid,
            expected_status,
            expected_head,
        } = detail
        else {
            return Err(EffectError::Unavailable);
        };
        let cancel = CancellationToken::new();
        let head = self
            .head_oid(worktree, &cancel)
            .await
            .map_err(effect_git_error)?;
        let status = self
            .status_digest(worktree, &cancel)
            .await
            .map_err(effect_git_error)?;
        if head != *expected_head || status != *expected_status {
            return Err(EffectError::Conflict);
        }
        let stash_list = self
            .checked(worktree, &["stash", "list", "--format=%H%x00%gd"], &cancel)
            .await
            .map_err(effect_git_error)?;
        let found = stash_list.split(|byte| *byte == b'\n').any(|line| {
            let mut fields = line.split(|byte| *byte == b'\0');
            fields.next().is_some_and(|value| value == oid.as_bytes())
                && fields
                    .next()
                    .is_some_and(|value| value == selector.as_bytes())
        });
        if !found {
            return Err(EffectError::Conflict);
        }
        let output = self
            .run_desktop(
                worktree,
                &[
                    OsString::from("stash"),
                    OsString::from("apply"),
                    OsString::from(selector),
                ],
                &[("GIT_EDITOR", "true")],
                &cancel,
            )
            .await
            .map_err(effect_git_error)?;
        let unmerged = self
            .unresolved_paths(worktree, &cancel)
            .await
            .map_err(effect_git_error)?;
        if !output.status.success() && unmerged.is_empty() {
            return Err(EffectError::Failed);
        }
        if !unmerged.is_empty() {
            return Ok("paused".to_owned());
        }
        let digest = self
            .status_digest(worktree, &cancel)
            .await
            .map_err(effect_git_error)?;
        Ok(digest)
    }

    async fn apply_rebase(
        &self,
        worktree: &Path,
        detail: &DesktopDetail,
    ) -> Result<String, EffectError> {
        let DesktopDetail::Rebase {
            base,
            todo,
            expected_head,
        } = detail
        else {
            return Err(EffectError::Unavailable);
        };
        let cancel = CancellationToken::new();
        let head = self
            .head_oid(worktree, &cancel)
            .await
            .map_err(effect_git_error)?
            .ok_or(EffectError::Conflict)?;
        if head != *expected_head {
            return Err(EffectError::Conflict);
        }
        let clean = self
            .checked(worktree, &["status", "--porcelain"], &cancel)
            .await
            .map_err(effect_git_error)?
            .is_empty();
        if !clean {
            return Err(EffectError::Conflict);
        }
        let resolved = self
            .resolve_commit(worktree, base, &cancel)
            .await
            .map_err(effect_git_error)?;
        if resolved != *base {
            return Err(EffectError::Conflict);
        }
        self.guard_ignored_paths(worktree, base, &cancel)
            .await
            .map_err(effect_git_error)?;
        let directory = tempfile::tempdir().map_err(|_| EffectError::Unavailable)?;
        let todo_path = directory.path().join("todo");
        fs::write(&todo_path, todo).map_err(|_| EffectError::Unavailable)?;
        let todo_text = todo_path
            .to_str()
            .ok_or(EffectError::Unavailable)?
            .replace('\\', "/");
        let editor = format!("cp '{}'", todo_text.replace('\'', "'\\''"));
        let output = self
            .run_desktop(
                worktree,
                &[
                    OsString::from("-c"),
                    OsString::from("core.hooksPath="),
                    OsString::from("-c"),
                    OsString::from("core.editor=true"),
                    OsString::from("rebase"),
                    OsString::from("-i"),
                    OsString::from("--empty=keep"),
                    OsString::from(base),
                ],
                &[("GIT_SEQUENCE_EDITOR", &editor), ("GIT_EDITOR", "true")],
                &cancel,
            )
            .await;
        drop(directory);
        let output = output.map_err(effect_git_error)?;
        if output.status.success() {
            return self
                .head_oid(worktree, &cancel)
                .await
                .map_err(effect_git_error)?
                .ok_or(EffectError::Failed);
        }
        let location = self
            .discover(worktree, &cancel)
            .await
            .map_err(effect_git_error)?;
        let kind = self
            .operation_kind(&location, &cancel)
            .await
            .map_err(effect_git_error)?;
        let unmerged = self
            .unresolved_paths(worktree, &cancel)
            .await
            .map_err(effect_git_error)?;
        if kind == "rebase" || !unmerged.is_empty() {
            Ok("paused".to_owned())
        } else {
            Err(EffectError::Failed)
        }
    }

    async fn apply_conflict_resolution(
        &self,
        worktree: &Path,
        detail: &DesktopDetail,
        payload: &DesktopPayload,
    ) -> Result<String, EffectError> {
        let DesktopDetail::ConflictResolve {
            path,
            stages,
            file_digest,
            hunks,
            whole,
            confirm_binary,
        } = detail
        else {
            return Err(EffectError::Unavailable);
        };
        let cancel = CancellationToken::new();
        let current = self
            .conflict_stage_oids(worktree, path, &cancel)
            .await
            .map_err(effect_git_error)?;
        if current != *stages {
            return Err(EffectError::Conflict);
        }
        let file_path = changes::checked_path(worktree, path).map_err(effect_git_error)?;
        let file_bytes = match fs::metadata(&file_path) {
            Ok(metadata) if metadata.len() <= MAX_EDIT_BYTES as u64 => {
                Some(fs::read(&file_path).map_err(|_| EffectError::Unavailable)?)
            }
            Ok(_) => return Err(EffectError::Conflict),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err(EffectError::Unavailable),
        };
        let digest = file_bytes.as_deref().map(hex_bytes_digest);
        if digest != *file_digest {
            return Err(EffectError::Conflict);
        }
        let mut blobs: BTreeMap<u8, Vec<u8>> = BTreeMap::new();
        for (stage, oid) in stages {
            let blob = self
                .read_blob(worktree, oid, &cancel)
                .await
                .map_err(effect_git_error)?;
            blobs.insert(*stage, blob);
        }
        let binary = blobs.values().any(|blob| is_binary(blob));
        let worktree_bytes = file_bytes.unwrap_or_default();
        let has_markers = !binary
            && !parse_markers(&worktree_bytes)
                .map_err(|_| EffectError::Conflict)?
                .is_empty();
        if binary && !*confirm_binary {
            return Err(EffectError::Conflict);
        }
        let resolved: Option<Vec<u8>> = if has_markers && whole.is_none() {
            if hunks.is_empty() {
                return Err(EffectError::Conflict);
            }
            Some(resolve_markers(&worktree_bytes, hunks).map_err(|_| EffectError::Conflict)?)
        } else {
            let choice = whole.as_deref().ok_or(EffectError::Conflict)?;
            match choice {
                "delete" => None,
                "current" => blobs.get(&2).cloned(),
                "incoming" => blobs.get(&3).cloned(),
                "both" => match (blobs.get(&2), blobs.get(&3)) {
                    (Some(current), Some(incoming)) => {
                        let mut combined = current.clone();
                        if !combined.ends_with(b"\n") {
                            combined.push(b'\n');
                        }
                        combined.extend_from_slice(incoming);
                        Some(combined)
                    }
                    (Some(only), None) | (None, Some(only)) => Some(only.clone()),
                    (None, None) => None,
                },
                _ => return Err(EffectError::Conflict),
            }
        };
        match &resolved {
            Some(bytes) => {
                if let Some(parent) = file_path.parent() {
                    fs::create_dir_all(parent).map_err(|_| EffectError::Unavailable)?;
                }
                fs::write(&file_path, bytes).map_err(|_| EffectError::Unavailable)?;
                let output = self
                    .run_desktop(
                        worktree,
                        &[
                            OsString::from("add"),
                            OsString::from("--"),
                            OsString::from(path),
                        ],
                        &[],
                        &cancel,
                    )
                    .await
                    .map_err(effect_git_error)?;
                if !output.status.success() {
                    return Err(EffectError::Failed);
                }
                let oid = self
                    .write_blob(worktree, bytes, &cancel)
                    .await
                    .map_err(effect_git_error)?;
                if payload.intended_after.as_deref() != Some(oid.as_str()) {
                    return Err(EffectError::Conflict);
                }
                Ok(oid)
            }
            None => {
                if let Err(error) = fs::remove_file(&file_path)
                    && error.kind() != std::io::ErrorKind::NotFound
                {
                    return Err(EffectError::Unavailable);
                }
                let output = self
                    .run_desktop(
                        worktree,
                        &[
                            OsString::from("rm"),
                            OsString::from("--cached"),
                            OsString::from("-f"),
                            OsString::from("--ignore-unmatch"),
                            OsString::from("--"),
                            OsString::from(path),
                        ],
                        &[],
                        &cancel,
                    )
                    .await
                    .map_err(effect_git_error)?;
                if !output.status.success() {
                    return Err(EffectError::Failed);
                }
                if payload.intended_after.is_some() {
                    return Err(EffectError::Conflict);
                }
                Ok("absent".to_owned())
            }
        }
    }

    async fn apply_continue(
        &self,
        worktree: &Path,
        detail: &DesktopDetail,
        abort: bool,
    ) -> Result<String, EffectError> {
        let expected = match detail {
            DesktopDetail::OperationContinue { expected_kind }
            | DesktopDetail::OperationAbort { expected_kind } => expected_kind,
            _ => return Err(EffectError::Unavailable),
        };
        let cancel = CancellationToken::new();
        let location = self
            .discover(worktree, &cancel)
            .await
            .map_err(effect_git_error)?;
        let kind = self
            .operation_kind(&location, &cancel)
            .await
            .map_err(effect_git_error)?;
        if kind != *expected {
            return Err(EffectError::Conflict);
        }
        if !abort {
            let unmerged = self
                .unresolved_paths(worktree, &cancel)
                .await
                .map_err(effect_git_error)?;
            if !unmerged.is_empty() {
                return Err(EffectError::Conflict);
            }
        }
        let command = if abort { "--abort" } else { "--continue" };
        let output = self
            .run_desktop(
                worktree,
                &[
                    OsString::from("-c"),
                    OsString::from("core.hooksPath="),
                    OsString::from("-c"),
                    OsString::from("core.editor=true"),
                    OsString::from(kind.as_str()),
                    OsString::from(command),
                ],
                &[("GIT_EDITOR", "true")],
                &cancel,
            )
            .await
            .map_err(effect_git_error)?;
        let head = self
            .head_oid(worktree, &cancel)
            .await
            .map_err(effect_git_error)?
            .unwrap_or_else(|| "unborn".to_owned());
        if output.status.success() {
            return Ok(head);
        }
        let after_kind = self
            .operation_kind(&location, &cancel)
            .await
            .map_err(effect_git_error)?;
        if after_kind != "none" {
            Ok("paused".to_owned())
        } else {
            Err(EffectError::Failed)
        }
    }

    async fn apply_tag(
        &self,
        worktree: &Path,
        detail: &DesktopDetail,
        create: bool,
    ) -> Result<String, EffectError> {
        let cancel = CancellationToken::new();
        match detail {
            DesktopDetail::TagCreate {
                name,
                target,
                message,
            } if create => {
                let exists = self
                    .run_desktop(
                        worktree,
                        &[
                            OsString::from("rev-parse"),
                            OsString::from("--verify"),
                            OsString::from("--quiet"),
                            OsString::from(format!("refs/tags/{name}")),
                        ],
                        &[],
                        &cancel,
                    )
                    .await
                    .map_err(effect_git_error)?;
                if exists.status.success() {
                    return Err(EffectError::Conflict);
                }
                let mut args = vec![OsString::from("tag")];
                if let Some(message) = message
                    .as_ref()
                    .filter(|message| !message.trim().is_empty())
                {
                    args.push(OsString::from("-a"));
                    args.push(OsString::from("-m"));
                    args.push(OsString::from(message));
                }
                args.push(OsString::from(name));
                args.push(OsString::from(target));
                let output = self
                    .run_desktop(worktree, &args, &[], &cancel)
                    .await
                    .map_err(effect_git_error)?;
                if !output.status.success() {
                    return Err(EffectError::Failed);
                }
                Ok(target.clone())
            }
            DesktopDetail::TagDelete { name, .. } if !create => {
                let output = self
                    .run_desktop(
                        worktree,
                        &[
                            OsString::from("tag"),
                            OsString::from("-d"),
                            OsString::from("--"),
                            OsString::from(name),
                        ],
                        &[],
                        &cancel,
                    )
                    .await
                    .map_err(effect_git_error)?;
                if !output.status.success() {
                    return Err(EffectError::Failed);
                }
                Ok("absent".to_owned())
            }
            _ => Err(EffectError::Unavailable),
        }
    }

    async fn apply_remote(
        &self,
        worktree: &Path,
        detail: &DesktopDetail,
        add: bool,
    ) -> Result<String, EffectError> {
        let cancel = CancellationToken::new();
        match detail {
            DesktopDetail::RemoteAdd { name, url } if add => {
                let output = self
                    .run_desktop(
                        worktree,
                        &[
                            OsString::from("remote"),
                            OsString::from("add"),
                            OsString::from("--"),
                            OsString::from(name),
                            OsString::from(url),
                        ],
                        &[],
                        &cancel,
                    )
                    .await
                    .map_err(effect_git_error)?;
                if !output.status.success() {
                    return Err(EffectError::Failed);
                }
                Ok(url.clone())
            }
            DesktopDetail::RemoteRemove { name, .. } if !add => {
                let output = self
                    .run_desktop(
                        worktree,
                        &[
                            OsString::from("remote"),
                            OsString::from("remove"),
                            OsString::from("--"),
                            OsString::from(name),
                        ],
                        &[],
                        &cancel,
                    )
                    .await
                    .map_err(effect_git_error)?;
                if !output.status.success() {
                    return Err(EffectError::Failed);
                }
                Ok("absent".to_owned())
            }
            _ => Err(EffectError::Unavailable),
        }
    }

    async fn apply_submodule_update(
        &self,
        worktree: &Path,
        detail: &DesktopDetail,
    ) -> Result<String, EffectError> {
        let DesktopDetail::SubmoduleUpdate { recursive, .. } = detail else {
            return Err(EffectError::Unavailable);
        };
        let cancel = CancellationToken::new();
        let mut args = vec![
            OsString::from("-c"),
            OsString::from("core.hooksPath="),
            OsString::from("submodule"),
            OsString::from("update"),
            OsString::from("--init"),
        ];
        if *recursive {
            args.push(OsString::from("--recursive"));
        }
        let output = self
            .run_desktop(
                worktree,
                &args,
                &[("GIT_ALLOW_PROTOCOL", "file:git:https:http:ssh")],
                &cancel,
            )
            .await
            .map_err(effect_git_error)?;
        if !output.status.success() {
            return Err(EffectError::Failed);
        }
        Ok("clean".to_owned())
    }

    async fn apply_head_move(
        &self,
        worktree: &Path,
        detail: &DesktopDetail,
    ) -> Result<String, EffectError> {
        let (from, to) = match detail {
            DesktopDetail::Undo { from, to } | DesktopDetail::Redo { from, to } => (from, to),
            _ => return Err(EffectError::Unavailable),
        };
        let cancel = CancellationToken::new();
        let head = self
            .head_oid(worktree, &cancel)
            .await
            .map_err(effect_git_error)?
            .ok_or(EffectError::Conflict)?;
        if head != *from {
            return Err(EffectError::Conflict);
        }
        let clean = self
            .checked(worktree, &["status", "--porcelain"], &cancel)
            .await
            .map_err(effect_git_error)?
            .is_empty();
        if !clean {
            return Err(EffectError::Conflict);
        }
        let output = self
            .run_desktop(
                worktree,
                &[
                    OsString::from("reset"),
                    OsString::from("--keep"),
                    OsString::from(to),
                ],
                &[],
                &cancel,
            )
            .await
            .map_err(effect_git_error)?;
        if !output.status.success() {
            return Err(EffectError::Failed);
        }
        Ok(to.clone())
    }
}

fn resolve_markers(bytes: &[u8], hunks: &BTreeMap<usize, String>) -> Result<Vec<u8>, ()> {
    let segments = split_markers(bytes)?;
    let mut output = Vec::with_capacity(bytes.len());
    let mut marker_index = 0usize;
    for segment in segments {
        match segment {
            Segment::Text(text) => output.extend_from_slice(&text),
            Segment::Marker {
                ours,
                theirs,
                ours_label: _,
                theirs_label: _,
            } => {
                let choice = hunks.get(&marker_index).ok_or(())?;
                marker_index += 1;
                match choice.as_str() {
                    "current" => output.extend_from_slice(&ours),
                    "incoming" => output.extend_from_slice(&theirs),
                    "both" => {
                        output.extend_from_slice(&ours);
                        if !ours.is_empty() && !ours.ends_with(b"\n") && !theirs.is_empty() {
                            output.push(b'\n');
                        }
                        output.extend_from_slice(&theirs);
                    }
                    _ => return Err(()),
                }
            }
        }
    }
    if marker_index != hunks.len() {
        return Err(());
    }
    Ok(output)
}

enum Segment {
    Text(Vec<u8>),
    Marker {
        ours: Vec<u8>,
        theirs: Vec<u8>,
        ours_label: String,
        theirs_label: String,
    },
}

fn split_markers(bytes: &[u8]) -> Result<Vec<Segment>, ()> {
    let mut segments = Vec::new();
    let mut text: Vec<u8> = Vec::new();
    let mut index = 0usize;
    let lines = split_lines(bytes);
    while index < lines.len() {
        let line = lines[index];
        let stripped = strip_newline(line);
        if stripped.starts_with(CONFLICT_MARKER_OURS.as_bytes())
            && stripped
                .get(CONFLICT_MARKER_OURS.len())
                .is_none_or(|byte| *byte == b' ')
        {
            let ours_label = String::from_utf8_lossy(&stripped[CONFLICT_MARKER_OURS.len()..])
                .trim()
                .to_owned();
            if !text.is_empty() {
                segments.push(Segment::Text(std::mem::take(&mut text)));
            }
            index += 1;
            let mut ours = Vec::new();
            while index < lines.len() {
                let candidate = strip_newline(lines[index]);
                if candidate.starts_with(CONFLICT_MARKER_SEPARATOR.as_bytes())
                    && candidate.len() == CONFLICT_MARKER_SEPARATOR.len()
                {
                    index += 1;
                    break;
                }
                if candidate.starts_with(CONFLICT_MARKER_BASE.as_bytes()) {
                    index += 1;
                    while index < lines.len() {
                        let candidate = strip_newline(lines[index]);
                        if candidate.starts_with(CONFLICT_MARKER_SEPARATOR.as_bytes()) {
                            index += 1;
                            break;
                        }
                        index += 1;
                    }
                    break;
                }
                ours.extend_from_slice(lines[index]);
                index += 1;
            }
            let mut theirs = Vec::new();
            let mut theirs_label = String::new();
            while index < lines.len() {
                let candidate = strip_newline(lines[index]);
                if candidate.starts_with(CONFLICT_MARKER_THEIRS.as_bytes())
                    && candidate
                        .get(CONFLICT_MARKER_THEIRS.len())
                        .is_none_or(|byte| *byte == b' ')
                {
                    theirs_label =
                        String::from_utf8_lossy(&candidate[CONFLICT_MARKER_THEIRS.len()..])
                            .trim()
                            .to_owned();
                    index += 1;
                    break;
                }
                theirs.extend_from_slice(lines[index]);
                index += 1;
            }
            segments.push(Segment::Marker {
                ours,
                theirs,
                ours_label,
                theirs_label,
            });
        } else {
            text.extend_from_slice(line);
            index += 1;
        }
    }
    if !text.is_empty() || segments.is_empty() {
        segments.push(Segment::Text(text));
    }
    Ok(segments)
}

fn parse_markers(bytes: &[u8]) -> Result<Vec<MarkerLine>, GitError> {
    let segments = split_markers(bytes).map_err(|_| GitError::InvalidOutput("conflict markers"))?;
    let mut markers = Vec::new();
    for segment in segments {
        if let Segment::Marker {
            ours,
            theirs,
            ours_label,
            theirs_label,
        } = segment
        {
            markers.push(MarkerLine {
                ours: String::from_utf8_lossy(&ours).into_owned(),
                theirs: String::from_utf8_lossy(&theirs).into_owned(),
                ours_label,
                theirs_label,
            });
        }
    }
    Ok(markers)
}

fn split_lines(bytes: &[u8]) -> Vec<&[u8]> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' {
            lines.push(&bytes[start..=index]);
            start = index + 1;
        }
    }
    if start < bytes.len() {
        lines.push(&bytes[start..]);
    }
    lines
}

fn strip_newline(line: &[u8]) -> &[u8] {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    line.strip_suffix(b"\r").unwrap_or(line)
}

fn conflict_kind(stages: &[IndexStage]) -> &'static str {
    let has = |stage: u8| stages.iter().any(|entry| entry.stage == stage);
    match (has(2), has(3)) {
        (true, true) => "both-modified",
        (true, false) => "deleted-by-incoming",
        (false, true) => "deleted-by-current",
        (false, false) => "both-deleted",
    }
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|byte| *byte == 0) || std::str::from_utf8(bytes).is_err()
}

fn hex_digest(bytes: &[u8]) -> String {
    hex_bytes_digest(bytes)
}

pub fn hex_bytes_digest(bytes: &[u8]) -> String {
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn effect_git_error(error: GitError) -> EffectError {
    match error {
        GitError::Process(process::ProcessError::Cancelled) | GitError::Changed => {
            EffectError::Conflict
        }
        GitError::Process(process::ProcessError::TimedOut | process::ProcessError::OutputLimit) => {
            EffectError::Unavailable
        }
        _ => EffectError::Unavailable,
    }
}

/// Execute a prepared desktop payload through the shared coordinator.
pub struct DesktopEffects {
    pub git: Git,
    pub location: RepositoryLocation,
    pub cancel: CancellationToken,
}

impl DesktopEffects {
    pub fn new(git: Git, location: RepositoryLocation, cancel: CancellationToken) -> Self {
        Self {
            git,
            location,
            cancel,
        }
    }

    async fn worktree(&self) -> Result<PathBuf, EffectError> {
        let path = self
            .location
            .worktree
            .clone()
            .ok_or(EffectError::Unavailable)?;
        let discovered = self
            .git
            .discover(&path, &self.cancel)
            .await
            .map_err(effect_git_error)?;
        if discovered != self.location {
            return Err(EffectError::Conflict);
        }
        Ok(path)
    }

    fn verify_intent_shape(
        &self,
        intent: &EffectIntent,
        payload: &DesktopPayload,
    ) -> Result<(), EffectError> {
        let draft = payload.draft();
        if draft.target != intent.target
            || draft.expected_before != intent.expected_before
            || draft.intended_after != intent.intended_after
            || payload.detail.action() != intent.action
        {
            return Err(EffectError::Conflict);
        }
        Ok(())
    }

    async fn observe_payload(
        &self,
        payload: &DesktopPayload,
    ) -> Result<EffectObservation, EffectError> {
        let worktree = self.worktree().await?;
        let cancel = &self.cancel;
        match &payload.detail {
            DesktopDetail::StageSelection { path, .. }
            | DesktopDetail::StageFile { path, .. }
            | DesktopDetail::UnstageFile { path, .. } => {
                let stages = self
                    .git
                    .index_state(&worktree, path, cancel)
                    .await
                    .map_err(effect_git_error)?;
                let observed = stages
                    .iter()
                    .find(|stage| stage.stage == 0)
                    .map(|stage| stage.oid.clone());
                if stages.iter().any(|stage| stage.stage > 0) {
                    return Ok(EffectObservation::Conflict {
                        evidence: "path has unmerged stages".to_owned(),
                    });
                }
                let before = payload
                    .expected_before
                    .clone()
                    .unwrap_or_else(|| "absent".to_owned());
                let current = observed.unwrap_or_else(|| "absent".to_owned());
                let after = payload
                    .intended_after
                    .clone()
                    .unwrap_or_else(|| "absent".to_owned());
                if current == after {
                    Ok(EffectObservation::Applied { evidence: current })
                } else if current == before {
                    Ok(EffectObservation::Absent)
                } else {
                    Ok(EffectObservation::Conflict {
                        evidence: "index entry differs".to_owned(),
                    })
                }
            }
            DesktopDetail::Commit { message, .. } => {
                let head = self
                    .git
                    .head_oid(&worktree, cancel)
                    .await
                    .map_err(effect_git_error)?;
                let before = payload
                    .expected_before
                    .clone()
                    .unwrap_or_else(|| "unborn".to_owned());
                let current = head.unwrap_or_else(|| "unborn".to_owned());
                if current == before {
                    return Ok(EffectObservation::Absent);
                }
                let (staged, _) = self
                    .git
                    .staged_digest(&worktree, cancel)
                    .await
                    .map_err(effect_git_error)?;
                if staged {
                    return Ok(EffectObservation::Conflict {
                        evidence: "new staged changes appeared".to_owned(),
                    });
                }
                let subject = self
                    .git
                    .checked(&worktree, &["log", "-1", "--format=%B", &current], cancel)
                    .await
                    .map_err(effect_git_error)?;
                if String::from_utf8_lossy(&subject).trim_end() == message.trim_end()
                    || message.trim().is_empty()
                {
                    Ok(EffectObservation::Applied { evidence: current })
                } else {
                    Ok(EffectObservation::Conflict {
                        evidence: "a different commit advanced HEAD".to_owned(),
                    })
                }
            }
            DesktopDetail::CherryPick { .. }
            | DesktopDetail::Revert { .. }
            | DesktopDetail::Rebase { .. } => {
                let head = self
                    .git
                    .head_oid(&worktree, cancel)
                    .await
                    .map_err(effect_git_error)?;
                let current = head.unwrap_or_else(|| "unborn".to_owned());
                let before = payload
                    .expected_before
                    .clone()
                    .unwrap_or_else(|| "unborn".to_owned());
                if current != before {
                    return Ok(EffectObservation::Applied { evidence: current });
                }
                let kind = self
                    .git
                    .operation_kind(&self.location, cancel)
                    .await
                    .map_err(effect_git_error)?;
                let unmerged = self
                    .git
                    .unresolved_paths(&worktree, cancel)
                    .await
                    .map_err(effect_git_error)?;
                if kind != "none" || !unmerged.is_empty() {
                    Ok(EffectObservation::Applied {
                        evidence: "paused".to_owned(),
                    })
                } else {
                    Ok(EffectObservation::Absent)
                }
            }
            DesktopDetail::StashApply { .. } => {
                let digest = self
                    .git
                    .status_digest(&worktree, cancel)
                    .await
                    .map_err(effect_git_error)?;
                let before = payload.expected_before.clone().unwrap_or_default();
                if digest == before {
                    return Ok(EffectObservation::Absent);
                }
                let unmerged = self
                    .git
                    .unresolved_paths(&worktree, cancel)
                    .await
                    .map_err(effect_git_error)?;
                if !unmerged.is_empty() {
                    Ok(EffectObservation::Applied {
                        evidence: "paused".to_owned(),
                    })
                } else {
                    Ok(EffectObservation::Applied { evidence: digest })
                }
            }
            DesktopDetail::ConflictResolve { path, stages, .. } => {
                let current = self
                    .git
                    .conflict_stage_oids(&worktree, path, cancel)
                    .await
                    .map_err(effect_git_error)?;
                if current == *stages {
                    return Ok(EffectObservation::Absent);
                }
                let all_stages = self
                    .git
                    .index_state(&worktree, path, cancel)
                    .await
                    .map_err(effect_git_error)?;
                if all_stages.iter().any(|stage| stage.stage > 0) {
                    return Ok(EffectObservation::Conflict {
                        evidence: "conflict stages changed".to_owned(),
                    });
                }
                let current_oid = all_stages
                    .iter()
                    .find(|stage| stage.stage == 0)
                    .map(|stage| stage.oid.clone());
                let expected = payload.intended_after.clone();
                if current_oid == expected {
                    Ok(EffectObservation::Applied {
                        evidence: current_oid.unwrap_or_else(|| "absent".to_owned()),
                    })
                } else {
                    Ok(EffectObservation::Conflict {
                        evidence: "resolved state differs".to_owned(),
                    })
                }
            }
            DesktopDetail::OperationContinue { expected_kind } => {
                let kind = self
                    .git
                    .operation_kind(&self.location, cancel)
                    .await
                    .map_err(effect_git_error)?;
                if kind == *expected_kind {
                    return Ok(EffectObservation::Absent);
                }
                if kind == "none" {
                    let unmerged = self
                        .git
                        .unresolved_paths(&worktree, cancel)
                        .await
                        .map_err(effect_git_error)?;
                    if unmerged.is_empty() {
                        let head = self
                            .git
                            .head_oid(&worktree, cancel)
                            .await
                            .map_err(effect_git_error)?
                            .unwrap_or_else(|| "unborn".to_owned());
                        return Ok(EffectObservation::Applied { evidence: head });
                    }
                }
                Ok(EffectObservation::Conflict {
                    evidence: "operation state changed".to_owned(),
                })
            }
            DesktopDetail::OperationAbort { expected_kind } => {
                let kind = self
                    .git
                    .operation_kind(&self.location, cancel)
                    .await
                    .map_err(effect_git_error)?;
                if kind == "none" {
                    let head = self
                        .git
                        .head_oid(&worktree, cancel)
                        .await
                        .map_err(effect_git_error)?
                        .unwrap_or_else(|| "unborn".to_owned());
                    Ok(EffectObservation::Applied { evidence: head })
                } else if kind == *expected_kind {
                    Ok(EffectObservation::Absent)
                } else {
                    Ok(EffectObservation::Conflict {
                        evidence: "operation state changed".to_owned(),
                    })
                }
            }
            DesktopDetail::TagCreate { name, .. } | DesktopDetail::TagDelete { name, .. } => {
                let output = self
                    .git
                    .run_desktop(
                        &worktree,
                        &[
                            OsString::from("rev-parse"),
                            OsString::from("--verify"),
                            OsString::from("--quiet"),
                            OsString::from(format!("refs/tags/{name}^{{commit}}")),
                        ],
                        &[],
                        cancel,
                    )
                    .await
                    .map_err(effect_git_error)?;
                let current = if output.status.success() {
                    Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
                } else {
                    None
                };
                compare_observed(payload, current)
            }
            DesktopDetail::RemoteAdd { name, .. } | DesktopDetail::RemoteRemove { name, .. } => {
                let output = self
                    .git
                    .run_desktop(
                        &worktree,
                        &[
                            OsString::from("remote"),
                            OsString::from("get-url"),
                            OsString::from("--"),
                            OsString::from(name),
                        ],
                        &[],
                        cancel,
                    )
                    .await
                    .map_err(effect_git_error)?;
                let current = if output.status.success() {
                    Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
                } else {
                    None
                };
                compare_observed(payload, current)
            }
            DesktopDetail::SubmoduleUpdate { .. } => {
                let (signature, clean) = self
                    .git
                    .submodule_signature(&self.location, cancel)
                    .await
                    .map_err(effect_git_error)?;
                if signature == payload.expected_before.clone().unwrap_or_default() {
                    Ok(EffectObservation::Absent)
                } else if clean {
                    Ok(EffectObservation::Applied {
                        evidence: signature,
                    })
                } else {
                    Ok(EffectObservation::Conflict {
                        evidence: "submodule state is still incomplete".to_owned(),
                    })
                }
            }
            DesktopDetail::Undo { .. } | DesktopDetail::Redo { .. } => {
                let head = self
                    .git
                    .head_oid(&worktree, cancel)
                    .await
                    .map_err(effect_git_error)?
                    .unwrap_or_else(|| "unborn".to_owned());
                let before = payload.expected_before.clone().unwrap_or_default();
                let after = payload.intended_after.clone().unwrap_or_default();
                if head == after {
                    Ok(EffectObservation::Applied { evidence: head })
                } else if head == before {
                    Ok(EffectObservation::Absent)
                } else {
                    Ok(EffectObservation::Conflict {
                        evidence: "HEAD differs".to_owned(),
                    })
                }
            }
        }
    }

    async fn apply_payload(&self, payload: &DesktopPayload) -> Result<String, EffectError> {
        let worktree = self.worktree().await?;
        if self
            .git
            .symbolic_head(&worktree, &self.cancel)
            .await
            .map_err(effect_git_error)?
            != payload.branch
        {
            return Err(EffectError::Conflict);
        }
        match &payload.detail {
            DesktopDetail::StageSelection { .. } => {
                self.git
                    .apply_stage_selection(&worktree, payload, &payload.detail)
                    .await
            }
            DesktopDetail::StageFile { .. } => {
                self.git.apply_stage_file(&worktree, &payload.detail).await
            }
            DesktopDetail::UnstageFile { .. } => {
                self.git
                    .apply_unstage_file(&worktree, &payload.detail)
                    .await
            }
            DesktopDetail::Commit { .. } => self.git.apply_commit(&worktree, &payload.detail).await,
            DesktopDetail::CherryPick { .. } | DesktopDetail::Revert { .. } => {
                self.git
                    .apply_sequence_operation(&worktree, &payload.detail)
                    .await
            }
            DesktopDetail::StashApply { .. } => {
                self.git.apply_stash(&worktree, &payload.detail).await
            }
            DesktopDetail::Rebase { .. } => self.git.apply_rebase(&worktree, &payload.detail).await,
            DesktopDetail::ConflictResolve { .. } => {
                self.git
                    .apply_conflict_resolution(&worktree, &payload.detail, payload)
                    .await
            }
            DesktopDetail::OperationContinue { .. } => {
                self.git
                    .apply_continue(&worktree, &payload.detail, false)
                    .await
            }
            DesktopDetail::OperationAbort { .. } => {
                self.git
                    .apply_continue(&worktree, &payload.detail, true)
                    .await
            }
            DesktopDetail::TagCreate { .. } => {
                self.git.apply_tag(&worktree, &payload.detail, true).await
            }
            DesktopDetail::TagDelete { .. } => {
                self.git.apply_tag(&worktree, &payload.detail, false).await
            }
            DesktopDetail::RemoteAdd { .. } => {
                self.git
                    .apply_remote(&worktree, &payload.detail, true)
                    .await
            }
            DesktopDetail::RemoteRemove { .. } => {
                self.git
                    .apply_remote(&worktree, &payload.detail, false)
                    .await
            }
            DesktopDetail::SubmoduleUpdate {
                expected_signature, ..
            } => {
                let (signature, _) = self
                    .git
                    .submodule_signature(&self.location, &self.cancel)
                    .await
                    .map_err(effect_git_error)?;
                if &signature != expected_signature {
                    return Err(EffectError::Conflict);
                }
                self.git
                    .apply_submodule_update(&worktree, &payload.detail)
                    .await
            }
            DesktopDetail::Undo { .. } | DesktopDetail::Redo { .. } => {
                if changes::detect_operation(&self.location.git_dir) != changes::OperationKind::None
                {
                    return Err(EffectError::Conflict);
                }
                self.git.apply_head_move(&worktree, &payload.detail).await
            }
        }
    }
}

fn compare_observed(
    payload: &DesktopPayload,
    current: Option<String>,
) -> Result<EffectObservation, EffectError> {
    let before = payload.expected_before.clone();
    let after = payload.intended_after.clone();
    if current == after {
        Ok(EffectObservation::Applied {
            evidence: current.unwrap_or_else(|| "absent".to_owned()),
        })
    } else if current == before {
        Ok(EffectObservation::Absent)
    } else {
        Ok(EffectObservation::Conflict {
            evidence: "observed state differs from the prepared plan".to_owned(),
        })
    }
}

impl LocalEffects for DesktopEffects {
    fn prepare(
        &mut self,
        plan: &ExecutionPlan,
        step: &ExecutionStep,
    ) -> Result<EffectDraft, EffectError> {
        let payload = DesktopPayload::decode(plan.message.as_deref())
            .map_err(|_| EffectError::Unavailable)?;
        if payload.detail.action() != step.effect {
            return Err(EffectError::Unavailable);
        }
        Ok(payload.draft())
    }

    fn observe(&mut self, intent: &EffectIntent) -> Result<EffectObservation, EffectError> {
        let payload = DesktopPayload::decode(intent.message.as_deref())
            .map_err(|_| EffectError::Unavailable)?;
        self.verify_intent_shape(intent, &payload)?;
        Handle::current().block_on(self.observe_payload(&payload))
    }

    fn apply(&mut self, intent: &EffectIntent) -> Result<String, EffectError> {
        let payload = DesktopPayload::decode(intent.message.as_deref())
            .map_err(|_| EffectError::Unavailable)?;
        self.verify_intent_shape(intent, &payload)?;
        Handle::current().block_on(self.apply_payload(&payload))
    }
}

// Keep the helper path public for desktop plan builders that compute file digests.
pub fn file_digest(worktree: &Path, path: &str) -> Result<Option<String>, GitError> {
    let full = changes::checked_path(worktree, path)?;
    match fs::metadata(&full) {
        Ok(metadata) if metadata.len() <= MAX_EDIT_BYTES as u64 => {
            let bytes = fs::read(&full).map_err(|error| GitError::Process(error.into()))?;
            Ok(Some(hex_bytes_digest(&bytes)))
        }
        Ok(_) => Err(GitError::InvalidOutput("conflict file size")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(GitError::Process(error.into())),
    }
}

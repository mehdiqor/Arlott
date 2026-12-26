use crate::{CancellationToken, Git, GitError, ProcessError, history::reject_grafts, process};
use arlott_application::{
    git::{Head, ObjectId},
    graph::PinnedHistory,
};
use std::{collections::HashSet, ffi::OsStr, fmt::Write as _};

impl Git {
    pub async fn graph_path_matches(
        &self,
        pins: &PinnedHistory,
        path: &str,
        tip: Option<&ObjectId>,
        cancel: &CancellationToken,
    ) -> Result<HashSet<ObjectId>, GitError> {
        let mut revisions = String::new();
        if let Some(tip) = tip {
            writeln!(revisions, "{}", tip.as_str()).map_err(|_| ProcessError::OutputLimit)?;
        } else {
            if let Head::Branch { commit, .. } | Head::Detached { commit } = &pins.head {
                writeln!(revisions, "{}", commit.as_str())
                    .map_err(|_| ProcessError::OutputLimit)?;
            }
            for tip in pins.refs.iter().filter_map(|tip| tip.commit.as_ref()) {
                writeln!(revisions, "{}", tip.as_str()).map_err(|_| ProcessError::OutputLimit)?;
            }
        }
        if revisions.is_empty() {
            return Ok(HashSet::new());
        }
        reject_grafts(&pins.location)?;
        let args = [
            "--literal-pathspecs",
            "-c",
            "core.commitGraph=false",
            "rev-list",
            "--stdin",
            "--full-history",
            "--",
            path,
        ]
        .map(OsStr::new);
        let bytes = process::run(
            &self.executable,
            pins.location.command_directory(),
            &args,
            Some(revisions.as_bytes()),
            self.timeout,
            cancel,
        )
        .await?
        .checked()?;
        self.check_graph_boundary(pins)?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| GitError::InvalidOutput("graph path matches"))?;
        text.lines()
            .map(|line| ObjectId::from_hex(line).ok_or(GitError::InvalidOutput("graph path match")))
            .collect()
    }

    pub async fn graph_message(
        &self,
        pins: &PinnedHistory,
        id: ObjectId,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, GitError> {
        // Use the exact object read with replacement refs disabled on both storage backends.
        let raw = self
            .checked(
                pins.location.command_directory(),
                &["cat-file", "commit", id.as_str()],
                cancel,
            )
            .await?;
        let oid = gix::ObjectId::from_hex(id.as_str().as_bytes())
            .map_err(|_| GitError::InvalidOutput("graph commit ID"))?;
        let object = gix::objs::CommitRef::from_bytes(&raw, oid.kind())
            .map_err(|_| GitError::InvalidOutput("graph commit content"))?;
        if object.message.len() > 128 * 1024 {
            return Err(ProcessError::OutputLimit.into());
        }
        Ok(object.message.to_vec())
    }

    pub async fn graph_changed_paths(
        &self,
        pins: &PinnedHistory,
        left: Option<&ObjectId>,
        right: &ObjectId,
        cancel: &CancellationToken,
    ) -> Result<Vec<Vec<u8>>, GitError> {
        self.check_graph_boundary(pins)?;
        let args = match left {
            Some(left) => vec![
                "diff-tree",
                "--no-commit-id",
                "-r",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--name-only",
                "-z",
                left.as_str(),
                right.as_str(),
                "--",
            ],
            None => vec![
                "diff-tree",
                "--no-commit-id",
                "-r",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--name-only",
                "-z",
                "--root",
                "-m",
                right.as_str(),
                "--",
            ],
        };
        let raw = self
            .checked(pins.location.command_directory(), &args, cancel)
            .await?;
        self.check_graph_boundary(pins)?;
        if raw.len() > 512 * 1024 {
            return Err(ProcessError::OutputLimit.into());
        }
        if raw.is_empty() {
            return Ok(Vec::new());
        }
        let raw = raw
            .strip_suffix(b"\0")
            .ok_or(GitError::InvalidOutput("graph paths"))?;
        let mut paths: Vec<_> = raw.split(|byte| *byte == 0).map(<[u8]>::to_vec).collect();
        paths.sort_unstable();
        paths.dedup();
        Ok(paths)
    }
}

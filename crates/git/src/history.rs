use crate::{CancellationToken, Git, GitError, ProcessError};
use arlott_application::{
    git::{ObjectId, RepositoryLocation},
    history::{CommitRecord, Range},
};
use std::{collections::BTreeSet, path::Path};

const MAX_COMMITS: usize = 4096;
const MAX_MESSAGES: usize = 16 * 1024 * 1024;

impl Git {
    pub async fn history(
        &self,
        location: &RepositoryLocation,
        base: &str,
        head: &str,
        require_ancestor: bool,
        forbid_from: &[String],
        cancel: &CancellationToken,
    ) -> Result<Range, GitError> {
        let cwd = location.command_directory();
        if self.discover(cwd, cancel).await? != *location {
            return Err(GitError::Changed);
        }
        self.complete_history(location, cancel).await?;

        let (base, head) = tokio::try_join!(
            self.resolve(cwd, base, cancel),
            self.resolve(cwd, head, cancel)
        )?;
        if require_ancestor {
            let result = self
                .command(
                    cwd,
                    &[
                        "-c",
                        "core.commitGraph=false",
                        "merge-base",
                        "--is-ancestor",
                        base.as_str(),
                        head.as_str(),
                    ],
                    cancel,
                )
                .await?;
            match result.status.code() {
                Some(0) => {}
                Some(1) => {
                    return Err(GitError::IncompleteHistory(
                        "the previous revision is not an ancestor of the head",
                    ));
                }
                _ => return Err(result.into_failure().into()),
            }
        }
        let ids = self.range_ids(cwd, Some(&base), &head, cancel).await?;
        let selected: BTreeSet<&str> = ids.iter().map(ObjectId::as_str).collect();
        let mut forbidden = BTreeSet::new();
        for reference in forbid_from {
            let tip = self.resolve(cwd, reference, cancel).await?;
            for id in self.range_ids(cwd, Some(&base), &tip, cancel).await? {
                if selected.contains(id.as_str()) {
                    forbidden.insert(id.as_str().to_owned());
                }
            }
        }
        let forbidden = ids
            .iter()
            .filter(|id| forbidden.contains(id.as_str()))
            .cloned()
            .collect();
        let commits = if ids.is_empty() {
            Vec::new()
        } else {
            self.messages(location, ids, cancel).await?
        };
        if self.discover(cwd, cancel).await? != *location
            || self
                .checked(cwd, &["rev-parse", "--is-shallow-repository"], cancel)
                .await?
                != b"false\n"
        {
            return Err(GitError::Changed);
        }
        Ok(Range {
            base,
            head,
            commits,
            forbidden,
        })
    }

    pub(crate) async fn history_from_root(
        &self,
        location: &RepositoryLocation,
        head: &str,
        cancel: &CancellationToken,
    ) -> Result<Range, GitError> {
        let cwd = location.command_directory();
        if self.discover(cwd, cancel).await? != *location {
            return Err(GitError::Changed);
        }
        self.complete_history(location, cancel).await?;
        let head = self.resolve(cwd, head, cancel).await?;
        let ids = self.range_ids(cwd, None, &head, cancel).await?;
        let commits = if ids.is_empty() {
            Vec::new()
        } else {
            self.messages(location, ids, cancel).await?
        };
        if self.discover(cwd, cancel).await? != *location
            || self
                .checked(cwd, &["rev-parse", "--is-shallow-repository"], cancel)
                .await?
                != b"false\n"
        {
            return Err(GitError::Changed);
        }
        Ok(Range {
            base: head.clone(),
            head,
            commits,
            forbidden: Vec::new(),
        })
    }

    pub(super) async fn complete_history(
        &self,
        location: &RepositoryLocation,
        cancel: &CancellationToken,
    ) -> Result<(), GitError> {
        let cwd = location.command_directory();
        reject_grafts(location)?;
        let shallow = self
            .checked(cwd, &["rev-parse", "--is-shallow-repository"], cancel)
            .await?;
        if shallow == b"true\n" {
            return Err(GitError::IncompleteHistory("the checkout is shallow"));
        }
        if shallow != b"false\n" {
            return Err(GitError::InvalidOutput("shallow repository indicator"));
        }

        Ok(())
    }

    pub(super) async fn resolve(
        &self,
        cwd: &Path,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<ObjectId, GitError> {
        if name.is_empty() || name.bytes().all(|byte| byte == b'0') {
            return Err(GitError::IncompleteHistory(
                "an explicit, nonzero revision is required",
            ));
        }
        let spec = format!("{name}^{{commit}}");
        let output = self
            .command(
                cwd,
                &["rev-parse", "--verify", "--end-of-options", &spec],
                cancel,
            )
            .await?;
        if !output.status.success() || !output.stderr.is_empty() {
            return Err(GitError::IncompleteHistory(
                "a required revision is unavailable or ambiguous",
            ));
        }
        let text = crate::snapshot::text_line(&output.stdout, "resolved revision")?;
        ObjectId::from_hex(&text).ok_or(GitError::InvalidOutput("resolved revision"))
    }

    pub(super) async fn range_ids(
        &self,
        cwd: &Path,
        base: Option<&ObjectId>,
        head: &ObjectId,
        cancel: &CancellationToken,
    ) -> Result<Vec<ObjectId>, GitError> {
        let exclude = base.map(|base| format!("^{}", base.as_str()));
        let max_count = format!("--max-count={}", MAX_COMMITS + 1);
        let mut args = vec![
            "-c",
            "core.commitGraph=false",
            "rev-list",
            "--reverse",
            "--topo-order",
            &max_count,
            head.as_str(),
        ];
        args.extend(exclude.as_deref());
        args.push("--");
        let output = self.checked(cwd, &args, cancel).await?;
        let text = std::str::from_utf8(&output)
            .map_err(|_| GitError::InvalidOutput("history object IDs"))?;
        let ids: Vec<_> = text
            .lines()
            .map(|line| {
                ObjectId::from_hex(line).ok_or(GitError::InvalidOutput("history object ID"))
            })
            .collect::<Result<_, _>>()?;
        if ids.len() > MAX_COMMITS {
            return Err(GitError::IncompleteHistory(
                "the range exceeds the commit limit",
            ));
        }
        Ok(ids)
    }

    pub(super) async fn messages(
        &self,
        location: &RepositoryLocation,
        ids: Vec<ObjectId>,
        cancel: &CancellationToken,
    ) -> Result<Vec<CommitRecord>, GitError> {
        let cwd = location.command_directory();
        let storage = self
            .checked(cwd, &["rev-parse", "--show-ref-format"], cancel)
            .await?;
        match storage.as_slice() {
            b"files\n" | b"--show-ref-format\n" => {
                let directory = location.git_dir.clone();
                let token = cancel.clone();
                let worker =
                    tokio::task::spawn_blocking(move || gix_messages(&directory, ids, &token));
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => Err(ProcessError::Cancelled.into()),
                    () = tokio::time::sleep(self.timeout) => Err(ProcessError::TimedOut.into()),
                    result = worker => result.map_err(|error| GitError::ObjectRead(Box::new(error)))?,
                }
            }
            b"reftable\n" => {
                let mut records = Vec::with_capacity(ids.len());
                let mut total = 0;
                for id in ids {
                    let raw = self
                        .checked(cwd, &["cat-file", "commit", id.as_str()], cancel)
                        .await?;
                    let oid = gix::ObjectId::from_hex(id.as_str().as_bytes())
                        .map_err(|_| GitError::InvalidOutput("commit ID"))?;
                    let object = gix::objs::CommitRef::from_bytes(&raw, oid.kind())
                        .map_err(|_| GitError::InvalidOutput("commit message object"))?;
                    records.push(record(id, object.message, &mut total)?);
                }
                Ok(records)
            }
            _ => Err(GitError::InvalidOutput("reference storage format")),
        }
    }
}

fn gix_messages(
    directory: &Path,
    ids: Vec<ObjectId>,
    cancel: &CancellationToken,
) -> Result<Vec<CommitRecord>, GitError> {
    let repository = gix::open(directory).map_err(|error| GitError::ObjectRead(Box::new(error)))?;
    let mut total = 0;
    ids.into_iter()
        .map(|id| {
            if cancel.is_cancelled() {
                return Err(ProcessError::Cancelled.into());
            }
            let oid = gix::ObjectId::from_hex(id.as_str().as_bytes())
                .map_err(|_| GitError::InvalidOutput("commit ID"))?;
            let commit = repository
                .find_commit(oid)
                .map_err(|error| GitError::ObjectRead(Box::new(error)))?;
            let message = commit
                .message_raw()
                .map_err(|error| GitError::ObjectRead(Box::new(error)))?;
            record(id, message, &mut total)
        })
        .collect()
}

fn record(id: ObjectId, message: &[u8], total: &mut usize) -> Result<CommitRecord, GitError> {
    *total += message.len();
    if *total > MAX_MESSAGES {
        return Err(GitError::IncompleteHistory(
            "the range exceeds the message output limit",
        ));
    }
    Ok(CommitRecord {
        id,
        message: message.to_vec(),
    })
}

pub(super) fn reject_grafts(location: &RepositoryLocation) -> Result<(), GitError> {
    match std::fs::symlink_metadata(location.common_dir.join("info/grafts")) {
        Ok(_) => {
            return Err(GitError::IncompleteHistory(
                "legacy grafts can change the commit graph",
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(ProcessError::Io(error).into()),
    }
    Ok(())
}

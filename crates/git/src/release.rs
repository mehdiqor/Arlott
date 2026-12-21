use crate::{CancellationToken, Git, GitError};
use arlott_application::{
    git::{ObjectId, RepositoryLocation},
    history::CommitRecord,
    release::{Tag, TagSnapshot},
};

impl Git {
    pub async fn release_blob(
        &self,
        location: &RepositoryLocation,
        head: &ObjectId,
        path: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, GitError> {
        if path.is_empty()
            || path.contains(['\0', '\\'])
            || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(GitError::InvalidOutput("project manifest path"));
        }
        let object = format!("{}:{path}", head.as_str());
        self.checked(
            location.command_directory(),
            &["cat-file", "blob", &object],
            cancel,
        )
        .await
    }

    pub async fn release_paths(
        &self,
        location: &RepositoryLocation,
        commit: &ObjectId,
        cancel: &CancellationToken,
    ) -> Result<Vec<Vec<u8>>, GitError> {
        let output = self
            .checked(
                location.command_directory(),
                &[
                    "diff-tree",
                    "--root",
                    "-m",
                    "-r",
                    "--no-commit-id",
                    "--no-renames",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--name-only",
                    "-z",
                    commit.as_str(),
                    "--",
                ],
                cancel,
            )
            .await?;
        if output.is_empty() {
            return Ok(Vec::new());
        }
        let paths = output
            .strip_suffix(b"\0")
            .ok_or(GitError::InvalidOutput("changed paths"))?;
        Ok(paths.split(|byte| *byte == 0).map(<[u8]>::to_vec).collect())
    }

    pub async fn release_tags(
        &self,
        location: &RepositoryLocation,
        head: &str,
        cancel: &CancellationToken,
    ) -> Result<TagSnapshot, GitError> {
        self.complete_history(location, cancel).await?;
        let directory = location.command_directory();
        let head = self.resolve(directory, head, cancel).await?;
        let output = self.checked(directory, &[
            "-c", "core.commitGraph=false", "for-each-ref", "--merged", head.as_str(),
            "--format=%(refname:strip=2)%00%(objecttype)%00%(objectname)%00%(*objecttype)%00%(*objectname)",
            "refs/tags/",
        ], cancel).await?;
        let text =
            std::str::from_utf8(&output).map_err(|_| GitError::InvalidOutput("tag names"))?;
        let mut reachable = Vec::new();
        for row in text.lines() {
            let mut fields = row.split('\0');
            let (Some(name), Some(kind), Some(object), Some(peeled_kind), Some(peeled), None) = (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            ) else {
                return Err(GitError::InvalidOutput("tag record"));
            };
            let (commit, annotation) = match (kind, peeled_kind) {
                ("commit", _) => (id(object)?, None),
                ("tag", "commit") => (id(peeled)?, Some(id(object)?)),
                ("tag", "tag") => {
                    let spec = format!("refs/tags/{name}");
                    (
                        self.resolve(directory, &spec, cancel).await?,
                        Some(id(object)?),
                    )
                }
                _ => continue,
            };
            reachable.push(Tag {
                name: name.into(),
                commit,
                annotation,
            });
        }
        if self.discover(directory, cancel).await? != *location {
            return Err(GitError::Changed);
        }
        Ok(TagSnapshot { head, reachable })
    }

    pub async fn release_commits(
        &self,
        location: &RepositoryLocation,
        base: Option<&ObjectId>,
        head: &ObjectId,
        cancel: &CancellationToken,
    ) -> Result<Vec<CommitRecord>, GitError> {
        self.complete_history(location, cancel).await?;
        let ids = self
            .range_ids(location.command_directory(), base, head, cancel)
            .await?;
        let records = if ids.is_empty() {
            Vec::new()
        } else {
            self.messages(location, ids, cancel).await?
        };
        self.complete_history(location, cancel).await?;
        if self.discover(location.command_directory(), cancel).await? != *location {
            return Err(GitError::Changed);
        }
        Ok(records)
    }

    pub async fn tag_exists(
        &self,
        location: &RepositoryLocation,
        tag: &str,
        cancel: &CancellationToken,
    ) -> Result<bool, GitError> {
        let directory = location.command_directory();
        let reference = format!("refs/tags/{tag}");
        self.checked(directory, &["check-ref-format", &reference], cancel)
            .await?;
        let result = self
            .command(directory, &["show-ref", "--exists", &reference], cancel)
            .await?;
        match result.status.code() {
            Some(0) => Ok(true),
            Some(2) => Ok(false),
            _ => Err(result.into_failure().into()),
        }
    }
}

fn id(raw: &str) -> Result<ObjectId, GitError> {
    ObjectId::from_hex(raw).ok_or(GitError::InvalidOutput("tag object ID"))
}

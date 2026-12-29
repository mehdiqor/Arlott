//! Desktop history reads: rename-aware file history, rebase input, stashes and refs.

use crate::{CancellationToken, Git, GitError};
use arlott_application::git::RepositoryLocation;
use serde::Serialize;

const MAX_FILE_HISTORY: usize = 200;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileHistoryEntry {
    pub commit: String,
    pub author: String,
    pub time: i64,
    pub subject: String,
    pub path: String,
    pub from_path: Option<String>,
    pub status: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitOption {
    pub id: String,
    pub author: String,
    pub time: i64,
    pub subject: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StashEntry {
    pub oid: String,
    pub selector: String,
    pub message: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefEntry {
    pub name: String,
    pub target: String,
    pub kind: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEntry {
    pub name: String,
    pub url: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefsView {
    pub tags: Vec<RefEntry>,
    pub remotes: Vec<RemoteEntry>,
}

impl Git {
    pub async fn file_history(
        &self,
        location: &RepositoryLocation,
        path: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<FileHistoryEntry>, GitError> {
        crate::changes::validate_relative_path(path)?;
        let cwd = location.command_directory();
        let raw = self
            .checked(
                cwd,
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "--literal-pathspecs",
                    "log",
                    "--follow",
                    "--name-status",
                    "-z",
                    "--format=%H%x00%an%x00%at%x00%s%x00",
                    "-n",
                    "200",
                    "--",
                    path,
                ],
                cancel,
            )
            .await?;
        let entries = parse_file_history(&raw)?
            .into_iter()
            .take(MAX_FILE_HISTORY)
            .collect();
        Ok(entries)
    }

    pub async fn recent_commits(
        &self,
        location: &RepositoryLocation,
        cancel: &CancellationToken,
    ) -> Result<Vec<CommitOption>, GitError> {
        let cwd = location.command_directory();
        let raw = self
            .checked(
                cwd,
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "log",
                    "-n",
                    "40",
                    "--format=%H%x00%an%x00%at%x00%s%x00",
                ],
                cancel,
            )
            .await?;
        let mut tokens = raw.split(|byte| *byte == b'\0');
        let mut commits = Vec::new();
        while let Some(id) = tokens.next() {
            let id = String::from_utf8_lossy(id).trim().to_owned();
            if id.is_empty() {
                break;
            }
            if arlott_application::git::ObjectId::from_hex(&id).is_none() {
                return Err(GitError::InvalidOutput("recent commit id"));
            }
            let author = tokens
                .next()
                .ok_or(GitError::InvalidOutput("recent commit author"))?;
            let time = tokens
                .next()
                .ok_or(GitError::InvalidOutput("recent commit time"))?;
            let subject = tokens
                .next()
                .ok_or(GitError::InvalidOutput("recent commit subject"))?;
            let time = std::str::from_utf8(time)
                .map_err(|_| GitError::InvalidOutput("recent commit time"))?
                .parse()
                .map_err(|_| GitError::InvalidOutput("recent commit time"))?;
            commits.push(CommitOption {
                id,
                author: String::from_utf8_lossy(author).into_owned(),
                time,
                subject: String::from_utf8_lossy(subject).into_owned(),
            });
        }
        Ok(commits)
    }

    pub async fn stash_list(
        &self,
        location: &RepositoryLocation,
        cancel: &CancellationToken,
    ) -> Result<Vec<StashEntry>, GitError> {
        let cwd = location.command_directory();
        let raw = self
            .checked(
                cwd,
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "stash",
                    "list",
                    "--format=%H%x00%gd%x00%gs",
                ],
                cancel,
            )
            .await?;
        let mut entries = Vec::new();
        for line in raw.split(|byte| *byte == b'\n') {
            if line.is_empty() {
                continue;
            }
            let mut fields = line.split(|byte| *byte == b'\0');
            let (Some(oid), Some(selector), Some(message), None) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                return Err(GitError::InvalidOutput("stash list entry"));
            };
            let oid = String::from_utf8_lossy(oid).into_owned();
            if arlott_application::git::ObjectId::from_hex(&oid).is_none() {
                return Err(GitError::InvalidOutput("stash object id"));
            }
            entries.push(StashEntry {
                oid,
                selector: String::from_utf8_lossy(selector).into_owned(),
                message: String::from_utf8_lossy(message).into_owned(),
            });
        }
        Ok(entries)
    }

    pub async fn refs_view(
        &self,
        location: &RepositoryLocation,
        cancel: &CancellationToken,
    ) -> Result<RefsView, GitError> {
        let cwd = location.command_directory();
        let raw = self
            .checked(
                cwd,
                &[
                    "for-each-ref",
                    "--format=%(refname)%00%(objectname)%00%(objecttype)",
                    "refs/tags/",
                ],
                cancel,
            )
            .await?;
        let mut tags = Vec::new();
        for line in raw.split(|byte| *byte == b'\n') {
            if line.is_empty() {
                continue;
            }
            let mut fields = line.split(|byte| *byte == b'\0');
            let (Some(name), Some(target), Some(kind), None) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                return Err(GitError::InvalidOutput("tag list entry"));
            };
            let name = String::from_utf8_lossy(name);
            let name = name
                .strip_prefix("refs/tags/")
                .ok_or(GitError::InvalidOutput("tag ref"))?;
            let target = String::from_utf8_lossy(target).into_owned();
            if arlott_application::git::ObjectId::from_hex(&target).is_none() {
                return Err(GitError::InvalidOutput("tag object id"));
            }
            tags.push(RefEntry {
                name: name.to_owned(),
                target,
                kind: String::from_utf8_lossy(kind).into_owned(),
            });
        }
        let remotes_raw = self.checked(cwd, &["remote", "-v"], cancel).await?;
        let mut remotes: Vec<RemoteEntry> = Vec::new();
        for line in remotes_raw.split(|byte| *byte == b'\n') {
            if line.is_empty() {
                continue;
            }
            let text = String::from_utf8_lossy(line);
            let Some((name, rest)) = text.split_once('\t') else {
                continue;
            };
            let Some(url) = rest.strip_suffix(" (fetch)") else {
                continue;
            };
            if !remotes.iter().any(|remote| remote.name == name) {
                remotes.push(RemoteEntry {
                    name: name.to_owned(),
                    url: redact_url(url),
                });
            }
        }
        Ok(RefsView { tags, remotes })
    }
}

/// Keep credentials out of the WebView while preserving the remote identity.
pub fn redact_url(url: &str) -> String {
    if let Some(scheme) = url.find("://") {
        let after = &url[scheme + 3..];
        if let Some(at) = after.find('@') {
            let slash = after.find('/').unwrap_or(after.len());
            if at < slash {
                return format!("{}://***@{}", &url[..scheme], &after[at + 1..]);
            }
        }
    }
    url.to_owned()
}

/// Parse the `-z` name-status output for one followed path.
pub fn parse_file_history(raw: &[u8]) -> Result<Vec<FileHistoryEntry>, GitError> {
    let tokens: Vec<&[u8]> = raw.split(|byte| *byte == b'\0').collect();
    let mut index = 0usize;
    let mut entries = Vec::new();
    let is_blank = |token: &[u8]| token.iter().all(|byte| matches!(byte, b'\n' | b'\r'));
    loop {
        while index < tokens.len() && is_blank(tokens[index]) {
            index += 1;
        }
        if index >= tokens.len() {
            break;
        }
        let id = String::from_utf8_lossy(tokens[index]).trim().to_owned();
        index += 1;
        if arlott_application::git::ObjectId::from_hex(&id).is_none() {
            return Err(GitError::InvalidOutput("file history commit"));
        }
        if index + 2 >= tokens.len() {
            return Err(GitError::InvalidOutput("file history fields"));
        }
        let author = String::from_utf8_lossy(tokens[index]).into_owned();
        let time = std::str::from_utf8(tokens[index + 1])
            .map_err(|_| GitError::InvalidOutput("file history time"))?
            .trim()
            .parse()
            .map_err(|_| GitError::InvalidOutput("file history time"))?;
        let subject = String::from_utf8_lossy(tokens[index + 2]).into_owned();
        index += 3;
        loop {
            while index < tokens.len() && is_blank(tokens[index]) {
                index += 1;
            }
            if index >= tokens.len() {
                break;
            }
            let status_code = std::str::from_utf8(tokens[index])
                .map_err(|_| GitError::InvalidOutput("file history status"))?
                .trim_matches('\n');
            if arlott_application::git::ObjectId::from_hex(status_code).is_some() {
                break;
            }
            let status_code = status_code.trim_start();
            if status_code.is_empty()
                || !status_code
                    .bytes()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
            {
                return Err(GitError::InvalidOutput("file history status"));
            }
            let status = match status_code.as_bytes().first() {
                Some(b'A') => "added",
                Some(b'M') => "modified",
                Some(b'D') => "deleted",
                Some(b'T') => "typechange",
                Some(b'R') => "renamed",
                Some(b'C') => "copied",
                _ => return Err(GitError::InvalidOutput("file history status")),
            };
            index += 1;
            let first_path = tokens
                .get(index)
                .ok_or(GitError::InvalidOutput("file history path"))?;
            index += 1;
            let first_path = String::from_utf8_lossy(first_path).into_owned();
            let (path, from_path) = if matches!(status, "renamed" | "copied") {
                let target = tokens
                    .get(index)
                    .ok_or(GitError::InvalidOutput("file history target path"))?;
                index += 1;
                (
                    String::from_utf8_lossy(target).into_owned(),
                    Some(first_path),
                )
            } else {
                (first_path, None)
            };
            entries.push(FileHistoryEntry {
                commit: id.clone(),
                author: author.clone(),
                time,
                subject: subject.clone(),
                path,
                from_path,
                status: status.to_owned(),
            });
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rename_aware_history_records() {
        let raw = b"63015e8f411d89a92997da91dc6d21028c9d66cd\x00Alice\x001700000000\x00rename and change\x00\x00\nR075\x00old.txt\x00new.txt\x00\
4fcf448198900ebb9168ca45acb3714ae3378c39\x00Bob\x001700000001\x00first\x00\x00\nA\x00old.txt\x00";
        let entries = parse_file_history(raw).expect("parse");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].status, "renamed");
        assert_eq!(entries[0].path, "new.txt");
        assert_eq!(entries[0].from_path.as_deref(), Some("old.txt"));
        assert_eq!(entries[1].status, "added");
        assert_eq!(entries[1].path, "old.txt");
    }

    #[test]
    fn redacts_remote_credentials() {
        assert_eq!(
            redact_url("https://user:token@example.invalid/repo.git"),
            "https://***@example.invalid/repo.git"
        );
        assert_eq!(
            redact_url("https://example.invalid/repo.git"),
            "https://example.invalid/repo.git"
        );
        assert_eq!(
            redact_url("git@example.invalid:repo.git"),
            "git@example.invalid:repo.git"
        );
    }
}

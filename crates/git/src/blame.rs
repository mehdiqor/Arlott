//! Line attribution and rename-aware file history reads.

use crate::{CancellationToken, Git, GitError, ProcessError};
use arlott_application::git::RepositoryLocation;
use serde::Serialize;
use std::collections::HashMap;

pub const MAX_BLAME_LINES: usize = 5000;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlameLine {
    pub commit: String,
    pub author: String,
    pub time: i64,
    pub summary: String,
    pub line: usize,
    pub content: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlameView {
    pub path: String,
    pub lines: Vec<BlameLine>,
}

#[derive(Clone, Default)]
struct Author {
    name: String,
    time: i64,
    summary: String,
}

impl Git {
    pub async fn blame(
        &self,
        location: &RepositoryLocation,
        path: &str,
        cancel: &CancellationToken,
    ) -> Result<BlameView, GitError> {
        crate::changes::validate_relative_path(path)?;
        let cwd = location.command_directory();
        let raw = self
            .checked(
                cwd,
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "blame",
                    "--line-porcelain",
                    "--",
                    path,
                ],
                cancel,
            )
            .await?;
        let lines = parse_blame(&raw)?;
        if lines.len() > MAX_BLAME_LINES {
            return Err(ProcessError::OutputLimit.into());
        }
        Ok(BlameView {
            path: path.to_owned(),
            lines,
        })
    }
}

pub fn parse_blame(raw: &[u8]) -> Result<Vec<BlameLine>, GitError> {
    let mut authors: HashMap<String, Author> = HashMap::new();
    let mut result = Vec::new();
    let mut current = String::new();
    let mut current_line = 0usize;
    for line in raw.split(|byte| *byte == b'\n') {
        let Some(&first) = line.first() else {
            continue;
        };
        if first == b'\t' {
            if current.is_empty() {
                return Err(GitError::InvalidOutput("blame content"));
            }
            let author = authors.get(&current).cloned().unwrap_or_default();
            result.push(BlameLine {
                commit: current.clone(),
                author: author.name,
                time: author.time,
                summary: author.summary,
                line: current_line,
                content: String::from_utf8_lossy(&line[1..]).into_owned(),
            });
            continue;
        }
        let text = String::from_utf8_lossy(line);
        if let Some(rest) = text.strip_prefix("author ") {
            authors.entry(current.clone()).or_default().name = rest.to_owned();
            continue;
        }
        if let Some(rest) = text.strip_prefix("author-time ") {
            if let Ok(time) = rest.parse() {
                authors.entry(current.clone()).or_default().time = time;
            }
            continue;
        }
        if let Some(rest) = text.strip_prefix("summary ") {
            authors.entry(current.clone()).or_default().summary = rest.to_owned();
            continue;
        }
        let mut fields = text.split(' ');
        let oid = fields.next().unwrap_or_default();
        let orig = fields.next().unwrap_or_default();
        let final_line = fields.next().unwrap_or_default();
        if arlott_application::git::ObjectId::from_hex(oid).is_some()
            && orig.parse::<usize>().is_ok()
            && let Ok(number) = final_line.parse::<usize>()
        {
            current = oid.to_owned();
            current_line = number;
        }
    }
    Ok(result)
}

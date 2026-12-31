use crate::{CancellationToken, Git, GitError, ProcessError, process, snapshot};
use arlott_application::{
    git::{Head, ObjectId, RepositoryLocation},
    graph::{
        Commit, PinnedHistory, RefTip, SNAPSHOT_MEMORY_BUDGET, commit_memory_bytes,
        history_memory_bytes, object_set_memory_bytes,
    },
};
use std::{
    collections::HashSet,
    ffi::OsStr,
    io::{self, Read},
    path::Path,
};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const MAX_OBJECTS: usize = 2_000_000;
const MAX_COMMIT_BYTES: usize = 32 * 1024 * 1024;
const MAX_PARENT_LINKS: usize = 8_000_000;

impl Git {
    pub async fn graph_history(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<(PinnedHistory, Vec<Commit>), GitError> {
        self.graph_history_within(cwd, cancel, SNAPSHOT_MEMORY_BUDGET)
            .await
    }

    pub async fn graph_history_within(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
        memory_limit: usize,
    ) -> Result<(PinnedHistory, Vec<Commit>), GitError> {
        let location = self.discover(cwd, cancel).await?;
        let pins = self.graph_pins(&location, cancel).await?;
        let storage = self
            .checked(
                location.command_directory(),
                &["rev-parse", "--show-ref-format"],
                cancel,
            )
            .await?;
        let walk = Walk::new(&pins, memory_limit);
        if walk.memory_bytes > memory_limit {
            return Err(GitError::GraphMemoryLimit);
        }
        let commits = match storage.as_slice() {
            b"files\n" | b"--show-ref-format\n" => {
                let directory = location.git_dir.clone();
                let worker_cancel = cancel.child_token();
                let _guard = worker_cancel.clone().drop_guard();
                let worker =
                    tokio::task::spawn_blocking(move || read_gix(&directory, walk, &worker_cancel));
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Err(ProcessError::Cancelled.into()),
                    () = tokio::time::sleep(self.timeout) => return Err(ProcessError::TimedOut.into()),
                    result = worker => result.map_err(object_read)??,
                }
            }
            b"reftable\n" => self.graph_cli_walk(&location, walk, cancel).await?,
            _ => return Err(GitError::InvalidOutput("reference storage format")),
        };
        if self.discover(cwd, cancel).await? != location
            || self.graph_pins(&location, cancel).await? != pins
        {
            return Err(GitError::Changed);
        }
        Ok((pins, commits))
    }

    pub(super) fn check_graph_boundary(&self, pins: &PinnedHistory) -> Result<(), GitError> {
        crate::history::reject_grafts(&pins.location)?;
        if shallow_boundary(&pins.location.common_dir.join("shallow"))? != pins.shallow {
            return Err(GitError::Changed);
        }
        Ok(())
    }

    async fn graph_pins(
        &self,
        location: &RepositoryLocation,
        cancel: &CancellationToken,
    ) -> Result<PinnedHistory, GitError> {
        let cwd = location.command_directory();
        crate::history::reject_grafts(location)?;
        let shallow = shallow_boundary(&location.common_dir.join("shallow"))?;
        let (refs_output, symbolic) = tokio::try_join!(
            self.command(
                cwd,
                &[
                    "for-each-ref",
                    "--format=%(refname)%00%(objectname)%00%(objecttype)%00%(*objectname)%00%(*objecttype)",
                    "refs/heads/",
                    "refs/remotes/",
                    "refs/tags/",
                ],
                cancel,
            ),
            self.command(cwd, &["symbolic-ref", "--quiet", "HEAD"], cancel),
        )?;
        if refs_output.status.success() && !refs_output.stderr.is_empty() {
            return Err(GitError::InvalidOutput("graph reference diagnostics"));
        }
        let raw = refs_output.checked()?;
        let mut refs = Vec::new();
        for line in byte_lines(&raw)? {
            let fields: Vec<_> = line.split(|byte| *byte == 0).collect();
            let [name, object, kind, peeled, peeled_kind] = fields.as_slice() else {
                return Err(GitError::InvalidOutput("graph reference"));
            };
            let object = parse_id(object)?;
            let commit = match (*kind, *peeled_kind) {
                (b"commit", _) => Some(object.clone()),
                (b"tag", b"commit") => Some(parse_id(peeled)?),
                (b"tag", b"tag") => {
                    let revision = format!("{}^{{}}", object.as_str());
                    let id = self
                        .checked(
                            cwd,
                            &["rev-parse", "--verify", "--end-of-options", &revision],
                            cancel,
                        )
                        .await?;
                    let id = parse_id(
                        id.strip_suffix(b"\n")
                            .ok_or(GitError::InvalidOutput("peeled graph tag"))?,
                    )?;
                    let kind = self
                        .checked(cwd, &["cat-file", "-t", id.as_str()], cancel)
                        .await?;
                    (kind == b"commit\n").then_some(id)
                }
                _ => None,
            };
            refs.push(RefTip {
                name: name.to_vec(),
                object,
                commit,
            });
        }
        refs.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        let head = match symbolic.status.code() {
            Some(0) => {
                let reference = snapshot::text_line(&symbolic.stdout, "graph HEAD")?;
                let name = reference
                    .strip_prefix("refs/heads/")
                    .ok_or(GitError::InvalidOutput("graph HEAD branch"))?
                    .to_owned();
                match refs.iter().find(|tip| tip.name == reference.as_bytes()) {
                    Some(tip) => Head::Branch {
                        name,
                        commit: tip
                            .commit
                            .clone()
                            .ok_or(GitError::InvalidOutput("graph HEAD commit"))?,
                    },
                    None => Head::Unborn { name },
                }
            }
            Some(1) => {
                let head = self
                    .checked(cwd, &["rev-parse", "--verify", "HEAD"], cancel)
                    .await?;
                let id = snapshot::text_line(&head, "detached graph HEAD")?;
                Head::Detached {
                    commit: parse_id(id.as_bytes())?,
                }
            }
            _ => return Err(symbolic.into_failure().into()),
        };
        Ok(PinnedHistory {
            location: location.clone(),
            head,
            refs,
            shallow,
        })
    }

    async fn graph_cli_walk(
        &self,
        location: &RepositoryLocation,
        walk: Walk,
        cancel: &CancellationToken,
    ) -> Result<Vec<Commit>, GitError> {
        let (status, commits, stderr) = process::run_with(
            &self.executable,
            location.command_directory(),
            &[OsStr::new("cat-file"), OsStr::new("--batch")],
            true,
            self.timeout,
            cancel,
            async move |stdin, stdout| {
                let mut stdin = stdin.ok_or(GitError::InvalidOutput("batch input pipe"))?;
                let mut stdout = BufReader::new(stdout);
                let mut walk = walk;
                let mut header = Vec::new();
                let mut raw = Vec::new();
                while let Some(id) = walk.pending.pop() {
                    let oid = id.as_str().as_bytes();
                    stdin.write_all(oid).await.map_err(ProcessError::Io)?;
                    stdin.write_all(b"\n").await.map_err(ProcessError::Io)?;
                    header.clear();
                    (&mut stdout)
                        .take(128)
                        .read_until(b'\n', &mut header)
                        .await
                        .map_err(ProcessError::Io)?;
                    let header = header
                        .strip_suffix(b"\n")
                        .ok_or(GitError::InvalidOutput("graph batch header"))?;
                    let fields: Vec<_> = header.split(|byte| *byte == b' ').collect();
                    let commit = match fields.as_slice() {
                        [actual, b"missing"] if *actual == oid => None,
                        [actual, b"commit", size] if *actual == oid => {
                            let size = std::str::from_utf8(size)
                                .ok()
                                .and_then(|size| size.parse::<usize>().ok())
                                .ok_or(GitError::InvalidOutput("graph commit size"))?;
                            if size > MAX_COMMIT_BYTES {
                                return Err(ProcessError::OutputLimit.into());
                            }
                            raw.resize(size, 0);
                            stdout
                                .read_exact(&mut raw)
                                .await
                                .map_err(ProcessError::Io)?;
                            if stdout.read_u8().await.map_err(ProcessError::Io)? != b'\n' {
                                return Err(GitError::InvalidOutput("graph commit terminator"));
                            }
                            Some(decode(&id, &raw, gix_id(&id)?.kind())?)
                        }
                        _ => return Err(GitError::InvalidOutput("graph batch object")),
                    };
                    walk.record(id, commit)?;
                }
                Ok::<_, GitError>(walk.commits)
            },
        )
        .await?;

        if !status.success() {
            return Err(ProcessError::Failed {
                status,
                stdout: Vec::new(),
                stderr,
            }
            .into());
        }
        if !stderr.is_empty() {
            return Err(GitError::InvalidOutput("graph batch diagnostics"));
        }
        Ok(commits)
    }
}

struct Walk {
    pending: Vec<ObjectId>,
    visited: HashSet<ObjectId>,
    tips: HashSet<ObjectId>,
    shallow: HashSet<ObjectId>,
    commits: Vec<Commit>,
    parent_links: usize,
    memory_bytes: usize,
    memory_limit: usize,
}

impl Walk {
    fn new(pins: &PinnedHistory, memory_limit: usize) -> Self {
        let mut tips: HashSet<_> = pins
            .refs
            .iter()
            .filter_map(|tip| tip.commit.clone())
            .collect();
        if let Head::Branch { commit, .. } | Head::Detached { commit } = &pins.head {
            tips.insert(commit.clone());
        }
        let mut pending: Vec<_> = tips.iter().cloned().collect();
        pending.sort_unstable();
        let shallow: HashSet<ObjectId> = pins.shallow.iter().cloned().collect();
        let id_bytes = pins
            .refs
            .iter()
            .find_map(|tip| tip.commit.as_ref().map(|id| id.as_str().len()))
            .or_else(|| match &pins.head {
                Head::Branch { commit, .. } | Head::Detached { commit } => {
                    Some(commit.as_str().len())
                }
                Head::Unborn { .. } => None,
            })
            .or_else(|| pins.shallow.first().map(|id| id.as_str().len()))
            .unwrap_or(40);
        let pending_cost = pending.len().saturating_mul(
            size_of::<ObjectId>()
                .saturating_add(id_bytes)
                .saturating_add(16),
        );
        let memory_bytes = history_memory_bytes(pins, &[])
            .saturating_add(object_set_memory_bytes(tips.len(), id_bytes).saturating_mul(2))
            .saturating_add(object_set_memory_bytes(shallow.len(), id_bytes))
            .saturating_add(pending_cost);
        Self {
            pending,
            visited: tips.clone(),
            tips,
            shallow,
            commits: Vec::new(),
            parent_links: 0,
            memory_bytes,
            memory_limit,
        }
    }

    fn record(&mut self, id: ObjectId, commit: Option<Commit>) -> Result<(), GitError> {
        let Some(commit) = commit else {
            if self.tips.contains(&id) {
                return Err(GitError::IncompleteHistory("a pinned graph tip is missing"));
            }
            return Ok(());
        };
        self.parent_links += commit.parents.len();
        if self.parent_links > MAX_PARENT_LINKS {
            return Err(ProcessError::OutputLimit.into());
        }
        let id_bytes = id.as_str().len();
        let new_parents = if self.shallow.contains(&id) {
            0
        } else {
            commit
                .parents
                .iter()
                .filter(|parent| !self.visited.contains(*parent))
                .count()
        };
        let parent_cost = object_set_memory_bytes(new_parents, id_bytes).saturating_add(
            new_parents.saturating_mul(
                size_of::<ObjectId>()
                    .saturating_add(id_bytes)
                    .saturating_add(16),
            ),
        );
        let next_memory = self
            .memory_bytes
            .saturating_add(commit_memory_bytes(&commit))
            .saturating_add(parent_cost);
        if next_memory > self.memory_limit {
            return Err(GitError::GraphMemoryLimit);
        }
        self.memory_bytes = next_memory;
        if !self.shallow.contains(&id) {
            for parent in &commit.parents {
                if self.visited.insert(parent.clone()) {
                    self.pending.push(parent.clone());
                }
            }
        }
        if self.visited.len() > MAX_OBJECTS {
            return Err(ProcessError::OutputLimit.into());
        }
        self.commits.push(commit);
        Ok(())
    }
}

fn read_gix(
    directory: &Path,
    mut walk: Walk,
    cancel: &CancellationToken,
) -> Result<Vec<Commit>, GitError> {
    let options = gix::open::Options::isolated().config_overrides(["core.useReplaceRefs=false"]);
    let repo = gix::open_opts(directory, options).map_err(object_read)?;
    while let Some(id) = walk.pending.pop() {
        if cancel.is_cancelled() {
            return Err(ProcessError::Cancelled.into());
        }
        let oid = gix_id(&id)?;
        let commit = repo
            .try_find_object(oid)
            .map_err(object_read)?
            .map(|object| {
                if object.kind != gix::objs::Kind::Commit {
                    return Err(GitError::InvalidOutput("graph commit type"));
                }
                decode(&id, &object.data, oid.kind())
            })
            .transpose()?;
        walk.record(id, commit)?;
    }
    Ok(walk.commits)
}

fn shallow_boundary(path: &Path) -> Result<Vec<ObjectId>, GitError> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(ProcessError::Io(error).into()),
    };
    let mut raw = Vec::new();
    file.take((MAX_COMMIT_BYTES + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(ProcessError::Io)?;
    if raw.len() > MAX_COMMIT_BYTES {
        return Err(ProcessError::OutputLimit.into());
    }
    let mut boundary: Vec<_> = byte_lines(&raw)?.map(parse_id).collect::<Result<_, _>>()?;
    boundary.sort_unstable();
    boundary.dedup();
    Ok(boundary)
}

fn byte_lines(raw: &[u8]) -> Result<impl Iterator<Item = &[u8]>, GitError> {
    if !raw.is_empty() && !raw.ends_with(b"\n") {
        return Err(GitError::InvalidOutput("graph line terminator"));
    }
    Ok(raw
        .split_inclusive(|byte| *byte == b'\n')
        .map(|line| &line[..line.len() - 1]))
}

fn decode(id: &ObjectId, raw: &[u8], kind: gix::hash::Kind) -> Result<Commit, GitError> {
    if raw.len() > MAX_COMMIT_BYTES {
        return Err(ProcessError::OutputLimit.into());
    }
    let object = gix::objs::CommitRef::from_bytes(raw, kind).map_err(object_read)?;
    let parents = object
        .parents()
        .map(|parent| parse_id(parent.to_string().as_bytes()))
        .collect::<Result<_, _>>()?;
    let time = object.time().map_err(object_read)?.seconds;
    let first_line = object
        .message
        .split(|byte| *byte == b'\n')
        .next()
        .unwrap_or_default();
    let author = object.author().map_err(object_read)?;
    Ok(Commit {
        id: id.clone(),
        parents,
        time,
        subject: preview(first_line),
        author: preview(author.name),
    })
}

fn preview(raw: &[u8]) -> String {
    String::from_utf8_lossy(&raw[..raw.len().min(256)])
        .trim_end()
        .to_owned()
}

fn gix_id(id: &ObjectId) -> Result<gix::ObjectId, GitError> {
    gix::ObjectId::from_hex(id.as_str().as_bytes()).map_err(object_read)
}

fn parse_id(bytes: &[u8]) -> Result<ObjectId, GitError> {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(ObjectId::from_hex)
        .ok_or(GitError::InvalidOutput("graph object ID"))
}

fn object_read(error: impl std::error::Error + Send + Sync + 'static) -> GitError {
    GitError::ObjectRead(Box::new(error))
}

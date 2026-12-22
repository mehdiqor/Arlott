use crate::{CancellationToken, Git, GitError, ProcessError, process, snapshot};
use arlott_application::{
    git::{Head, ObjectId, RepositoryLocation},
    graph::{Commit, PinnedHistory, RefTip},
};
use std::{
    collections::HashSet,
    ffi::OsStr,
    io::{self, Read},
    path::Path,
};

const MAX_OBJECTS: usize = 2_000_000;
const MAX_COMMIT_BYTES: usize = 32 * 1024 * 1024;
const MAX_PARENT_LINKS: usize = 8_000_000;

impl Git {
    pub async fn graph_history(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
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
        let mut walk = Walk::new(&pins);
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
            b"reftable\n" => tokio::time::timeout(self.timeout, async {
                while let Some(id) = walk.pending.pop() {
                    let commit = self
                        .graph_cli_commit(location.command_directory(), &id, cancel)
                        .await?;
                    walk.record(id, commit)?;
                }
                Ok::<_, GitError>(walk.commits)
            })
            .await
            .map_err(|_| ProcessError::TimedOut)??,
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

    async fn graph_cli_commit(
        &self,
        cwd: &Path,
        id: &ObjectId,
        cancel: &CancellationToken,
    ) -> Result<Option<Commit>, GitError> {
        let input = format!("{}\n", id.as_str());
        let result = process::run(
            &self.executable,
            cwd,
            &[OsStr::new("cat-file"), OsStr::new("--batch")],
            Some(input.as_bytes()),
            self.timeout,
            cancel,
        )
        .await?;
        if result.status.success() && !result.stderr.is_empty() {
            return Err(GitError::InvalidOutput("graph batch diagnostics"));
        }
        let output = result.checked()?;
        let (header, body) = output
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|end| (&output[..end], &output[end + 1..]))
            .ok_or(GitError::InvalidOutput("graph batch header"))?;
        let fields: Vec<_> = header.split(|byte| *byte == b' ').collect();
        match fields.as_slice() {
            [actual, b"missing"] if *actual == id.as_str().as_bytes() && body.is_empty() => {
                Ok(None)
            }
            [actual, b"commit", size] if *actual == id.as_str().as_bytes() => {
                let raw = body
                    .strip_suffix(b"\n")
                    .ok_or(GitError::InvalidOutput("graph commit terminator"))?;
                if std::str::from_utf8(size)
                    .ok()
                    .and_then(|size| size.parse::<usize>().ok())
                    != Some(raw.len())
                {
                    return Err(GitError::InvalidOutput("graph commit size"));
                }
                let oid = gix_id(id)?;
                Ok(Some(decode(id, raw, oid.kind())?))
            }
            _ => Err(GitError::InvalidOutput("graph batch object")),
        }
    }
}

struct Walk {
    pending: Vec<ObjectId>,
    visited: HashSet<ObjectId>,
    tips: HashSet<ObjectId>,
    shallow: HashSet<ObjectId>,
    commits: Vec<Commit>,
    parent_links: usize,
}

impl Walk {
    fn new(pins: &PinnedHistory) -> Self {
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
        Self {
            pending,
            visited: tips.clone(),
            tips,
            shallow: pins.shallow.iter().cloned().collect(),
            commits: Vec::new(),
            parent_links: 0,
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
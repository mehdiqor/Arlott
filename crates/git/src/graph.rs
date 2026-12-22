use crate::{CancellationToken, Git, GitError, ProcessError, process, snapshot};
use arlott_application::{
    git::{Head, ObjectId, RepositoryLocation},
    graph::{Commit, History, HistorySource, RefTip, ReplacementPolicy},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    ffi::OsStr,
    io,
    path::Path,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const MAX_COMMIT_BYTES: usize = 32 * 1024 * 1024;
const MAX_SUBJECT_BYTES: usize = 240;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Backend {
    Files,
    Reftable,
}

impl Git {
    /// Read the history reachable from commit-valued local refs and the selected HEAD.
    /// Ref movement and history-boundary changes invalidate the in-flight observation.
    pub async fn graph_history(
        &self,
        directory: &Path,
        cancel: &CancellationToken,
    ) -> Result<History, GitError> {
        let location = self.discover(directory, cancel).await?;
        let (source, backend) = self.graph_source(&location, cancel).await?;
        let walk = Walk::new(&source);
        let walk = match backend {
            Backend::Files => {
                let git_dir = location.git_dir.clone();
                let worker_cancel = cancel.child_token();
                let _stop_worker = worker_cancel.clone().drop_guard();
                let worker =
                    tokio::task::spawn_blocking(move || read_files(&git_dir, walk, &worker_cancel));
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Err(ProcessError::Cancelled.into()),
                    () = tokio::time::sleep(self.timeout) => return Err(ProcessError::TimedOut.into()),
                    result = worker => result.map_err(object_error)??,
                }
            }
            Backend::Reftable => self.read_reftable(&location, walk, cancel).await?,
        };
        let (after, after_backend) = self.graph_source(&location, cancel).await?;
        if self.discover(directory, cancel).await? != location
            || after != source
            || after_backend != backend
        {
            return Err(GitError::Changed);
        }

        Ok(History {
            source,
            commits: walk.commits,
            missing_parents: walk.missing,
        })
    }

    async fn graph_source(
        &self,
        location: &RepositoryLocation,
        cancel: &CancellationToken,
    ) -> Result<(HistorySource, Backend), GitError> {
        match std::fs::symlink_metadata(location.common_dir.join("info/grafts")) {
            Ok(_) => {
                return Err(GitError::IncompleteHistory(
                    "legacy grafts can change history",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(ProcessError::Io(error).into()),
        }
        let cwd = location.command_directory();
        let (head, storage, shallow_path, refs) = tokio::try_join!(
            self.cli_head(cwd, cancel),
            self.checked(cwd, &["rev-parse", "--show-ref-format"], cancel),
            self.checked(
                cwd,
                &[
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-path",
                    "shallow"
                ],
                cancel
            ),
            async {
                self.command(
                    cwd,
                    &[
                        "for-each-ref",
                        "--format=%(refname)%00%(objectname)%00%(objecttype)%00%(*objectname)%00%(*objecttype)",
                    ],
                    cancel,
                )
                .await
                .map_err(GitError::from)
            },
        )?;
        let backend = match storage.as_slice() {
            b"files\n" | b"--show-ref-format\n" => Backend::Files,
            b"reftable\n" => Backend::Reftable,
            _ => return Err(GitError::InvalidOutput("reference storage format")),
        };
        if refs.status.success() && !refs.stderr.is_empty() {
            return Err(GitError::InvalidOutput("reference enumeration warning"));
        }
        let refs = refs.checked()?;
        let text = std::str::from_utf8(&refs).map_err(|_| GitError::InvalidOutput("ref tips"))?;
        let mut tips = BTreeMap::new();
        for row in text.lines() {
            let fields: Vec<_> = row.split('\0').collect();
            let [name, id, kind, peeled, peeled_kind] = fields.as_slice() else {
                return Err(GitError::InvalidOutput("ref tip"));
            };
            if name.starts_with("refs/replace/") {
                continue;
            }
            // A nested annotated tag needs recursive peeling. Pin the tag object itself.
            let object = parse_id(id)?;
            let commit = match (*kind, *peeled_kind) {
                ("commit", _) => object.clone(),
                ("tag", "commit") => parse_id(peeled)?,
                ("tag", "tag") => {
                    let spec = format!("{}^{{}}", object.as_str());
                    let raw = self
                        .checked(cwd, &["cat-file", "-t", &spec], cancel)
                        .await?;
                    if raw != b"commit\n" {
                        continue;
                    }
                    let raw = self
                        .checked(cwd, &["rev-parse", "--verify", &spec], cancel)
                        .await?;
                    parse_id(&snapshot::text_line(&raw, "peeled ref")?)?
                }
                _ => continue,
            };
            tips.insert((*name).to_owned(), RefTip { object, commit });
        }
        let shallow = match std::fs::read_to_string(snapshot::path_line(&shallow_path)?) {
            Ok(text) => text.lines().map(parse_id).collect::<Result<_, _>>()?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeSet::new(),
            Err(error) => return Err(ProcessError::Io(error).into()),
        };
        Ok((
            HistorySource {
                location: location.clone(),
                head,
                tips,
                shallow,
                replacements: ReplacementPolicy::Ignore,
            },
            backend,
        ))
    }

    async fn read_reftable(
        &self,
        location: &RepositoryLocation,
        walk: Walk,
        cancel: &CancellationToken,
    ) -> Result<Walk, GitError> {
        let (status, walk, stderr) = process::run_with(
            &self.executable,
            location.command_directory(),
            &[OsStr::new("cat-file"), OsStr::new("--batch")],
            &[],
            self.timeout,
            cancel,
            async move |stdin, stdout| {
                let mut stdin = stdin.ok_or(GitError::InvalidOutput("batch input pipe"))?;
                let mut stdout = BufReader::new(stdout);
                let mut walk = walk;
                let mut header = String::new();
                let mut raw = Vec::new();
                while let Some(id) = walk.pending.pop() {
                    let oid = id.as_str();
                    stdin
                        .write_all(oid.as_bytes())
                        .await
                        .map_err(ProcessError::Io)?;
                    stdin.write_all(b"\n").await.map_err(ProcessError::Io)?;
                    header.clear();
                    (&mut stdout)
                        .take(128)
                        .read_line(&mut header)
                        .await
                        .map_err(ProcessError::Io)?;
                    let fields: Vec<_> = header
                        .strip_suffix('\n')
                        .ok_or(GitError::InvalidOutput("batch response header"))?
                        .split(' ')
                        .collect();
                    match fields.as_slice() {
                        [name, "missing"] if *name == oid => walk.record_missing(id)?,
                        [name, "commit", size] if *name == oid => {
                            let size: usize = size
                                .parse()
                                .map_err(|_| GitError::InvalidOutput("batch object size"))?;
                            if size > MAX_COMMIT_BYTES {
                                return Err(ProcessError::OutputLimit.into());
                            }
                            raw.resize(size, 0);
                            stdout
                                .read_exact(&mut raw)
                                .await
                                .map_err(ProcessError::Io)?;
                            if stdout.read_u8().await.map_err(ProcessError::Io)? != b'\n' {
                                return Err(GitError::InvalidOutput("batch object terminator"));
                            }
                            walk.record(decode(id, &raw)?);
                        }
                        _ => return Err(GitError::InvalidOutput("batch commit response")),
                    }
                }
                Ok::<_, GitError>(walk)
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
            return Err(GitError::InvalidOutput("batch object warning"));
        }
        Ok(walk)
    }
}

struct Walk {
    pending: Vec<ObjectId>,
    seen: HashSet<ObjectId>,
    roots: BTreeSet<ObjectId>,
    shallow: BTreeSet<ObjectId>,
    missing: BTreeSet<ObjectId>,
    commits: Vec<Commit>,
}

impl Walk {
    fn new(source: &HistorySource) -> Self {
        let mut roots: BTreeSet<_> = source.tips.values().map(|tip| tip.commit.clone()).collect();
        if let Head::Branch { commit, .. } | Head::Detached { commit } = &source.head {
            roots.insert(commit.clone());
        }
        Self {
            pending: roots.iter().rev().cloned().collect(),
            seen: roots.iter().cloned().collect(),
            roots,
            shallow: source.shallow.clone(),
            missing: BTreeSet::new(),
            commits: Vec::new(),
        }
    }

    fn record(&mut self, commit: Commit) {
        if !self.shallow.contains(&commit.id) {
            for parent in commit.parents.iter().rev() {
                if self.seen.insert(parent.clone()) {
                    self.pending.push(parent.clone());
                }
            }
        }
        self.commits.push(commit);
    }

    fn record_missing(&mut self, id: ObjectId) -> Result<(), GitError> {
        if self.roots.contains(&id) || self.shallow.contains(&id) {
            return Err(GitError::IncompleteHistory(
                "a pinned tip or shallow boundary is missing",
            ));
        }
        self.missing.insert(id);
        Ok(())
    }
}

fn read_files(
    directory: &Path,
    mut walk: Walk,
    cancel: &CancellationToken,
) -> Result<Walk, GitError> {
    let options = gix::open::Options::default().config_overrides([
        "core.useReplaceRefs=false",
        "gitoxide.objects.allocLimit=32m",
    ]);
    let mut repo = gix::open_opts(directory, options).map_err(object_error)?;
    repo.object_cache_size_if_unset(4 * 1024 * 1024);
    while let Some(id) = walk.pending.pop() {
        if cancel.is_cancelled() {
            return Err(ProcessError::Cancelled.into());
        }
        let oid = gix_id(&id)?;
        match repo.try_find_object(oid).map_err(object_error)? {
            Some(object) if object.kind == gix::object::Kind::Commit => {
                walk.record(decode(id, &object.data)?);
            }
            Some(_) => return Err(GitError::InvalidOutput("graph commit object type")),
            None => walk.record_missing(id)?,
        }
    }
    Ok(walk)
}

fn decode(id: ObjectId, raw: &[u8]) -> Result<Commit, GitError> {
    if raw.len() > MAX_COMMIT_BYTES {
        return Err(ProcessError::OutputLimit.into());
    }
    let raw = gix::objs::CommitRef::from_bytes(raw, gix_id(&id)?.kind()).map_err(object_error)?;
    let time = raw
        .committer()
        .map_err(object_error)?
        .time()
        .map_err(object_error)?
        .seconds;
    let subject = raw
        .message
        .split(|byte| matches!(byte, b'\r' | b'\n'))
        .next()
        .unwrap_or_default();
    let subject =
        String::from_utf8_lossy(&subject[..subject.len().min(MAX_SUBJECT_BYTES)]).into_owned();
    let parents = raw
        .parents()
        .map(|id| parse_id(&id.to_string()))
        .collect::<Result<_, _>>()?;
    Ok(Commit {
        id,
        time,
        subject,
        parents,
    })
}

fn parse_id(text: &str) -> Result<ObjectId, GitError> {
    ObjectId::from_hex(text).ok_or(GitError::InvalidOutput("graph object ID"))
}

fn gix_id(id: &ObjectId) -> Result<gix::ObjectId, GitError> {
    gix::ObjectId::from_hex(id.as_str().as_bytes()).map_err(object_error)
}

fn object_error(error: impl std::error::Error + Send + Sync + 'static) -> GitError {
    GitError::ObjectRead(Box::new(error))
}
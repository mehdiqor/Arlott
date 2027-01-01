use crate::graph::{GraphMemory, GraphSlot};
use arlott_application::git::{Head, ReadError, RepositoryLocation, RepositorySnapshot};
use arlott_application::inspection::{self, InspectionError};
use arlott_git::{CancellationToken, Git};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "code", rename_all = "camelCase")]
pub(crate) enum BridgeError {
    StaleHandle,
    OutsideRepository,
    DependencyUnavailable,
    ChangedRepository,
    Cancelled,
    ReadFailed,
    WindowFailed,
    StaleGraph,
    InvalidGraphQuery,
    GraphLimit,
    GraphMemory,
    GraphTimeout,
    PlanChanged,
    StaleDiff,
    Conflict,
    StateUnavailable,
    Unavailable,
    InvalidInput,
    ConfirmationRequired,
    UnresolvedConflicts,
    DirtyWorktree,
    Busy,
    BinaryDiff,
    LargeDiff,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RepositoryView {
    pub(crate) handle: String,
    name: String,
    worktree: Option<String>,
    git_directory: String,
    head: HeadView,
    index_entries: usize,
    unmerged_entries: usize,
    worktrees: Vec<WorktreeView>,
    remotes: Vec<String>,
    upstream: Option<String>,
    shallow: bool,
}

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum HeadView {
    Branch { name: String, commit: String },
    Detached { commit: String },
    Unborn { name: String },
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeView {
    path: String,
    branch: Option<String>,
    active: bool,
    locked: bool,
    prunable: bool,
}

impl RepositoryView {
    pub(crate) fn title(&self) -> String {
        format!("{} | Arlott", self.name)
    }

    fn from_snapshot(handle: String, snapshot: RepositorySnapshot) -> Self {
        let directory = snapshot.location.command_directory();
        let name = directory.file_name().map_or_else(
            || directory.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        let head = match snapshot.head {
            Head::Branch { name, commit } => HeadView::Branch {
                name,
                commit: commit.as_str().into(),
            },
            Head::Detached { commit } => HeadView::Detached {
                commit: commit.as_str().into(),
            },
            Head::Unborn { name } => HeadView::Unborn { name },
        };
        let worktrees = snapshot
            .worktrees
            .into_iter()
            .map(|worktree| WorktreeView {
                active: snapshot.location.worktree.as_ref() == Some(&worktree.path),
                path: worktree.path.display().to_string(),
                branch: worktree.branch,
                locked: worktree.locked,
                prunable: worktree.prunable,
            })
            .collect();
        Self {
            handle,
            name,
            worktree: snapshot
                .location
                .worktree
                .as_ref()
                .map(|path| path.display().to_string()),
            git_directory: snapshot.location.git_dir.display().to_string(),
            head,
            index_entries: snapshot.index.len(),
            unmerged_entries: snapshot
                .index
                .iter()
                .filter(|entry| entry.stage > 0)
                .count(),
            worktrees,
            remotes: snapshot.remotes,
            upstream: snapshot.upstream,
            shallow: snapshot.shallow,
        }
    }
}

pub(crate) struct Repositories {
    state: Mutex<State>,
    graph_memory: Arc<GraphMemory>,
}

impl Default for Repositories {
    fn default() -> Self {
        Self {
            state: Mutex::new(State::default()),
            graph_memory: GraphMemory::shared(),
        }
    }
}

#[derive(Default)]
struct State {
    generation: u64,
    windows: BTreeMap<String, Window>,
}

#[derive(Default)]
struct Window {
    binding: Option<Binding>,
    selection: Option<Selection>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UndoRecord {
    pub(crate) branch: Option<String>,
    pub(crate) before: String,
    pub(crate) after: String,
    pub(crate) label: String,
}

#[derive(Default)]
pub(crate) struct UndoHistory {
    pub(crate) undo: Vec<UndoRecord>,
    pub(crate) redo: Vec<UndoRecord>,
}

#[derive(Clone)]
pub(crate) struct Binding {
    handle: String,
    pub(crate) location: RepositoryLocation,
    pub(crate) cancellation: CancellationToken,
    pub(crate) graph: Arc<Mutex<GraphSlot>>,
    pub(crate) history: Arc<Mutex<UndoHistory>>,
}

#[derive(Clone)]
pub(crate) struct Selection {
    generation: u64,
    cancellation: CancellationToken,
}

impl Repositories {
    pub(crate) fn register(&self, window: &str) -> Result<(), BridgeError> {
        let mut state = self.lock()?;
        if state.windows.contains_key(window) {
            return Err(BridgeError::WindowFailed);
        }
        state.windows.insert(window.into(), Window::default());
        Ok(())
    }

    pub(crate) fn register_new(&self) -> Result<String, BridgeError> {
        let mut state = self.lock()?;
        let label = format!("repo-{}", state.next()?);
        state.windows.insert(label.clone(), Window::default());
        Ok(label)
    }

    pub(crate) fn close(&self, label: &str) {
        let Ok(mut state) = self.lock() else { return };
        if let Some(window) = state.windows.remove(label) {
            if let Some(binding) = window.binding {
                binding.cancellation.cancel();
            }
            if let Some(selection) = window.selection {
                selection.cancellation.cancel();
            }
        }
    }

    pub(crate) fn select(&self, label: &str) -> Result<Selection, BridgeError> {
        let mut state = self.lock()?;
        let generation = state.next()?;
        let window = state
            .windows
            .get_mut(label)
            .ok_or(BridgeError::StaleHandle)?;
        let selection = Selection {
            generation,
            cancellation: CancellationToken::new(),
        };
        if let Some(previous) = window.selection.replace(selection.clone()) {
            previous.cancellation.cancel();
        }
        Ok(selection)
    }

    pub(crate) async fn bind(
        &self,
        label: &str,
        selection: Selection,
        path: PathBuf,
    ) -> Result<RepositoryView, BridgeError> {
        if selection.cancellation.is_cancelled() {
            return Err(BridgeError::StaleHandle);
        }
        let snapshot = read(&path, &selection.cancellation).await;
        self.publish(label, selection, snapshot)
    }

    fn publish(
        &self,
        label: &str,
        selection: Selection,
        snapshot: Result<RepositorySnapshot, BridgeError>,
    ) -> Result<RepositoryView, BridgeError> {
        let mut state = self.lock()?;
        let window = state
            .windows
            .get_mut(label)
            .ok_or(BridgeError::StaleHandle)?;
        if window
            .selection
            .as_ref()
            .is_none_or(|pending| pending.generation != selection.generation)
        {
            return Err(BridgeError::StaleHandle);
        }
        window.selection = None;
        let snapshot = snapshot?;
        let handle = selection.generation.to_string();
        let binding = Binding {
            handle: handle.clone(),
            location: snapshot.location.clone(),
            cancellation: CancellationToken::new(),
            graph: Arc::new(Mutex::new(GraphSlot::new(Arc::clone(&self.graph_memory)))),
            history: Arc::default(),
        };
        if let Some(previous) = window.binding.replace(binding) {
            previous.cancellation.cancel();
        }
        Ok(RepositoryView::from_snapshot(handle, snapshot))
    }

    pub(crate) async fn switch_worktree(
        &self,
        label: &str,
        handle: &str,
        path: PathBuf,
    ) -> Result<RepositoryView, BridgeError> {
        let binding = self.binding(label, handle)?;
        let selection = self.select(label)?;
        let current = read(
            binding.location.command_directory(),
            &selection.cancellation,
        )
        .await?;
        if current.location != binding.location
            || !current
                .worktrees
                .iter()
                .any(|entry| entry.path == path && !entry.prunable)
        {
            return Err(BridgeError::ChangedRepository);
        }
        let target = read(&path, &selection.cancellation).await?;
        if target.location.common_dir != binding.location.common_dir
            || target.location.worktree.as_ref() != Some(&path)
        {
            return Err(BridgeError::ChangedRepository);
        }
        self.binding(label, handle)?;
        self.publish(label, selection, Ok(target))
    }

    #[cfg(test)]
    pub(crate) async fn bind_path(
        &self,
        label: &str,
        path: PathBuf,
    ) -> Result<RepositoryView, BridgeError> {
        self.bind(label, self.select(label)?, path).await
    }

    pub(crate) async fn refresh(
        &self,
        label: &str,
        handle: &str,
    ) -> Result<RepositoryView, BridgeError> {
        let binding = self.binding(label, handle)?;
        let observed = read(binding.location.command_directory(), &binding.cancellation).await;
        self.binding(label, handle)?;
        let snapshot = observed?;
        if snapshot.location != binding.location {
            return Err(BridgeError::ChangedRepository);
        }
        Ok(RepositoryView::from_snapshot(handle.into(), snapshot))
    }

    pub(crate) fn binding(&self, label: &str, handle: &str) -> Result<Binding, BridgeError> {
        self.lock()?
            .windows
            .get(label)
            .and_then(|window| window.binding.as_ref())
            .filter(|binding| binding.handle == handle)
            .cloned()
            .ok_or(BridgeError::StaleHandle)
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>, BridgeError> {
        self.state.lock().map_err(|_| BridgeError::ReadFailed)
    }
}

impl State {
    fn next(&mut self) -> Result<u64, BridgeError> {
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(BridgeError::WindowFailed)?;
        Ok(self.generation)
    }
}

async fn read(
    path: &Path,
    cancellation: &CancellationToken,
) -> Result<RepositorySnapshot, BridgeError> {
    let git = Git::default();
    inspection::status(&git.reader(cancellation), path)
        .await
        .map_err(|error| match error {
            InspectionError::Git(ReadError::OutsideRepository) => BridgeError::OutsideRepository,
            InspectionError::Git(ReadError::DependencyUnavailable) => {
                BridgeError::DependencyUnavailable
            }
            InspectionError::Git(ReadError::Changed) => BridgeError::ChangedRepository,
            InspectionError::Git(ReadError::Cancelled) => BridgeError::Cancelled,
            _ => BridgeError::ReadFailed,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    struct Fixture {
        path: tempfile::TempDir,
    }

    impl Fixture {
        fn new(branch: &str) -> Self {
            let path = tempfile::tempdir().expect("disposable Git checkout");
            let git = |arguments: &[&str]| {
                let result = Command::new("git")
                    .current_dir(path.path())
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .env("GIT_CONFIG_GLOBAL", path.path().join("global-fixture"))
                    .args([
                        "-c",
                        "user.name=Fixture",
                        "-c",
                        "user.email=fixture@example.invalid",
                        "-c",
                        "commit.gpgSign=false",
                    ])
                    .args(arguments)
                    .output()
                    .expect("run fixture Git command");
                assert!(
                    result.status.success(),
                    "{}",
                    String::from_utf8_lossy(&result.stderr)
                );
            };
            git(&["init", "--initial-branch", branch, "--template="]);
            git(&["commit", "--allow-empty", "-m", "fixture: initial"]);
            Self { path }
        }
    }

    #[tokio::test]
    async fn binds_two_window_scopes_to_independent_disposable_repositories() {
        let left = Fixture::new("alpha");
        let right = Fixture::new("beta");
        let registry = Repositories::default();
        registry.register("main").expect("open first window");
        let second = registry.register_new().expect("open second window");
        let first_selection = registry.select("main").expect("select first repo");
        let second_selection = registry.select(&second).expect("select second repo");
        let (first, second_binding) = tokio::join!(
            registry.bind("main", first_selection, left.path.path().into()),
            registry.bind(&second, second_selection, right.path.path().into()),
        );
        let first = first.expect("first binding");
        let second_binding = second_binding.expect("second binding");
        assert!(matches!(first.head, HeadView::Branch { name, .. } if name == "alpha"));
        assert!(matches!(second_binding.head, HeadView::Branch { name, .. } if name == "beta"));
        assert_ne!(first.git_directory, second_binding.git_directory);
        assert!(matches!(
            registry.refresh("main", &second_binding.handle).await,
            Err(BridgeError::StaleHandle)
        ));
        assert!(matches!(
            registry.refresh(&second, &first.handle).await,
            Err(BridgeError::StaleHandle)
        ));
        let refreshed = registry
            .refresh(&second, &second_binding.handle)
            .await
            .expect("second remains scoped");
        assert!(matches!(refreshed.head, HeadView::Branch { name, .. } if name == "beta"));
    }

    #[tokio::test]
    async fn rejects_replaced_closed_and_superseded_window_handles() {
        let left = Fixture::new("old");
        let right = Fixture::new("new");
        let registry = Repositories::default();
        registry.register("main").expect("register workspace");
        let old_selection = registry.select("main").expect("first selection");
        let old = registry
            .bind("main", old_selection, left.path.path().into())
            .await
            .expect("bind old");
        let superseded = registry.select("main").expect("superseded selection");
        let recent = registry.select("main").expect("latest selection");
        assert!(matches!(
            registry
                .bind("main", superseded, left.path.path().into())
                .await,
            Err(BridgeError::StaleHandle)
        ));
        let current = registry
            .bind("main", recent, right.path.path().into())
            .await
            .expect("bind latest");
        assert!(matches!(
            registry.refresh("main", &old.handle).await,
            Err(BridgeError::StaleHandle)
        ));

        let closing = registry.select("main").expect("queued selection");
        registry.close("main");
        registry.register("main").expect("reuse the window label");
        assert!(matches!(
            registry
                .bind("main", closing, right.path.path().into())
                .await,
            Err(BridgeError::StaleHandle)
        ));
        assert!(matches!(
            registry.refresh("main", &current.handle).await,
            Err(BridgeError::StaleHandle)
        ));
    }
}

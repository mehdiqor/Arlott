use crate::repositories::{BridgeError, Repositories};
use arlott_application::{
    git::ObjectId,
    graph::{Commit, Continuation, EdgeKind, GraphIndex, Lane, LocateError, Page, PinnedHistory},
};
use arlott_git::{CancellationToken, Git, GitError, ProcessError};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};
use tauri::{State, WebviewWindow};

const PAGE_ROWS: usize = 80;
const WIRE_BUDGET: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct GraphSlot {
    request: u32,
    cancellation: Option<CancellationToken>,
    index: Option<Arc<GraphIndex>>,
}

impl GraphSlot {
    fn cancel(&mut self, request: u32) {
        if request >= self.request {
            self.request = request;
            if let Some(token) = self.cancellation.take() {
                token.cancel();
            }
            self.index = None;
        }
    }

    fn begin(
        &mut self,
        request: u32,
        parent: &CancellationToken,
    ) -> Result<CancellationToken, BridgeError> {
        if request <= self.request || parent.is_cancelled() {
            return Err(BridgeError::StaleGraph);
        }
        self.cancel(request);
        let token = parent.child_token();
        self.cancellation = Some(token.clone());
        Ok(token)
    }

    fn publish(&mut self, request: u32, index: GraphIndex) -> Result<OpenedGraph, BridgeError> {
        if request != self.request
            || self
                .cancellation
                .as_ref()
                .is_none_or(CancellationToken::is_cancelled)
        {
            return Err(BridgeError::StaleGraph);
        }
        let refs: Vec<_> = index
            .pins()
            .refs
            .iter()
            .filter_map(|tip| {
                Some(RefView {
                    key: ref_key(&tip.name),
                    name: String::from_utf8_lossy(&tip.name).into_owned(),
                    id: tip.commit.as_ref()?.as_str().into(),
                })
            })
            .collect();
        if refs
            .iter()
            .map(|tip| text_cost(&tip.name) + tip.key.len() + 112)
            .sum::<usize>()
            > WIRE_BUDGET
        {
            return Err(BridgeError::GraphLimit);
        }
        let result = OpenedGraph {
            snapshot: index.snapshot_id().to_string(),
            total: index.len(),
            partial: index.is_partial(),
            refs,
            page: PageView::from_page(
                index
                    .page(None, PAGE_ROWS)
                    .map_err(|_| BridgeError::GraphLimit)?,
                0,
            )?,
        };
        self.index = Some(Arc::new(index));
        Ok(result)
    }

    fn read(&self, snapshot: &str) -> Result<(Arc<GraphIndex>, CancellationToken), BridgeError> {
        let index = self
            .index
            .as_ref()
            .filter(|index| index.snapshot_id().to_string() == snapshot)
            .ok_or(BridgeError::StaleGraph)?;
        let token = self
            .cancellation
            .as_ref()
            .filter(|token| !token.is_cancelled())
            .ok_or(BridgeError::StaleGraph)?;
        Ok((index.clone(), token.clone()))
    }
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphFilter {
    query: String,
    author: String,
    path: String,
    since: Option<i64>,
    until: Option<i64>,
    tip: Option<String>,
}

impl GraphFilter {
    fn validate(&self) -> Result<(), BridgeError> {
        if self.query.len() > 512
            || self.author.len() > 256
            || self.path.len() > 4096
            || self.tip.as_ref().is_some_and(|key| key.len() > 8192)
            || self.path.starts_with('/')
            || self.path.contains(['\\', ':', '\0'])
            || self.path.split('/').any(|part| part == "..")
            || self
                .since
                .zip(self.until)
                .is_some_and(|(since, until)| since >= until)
        {
            return Err(BridgeError::InvalidGraphQuery);
        }
        Ok(())
    }

    fn active(&self) -> bool {
        !self.query.is_empty()
            || !self.author.is_empty()
            || !self.path.is_empty()
            || self.since.is_some()
            || self.until.is_some()
            || self.tip.is_some()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpenedGraph {
    snapshot: String,
    total: usize,
    partial: bool,
    refs: Vec<RefView>,
    page: PageView,
}

#[derive(Serialize)]
struct RefView {
    key: String,
    name: String,
    id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageView {
    snapshot: String,
    request: u32,
    start: usize,
    next: Option<usize>,
    incoming: Vec<LaneView>,
    outgoing: Vec<LaneView>,
    rows: Vec<RowView>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct LaneView {
    column: usize,
    color: usize,
}

impl From<Lane> for LaneView {
    fn from(lane: Lane) -> Self {
        Self {
            column: lane.column,
            color: lane.color_key,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RowView {
    id: String,
    subject: String,
    author: String,
    time: i64,
    labels: Vec<String>,
    lane: LaneView,
    through: Vec<LaneView>,
    parents: Vec<ParentView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ParentView {
    id: String,
    kind: &'static str,
    lane: Option<LaneView>,
}

fn ref_key(name: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut key = String::with_capacity(name.len() * 2);
    for &byte in name {
        key.push(char::from(HEX[usize::from(byte >> 4)]));
        key.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    key
}

fn text_cost(text: &str) -> usize {
    text.len().saturating_mul(6)
}

fn lanes(frontier: &[Continuation]) -> Vec<LaneView> {
    frontier.iter().map(|edge| edge.lane.into()).collect()
}

impl PageView {
    fn from_page(page: Page<'_>, request: u32) -> Result<Self, BridgeError> {
        let mut cost = 256 + 64 * (page.incoming.len() + page.outgoing.len());
        for row in page.rows {
            cost = cost.saturating_add(
                320 + text_cost(&row.commit.subject)
                    + text_cost(&row.commit.author)
                    + row
                        .labels
                        .iter()
                        .map(|label| 8 + label.len().saturating_mul(12))
                        .sum::<usize>()
                    + 64 * row.through.len()
                    + 192 * row.parents.len(),
            );
            if cost > WIRE_BUDGET {
                return Err(BridgeError::GraphLimit);
            }
        }
        if cost > WIRE_BUDGET {
            return Err(BridgeError::GraphLimit);
        }
        Ok(Self {
            snapshot: page.snapshot.to_string(),
            request,
            start: page.start,
            next: page.next.map(|cursor| cursor.row()),
            incoming: lanes(&page.incoming),
            outgoing: lanes(&page.outgoing),
            rows: page
                .rows
                .iter()
                .map(|row| RowView {
                    id: row.commit.id.as_str().into(),
                    subject: row.commit.subject.clone(),
                    author: row.commit.author.clone(),
                    time: row.commit.time,
                    labels: row
                        .labels
                        .iter()
                        .map(|label| String::from_utf8_lossy(label).into_owned())
                        .collect(),
                    lane: row.lane.into(),
                    through: lanes(&row.through),
                    parents: row
                        .commit
                        .parents
                        .iter()
                        .zip(&row.parents)
                        .map(|(id, edge)| ParentView {
                            id: id.as_str().into(),
                            kind: match edge.kind {
                                EdgeKind::Parent => "parent",
                                EdgeKind::Shallow => "shallow",
                                EdgeKind::Missing => "missing",
                                EdgeKind::Filtered => "filtered",
                            },
                            lane: edge.destination.map(|next| next.lane.into()),
                        })
                        .collect(),
                })
                .collect(),
        })
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Anchor {
    Found { row: usize },
    Filtered,
    Absent,
}

#[derive(Serialize)]
pub(crate) struct CommitView {
    message: Option<String>,
    paths: Option<Vec<String>>,
}

fn pinned_id(index: &GraphIndex, id: &str) -> Result<ObjectId, BridgeError> {
    let id = ObjectId::from_hex(id).ok_or(BridgeError::InvalidGraphQuery)?;
    if index.locate(&id) == Err(LocateError::OutsideHistory) {
        return Err(BridgeError::InvalidGraphQuery);
    }
    Ok(id)
}

fn git_error(error: GitError) -> BridgeError {
    match error {
        GitError::Changed => BridgeError::ChangedRepository,
        GitError::Process(ProcessError::Cancelled) => BridgeError::Cancelled,
        GitError::Process(ProcessError::OutputLimit) => BridgeError::GraphLimit,
        GitError::Process(ProcessError::Spawn(_)) => BridgeError::DependencyUnavailable,
        GitError::Process(ProcessError::TimedOut) => BridgeError::GraphTimeout,
        _ => BridgeError::ReadFailed,
    }
}

fn select_commits(
    pins: &PinnedHistory,
    commits: &[Commit],
    filter: &GraphFilter,
    tip: Option<&ObjectId>,
    paths: Option<&HashSet<ObjectId>>,
    cancel: &CancellationToken,
) -> Result<HashSet<ObjectId>, BridgeError> {
    let reachable = if let Some(tip) = tip {
        let parents: HashMap<_, _> = commits
            .iter()
            .map(|commit| (&commit.id, &commit.parents))
            .collect();
        let shallow: HashSet<_> = pins.shallow.iter().collect();
        let mut pending = vec![tip];
        let mut seen = HashSet::new();
        while let Some(id) = pending.pop() {
            if cancel.is_cancelled() {
                return Err(BridgeError::Cancelled);
            }
            if seen.insert(id)
                && !shallow.contains(id)
                && let Some(next) = parents.get(id)
            {
                pending.extend(next.iter());
            }
        }
        Some(seen)
    } else {
        None
    };
    let query = filter.query.to_lowercase();
    let author = filter.author.to_lowercase();
    let mut selected = HashSet::new();
    for commit in commits {
        if cancel.is_cancelled() {
            return Err(BridgeError::Cancelled);
        }
        if reachable
            .as_ref()
            .is_none_or(|ids| ids.contains(&commit.id))
            && paths.is_none_or(|ids| ids.contains(&commit.id))
            && filter.since.is_none_or(|since| commit.time >= since)
            && filter.until.is_none_or(|until| commit.time < until)
            && (author.is_empty() || commit.author.to_lowercase().contains(&author))
            && (query.is_empty()
                || commit.id.as_str().starts_with(&query)
                || commit.subject.to_lowercase().contains(&query))
        {
            selected.insert(commit.id.clone());
        }
    }
    Ok(selected)
}

fn lock(slot: &Mutex<GraphSlot>) -> Result<std::sync::MutexGuard<'_, GraphSlot>, BridgeError> {
    slot.lock().map_err(|_| BridgeError::ReadFailed)
}

#[tauri::command]
pub(crate) async fn graph_open(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    request: u32,
    filter: GraphFilter,
) -> Result<OpenedGraph, BridgeError> {
    filter.validate()?;
    let binding = repositories.binding(window.label(), &handle)?;
    let cancellation = lock(&binding.graph)?.begin(request, &binding.cancellation)?;
    let git = Git::default();
    let (pins, commits) = git
        .graph_history(binding.location.command_directory(), &cancellation)
        .await
        .map_err(git_error)?;
    if pins.location != binding.location {
        return Err(BridgeError::ChangedRepository);
    }
    let tip = filter
        .tip
        .as_deref()
        .map(|key| {
            pins.refs
                .iter()
                .find(|tip| ref_key(&tip.name) == key)
                .and_then(|tip| tip.commit.clone())
                .ok_or(BridgeError::InvalidGraphQuery)
        })
        .transpose()?;
    let paths = if filter.path.is_empty() {
        None
    } else {
        Some(
            git.graph_path_matches(&pins, &filter.path, tip.as_ref(), &cancellation)
                .await
                .map_err(git_error)?,
        )
    };
    let index = tokio::task::spawn_blocking(move || {
        let visible = filter
            .active()
            .then(|| {
                select_commits(
                    &pins,
                    &commits,
                    &filter,
                    tip.as_ref(),
                    paths.as_ref(),
                    &cancellation,
                )
            })
            .transpose()?;
        GraphIndex::build(pins, commits, visible.as_ref(), || {
            cancellation.is_cancelled()
        })
        .map_err(|error| match error {
            arlott_application::graph::LayoutError::Cancelled => BridgeError::Cancelled,
            arlott_application::graph::LayoutError::GeometryLimit => BridgeError::GraphLimit,
            _ => BridgeError::ReadFailed,
        })
    })
    .await
    .map_err(|_| BridgeError::ReadFailed)??;
    lock(&binding.graph)?.publish(request, index)
}

#[tauri::command]
pub(crate) fn graph_cancel(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    request: u32,
) -> Result<(), BridgeError> {
    let binding = repositories.binding(window.label(), &handle)?;
    lock(&binding.graph)?.cancel(request);
    Ok(())
}

#[tauri::command]
pub(crate) fn graph_window(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    snapshot: String,
    start: usize,
    request: u32,
) -> Result<PageView, BridgeError> {
    let binding = repositories.binding(window.label(), &handle)?;
    let (index, token) = lock(&binding.graph)?.read(&snapshot)?;
    let page = index
        .page_from(start, PAGE_ROWS)
        .map_err(|_| BridgeError::InvalidGraphQuery)?;
    let view = PageView::from_page(page, request)?;
    if token.is_cancelled() {
        return Err(BridgeError::StaleGraph);
    }
    Ok(view)
}

#[tauri::command]
pub(crate) fn graph_locate(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    snapshot: String,
    id: String,
) -> Result<Anchor, BridgeError> {
    let binding = repositories.binding(window.label(), &handle)?;
    let (index, _) = lock(&binding.graph)?.read(&snapshot)?;
    let id = ObjectId::from_hex(&id).ok_or(BridgeError::InvalidGraphQuery)?;
    Ok(match index.locate(&id) {
        Ok(cursor) => Anchor::Found { row: cursor.row() },
        Err(LocateError::Filtered) => Anchor::Filtered,
        Err(LocateError::OutsideHistory) => Anchor::Absent,
    })
}

#[tauri::command]
pub(crate) async fn graph_details(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
    snapshot: String,
    id: String,
    files: bool,
    compare_to: Option<String>,
) -> Result<CommitView, BridgeError> {
    let binding = repositories.binding(window.label(), &handle)?;
    let (index, cancellation) = lock(&binding.graph)?.read(&snapshot)?;
    let id = pinned_id(&index, &id)?;
    let compare = compare_to
        .as_deref()
        .map(|id| pinned_id(&index, id))
        .transpose()?;
    let git = Git::default();
    let (message, paths) = if files || compare.is_some() {
        let paths = git
            .graph_changed_paths(index.pins(), compare.as_ref(), &id, &cancellation)
            .await
            .map_err(git_error)?;
        (
            None,
            Some(
                paths
                    .into_iter()
                    .map(|path| String::from_utf8_lossy(&path).into_owned())
                    .collect(),
            ),
        )
    } else {
        let message = git
            .graph_message(index.pins(), id, &cancellation)
            .await
            .map_err(git_error)?;
        (Some(String::from_utf8_lossy(&message).into_owned()), None)
    };
    lock(&binding.graph)?.read(&snapshot)?;
    Ok(CommitView { message, paths })
}

#[cfg(test)]
mod tests {
    use super::*;
    use arlott_application::git::{Head, RepositoryLocation};

    fn object(n: u32) -> ObjectId {
        ObjectId::from_hex(&format!("{n:040x}")).unwrap()
    }

    #[test]
    fn only_the_active_request_can_publish_and_cancel_is_window_scoped() {
        let first = CancellationToken::new();
        let second = CancellationToken::new();
        let mut left = GraphSlot::default();
        let mut right = GraphSlot::default();
        let stale = left.begin(1, &first).unwrap();
        let fresh = left.begin(2, &first).unwrap();
        let other = right.begin(1, &second).unwrap();
        assert!(stale.is_cancelled());
        left.cancel(1);
        assert!(!fresh.is_cancelled());
        left.cancel(2);
        assert!(fresh.is_cancelled());
        assert!(!other.is_cancelled());
        assert!(matches!(
            left.begin(2, &first),
            Err(BridgeError::StaleGraph)
        ));
        second.cancel();
        assert!(other.is_cancelled());
    }

    #[test]
    fn combines_text_author_date_paths_and_pinned_ancestry() {
        let pins = PinnedHistory {
            location: RepositoryLocation {
                git_dir: "fixture/.git".into(),
                common_dir: "fixture/.git".into(),
                worktree: Some("fixture".into()),
            },
            head: Head::Detached { commit: object(3) },
            refs: Vec::new(),
            shallow: Vec::new(),
        };
        let commits: Vec<_> = (1..=4)
            .map(|index| Commit {
                id: object(index),
                parents: if index == 2 || index == 3 {
                    vec![object(index - 1)]
                } else {
                    vec![]
                },
                subject: if index == 1 {
                    "Previous".into()
                } else {
                    "Fixture update".into()
                },
                author: if index == 1 {
                    "Other".into()
                } else {
                    "Arlott".into()
                },
                time: i64::from(index),
            })
            .collect();
        let filters = GraphFilter {
            query: "FIXTURE".into(),
            author: "arlott".into(),
            since: Some(2),
            until: Some(4),
            ..GraphFilter::default()
        };
        let paths = HashSet::from([object(1), object(2), object(4)]);
        let cancel = CancellationToken::new();
        let result = select_commits(
            &pins,
            &commits,
            &filters,
            Some(&object(3)),
            Some(&paths),
            &cancel,
        )
        .unwrap();
        assert_eq!(result, HashSet::from([object(2)]));
    }
}

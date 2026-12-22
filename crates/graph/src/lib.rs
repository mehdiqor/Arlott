//! Deterministic topology, lane geometry and snapshot-scoped viewport queries.

mod layout;

use arlott_application::{
    git::ObjectId,
    graph::{Commit, History, HistorySource},
};
use layout::{Layout, Span};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap},
    ops::RangeInclusive,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_SNAPSHOT: AtomicU64 = AtomicU64::new(1);

pub const MAX_PAGE_ROWS: usize = 500;
const PAGE_ROWS: RangeInclusive<usize> = 1..=MAX_PAGE_ROWS;

/// Opaque, process-local identifier for an immutable history and view.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SnapshotId(u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cursor {
    snapshot: SnapshotId,
    start: usize,
}

#[derive(Default)]
pub enum Visibility {
    #[default]
    All,
    /// Results of a caller's filter against the pinned history.
    Commits(BTreeSet<ObjectId>),
}

impl Visibility {
    fn includes(&self, id: &ObjectId) -> bool {
        match self {
            Self::All => true,
            Self::Commits(ids) => ids.contains(id),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParentEdge {
    Direct(Track),
    Shallow,
    Missing,
    Filtered,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Track {
    pub lane: usize,
    pub color_key: usize,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Row {
    pub commit: Commit,
    pub track: Track,
    /// One edge for each raw parent, in parent order.
    pub parents: Vec<ParentEdge>,
    pub refs: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Continuation<'a> {
    pub track: Track,
    pub target: &'a ObjectId,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Page<'a> {
    pub snapshot: SnapshotId,
    pub start: usize,
    pub rows: &'a [Row],
    pub incoming: Vec<Continuation<'a>>,
    pub outgoing: Vec<Continuation<'a>>,
    pub next: Option<Cursor>,
    pub partial_history: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Absence {
    Filtered,
    MissingParent,
    OutsideSnapshot,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BuildError {
    DuplicateCommit,
    UnmarkedMissingParent,
    CyclicHistory,
    Cancelled,
    SnapshotIdsExhausted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PageError {
    StaleCursor,
    InvalidCount,
    Cancelled,
}

pub struct Graph {
    id: SnapshotId,
    source: HistorySource,
    filtered: BTreeSet<ObjectId>,
    missing: BTreeSet<ObjectId>,
    partial_history: bool,
    rows: Vec<Row>,
    rows_by_id: Vec<usize>,
    spans: Vec<Vec<Span>>,
}

impl Graph {
    pub fn build(
        history: History,
        visibility: Visibility,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, BuildError> {
        let History {
            source,
            commits,
            missing_parents,
        } = history;
        let order = topological_order(&commits, &source, &missing_parents, &cancelled)?;
        let mut positions = HashMap::new();
        let mut filtered = BTreeSet::new();
        let mut partial_history = !missing_parents.is_empty();
        for index in &order {
            check_cancelled(&cancelled)?;
            let commit = &commits[*index];
            partial_history |= source.shallow.contains(&commit.id) && !commit.parents.is_empty();
            if visibility.includes(&commit.id) {
                positions.insert(commit.id.clone(), positions.len());
            } else {
                filtered.insert(commit.id.clone());
            }
        }

        let mut labels: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for (reference, tip) in &source.tips {
            labels
                .entry(&tip.commit)
                .or_default()
                .push(reference.clone());
        }
        let mut commits: Vec<_> = commits.into_iter().map(Some).collect();
        let mut layout = Layout::default();
        for index in order {
            check_cancelled(&cancelled)?;
            let commit = commits[index].take().ok_or(BuildError::DuplicateCommit)?;
            if visibility.includes(&commit.id) {
                let parents = parent_targets(&commit, &source, &positions, &missing_parents);
                let refs = labels.remove(&commit.id).unwrap_or_default();
                let (track, parents) = layout.plan_row(parents);
                layout.rows.push(Row {
                    commit,
                    track,
                    parents,
                    refs,
                });
            }
        }

        drop(positions);
        let mut rows_by_id: Vec<_> = (0..layout.rows.len()).collect();
        rows_by_id.sort_unstable_by_key(|index| &layout.rows[*index].commit.id);
        check_cancelled(&cancelled)?;
        let id = NEXT_SNAPSHOT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| BuildError::SnapshotIdsExhausted)?;
        Ok(Self {
            id: SnapshotId(id),
            source,
            filtered,
            missing: missing_parents,
            partial_history,
            rows: layout.rows,
            rows_by_id,
            spans: layout.spans,
        })
    }

    pub fn id(&self) -> SnapshotId {
        self.id
    }

    pub fn source(&self) -> &HistorySource {
        &self.source
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn locate(&self, id: &ObjectId) -> Result<Cursor, Absence> {
        let index = self
            .rows_by_id
            .binary_search_by(|row| self.rows[*row].commit.id.cmp(id))
            .map_err(|_| {
                if self.missing.contains(id) {
                    Absence::MissingParent
                } else if self.filtered.contains(id) {
                    Absence::Filtered
                } else {
                    Absence::OutsideSnapshot
                }
            })?;
        Ok(self.cursor(self.rows_by_id[index]))
    }

    /// The caller must associate this anchor with the current snapshot before a jump.
    pub fn cursor_at(&self, start: usize) -> Option<Cursor> {
        (start <= self.len()).then(|| self.cursor(start))
    }

    pub fn page(
        &self,
        cursor: Option<Cursor>,
        count: usize,
        cancelled: impl Fn() -> bool,
    ) -> Result<Page<'_>, PageError> {
        if !PAGE_ROWS.contains(&count) {
            return Err(PageError::InvalidCount);
        }
        let start = match cursor {
            Some(cursor) if cursor.snapshot == self.id => cursor.start,
            Some(_) => return Err(PageError::StaleCursor),
            None => 0,
        };
        let end = start.saturating_add(count).min(self.len());
        let incoming = self.frontier(start, &cancelled)?;
        let outgoing = self.frontier(end, &cancelled)?;
        Ok(Page {
            snapshot: self.id,
            start,
            rows: &self.rows[start..end],
            incoming,
            outgoing,
            next: (end < self.len()).then(|| self.cursor(end)),
            partial_history: self.partial_history,
        })
    }

    fn cursor(&self, start: usize) -> Cursor {
        Cursor {
            snapshot: self.id,
            start,
        }
    }

    fn frontier(
        &self,
        boundary: usize,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Vec<Continuation<'_>>, PageError> {
        if cancelled() {
            return Err(PageError::Cancelled);
        }
        let mut entries = Vec::new();
        for (lane, spans) in self.spans.iter().enumerate() {
            if cancelled() {
                return Err(PageError::Cancelled);
            }
            let index = spans.partition_point(|span| span.first_boundary <= boundary);
            if let Some(span) = index.checked_sub(1).map(|previous| &spans[previous])
                && span.target >= boundary
            {
                entries.push(Continuation {
                    track: Track {
                        lane,
                        color_key: span.color_key,
                    },
                    target: &self.rows[span.target].commit.id,
                });
            }
        }
        Ok(entries)
    }
}

fn check_cancelled(cancelled: &impl Fn() -> bool) -> Result<(), BuildError> {
    if cancelled() {
        return Err(BuildError::Cancelled);
    }
    Ok(())
}

fn topological_order(
    commits: &[Commit],
    source: &HistorySource,
    missing: &BTreeSet<ObjectId>,
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<usize>, BuildError> {
    let mut by_id = HashMap::with_capacity(commits.len());
    for (index, commit) in commits.iter().enumerate() {
        check_cancelled(cancelled)?;
        if by_id.insert(&commit.id, index).is_some() {
            return Err(BuildError::DuplicateCommit);
        }
    }

    let mut children = vec![0; commits.len()];
    let parents = |index: usize| {
        let commit = &commits[index];
        commit
            .parents
            .iter()
            .filter(move |_| !source.shallow.contains(&commit.id))
    };
    for index in 0..commits.len() {
        check_cancelled(cancelled)?;
        for parent in parents(index) {
            if let Some(parent) = by_id.get(parent) {
                children[*parent] += 1;
            } else if !missing.contains(parent) {
                return Err(BuildError::UnmarkedMissingParent);
            }
        }
    }

    let key = |index: usize| (commits[index].time, Reverse(&commits[index].id), index);
    let mut ready = BinaryHeap::new();
    for (index, count) in children.iter().enumerate() {
        check_cancelled(cancelled)?;
        if *count == 0 {
            ready.push(key(index));
        }
    }
    let mut order = Vec::with_capacity(commits.len());
    while let Some((_, _, index)) = ready.pop() {
        check_cancelled(cancelled)?;
        order.push(index);
        for parent in parents(index).filter_map(|id| by_id.get(id)) {
            children[*parent] -= 1;
            if children[*parent] == 0 {
                ready.push(key(*parent));
            }
        }
    }
    if order.len() != commits.len() {
        return Err(BuildError::CyclicHistory);
    }
    Ok(order)
}

fn parent_targets<'a>(
    commit: &'a Commit,
    source: &HistorySource,
    positions: &'a HashMap<ObjectId, usize>,
    missing: &'a BTreeSet<ObjectId>,
) -> impl Iterator<Item = layout::Target> + use<'a> {
    let shallow = source.shallow.contains(&commit.id);
    commit.parents.iter().map(move |id| {
        if shallow {
            layout::Target::Boundary(ParentEdge::Shallow)
        } else if let Some(row) = positions.get(id) {
            layout::Target::Visible(*row)
        } else if missing.contains(id) {
            layout::Target::Boundary(ParentEdge::Missing)
        } else {
            layout::Target::Boundary(ParentEdge::Filtered)
        }
    })
}
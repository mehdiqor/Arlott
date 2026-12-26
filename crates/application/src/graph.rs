//! Immutable history facts and renderer-independent graph pages.

use crate::git::{Head, ObjectId, RepositoryLocation};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
};

const MAX_SEGMENTS: usize = 8_000_000;
pub const MAX_PAGE_ROWS: usize = 500;
static NEXT_SNAPSHOT: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefTip {
    pub name: Vec<u8>,
    pub object: ObjectId,
    pub commit: Option<ObjectId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PinnedHistory {
    pub location: RepositoryLocation,
    pub head: Head,
    pub refs: Vec<RefTip>,
    pub shallow: Vec<ObjectId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Commit {
    pub id: ObjectId,
    pub parents: Vec<ObjectId>,
    pub time: i64,
    pub subject: String,
    pub author: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EdgeKind {
    Parent,
    Shallow,
    Missing,
    Filtered,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lane {
    pub column: usize,
    pub color_key: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Continuation {
    pub lane: Lane,
    pub target_row: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ParentEdge {
    pub kind: EdgeKind,
    pub destination: Option<Continuation>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Row {
    pub commit: Commit,
    pub labels: Vec<Vec<u8>>,
    pub lane: Lane,
    /// One entry for each raw parent in its original order.
    pub parents: Vec<ParentEdge>,
    /// Lanes crossing this row without terminating at its commit.
    pub through: Vec<Continuation>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cursor {
    snapshot: u64,
    row: usize,
}

impl Cursor {
    pub fn row(&self) -> usize {
        self.row
    }
}

#[derive(Debug)]
pub struct Page<'a> {
    pub snapshot: u64,
    pub start: usize,
    pub rows: &'a [Row],
    pub incoming: Vec<Continuation>,
    pub outgoing: Vec<Continuation>,
    pub next: Option<Cursor>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum LayoutError {
    InvalidTopology,
    GeometryLimit,
    Cancelled,
}

#[derive(Debug, Eq, PartialEq)]
pub enum PageError {
    InvalidCount,
    StaleCursor,
}

#[derive(Debug, Eq, PartialEq)]
pub enum LocateError {
    Filtered,
    OutsideHistory,
}

#[derive(Debug)]
pub struct GraphIndex {
    snapshot: u64,
    pins: PinnedHistory,
    rows: Vec<Row>,
    positions: HashMap<ObjectId, Option<usize>>,
    partial: bool,
}

impl GraphIndex {
    /// Build a fresh snapshot. The optional selection contains the IDs visible to the caller.
    pub fn build(
        pins: PinnedHistory,
        commits: Vec<Commit>,
        visible: Option<&HashSet<ObjectId>>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, LayoutError> {
        let shallow: HashSet<_> = pins.shallow.iter().cloned().collect();
        let order = topological_order(&commits, &shallow, &cancelled)?;
        let mut labels: HashMap<ObjectId, Vec<Vec<u8>>> = HashMap::new();
        for tip in &pins.refs {
            if let Some(id) = &tip.commit {
                labels.entry(id.clone()).or_default().push(tip.name.clone());
            }
        }
        for names in labels.values_mut() {
            names.sort_unstable();
        }
        let mut positions: HashMap<_, _> = commits
            .iter()
            .map(|commit| (commit.id.clone(), None))
            .collect();
        let partial = !shallow.is_empty()
            || commits.iter().any(|commit| {
                commit
                    .parents
                    .iter()
                    .any(|parent| !positions.contains_key(parent))
            });
        let mut commits: Vec<_> = commits.into_iter().map(Some).collect();
        let selected: Vec<_> = order
            .into_iter()
            .filter_map(|index| {
                let commit = commits[index].take()?;
                visible
                    .is_none_or(|ids| ids.contains(&commit.id))
                    .then_some(commit)
            })
            .collect();
        for (row, commit) in selected.iter().enumerate() {
            if let Some(position) = positions.get_mut(&commit.id) {
                *position = Some(row);
            }
        }

        let mut planner = LanePlanner::default();
        let mut rows = Vec::with_capacity(selected.len());
        let mut segments = 0;
        for (row, commit) in selected.into_iter().enumerate() {
            if cancelled() {
                return Err(LayoutError::Cancelled);
            }
            let lane = planner.take(row);
            segments += planner.active.len() + commit.parents.len();
            if segments > MAX_SEGMENTS {
                return Err(LayoutError::GeometryLimit);
            }
            let through = planner.active.values().copied().collect();
            let mut parents = Vec::with_capacity(commit.parents.len());

            for (ordinal, parent) in commit.parents.iter().enumerate() {
                let (kind, destination) = if shallow.contains(&commit.id) {
                    (EdgeKind::Shallow, None)
                } else if let Some(&Some(target)) = positions.get(parent) {
                    let preferred = (ordinal == 0).then_some(lane);
                    (EdgeKind::Parent, Some(planner.connect(target, preferred)))
                } else if positions.contains_key(parent) {
                    (EdgeKind::Filtered, None)
                } else {
                    (EdgeKind::Missing, None)
                };
                parents.push(ParentEdge { kind, destination });
            }
            if !planner.active.contains_key(&lane.column) {
                planner.free.insert(lane.column);
            }
            rows.push(Row {
                labels: labels.remove(&commit.id).unwrap_or_default(),
                commit,
                lane,
                parents,
                through,
            });
        }
        Ok(Self {
            snapshot: NEXT_SNAPSHOT.fetch_add(1, Ordering::Relaxed),
            pins,
            rows,
            positions,
            partial,
        })
    }

    pub fn snapshot_id(&self) -> u64 {
        self.snapshot
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn page_from(&self, row: usize, count: usize) -> Result<Page<'_>, PageError> {
        if row > self.len() {
            return Err(PageError::StaleCursor);
        }
        self.page(Some(self.cursor(row)), count)
    }

    pub fn pins(&self) -> &PinnedHistory {
        &self.pins
    }

    pub fn is_partial(&self) -> bool {
        self.partial
    }

    pub fn locate(&self, id: &ObjectId) -> Result<Cursor, LocateError> {
        match self.positions.get(id) {
            Some(Some(row)) => Ok(self.cursor(*row)),
            Some(None) => Err(LocateError::Filtered),
            None => Err(LocateError::OutsideHistory),
        }
    }

    pub fn page(&self, cursor: Option<Cursor>, count: usize) -> Result<Page<'_>, PageError> {
        if !(1..=MAX_PAGE_ROWS).contains(&count) {
            return Err(PageError::InvalidCount);
        }
        let start = match cursor {
            Some(cursor) if cursor.snapshot == self.snapshot => cursor.row,
            Some(_) => return Err(PageError::StaleCursor),
            None => 0,
        };
        let end = (start + count).min(self.rows.len());
        Ok(Page {
            snapshot: self.snapshot,
            start,
            rows: &self.rows[start..end],
            incoming: self.frontier(start),
            outgoing: self.frontier(end),
            next: (end < self.rows.len()).then(|| self.cursor(end)),
        })
    }

    fn cursor(&self, row: usize) -> Cursor {
        Cursor {
            snapshot: self.snapshot,
            row,
        }
    }

    fn frontier(&self, row: usize) -> Vec<Continuation> {
        let Some(previous) = row.checked_sub(1).and_then(|index| self.rows.get(index)) else {
            return Vec::new();
        };
        let mut frontier = previous.through.clone();
        frontier.extend(previous.parents.iter().filter_map(|edge| edge.destination));
        frontier.sort_unstable_by_key(|edge| edge.lane.column);
        frontier.dedup();
        frontier
    }
}

fn topological_order(
    commits: &[Commit],
    shallow: &HashSet<ObjectId>,
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<usize>, LayoutError> {
    let mut by_id = HashMap::with_capacity(commits.len());
    for (index, commit) in commits.iter().enumerate() {
        if cancelled() {
            return Err(LayoutError::Cancelled);
        }
        if by_id.insert(&commit.id, index).is_some() {
            return Err(LayoutError::InvalidTopology);
        }
    }
    let mut children = vec![0_usize; commits.len()];
    let parents = |index: usize| {
        commits[index]
            .parents
            .iter()
            .filter(move |_| !shallow.contains(&commits[index].id))
            .filter_map(|parent| by_id.get(parent).copied())
    };
    for index in 0..commits.len() {
        if cancelled() {
            return Err(LayoutError::Cancelled);
        }
        for parent in parents(index) {
            children[parent] += 1;
        }
    }
    let priority = |index: usize| (commits[index].time, Reverse(&commits[index].id), index);
    let mut ready: BinaryHeap<_> = children
        .iter()
        .enumerate()
        .filter(|(_, count)| **count == 0)
        .map(|(index, _)| priority(index))
        .collect();
    let mut order = Vec::with_capacity(commits.len());
    while let Some((_, _, index)) = ready.pop() {
        if cancelled() {
            return Err(LayoutError::Cancelled);
        }
        order.push(index);
        for parent in parents(index) {
            children[parent] -= 1;
            if children[parent] == 0 {
                ready.push(priority(parent));
            }
        }
    }
    if order.len() != commits.len() {
        return Err(LayoutError::InvalidTopology);
    }
    Ok(order)
}

#[derive(Default)]
struct LanePlanner {
    active: BTreeMap<usize, Continuation>,
    pending: HashMap<usize, Lane>,
    free: BTreeSet<usize>,
    columns: usize,
    colors: usize,
}

impl LanePlanner {
    fn take(&mut self, row: usize) -> Lane {
        let Some(lane) = self.pending.remove(&row) else {
            return self.allocate();
        };
        self.active.remove(&lane.column);
        lane
    }

    fn connect(&mut self, target_row: usize, preferred: Option<Lane>) -> Continuation {
        let lane = match self.pending.get(&target_row) {
            Some(&lane) => lane,
            None => {
                let lane = preferred.unwrap_or_else(|| self.allocate());
                self.pending.insert(target_row, lane);
                self.active
                    .insert(lane.column, Continuation { lane, target_row });
                lane
            }
        };
        Continuation { lane, target_row }
    }

    fn allocate(&mut self) -> Lane {
        let column = self.free.pop_first().unwrap_or_else(|| {
            let column = self.columns;
            self.columns += 1;
            column
        });
        let color_key = self.colors;
        self.colors += 1;
        Lane { column, color_key }
    }
}

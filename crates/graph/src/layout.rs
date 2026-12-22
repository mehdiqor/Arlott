use crate::{ParentEdge, Row, Track};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
};

pub(super) enum Target {
    Visible(usize),
    Boundary(ParentEdge),
}

/// A pending lane is present from the boundary after its first originating row
/// through the boundary immediately before its target row.
pub(super) struct Span {
    pub first_boundary: usize,
    pub target: usize,
    pub color_key: usize,
}

#[derive(Default)]
pub(super) struct Layout {
    pub rows: Vec<Row>,
    pub spans: Vec<Vec<Span>>,
    pending: HashMap<usize, Track>,
    free: BinaryHeap<Reverse<usize>>,
    next_color: usize,
}

impl Layout {
    pub fn plan_row(&mut self, parents: impl Iterator<Item = Target>) -> (Track, Vec<ParentEdge>) {
        let index = self.rows.len();
        let track = match self.pending.remove(&index) {
            Some(track) => track,
            None => self.allocate(),
        };
        let mut parents = parents.peekable();
        if let Some(Target::Visible(parent)) = parents.peek()
            && !self.pending.contains_key(parent)
        {
            self.connect(index, *parent, track);
        } else {
            self.free.push(Reverse(track.lane));
        }

        let parents = parents
            .map(|parent| match parent {
                Target::Boundary(edge) => edge,
                Target::Visible(target) => {
                    let destination = match self.pending.get(&target) {
                        Some(destination) => *destination,
                        None => {
                            let destination = self.allocate();
                            self.connect(index, target, destination);
                            destination
                        }
                    };
                    ParentEdge::Direct(destination)
                }
            })
            .collect();

        (track, parents)
    }

    fn allocate(&mut self) -> Track {
        let lane = if let Some(Reverse(lane)) = self.free.pop() {
            lane
        } else {
            let lane = self.spans.len();
            self.spans.push(Vec::new());
            lane
        };
        let color_key = self.next_color;
        self.next_color += 1;
        Track { lane, color_key }
    }

    fn connect(&mut self, row: usize, target: usize, track: Track) {
        debug_assert!(row < target);
        self.spans[track.lane].push(Span {
            first_boundary: row + 1,
            target,
            color_key: track.color_key,
        });
        self.pending.insert(target, track);
    }
}
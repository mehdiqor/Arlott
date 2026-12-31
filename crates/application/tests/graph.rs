use arlott_application::{
    git::{Head, ObjectId, RepositoryLocation},
    graph::{
        Commit, EdgeKind, GraphIndex, LayoutError, PageError, PinnedHistory, RefTip,
        SNAPSHOT_MEMORY_BUDGET, index_peak_memory_bytes,
    },
};
use std::{collections::HashSet, time::Instant};

fn id(n: usize) -> ObjectId {
    ObjectId::from_hex(&format!("{n:040x}")).unwrap()
}

fn commit(n: usize, time: i64, parents: &[usize]) -> Commit {
    Commit {
        id: id(n),
        parents: parents.iter().copied().map(id).collect(),
        time,
        subject: format!("Commit {n}"),
        author: "Fixture".into(),
    }
}

fn pins(shallow: &[usize]) -> PinnedHistory {
    PinnedHistory {
        location: RepositoryLocation {
            git_dir: "fixture/.git".into(),
            common_dir: "fixture/.git".into(),
            worktree: Some("fixture".into()),
        },
        head: Head::Detached { commit: id(12) },
        refs: ["refs/heads/main", "refs/tags/shared"]
            .into_iter()
            .map(|name| RefTip {
                name: name.as_bytes().to_vec(),
                object: id(12),
                commit: Some(id(12)),
            })
            .collect(),
        shallow: shallow.iter().copied().map(id).collect(),
    }
}

#[test]
fn octopus_criss_cross_skew_and_disconnected_roots_have_stable_geometry() {
    let mut commits = vec![
        commit(12, 0, &[4, 5, 6, 7, 8, 9, 10, 11]),
        commit(4, 100, &[2, 3]),
        commit(5, 100, &[3, 2]),
        commit(2, 200, &[1]),
        commit(3, 200, &[1]),
        commit(1, 300, &[]),
        commit(13, 0, &[]),
    ];
    commits.extend((6..=11).map(|n| commit(n, 10, &[1])));
    let graph = GraphIndex::build(pins(&[]), commits.clone(), None, || false).unwrap();
    let all = graph.page(None, 500).unwrap();
    assert_eq!(all.rows[0].commit.id, id(12));
    assert_eq!(all.rows[0].labels.len(), 2);
    assert_eq!(all.rows[1].commit.id, id(4));
    assert_eq!(all.rows[2].commit.id, id(5));
    assert_eq!(all.rows[0].parents.len(), 8);
    assert_eq!(all.rows[0].lane, all.rows[1].lane);
    assert!(all.incoming.is_empty() && all.outgoing.is_empty());
    for (row, item) in all.rows.iter().enumerate() {
        for (parent, edge) in item.commit.parents.iter().zip(&item.parents) {
            let destination = edge.destination.unwrap();
            assert_eq!(edge.kind, EdgeKind::Parent);
            assert!(destination.target_row > row);
            assert_eq!(all.rows[destination.target_row].commit.id, *parent);
            assert_eq!(all.rows[destination.target_row].lane, destination.lane);
        }
    }
    let jump = graph.page(Some(graph.locate(&id(5)).unwrap()), 1).unwrap();
    let prior = graph.page(Some(graph.locate(&id(4)).unwrap()), 1).unwrap();
    assert_eq!(jump.incoming, prior.outgoing);

    commits.reverse();
    let rebuilt = GraphIndex::build(pins(&[]), commits, None, || false).unwrap();
    assert_eq!(rebuilt.page(None, 500).unwrap().rows, all.rows);
    assert_eq!(
        rebuilt
            .page(Some(graph.locate(&id(5)).unwrap()), 1)
            .unwrap_err(),
        PageError::StaleCursor
    );
    assert_eq!(graph.page(None, 501).unwrap_err(), PageError::InvalidCount);
}

#[test]
fn shallow_missing_and_filtered_edges_preserve_raw_parent_ids() {
    let commits = vec![
        commit(12, 30, &[3, 2, 99]),
        commit(3, 20, &[1]),
        commit(2, 10, &[]),
        commit(1, 500, &[]),
    ];
    let visible = HashSet::from([id(12), id(3), id(1)]);
    let graph = GraphIndex::build(pins(&[3]), commits, Some(&visible), || false).unwrap();
    let page = graph.page(None, 50).unwrap();
    assert!(graph.is_partial());
    assert_eq!(
        graph.locate(&id(2)),
        Err(arlott_application::graph::LocateError::Filtered)
    );
    assert_eq!(page.rows[1].commit.parents, [id(3), id(2), id(99)]);
    assert_eq!(page.rows[1].parents[1].kind, EdgeKind::Filtered);
    assert_eq!(page.rows[1].parents[2].kind, EdgeKind::Missing);
    assert_eq!(page.rows[2].parents[0].kind, EdgeKind::Shallow);
    assert!(page.rows[2].parents[0].destination.is_none());
}

#[test]
fn detects_invalid_topology_and_cancellation() {
    let commits = vec![commit(1, 0, &[2]), commit(2, 0, &[1])];
    assert_eq!(
        GraphIndex::build(pins(&[]), commits.clone(), None, || false).unwrap_err(),
        LayoutError::InvalidTopology
    );
    assert_eq!(
        GraphIndex::build(pins(&[]), commits, None, || true).unwrap_err(),
        LayoutError::Cancelled
    );
}

#[test]
fn page_boundaries_match_on_a_thousand_rows() {
    let mut commits = vec![
        commit(1000, 200, &[1, 2]),
        commit(1, 0, &[]),
        commit(2, 0, &[]),
    ];
    commits.extend((3..1000).map(|n| commit(n, 100, &[])));
    let graph = GraphIndex::build(pins(&[]), commits, None, || false).unwrap();
    let mut reference = Vec::new();
    let mut cursor = None;
    loop {
        let page = graph.page(cursor, 500).unwrap();
        reference.extend(page.rows.iter());
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    for count in [1, 50, 500] {
        let mut cursor = None;
        let mut total = 0;
        let mut frontier = Vec::new();
        loop {
            let page = graph.page(cursor, count).unwrap();
            assert_eq!(page.start, total);
            assert_eq!(page.incoming, frontier);
            for (offset, row) in page.rows.iter().enumerate() {
                assert_eq!(row, reference[total + offset]);
            }
            total += page.rows.len();
            frontier = page.outgoing;
            cursor = page.next;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(total, 1000);
        assert!(frontier.is_empty());
    }
}

fn chain_commits(count: usize) -> Vec<Commit> {
    (1..=count)
        .map(|n| {
            if n == 1 {
                commit(n, 0, &[])
            } else {
                commit(n, 0, &[n - 1])
            }
        })
        .collect()
}

#[test]
fn snapshot_memory_budget_rejects_oversized_builds_without_partial_indexes() {
    let commits = chain_commits(200);
    let history = pins(&[]);
    let peak = index_peak_memory_bytes(&history, &commits, None, 0);
    assert!(peak > 0);
    assert_eq!(
        GraphIndex::build_within(
            history.clone(),
            commits.clone(),
            None,
            || false,
            peak - 1,
            0,
        )
        .unwrap_err(),
        LayoutError::MemoryLimit
    );
    let full = GraphIndex::build_within(history.clone(), commits.clone(), None, || false, peak, 0)
        .unwrap();
    assert_eq!(full.len(), 200);
    assert!(full.estimated_bytes() > 0 && full.estimated_bytes() <= peak);
    assert_eq!(
        GraphIndex::build_within(
            history.clone(),
            commits.clone(),
            None,
            || false,
            peak + 10,
            11,
        )
        .unwrap_err(),
        LayoutError::MemoryLimit
    );
    let visible: HashSet<_> = commits
        .iter()
        .step_by(2)
        .map(|item| item.id.clone())
        .collect();
    let filtered =
        GraphIndex::build_within(history, commits, Some(&visible), || false, usize::MAX, 0)
            .unwrap();
    assert_eq!(filtered.len(), 100);
    assert!(filtered.estimated_bytes() < full.estimated_bytes());
}

#[test]
fn default_snapshot_budget_accepts_a_hundred_thousand_commit_chain() {
    let commits = chain_commits(100_000);
    let peak = index_peak_memory_bytes(&pins(&[]), &commits, None, 0);
    assert!(peak <= SNAPSHOT_MEMORY_BUDGET, "peak estimate {peak}");
    let graph = GraphIndex::build(pins(&[]), commits, None, || false).unwrap();
    assert_eq!(graph.len(), 100_000);
    assert!(graph.estimated_bytes() <= SNAPSHOT_MEMORY_BUDGET);
}

#[test]
#[ignore = "run explicitly in release mode to measure index and first page cost"]
fn large_graph_cost() {
    let count = std::env::var("ARLOTT_GRAPH_FIXTURE_ROWS")
        .map_or(100_000, |value| value.parse().expect("fixture row count"));
    let commits = chain_commits(count);
    let peak = index_peak_memory_bytes(&pins(&[]), &commits, None, 0);
    let start = Instant::now();
    match GraphIndex::build(pins(&[]), commits, None, || false) {
        Ok(graph) => {
            let build = start.elapsed();
            let start = Instant::now();
            let page = graph.page(None, 100).unwrap();
            let first_page = start.elapsed();
            assert_eq!(page.rows.len(), count.min(100));
            assert_eq!(page.rows[0].commit.id, id(count));
            assert_eq!(
                graph
                    .page(Some(graph.locate(&id(1)).unwrap()), 1)
                    .unwrap()
                    .start,
                count - 1
            );
            println!(
                "{count} commits, estimated peak {peak} bytes, retained {} bytes, fixture plus build {build:?}, first page {first_page:?}",
                graph.estimated_bytes()
            );
        }
        Err(LayoutError::MemoryLimit) => {
            assert!(peak > SNAPSHOT_MEMORY_BUDGET);
            println!(
                "{count} commits, estimated peak {peak} bytes rejected by snapshot budget {SNAPSHOT_MEMORY_BUDGET} bytes"
            );
        }
        Err(error) => panic!("unexpected graph error: {error:?}"),
    }
}

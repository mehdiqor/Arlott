use arlott_application::{
    git::{Head, ObjectId, RepositoryLocation},
    graph::{Commit, History, HistorySource, RefTip, ReplacementPolicy},
};
use arlott_graph::{Absence, BuildError, Graph, PageError, ParentEdge, Visibility};
use std::collections::{BTreeMap, BTreeSet};

fn id(value: usize) -> ObjectId {
    ObjectId::from_hex(&format!("{value:040x}")).expect("fixture ID")
}

fn commit(value: usize, time: i64, parents: &[usize]) -> Commit {
    Commit {
        id: id(value),
        time,
        parents: parents.iter().copied().map(id).collect(),
        subject: format!("fixture {value}"),
    }
}

fn history(commits: Vec<Commit>) -> History {
    History {
        source: HistorySource {
            head: Head::Unborn {
                name: "main".into(),
            },
            location: RepositoryLocation {
                git_dir: ".git".into(),
                common_dir: ".git".into(),
                worktree: Some(".".into()),
            },
            tips: BTreeMap::new(),
            shallow: BTreeSet::new(),
            replacements: ReplacementPolicy::Ignore,
        },
        commits,
        missing_parents: BTreeSet::new(),
    }
}

#[test]
fn topology_uses_timestamp_and_id_for_ready_rows_only() {
    let facts = || {
        history(vec![
            commit(3, -300, &[4]),
            commit(4, 900, &[]),
            commit(2, 1, &[]),
            commit(1, 1, &[]),
        ])
    };
    let first = Graph::build(facts(), Visibility::All, || false).expect("graph");
    let mut reversed = facts();
    reversed.commits.reverse();
    let second = Graph::build(reversed, Visibility::All, || false).expect("graph");
    let a = first.page(None, 50, || false).expect("page");
    let b = second.page(None, 50, || false).expect("page");
    assert_eq!(a.rows, b.rows);
    assert_eq!(
        a.rows
            .iter()
            .map(|row| row.commit.id.clone())
            .collect::<Vec<_>>(),
        [id(1), id(2), id(3), id(4)],
    );
    assert_eq!(a.rows[2].track, a.rows[3].track);
}

#[test]
fn indexed_frontiers_match_a_continuous_walk_for_all_page_sizes_and_jumps() {
    // Two crossing merges, an octopus, a deep first-parent chain and a disconnected root.
    let mut commits = vec![commit(1, 1, &[]), commit(2, 2, &[])];
    for branch in 3..=10 {
        commits.push(commit(branch, branch as i64, &[1, 2]));
    }
    commits.extend([
        commit(11, 11, &[3, 4, 5, 7, 9]),
        commit(12, 12, &[4, 3, 6, 8, 10]),
        commit(13, 13, &[11, 12, 3, 4, 5, 6, 7, 8]),
        commit(14, 14, &[]),
    ]);
    for value in 15..=620 {
        let parent = if value == 15 { 13 } else { value - 1 };
        commits.push(commit(value, value as i64, &[parent]));
    }
    let mut facts = history(commits);
    facts.source.tips.insert(
        "refs/heads/main".into(),
        RefTip {
            object: id(620),
            commit: id(620),
        },
    );
    facts.source.tips.insert(
        "refs/tags/v1".into(),
        RefTip {
            object: id(621),
            commit: id(620),
        },
    );
    let graph = Graph::build(facts, Visibility::All, || false).expect("graph");

    let mut expected = BTreeMap::new();
    let mut continuous = Vec::new();
    let mut boundaries = vec![expected.clone()];
    let mut cursor = None;
    loop {
        let page = graph.page(cursor, 1, || false).expect("page");
        let row = &page.rows[0];
        let to_map = |entries: &[arlott_graph::Continuation<'_>]| {
            entries
                .iter()
                .map(|entry| {
                    (
                        entry.track.lane,
                        (entry.track.color_key, entry.target.clone()),
                    )
                })
                .collect::<BTreeMap<_, _>>()
        };
        assert_eq!(to_map(&page.incoming), expected);
        if let Some((color, pending)) = expected.remove(&row.track.lane) {
            assert_eq!(pending, row.commit.id);
            assert_eq!(color, row.track.color_key);
        }
        for (parent, edge) in row.commit.parents.iter().zip(&row.parents) {
            let ParentEdge::Direct(track) = edge else {
                panic!("complete fixture");
            };
            let entry = (track.color_key, parent.clone());
            assert_eq!(
                expected.entry(track.lane).or_insert_with(|| entry.clone()),
                &entry
            );
        }
        assert_eq!(to_map(&page.outgoing), expected);
        boundaries.push(expected.clone());
        continuous.push(row);
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert!(expected.is_empty());
    assert_eq!(continuous[0].refs, ["refs/heads/main", "refs/tags/v1"]);
    assert_eq!(
        continuous
            .iter()
            .find(|row| row.commit.id == id(13))
            .expect("octopus")
            .parents
            .len(),
        8
    );
    for count in [1, 50, 500] {
        let mut start = 0;
        while start < continuous.len() {
            let cursor = graph.cursor_at(start).expect("anchor");
            let page = graph.page(Some(cursor), count, || false).expect("window");
            let end = (start + count).min(continuous.len());
            assert_eq!(page.rows.iter().collect::<Vec<_>>(), continuous[start..end]);
            for (entries, boundary) in [(&page.incoming, start), (&page.outgoing, end)] {
                assert_eq!(entries.len(), boundaries[boundary].len());
                for entry in entries {
                    let (color, target) = &boundaries[boundary][&entry.track.lane];
                    assert_eq!((*color, target), (entry.track.color_key, entry.target));
                }
            }
            start = end;
        }
    }
    let jump = graph.locate(&id(13)).expect("locate octopus");
    assert_eq!(
        graph.page(Some(jump), 1, || false).expect("jump").rows[0]
            .commit
            .id,
        id(13)
    );
}

#[test]
fn missing_shallow_and_filtered_edges_have_distinct_status() {
    let mut facts = history(vec![
        commit(6, 6, &[4, 5]),
        commit(4, 4, &[3]),
        commit(3, 3, &[2]),
    ]);
    facts.source.shallow.insert(id(3));
    facts.missing_parents.insert(id(5));
    let graph = Graph::build(
        facts,
        Visibility::Commits(BTreeSet::from([id(6), id(3)])),
        || false,
    )
    .expect("partial graph");
    let page = graph.page(None, 50, || false).expect("page");
    assert!(page.partial_history);
    assert_eq!(
        page.rows[0].parents,
        [ParentEdge::Filtered, ParentEdge::Missing]
    );
    assert_eq!(page.rows[1].parents, [ParentEdge::Shallow]);
    assert_eq!(graph.locate(&id(4)), Err(Absence::Filtered));
    assert_eq!(graph.locate(&id(5)), Err(Absence::MissingParent));
    assert_eq!(graph.locate(&id(2)), Err(Absence::OutsideSnapshot));
}

#[test]
fn rebuild_rejects_stale_cursors_and_cancelled_requests() {
    let old = Graph::build(
        history(vec![commit(2, 2, &[1]), commit(1, 1, &[])]),
        Visibility::All,
        || false,
    )
    .expect("old graph");
    let mut rewritten = history(vec![commit(3, 3, &[1]), commit(1, 1, &[])]);
    rewritten.source.tips.insert(
        "refs/heads/main".into(),
        RefTip {
            object: id(3),
            commit: id(3),
        },
    );
    let new = Graph::build(rewritten, Visibility::All, || false).expect("rebuilt graph");
    let cursor = old.page(None, 1, || false).expect("initial page").next;
    assert_eq!(new.page(cursor, 1, || false), Err(PageError::StaleCursor));
    assert_eq!(new.locate(&id(2)), Err(Absence::OutsideSnapshot));
    assert_eq!(new.page(None, 1, || true), Err(PageError::Cancelled));
    assert_eq!(new.page(None, 501, || false), Err(PageError::InvalidCount));
    assert!(matches!(
        Graph::build(history(vec![]), Visibility::All, || true),
        Err(BuildError::Cancelled)
    ));
}

#[test]
fn malformed_topology_fails_instead_of_truncating() {
    for (commits, expected) in [
        (vec![commit(1, 1, &[1])], BuildError::CyclicHistory),
        (
            vec![commit(1, 1, &[]), commit(1, 4, &[])],
            BuildError::DuplicateCommit,
        ),
        (vec![commit(1, 1, &[2])], BuildError::UnmarkedMissingParent),
    ] {
        assert!(
            matches!(Graph::build(history(commits), Visibility::All, || false), Err(error) if error == expected)
        );
    }
}
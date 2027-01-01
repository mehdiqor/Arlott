use arlott_application::git::Head;
use arlott_git::{CancellationToken, Git, GitError, ProcessError};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use tempfile::TempDir;

struct Fixture {
    temp: TempDir,
    repository: PathBuf,
}

impl Fixture {
    fn new(options: &[&str]) -> Self {
        let temp = tempfile::tempdir().expect("temporary checkout");
        let repository = temp.path().join("checkout with space ü");
        std::fs::create_dir(&repository).expect("checkout directory");
        let fixture = Self { temp, repository };
        let mut args = vec!["init", "--initial-branch=main", "--template="];
        args.extend_from_slice(options);
        fixture.run(&args);
        fixture
    }

    fn run(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(&self.repository)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.temp.path().join("empty-global"))
            .env("GIT_AUTHOR_NAME", "Arlott Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Arlott Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .args(["-c", "commit.gpgSign=false"])
            .args(args)
            .output()
            .expect("run Git");
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .expect("text fixture output")
            .trim_end()
            .to_owned()
    }

    fn commit(&self) -> String {
        self.run(&["commit", "--allow-empty", "-m", "fixture: initial commit"]);
        self.run(&["rev-parse", "HEAD"])
    }
}

#[tokio::test]
async fn inspects_unborn_attached_detached_and_linked_worktrees() {
    let fixture = Fixture::new(&[]);
    let git = Git::default();
    let cancel = CancellationToken::new();
    let unborn = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect unborn");
    assert_eq!(
        unborn.head,
        Head::Unborn {
            name: "main".into()
        }
    );
    assert!(unborn.index.is_empty());

    let id = fixture.commit();
    let nested = fixture.repository.join("nested");
    std::fs::create_dir(&nested).expect("nested cwd");
    std::fs::write(nested.join("staged ü.txt"), "fixture").expect("fixture path");
    fixture.run(&["add", "--", "nested"]);
    fixture.run(&[
        "remote",
        "add",
        "upstream",
        "https://example.invalid/fixture.git",
    ]);
    fixture.run(&["update-ref", "refs/remotes/upstream/main", &id]);
    fixture.run(&["branch", "--set-upstream-to=upstream/main", "main"]);
    let attached = git
        .inspect(&nested, &cancel)
        .await
        .expect("inspect attached");
    assert!(
        matches!(&attached.head, Head::Branch { name, commit } if name == "main" && commit.as_str() == id)
    );
    assert_eq!(attached.index.len(), 1);
    assert_eq!(attached.index[0].path, "nested/staged ü.txt".as_bytes());
    assert_eq!(attached.remotes, ["upstream"]);
    assert_eq!(
        attached.upstream.as_deref(),
        Some("refs/remotes/upstream/main")
    );

    fixture.run(&["checkout", "--detach", &id]);
    let sibling = fixture.temp.path().join("linked ü");
    fixture.run(&[
        "worktree",
        "add",
        "--detach",
        sibling.to_str().expect("UTF-8 fixture path"),
        &id,
    ]);
    let linked = git
        .inspect(&sibling, &cancel)
        .await
        .expect("inspect linked");
    assert!(matches!(&linked.head, Head::Detached { commit } if commit.as_str() == id));
    assert_eq!(linked.worktrees.len(), 2);
    assert_ne!(linked.location.git_dir, linked.location.common_dir);
    assert_eq!(linked.location.common_dir, attached.location.common_dir);
    assert!(linked.index.is_empty());
}

#[tokio::test]
async fn inspects_bare_repository_and_rejects_outside_or_missing_git() {
    let fixture = Fixture::new(&["--bare"]);
    let cancel = CancellationToken::new();
    let git = Git::default();
    let bare = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect bare");
    assert!(bare.location.worktree.is_none());
    assert!(bare.worktrees[0].bare);
    assert!(matches!(
        git.inspect(fixture.temp.path(), &cancel).await,
        Err(GitError::OutsideRepository)
    ));
    let missing = Git::new(
        fixture.temp.path().join("missing-git"),
        Duration::from_secs(2),
    );
    assert!(matches!(
        missing.inspect(&fixture.repository, &cancel).await,
        Err(GitError::Process(ProcessError::Spawn(error))) if error.kind() == std::io::ErrorKind::NotFound
    ));
}

#[tokio::test]
async fn compares_sha256_and_reftable_with_git_cli() {
    for option in ["--object-format=sha256", "--ref-format=reftable"] {
        let fixture = Fixture::new(&[option]);
        let expected = fixture.commit();
        let snapshot = Git::default()
            .inspect(&fixture.repository, &CancellationToken::new())
            .await
            .expect(option);
        assert!(
            matches!(snapshot.head, Head::Branch { commit, .. } if commit.as_str() == expected)
        );
    }
}

#[tokio::test]
async fn rejects_missing_objects_and_guarded_mutations_recheck_state() {
    let fixture = Fixture::new(&[]);
    let git = Git::default();
    let cancel = CancellationToken::new();
    let id = fixture.commit();
    let snapshot = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect");
    git.create_branch(&snapshot, "feature/fixture", &cancel)
        .await
        .expect("create branch");
    assert_eq!(
        fixture.run(&["rev-parse", "refs/heads/feature/fixture"]),
        id
    );
    assert!(matches!(
        git.create_branch(&snapshot, "feature/fixture", &cancel)
            .await,
        Err(GitError::Process(ProcessError::Failed { .. }))
    ));

    fixture.run(&["commit", "--allow-empty", "-m", "fixture: advance HEAD"]);
    assert!(matches!(
        git.create_branch(&snapshot, "feature/stale", &cancel).await,
        Err(GitError::Changed)
    ));
    let current = fixture.run(&["rev-parse", "HEAD"]);
    let path = Path::new(".git/objects")
        .join(&current[..2])
        .join(&current[2..]);
    std::fs::remove_file(fixture.repository.join(path)).expect("remove fixture object");
    assert!(git.inspect(&fixture.repository, &cancel).await.is_err());
}

#[tokio::test]
async fn history_reads_the_same_raw_empty_and_nonempty_messages_with_reftable() {
    for options in [&[][..], &["--ref-format=reftable"][..]] {
        let fixture = Fixture::new(options);
        let base = fixture.commit();
        fixture.run(&["commit", "--allow-empty", "--allow-empty-message", "-m", ""]);
        let empty = fixture.run(&["rev-parse", "HEAD"]);
        fixture.run(&["commit", "--allow-empty", "-m", "fix: preserve ü"]);
        let head = fixture.run(&["rev-parse", "HEAD"]);
        let git = Git::default();
        let cancel = CancellationToken::new();
        let location = git
            .discover(&fixture.repository, &cancel)
            .await
            .expect("open fixture");
        let range = git
            .history(&location, &base, &head, true, &[], &cancel)
            .await
            .expect("read range");
        assert_eq!(range.commits.len(), 2);
        assert_eq!(range.commits[0].id.as_str(), empty);
        assert!(range.commits[0].message.is_empty());
        assert_eq!(range.commits[1].id.as_str(), head);
        assert_eq!(range.commits[1].message, "fix: preserve ü\n".as_bytes());
    }
}

#[tokio::test]
async fn graph_history_matches_git_parents_with_ref_formats_and_ignores_replacements() {
    use arlott_application::graph::{EdgeKind, GraphIndex};

    for options in [
        &[][..],
        &["--ref-format=reftable"][..],
        &["--object-format=sha256"][..],
    ] {
        let fixture = Fixture::new(options);
        let git = Git::default();
        let cancel = CancellationToken::new();
        let root = fixture.commit();
        let tree = fixture.run(&["rev-parse", "HEAD^{tree}"]);
        let mut parents = vec![root.clone()];
        for index in 1..8 {
            parents.push(fixture.run(&["commit-tree", &tree, "-m", &format!("parent {index}")]));
        }
        let mut args = vec!["commit-tree", &tree, "-m", "eight-parent merge"];
        for parent in &parents {
            args.extend(["-p", parent]);
        }
        let tip = fixture.run(&args);
        fixture.run(&["update-ref", "refs/heads/main", &tip]);
        let parent_line = fixture.run(&["rev-list", "--parents", "-1", &tip]);
        fixture.run(&["branch", "alias", &tip]);
        fixture.run(&["tag", "-a", "label", "-m", "fixture tag", &tip]);
        fixture.run(&["replace", &tip, &root]);

        let (pins, commits) = git
            .graph_history(&fixture.repository, &cancel)
            .await
            .unwrap();
        let index = GraphIndex::build(pins, commits, None, || false).unwrap();
        let page = index.page(None, 50).unwrap();
        assert_eq!(page.rows.len(), 9);
        let row = &page.rows[0];
        assert_eq!(row.commit.id.as_str(), tip);
        let expected: Vec<_> = parent_line.split_whitespace().skip(1).collect();
        assert_eq!(
            row.commit
                .parents
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(row.parents[0].kind, EdgeKind::Parent);
        assert_eq!(row.labels.len(), 3);
        assert!(!index.is_partial());

        let git_dir = &index.pins().location.git_dir;
        std::fs::write(git_dir.join("shallow"), format!("{tip}\n")).unwrap();
        let (pins, commits) = git
            .graph_history(&fixture.repository, &cancel)
            .await
            .unwrap();
        let shallow = GraphIndex::build(pins, commits, None, || false).unwrap();
        let page = shallow.page(None, 50).unwrap();
        assert!(shallow.is_partial());
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0].parents[0].kind, EdgeKind::Shallow);
        assert_eq!(page.rows[0].commit.parents[0].as_str(), root);
        assert_eq!(
            shallow
                .page(Some(index.locate(&row.commit.id).unwrap()), 50)
                .unwrap_err(),
            arlott_application::graph::PageError::StaleCursor
        );
    }
}

#[tokio::test]
async fn graph_history_keeps_missing_parent_and_rebuilds_after_ref_movement() {
    use arlott_application::graph::{EdgeKind, GraphIndex};

    let fixture = Fixture::new(&[]);
    let git = Git::default();
    let cancel = CancellationToken::new();
    let root = fixture.commit();
    let tip = fixture.commit();
    let sibling = fixture.temp.path().join("linked graph");
    fixture.run(&[
        "worktree",
        "add",
        "--detach",
        sibling.to_str().unwrap(),
        &root,
    ]);
    let (linked, _) = git.graph_history(&sibling, &cancel).await.unwrap();
    assert!(matches!(linked.head, Head::Detached { commit } if commit.as_str() == root));

    let (pins, commits) = git
        .graph_history(&fixture.repository, &cancel)
        .await
        .unwrap();
    let first = GraphIndex::build(pins, commits, None, || false).unwrap();
    assert_eq!(linked.location.common_dir, first.pins().location.common_dir);
    fixture.run(&["reset", "--hard", &root]);
    let (pins, commits) = git
        .graph_history(&fixture.repository, &cancel)
        .await
        .unwrap();
    let moved = GraphIndex::build(pins, commits, None, || false).unwrap();
    let tip_id = &first.page(None, 50).unwrap().rows[0].commit.id;
    assert_eq!(
        moved.locate(tip_id),
        Err(arlott_application::graph::LocateError::OutsideHistory)
    );
    assert_eq!(
        moved.page(None, 50).unwrap().rows[0].commit.id.as_str(),
        root
    );

    fixture.run(&["reset", "--hard", &tip]);
    let git_dir = &first.pins().location.git_dir;
    std::fs::remove_file(git_dir.join("objects").join(&root[..2]).join(&root[2..])).unwrap();
    let (pins, commits) = git
        .graph_history(&fixture.repository, &cancel)
        .await
        .unwrap();
    let missing = GraphIndex::build(pins, commits, None, || false).unwrap();
    let page = missing.page(None, 50).unwrap();
    assert!(missing.is_partial());
    assert_eq!(page.rows[0].commit.parents[0].as_str(), root);
    assert_eq!(page.rows[0].parents[0].kind, EdgeKind::Missing);

    cancel.cancel();
    assert!(matches!(
        git.graph_history(&fixture.repository, &cancel).await,
        Err(GitError::Process(ProcessError::Cancelled))
    ));
}

#[tokio::test]
async fn reftable_batch_preserves_a_missing_parent() {
    use arlott_application::graph::{EdgeKind, GraphIndex};

    let fixture = Fixture::new(&["--ref-format=reftable"]);
    let root = fixture.commit();
    let tip = fixture.commit();
    let git = Git::default();
    let cancel = CancellationToken::new();
    let location = git.discover(&fixture.repository, &cancel).await.unwrap();
    std::fs::remove_file(
        location
            .common_dir
            .join("objects")
            .join(&root[..2])
            .join(&root[2..]),
    )
    .unwrap();
    let (pins, commits) = git
        .graph_history(&fixture.repository, &cancel)
        .await
        .unwrap();
    let index = GraphIndex::build(pins, commits, None, || false).unwrap();
    let page = index.page(None, 50).unwrap();
    assert!(index.is_partial());
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].commit.id.as_str(), tip);
    assert_eq!(page.rows[0].commit.parents[0].as_str(), root);
    assert_eq!(page.rows[0].parents[0].kind, EdgeKind::Missing);
}

#[tokio::test]
async fn graph_history_rejects_a_walk_over_the_snapshot_memory_budget() {
    use arlott_application::graph::history_memory_bytes;

    for options in [&[][..], &["--ref-format=reftable"][..]] {
        let fixture = Fixture::new(options);
        fixture.commit();
        for index in 0..19 {
            fixture.run(&["commit", "--allow-empty", "-m", &format!("commit {index}")]);
        }
        let git = Git::default();
        let cancel = CancellationToken::new();
        let (pins, commits) = git
            .graph_history_within(&fixture.repository, &cancel, usize::MAX)
            .await
            .unwrap();
        assert_eq!(commits.len(), 20);
        let limit = history_memory_bytes(&pins, &commits[..8]);
        assert!(matches!(
            git.graph_history_within(&fixture.repository, &cancel, limit)
                .await,
            Err(GitError::GraphMemoryLimit)
        ));
        let sufficient = history_memory_bytes(&pins, &commits).saturating_mul(3);
        let (_, accepted) = git
            .graph_history_within(&fixture.repository, &cancel, sufficient)
            .await
            .unwrap();
        assert_eq!(accepted.len(), 20);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_interrupts_a_running_reftable_batch() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let fixture = Fixture::new(&["--ref-format=reftable"]);
    fixture.commit();
    let wrapper = fixture.temp.path().join("git-wrapper");
    fs::write(
        &wrapper,
        concat!(
            "#!/bin/sh\n",
            "if [ \"$1\" = cat-file ] && [ \"$2\" = --batch ]; then\n",
            "  : > batch-started || exit 1\n  exec sleep 60\nfi\n",
            "exec git \"$@\"\n",
        ),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let git = Git::new(wrapper, Duration::from_secs(45));
    let cancel = CancellationToken::new();
    let marker = fixture.repository.join("batch-started");
    let history = git.graph_history(&fixture.repository, &cancel);
    tokio::pin!(history);
    tokio::select! {
        result = &mut history => panic!("graph ended before entering the batch: {result:?}"),
        started = tokio::time::timeout(Duration::from_secs(20), async {
            while !marker.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }) => started.expect("batch process started"),
    }
    cancel.cancel();
    let result = tokio::time::timeout(Duration::from_secs(5), history)
        .await
        .expect("cancelled batch exits promptly");
    assert!(matches!(
        result,
        Err(GitError::Process(ProcessError::Cancelled))
    ));
}

#[tokio::test]
#[ignore = "run explicitly to measure local Git ingestion and the first page"]
async fn packed_graph_first_page_cost() {
    use arlott_application::graph::GraphIndex;
    use std::{
        io::{BufWriter, Write},
        process::Stdio,
        time::Instant,
    };

    let options = if std::env::var_os("ARLOTT_GRAPH_REFTABLE").is_some() {
        &["--ref-format=reftable"][..]
    } else {
        &[]
    };
    let fixture = Fixture::new(options);
    let count = std::env::var("ARLOTT_GRAPH_FIXTURE_ROWS").map_or(100_000, |value| {
        value.parse::<usize>().expect("fixture row count")
    });
    let mut importer = Command::new("git")
        .current_dir(&fixture.repository)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            fixture.temp.path().join("empty-global"),
        )
        .args(["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .spawn()
        .expect("start fixture import");
    {
        let mut input = BufWriter::new(importer.stdin.take().expect("import input"));
        for index in 1..=count {
            let subject = format!("fixture commit {index}");
            writeln!(input,
                "commit refs/heads/main\ncommitter Fixture <fixture@example.invalid> 946684800 +0000\ndata {}\n{subject}\n",
                subject.len(),
            ).expect("write fixture commit");
        }
        input.flush().expect("flush fixture import");
    }
    assert!(importer.wait().expect("finish fixture import").success());

    let git = Git::new("git", Duration::from_secs(120));
    let cancel = CancellationToken::new();
    for pass in ["first", "second"] {
        let start = Instant::now();
        let (pins, commits) = git
            .graph_history(&fixture.repository, &cancel)
            .await
            .unwrap();
        assert_eq!(commits.len(), count);
        let read = start.elapsed();
        let layout_start = Instant::now();
        let graph = GraphIndex::build(pins, commits, None, || false).unwrap();
        let layout = layout_start.elapsed();
        let page_start = Instant::now();
        let page = graph.page(None, 100).unwrap();
        let first_page = page_start.elapsed();
        assert_eq!(page.rows.len(), count.min(100));
        assert_eq!(
            page.rows[0].commit.subject,
            format!("fixture commit {count}")
        );
        println!(
            "{pass} read {read:?}, layout {layout:?}, page {first_page:?}, total {:?}",
            start.elapsed()
        );
    }
}

#[tokio::test]
async fn graph_queries_use_pinned_objects_and_literal_paths() {
    let fixture = Fixture::new(&[]);
    let git = Git::default();
    let cancel = CancellationToken::new();
    let root = fixture.commit();
    std::fs::write(fixture.repository.join("selected.txt"), "fixture\n").unwrap();
    fixture.run(&["add", "--", "selected.txt"]);
    let tip = fixture.commit();
    let (pins, commits) = git
        .graph_history(&fixture.repository, &cancel)
        .await
        .unwrap();
    assert!(
        commits
            .iter()
            .all(|commit| commit.author == "Arlott Fixture")
    );
    let root_id = arlott_application::git::ObjectId::from_hex(&root).unwrap();
    let tip_id = arlott_application::git::ObjectId::from_hex(&tip).unwrap();
    fixture.run(&["reset", "--hard", &root]);
    assert_eq!(
        git.graph_path_matches(&pins, "selected.txt", None, &cancel)
            .await
            .unwrap(),
        std::collections::HashSet::from([tip_id.clone()])
    );
    assert!(
        git.graph_path_matches(&pins, "*.txt", Some(&tip_id), &cancel)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        git.graph_path_matches_within(&pins, "selected.txt", None, &cancel, 1)
            .await,
        Err(GitError::GraphMemoryLimit)
    ));
    assert_eq!(
        git.graph_changed_paths(&pins, Some(&root_id), &tip_id, &cancel)
            .await
            .unwrap(),
        vec![b"selected.txt".to_vec()]
    );
    assert!(
        git.graph_message(&pins, tip_id, &cancel)
            .await
            .unwrap()
            .starts_with(b"fixture:")
    );
}

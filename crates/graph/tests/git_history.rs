use arlott_application::{git::ObjectId, graph::History};
use arlott_git::{CancellationToken, Git, GitError, ProcessError};
use arlott_graph::{Graph, PageError, ParentEdge, Visibility};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufWriter, Write},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use tempfile::TempDir;

struct Fixture {
    temp: TempDir,
}

impl Fixture {
    fn new(options: &[&str]) -> Self {
        let temp = tempfile::tempdir().expect("temporary repository");
        let fixture = Self { temp };
        let mut args = vec!["init", "--initial-branch=main", "--template="];
        args.extend_from_slice(options);
        fixture.run(&args);
        fixture
    }

    fn git(&self, directory: &Path) -> Command {
        let mut git = Command::new("git");
        for (name, _) in std::env::vars_os() {
            if name
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("GIT_")
            {
                git.env_remove(name);
            }
        }
        git.current_dir(directory)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.path().join("empty-git-config"))
            .env("GIT_AUTHOR_NAME", "Graph Fixture")
            .env("GIT_COMMITTER_NAME", "Graph Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .env("GIT_AUTHOR_DATE", "1700000000 +0000")
            .env("GIT_COMMITTER_DATE", "1700000000 +0000")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .args(["-c", "commit.gpgSign=false", "-c", "tag.gpgSign=false"]);
        git
    }

    fn path(&self) -> &Path {
        self.temp.path()
    }

    fn run(&self, args: &[&str]) -> String {
        let output = self.git(self.path()).args(args).output().expect("run Git");
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .expect("fixture output")
            .trim_end()
            .to_owned()
    }

    fn commit(&self, parents: &[&str], subject: &str) -> String {
        let tree = self.run(&["mktree"]);
        let mut args = vec!["commit-tree", &tree, "-m", subject];
        for parent in parents {
            args.extend(["-p", parent]);
        }
        self.run(&args)
    }
}

fn parent_map(history: &History) -> BTreeMap<&str, Vec<&str>> {
    history
        .commits
        .iter()
        .map(|commit| {
            (
                commit.id.as_str(),
                commit.parents.iter().map(ObjectId::as_str).collect(),
            )
        })
        .collect()
}

#[tokio::test]
async fn gitoxide_and_reftable_match_git_parents_for_pinned_octopus_history() {
    for flags in [
        &[][..],
        &["--object-format=sha256"][..],
        &["--ref-format=reftable"][..],
    ] {
        if flags.contains(&"--ref-format=reftable")
            && !Command::new("git")
                .args(["init", "-h"])
                .output()
                .expect("git help")
                .stdout
                .windows(b"--ref-format".len())
                .any(|part| part == b"--ref-format")
        {
            continue;
        }
        let fixture = Fixture::new(flags);
        let root = fixture.commit(&[], "root");
        let side: Vec<_> = (0..8)
            .map(|branch| fixture.commit(&[&root], &format!("side {branch}")))
            .collect();
        let parents: Vec<_> = side.iter().map(String::as_str).collect();
        let merge = fixture.commit(&parents, "merge");
        let detached = fixture.commit(&[], "detached");
        fixture.run(&["update-ref", "refs/heads/main", &merge]);
        fixture.run(&["branch", "alias", &merge]);
        fixture.run(&["tag", "-a", "-m", "annotated", "v1", &merge]);
        fixture.run(&["tag", "-a", "-m", "nested", "v2", "v1"]);
        fixture.run(&["replace", &root, &detached]);
        fixture.run(&["update-ref", "refs/remotes/example/topic", &side[1]]);
        fixture.run(&["switch", "--detach", &detached]);
        let history = Git::default()
            .graph_history(fixture.path(), &CancellationToken::new())
            .await
            .expect("pinned graph");
        let raw = fixture.run(&["rev-list", "--all", "--parents"]);
        let expected: BTreeMap<_, Vec<_>> = raw
            .lines()
            .map(|line| {
                let mut fields = line.split(' ');
                (fields.next().expect("commit ID"), fields.collect())
            })
            .collect();
        assert_eq!(parent_map(&history), expected);
        assert!(
            history
                .source
                .tips
                .keys()
                .all(|name| !name.starts_with("refs/replace/"))
        );
        let nested = &history.source.tips["refs/tags/v2"];
        assert_eq!(nested.commit.as_str(), merge);
        assert_eq!(
            nested.object.as_str(),
            fixture.run(&["rev-parse", "refs/tags/v2"])
        );

        let graph = Graph::build(history, Visibility::All, || false).expect("indexed graph");
        let page = graph.page(None, 50, || false).expect("window");
        let positions: BTreeMap<_, _> = page
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| (row.commit.id.as_str(), index))
            .collect();
        for row in page.rows {
            for parent in &row.commit.parents {
                assert!(positions[row.commit.id.as_str()] < positions[parent.as_str()]);
            }
        }
        let merge_row = &page.rows[positions[merge.as_str()]];
        assert_eq!(
            merge_row.refs,
            [
                "refs/heads/alias",
                "refs/heads/main",
                "refs/tags/v1",
                "refs/tags/v2"
            ]
        );
        assert_eq!(merge_row.parents.len(), 8);
    }
}

#[tokio::test]
async fn shallow_and_missing_parent_edges_keep_the_raw_parent_id() {
    let source = Fixture::new(&[]);
    let root = source.commit(&[], "root");
    let tip = source.commit(&[&root], "tip");
    source.run(&["update-ref", "refs/heads/main", &tip]);
    let shallow = tempfile::tempdir().expect("shallow repository");
    let output = source
        .git(shallow.path())
        .args(["clone", "--no-local", "--depth", "1"])
        .arg(source.path())
        .arg(".")
        .output()
        .expect("clone shallow");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let git = Git::default();
    let cancel = CancellationToken::new();
    let shallow_history = git
        .graph_history(shallow.path(), &cancel)
        .await
        .expect("shallow graph");
    assert_eq!(
        shallow_history.source.shallow,
        BTreeSet::from([ObjectId::from_hex(&tip).expect("tip ID")])
    );
    assert_eq!(parent_map(&shallow_history)[tip.as_str()], [&root]);
    let shallow_graph =
        Graph::build(shallow_history, Visibility::All, || false).expect("shallow layout");
    let page = shallow_graph.page(None, 1, || false).expect("page");
    assert!(page.partial_history);
    assert_eq!(page.rows[0].parents, [ParentEdge::Shallow]);

    let (fanout, path) = root.split_at(2);
    std::fs::remove_file(source.path().join(".git/objects").join(fanout).join(path))
        .expect("remove fixture parent");
    let missing = git
        .graph_history(source.path(), &cancel)
        .await
        .expect("partial graph");
    assert_eq!(parent_map(&missing)[tip.as_str()], [&root]);
    assert_eq!(
        missing.missing_parents,
        BTreeSet::from([ObjectId::from_hex(&root).expect("parent ID")])
    );
    let graph = Graph::build(missing, Visibility::All, || false).expect("partial layout");
    let page = graph.page(None, 1, || false).expect("page");
    assert!(page.partial_history);
    assert_eq!(page.rows[0].parents, [ParentEdge::Missing]);

    std::fs::write(
        source.path().join(".git/objects").join(fanout).join(path),
        b"corrupt",
    )
    .expect("corrupt fixture parent");
    assert!(matches!(
        git.graph_history(source.path(), &cancel).await,
        Err(GitError::ObjectRead(_))
    ));
}

#[tokio::test]
async fn worktree_head_is_scoped_and_a_forced_update_invalidates_the_cursor() {
    let fixture = Fixture::new(&[]);
    let main = fixture.commit(&[], "main");
    fixture.run(&["update-ref", "refs/heads/main", &main]);
    let second = fixture.commit(&[], "second");
    let path = fixture.path().join("linked checkout");
    fixture.run(&[
        "worktree",
        "add",
        "--detach",
        path.to_str().expect("worktree path"),
        &second,
    ]);
    let reader = Git::default();
    let cancel = CancellationToken::new();
    let linked = reader
        .graph_history(&path, &cancel)
        .await
        .expect("linked graph");
    let original = reader
        .graph_history(fixture.path(), &cancel)
        .await
        .expect("main graph");
    assert_eq!(
        linked.source.location.common_dir,
        original.source.location.common_dir
    );
    assert_ne!(linked.source.head, original.source.head);
    assert!(parent_map(&linked).contains_key(second.as_str()));
    assert!(!parent_map(&original).contains_key(second.as_str()));
    let old = Graph::build(original, Visibility::All, || false).expect("old layout");
    let cursor = old
        .locate(&ObjectId::from_hex(&main).expect("old ID"))
        .expect("old cursor");

    fixture.run(&["update-ref", "refs/heads/main", &second]);
    let new = reader
        .graph_history(fixture.path(), &cancel)
        .await
        .expect("updated graph");
    assert!(!parent_map(&new).contains_key(main.as_str()));
    let new = Graph::build(new, Visibility::All, || false).expect("updated layout");
    assert_eq!(
        new.page(Some(cursor), 1, || false),
        Err(PageError::StaleCursor)
    );
    cancel.cancel();
    assert!(matches!(
        reader.graph_history(&path, &cancel).await,
        Err(GitError::Process(ProcessError::Cancelled))
    ));
}

#[tokio::test]
#[ignore = "generates packed 1k, 100k and 1M-commit histories for profiling"]
async fn profile_graph_first_page() {
    let counts = match std::env::var("ARLOTT_GRAPH_PROFILE_COUNT") {
        Ok(value) => vec![value.parse().expect("profile fixture size")],
        Err(std::env::VarError::NotPresent) => vec![1_000, 100_000, 1_000_000],
        Err(error) => panic!("invalid profile fixture size: {error}"),
    };
    for count in counts {
        let fixture = Fixture::new(&[]);
        let mut child = fixture
            .git(fixture.path())
            .args(["fast-import", "--quiet", "--date-format=raw"])
            .stdin(Stdio::piped())
            .spawn()
            .expect("fast-import");
        {
            let mut input = BufWriter::new(child.stdin.take().expect("fast-import input"));
            for index in 0..count {
                // Use Git's implicit first parent and repeat a commit timestamp to exercise ties.
                let message = format!("fixture {index}");
                write!(input, "commit refs/heads/main\ncommitter Graph Fixture <fixture@example.invalid> 1700000000 +0000\ndata {}\n{message}\n\n", message.len()).expect("write fixture");
            }
            writeln!(input, "done").expect("finish input");
            input.flush().expect("flush fixture");
        }
        assert!(child.wait().expect("import fixture").success());

        for run in ["first", "repeat"] {
            let begin = Instant::now();
            let history = Git::new("git", Duration::from_secs(120))
                .graph_history(fixture.path(), &CancellationToken::new())
                .await
                .expect("read packed history");
            let read = begin.elapsed();
            let index = Instant::now();
            let graph =
                Graph::build(history, Visibility::All, || false).expect("index packed history");
            let build = index.elapsed();
            let window = Instant::now();
            let page = graph.page(None, 100, || false).expect("first page");
            let page_time = window.elapsed();
            assert_eq!(graph.len(), count);
            assert_eq!(page.rows.len(), 100);
            let final_page = graph
                .page(graph.cursor_at(count - 1), 1, || false)
                .expect("last page");
            assert!(final_page.next.is_none());
            eprintln!(
                "{count} {run}: read {read:?}, index {build:?}, window {page_time:?}, first page total {:?}",
                begin.elapsed()
            );
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn movement_between_observations_rejects_the_snapshot() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let fixture = Fixture::new(&[]);
    let old = fixture.commit(&[], "old");
    let new = fixture.commit(&[], "new");
    fixture.run(&["update-ref", "refs/heads/main", &old]);

    let wrapper = fixture.path().join("git-wrapper");
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = for-each-ref ] && [ ! -e moved-ref ]; then\n  git \"$@\" || exit $?\n  git update-ref refs/heads/main {} || exit $?\n  touch moved-ref\nelse\n  exec git \"$@\"\nfi\n",
        new,
    );
    fs::write(&wrapper, script).expect("Git wrapper");
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).expect("executable wrapper");
    let git = Git::new(wrapper, Duration::from_secs(5));
    assert!(matches!(
        git.graph_history(fixture.path(), &CancellationToken::new())
            .await,
        Err(GitError::Changed)
    ));
}
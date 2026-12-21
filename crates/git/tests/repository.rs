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

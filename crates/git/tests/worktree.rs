use arlott_git::{
    CancellationToken, DEFAULT_MINIMUM_FREE_BYTES, Git, GitError, WorktreeBlocker, WorktreeCleanup,
    WorktreeError,
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    base: PathBuf,
    repository: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temporary checkout");
        let base = dunce::canonicalize(temp.path()).expect("canonical temporary directory");
        let repository = base.join("main checkout");
        fs::create_dir(&repository).expect("main directory");
        let fixture = Self {
            _temp: temp,
            base,
            repository,
        };
        fixture.run(&["init", "--initial-branch=main", "--template="]);
        fixture.run(&["config", "core.autocrlf", "false"]);
        fixture
    }

    fn run(&self, args: &[&str]) -> String {
        self.run_in(&self.repository, args)
    }

    fn run_in(&self, cwd: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(cwd)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.base.join("empty-global"))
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
            "git {args:?} in {cwd:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .expect("text fixture output")
            .trim_end()
            .to_owned()
    }

    fn commit_file(&self, name: &str, content: &str) -> String {
        fs::write(self.repository.join(name), content).expect("fixture file");
        self.run(&["add", "--", name]);
        self.run(&["commit", "-m", "fixture: add file"]);
        self.run(&["rev-parse", "HEAD"])
    }

    fn root(&self, name: &str) -> PathBuf {
        let root = self.base.join(name);
        fs::create_dir(&root).expect("worktree root");
        root
    }
}

fn same_existing_path(actual: &Path, expected: &Path) -> bool {
    fs::canonicalize(actual).expect("resolve Git path")
        == fs::canonicalize(expected).expect("resolve fixture path")
}

fn cleanup_blockers(preview: &WorktreeCleanup) -> &[WorktreeBlocker] {
    &preview.blockers
}

#[tokio::test]
async fn opens_a_hotfix_worktree_while_a_dirty_feature_checkout_is_preserved() {
    let fixture = Fixture::new();
    let base = fixture.commit_file("base.txt", "base\n");
    let git = Git::default();
    let cancel = CancellationToken::new();
    let root = fixture.root("worktrees");

    let initial = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect main");
    let feature_path = root.join("feature");
    let preview = git
        .preview_worktree_open(&initial, &root, &feature_path, "feature/demo", &cancel)
        .await
        .expect("preview feature");
    assert_eq!(preview.path, feature_path);
    assert_eq!(preview.branch, "feature/demo");
    assert_eq!(preview.head.as_str(), base);
    assert_eq!(preview.space.required_bytes, DEFAULT_MINIMUM_FREE_BYTES);
    assert!(preview.space.available_bytes >= preview.space.required_bytes);
    assert!(!feature_path.exists());
    assert_eq!(
        git.inspect(&fixture.repository, &cancel)
            .await
            .expect("unchanged after preview"),
        initial
    );
    let feature = git
        .open_worktree(&initial, &root, &feature_path, "feature/demo", &cancel)
        .await
        .expect("open feature");
    assert_eq!(feature.path, feature_path);
    assert_eq!(feature.branch, "feature/demo");
    assert_eq!(feature.head.as_str(), base);
    assert_eq!(feature.space.required_bytes, preview.space.required_bytes);
    assert!(feature.space.available_bytes > 0);
    assert_eq!(feature.snapshot.worktrees.len(), 2);
    assert_eq!(
        fs::read_to_string(feature_path.join("base.txt")).expect("feature file"),
        "base\n"
    );

    fs::write(feature_path.join("staged.txt"), "staged\n").expect("staged file");
    fixture.run_in(&feature_path, &["add", "--", "staged.txt"]);
    fs::write(feature_path.join("base.txt"), "local edit\n").expect("local edit");
    fs::write(feature_path.join("notes.tmp"), "untracked\n").expect("untracked file");
    let status_before = fixture.run_in(
        &feature_path,
        &["status", "--porcelain=v1", "--untracked-files=all"],
    );
    let staged_before = fixture.run_in(&feature_path, &["show", ":staged.txt"]);

    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect main after sibling edits");
    let hotfix_path = root.join("hotfix");
    let hotfix = git
        .open_worktree(&expected, &root, &hotfix_path, "hotfix/urgent", &cancel)
        .await
        .expect("open hotfix while sibling is dirty");
    assert_eq!(hotfix.head.as_str(), base);
    assert_eq!(hotfix.snapshot.worktrees.len(), 3);
    assert!(hotfix.snapshot.worktrees.iter().any(|worktree| {
        worktree.branch.as_deref() == Some("feature/demo")
            && same_existing_path(&worktree.path, &feature_path)
    }));
    assert!(hotfix.snapshot.worktrees.iter().any(|worktree| {
        worktree.branch.as_deref() == Some("hotfix/urgent")
            && same_existing_path(&worktree.path, &hotfix_path)
    }));
    assert_eq!(
        fs::read_to_string(feature_path.join("base.txt")).expect("preserved edit"),
        "local edit\n"
    );
    assert_eq!(
        fs::read_to_string(feature_path.join("notes.tmp")).expect("preserved untracked"),
        "untracked\n"
    );
    assert_eq!(
        fixture.run_in(&feature_path, &["show", ":staged.txt"]),
        staged_before
    );
    assert_eq!(
        fixture.run_in(
            &feature_path,
            &["status", "--porcelain=v1", "--untracked-files=all"],
        ),
        status_before
    );
    assert_eq!(
        fixture.run_in(&feature_path, &["rev-parse", "--abbrev-ref", "HEAD"],),
        "feature/demo"
    );
    assert_eq!(
        fixture.run_in(
            &fixture.repository,
            &["status", "--porcelain=v1", "--untracked-files=all"],
        ),
        ""
    );

    let fresh = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect current");
    let occupied_path = root.join("occupied-branch");
    assert!(matches!(
        git.open_worktree(
            &fresh,
            &root,
            &occupied_path,
            "feature/demo",
            &cancel,
        )
        .await,
        Err(WorktreeError::BranchOccupied(branch)) if branch == "feature/demo"
    ));
    assert!(!occupied_path.exists());

    fixture.run(&["branch", "existing", &base]);
    let fresh = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect");
    let existing_path = root.join("existing");
    assert!(matches!(
        git.open_worktree(&fresh, &root, &existing_path, "existing", &cancel)
            .await,
        Err(WorktreeError::BranchExists(branch)) if branch == "existing"
    ));
    assert!(!existing_path.exists());

    let taken = root.join("taken");
    fs::create_dir(&taken).expect("occupied destination");
    let fresh = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect");
    assert!(matches!(
        git.open_worktree(&fresh, &root, &taken, "feature/new", &cancel,)
            .await,
        Err(WorktreeError::PathOccupied)
    ));
    assert!(taken.is_dir());
}

#[tokio::test]
async fn rejects_unsafe_worktree_paths_and_stale_snapshots_before_mutation() {
    let fixture = Fixture::new();
    let base = fixture.commit_file("base.txt", "base\n");
    let git = Git::default();
    let cancel = CancellationToken::new();
    let root = fixture.root("worktrees");
    let snapshot = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect");

    let outside = fixture.base.join("outside");
    fs::create_dir(&outside).expect("outside directory");
    assert!(matches!(
        git.preview_worktree_open(
            &snapshot,
            &root,
            &outside.join("escape"),
            "feature/outside",
            &cancel,
        )
        .await,
        Err(WorktreeError::PathOutsideRoot)
    ));
    assert!(matches!(
        git.open_worktree(
            &snapshot,
            &root,
            &outside.join("escape"),
            "feature/outside",
            &cancel,
        )
        .await,
        Err(WorktreeError::PathOutsideRoot)
    ));
    assert!(!outside.join("escape").exists());

    assert!(matches!(
        git.open_worktree(
            &snapshot,
            &root,
            Path::new("relative"),
            "feature/relative",
            &cancel,
        )
        .await,
        Err(WorktreeError::PathNotAbsolute)
    ));

    let parent_escape = root.join("..").join("escaped");
    assert!(matches!(
        git.open_worktree(&snapshot, &root, &parent_escape, "feature/parent", &cancel,)
            .await,
        Err(WorktreeError::UnsafePath(_))
    ));
    assert!(!fixture.base.join("escaped").exists());

    let taken = root.join("taken");
    fs::write(&taken, "occupied").expect("occupied file");
    assert!(matches!(
        git.open_worktree(&snapshot, &root, &taken, "feature/taken", &cancel)
            .await,
        Err(WorktreeError::PathOccupied)
    ));
    assert_eq!(
        fs::read_to_string(&taken).expect("occupied content"),
        "occupied"
    );

    let existing = root.join("Feature");
    fs::create_dir(&existing).expect("existing case");
    assert!(matches!(
        git.open_worktree(
            &snapshot,
            &root,
            &root.join("feature"),
            "feature/case",
            &cancel,
        )
        .await,
        Err(WorktreeError::UnsafePath(_) | WorktreeError::PathOccupied)
    ));
    assert!(root.join("Feature").is_dir());

    #[cfg(unix)]
    {
        let outside_target = fixture.base.join("symlink-target");
        fs::create_dir(&outside_target).expect("symlink target");
        std::os::unix::fs::symlink(&outside_target, root.join("linked"))
            .expect("symlink inside root");
        assert!(matches!(
            git.open_worktree(
                &snapshot,
                &root,
                &root.join("linked").join("escape"),
                "feature/symlink",
                &cancel,
            )
            .await,
            Err(WorktreeError::UnsafePath(_))
        ));
        assert!(!outside_target.join("escape").exists());
    }

    let low_space_path = root.join("nested").join("low-space");
    match git
        .preview_worktree_open_with_minimum(
            &snapshot,
            &root,
            &low_space_path,
            "feature/low-space",
            u64::MAX,
            &cancel,
        )
        .await
    {
        Err(WorktreeError::InsufficientSpace {
            available,
            required,
        }) => {
            assert!(available < required);
            assert_eq!(required, u64::MAX);
        }
        other => panic!("expected an insufficient-space diagnostic, got {other:?}"),
    }
    assert!(matches!(
        git.open_worktree_with_minimum(
            &snapshot,
            &root,
            &low_space_path,
            "feature/low-space",
            u64::MAX,
            &cancel,
        )
        .await,
        Err(WorktreeError::InsufficientSpace { .. })
    ));
    assert!(!low_space_path.exists());
    assert!(!root.join("nested").exists());
    assert_eq!(
        git.inspect(&fixture.repository, &cancel)
            .await
            .expect("unchanged after space rejection"),
        snapshot
    );
    assert_eq!(fixture.run(&["branch", "--list", "feature/low-space"]), "");
    let nested = root.join("nested").join("feature");
    let opened = git
        .open_worktree(&snapshot, &root, &nested, "feature/nested", &cancel)
        .await
        .expect("open nested worktree");
    assert_eq!(opened.head.as_str(), base);
    assert_eq!(opened.space.required_bytes, DEFAULT_MINIMUM_FREE_BYTES);
    assert!(nested.is_dir());

    let advance = fixture.run(&["commit", "--allow-empty", "-m", "fixture: advance"]);
    assert_ne!(advance, base);
    let stale_path = root.join("stale");
    assert!(matches!(
        git.open_worktree(&snapshot, &root, &stale_path, "feature/stale", &cancel,)
            .await,
        Err(WorktreeError::Git(GitError::Changed))
    ));
    assert!(!stale_path.exists());

    let fresh = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect fresh");
    let preview = git
        .preview_worktree_cleanup(&fresh, &nested, &opened.head, &cancel)
        .await
        .expect("preview drift after main advance");
    assert!(preview.is_removable());
    assert_eq!(preview.observed_head, Some(opened.head.clone()));
}

#[cfg(windows)]
#[tokio::test]
async fn rejects_windows_junctions_as_the_managed_root_or_a_destination_component() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n");
    let root = fixture.root("worktrees");
    let target = root.join("real");
    fs::create_dir(&target).expect("junction target");
    let junction = root.join("linked");
    let output = Command::new("cmd.exe")
        .current_dir(fixture._temp.path().join("worktrees"))
        .args(["/D", "/C", "mklink", "/J", "linked", "real"])
        .output()
        .expect("create a directory junction");
    assert!(
        output.status.success(),
        "mklink failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::canonicalize(&junction).expect("resolve junction"),
        fs::canonicalize(&target).expect("resolve target")
    );

    let git = Git::default();
    let cancel = CancellationToken::new();
    let snapshot = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect");
    let destination = junction.join("nested").join("checkout");
    for managed_root in [&root, &junction] {
        assert!(matches!(
            git.preview_worktree_open(
                &snapshot,
                managed_root,
                &destination,
                "feature/junction",
                &cancel,
            )
            .await,
            Err(WorktreeError::UnsafePath(_))
        ));
        assert!(matches!(
            git.open_worktree(
                &snapshot,
                managed_root,
                &destination,
                "feature/junction",
                &cancel,
            )
            .await,
            Err(WorktreeError::UnsafePath(_))
        ));
    }
    assert!(!target.join("nested").exists());
    assert_eq!(fixture.run(&["branch", "--list", "feature/junction"]), "");
    assert_eq!(
        git.inspect(&fixture.repository, &cancel)
            .await
            .expect("unchanged after junction rejection"),
        snapshot
    );
    // A caller can still supply standard Rust's verbatim spelling. Git only
    // receives a compatible spelling; the space probe uses the original path.
    let verbatim_root = fs::canonicalize(&root).expect("verbatim managed root");
    let verbatim_checkout = verbatim_root.join("safe").join("checkout");
    let opened = git
        .open_worktree(
            &snapshot,
            &verbatim_root,
            &verbatim_checkout,
            "feature/safe",
            &cancel,
        )
        .await
        .expect("open with a verbatim Windows path");
    assert!(verbatim_checkout.is_dir());
    git.remove_worktree(&opened.snapshot, &verbatim_checkout, &opened.head, &cancel)
        .await
        .expect("remove checkout via verbatim path");
    assert!(!verbatim_checkout.exists());
}

#[tokio::test]
async fn previews_and_removes_only_clean_registered_worktrees() {
    let fixture = Fixture::new();
    fs::write(fixture.repository.join(".gitignore"), "ignored/\n").expect("ignore rules");
    fixture.run(&["add", "--", ".gitignore"]);
    fixture.run(&["commit", "-m", "fixture: ignore build output"]);
    let base = fixture.commit_file("base.txt", "base\n");
    let git = Git::default();
    let cancel = CancellationToken::new();
    let root = fixture.root("worktrees");

    let initial = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect main");
    let clean_path = root.join("clean");
    let clean = git
        .open_worktree(&initial, &root, &clean_path, "feature/clean", &cancel)
        .await
        .expect("open clean checkout");
    let preview = git
        .preview_worktree_cleanup(&clean.snapshot, &clean_path, &clean.head, &cancel)
        .await
        .expect("preview clean checkout");
    assert!(preview.is_removable());
    assert!(preview.blockers.is_empty());
    let removed = git
        .remove_worktree(&clean.snapshot, &clean_path, &clean.head, &cancel)
        .await
        .expect("remove clean checkout");
    assert!(!clean_path.exists());
    assert_eq!(removed.worktrees.len(), 1);

    let dirty_path = root.join("dirty");
    let dirty = git
        .open_worktree(&removed, &root, &dirty_path, "feature/dirty", &cancel)
        .await
        .expect("open dirty checkout");
    fs::write(dirty_path.join("untracked.txt"), "keep me\n").expect("untracked file");
    let preview = git
        .preview_worktree_cleanup(&dirty.snapshot, &dirty_path, &dirty.head, &cancel)
        .await
        .expect("preview untracked");
    assert_eq!(cleanup_blockers(&preview), &[WorktreeBlocker::Dirty]);
    assert!(matches!(
        git.remove_worktree(&dirty.snapshot, &dirty_path, &dirty.head, &cancel)
            .await,
        Err(WorktreeError::Dirty)
    ));
    assert!(dirty_path.join("untracked.txt").exists());

    fs::remove_file(dirty_path.join("untracked.txt")).expect("remove untracked");
    fs::write(dirty_path.join("base.txt"), "edited\n").expect("edit tracked file");
    let preview = git
        .preview_worktree_cleanup(&dirty.snapshot, &dirty_path, &dirty.head, &cancel)
        .await
        .expect("preview local edit");
    assert_eq!(cleanup_blockers(&preview), &[WorktreeBlocker::Dirty]);
    assert!(matches!(
        git.remove_worktree(&dirty.snapshot, &dirty_path, &dirty.head, &cancel)
            .await,
        Err(WorktreeError::Dirty)
    ));
    assert_eq!(
        fs::read_to_string(dirty_path.join("base.txt")).expect("preserved edit"),
        "edited\n"
    );

    fs::write(dirty_path.join("staged.txt"), "staged\n").expect("staged file");
    fixture.run_in(&dirty_path, &["add", "--", "staged.txt"]);
    let preview = git
        .preview_worktree_cleanup(&dirty.snapshot, &dirty_path, &dirty.head, &cancel)
        .await
        .expect("preview staged change");
    assert_eq!(cleanup_blockers(&preview), &[WorktreeBlocker::Dirty]);

    fs::write(dirty_path.join("base.txt"), "base\n").expect("restore tracked file");
    fs::remove_file(dirty_path.join("staged.txt")).expect("remove staged worktree file");
    fixture.run_in(&dirty_path, &["reset", "--hard", &base]);
    let ignored_dir = dirty_path.join("ignored");
    fs::create_dir_all(&ignored_dir).expect("ignored directory");
    fs::write(ignored_dir.join("build-output"), "ignored\n").expect("ignored file");
    let preview = git
        .preview_worktree_cleanup(&dirty.snapshot, &dirty_path, &dirty.head, &cancel)
        .await
        .expect("preview ignored file");
    assert_eq!(cleanup_blockers(&preview), &[WorktreeBlocker::Dirty]);
    assert!(matches!(
        git.remove_worktree(&dirty.snapshot, &dirty_path, &dirty.head, &cancel)
            .await,
        Err(WorktreeError::Dirty)
    ));
    assert_eq!(
        fs::read_to_string(ignored_dir.join("build-output")).expect("ignored file preserved"),
        "ignored\n"
    );

    fs::remove_dir_all(&ignored_dir).expect("remove ignored directory");
    let preview = git
        .preview_worktree_cleanup(&dirty.snapshot, &dirty_path, &dirty.head, &cancel)
        .await
        .expect("preview after restore");
    assert!(preview.is_removable());
    let removed = git
        .remove_worktree(&dirty.snapshot, &dirty_path, &dirty.head, &cancel)
        .await
        .expect("remove restored checkout");
    assert!(!dirty_path.exists());

    let locked_path = root.join("locked");
    let locked = git
        .open_worktree(&removed, &root, &locked_path, "feature/locked", &cancel)
        .await
        .expect("open locked checkout");
    fixture.run(&[
        "worktree",
        "lock",
        locked_path.to_str().expect("fixture path"),
    ]);
    let locked_snapshot = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect locked");
    assert!(
        locked_snapshot.worktrees.iter().any(|worktree| {
            same_existing_path(&worktree.path, &locked_path) && worktree.locked
        })
    );
    let preview = git
        .preview_worktree_cleanup(&locked_snapshot, &locked_path, &locked.head, &cancel)
        .await
        .expect("preview locked");
    assert_eq!(cleanup_blockers(&preview), &[WorktreeBlocker::Locked]);
    assert!(matches!(
        git.remove_worktree(&locked_snapshot, &locked_path, &locked.head, &cancel)
            .await,
        Err(WorktreeError::Locked)
    ));
    assert!(locked_path.exists());
    fixture.run(&[
        "worktree",
        "unlock",
        locked_path.to_str().expect("fixture path"),
    ]);
    let unlocked_snapshot = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect unlocked");
    git.remove_worktree(&unlocked_snapshot, &locked_path, &locked.head, &cancel)
        .await
        .expect("remove unlocked checkout");
    assert!(!locked_path.exists());

    let drift_path = root.join("drift");
    let drift = git
        .open_worktree(
            &git.inspect(&fixture.repository, &cancel).await.unwrap(),
            &root,
            &drift_path,
            "feature/drift",
            &cancel,
        )
        .await
        .expect("open drift checkout");
    fs::write(drift_path.join("drift.txt"), "next\n").expect("drift file");
    fixture.run_in(&drift_path, &["add", "--", "drift.txt"]);
    fixture.run_in(&drift_path, &["commit", "-m", "fixture: drift"]);
    let drifted = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect drifted");
    let preview = git
        .preview_worktree_cleanup(&drifted, &drift_path, &drift.head, &cancel)
        .await
        .expect("preview drift");
    assert_eq!(cleanup_blockers(&preview), &[WorktreeBlocker::HeadDrift]);
    assert!(matches!(
        git.remove_worktree(&drifted, &drift_path, &drift.head, &cancel)
            .await,
        Err(WorktreeError::HeadDrift)
    ));
    assert!(drift_path.join("drift.txt").exists());

    let replaced_path = root.join("replaced");
    let replaced = git
        .open_worktree(&drifted, &root, &replaced_path, "feature/replaced", &cancel)
        .await
        .expect("open replaced checkout");
    fs::remove_dir_all(&replaced_path).expect("remove replaced checkout directory");
    fs::create_dir(&replaced_path).expect("plain directory at checkout path");
    fs::write(replaced_path.join("user.txt"), "user content\n").expect("user file");
    let replaced_snapshot = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect replaced");
    let preview = git
        .preview_worktree_cleanup(&replaced_snapshot, &replaced_path, &replaced.head, &cancel)
        .await
        .expect("preview replaced");
    assert_eq!(cleanup_blockers(&preview), &[WorktreeBlocker::Replaced]);
    assert!(matches!(
        git.remove_worktree(&replaced_snapshot, &replaced_path, &replaced.head, &cancel,)
            .await,
        Err(WorktreeError::Replaced)
    ));
    assert_eq!(
        fs::read_to_string(replaced_path.join("user.txt")).expect("user file preserved"),
        "user content\n"
    );

    let stale_path = root.join("stale");
    let stale = git
        .open_worktree(
            &replaced_snapshot,
            &root,
            &stale_path,
            "feature/stale",
            &cancel,
        )
        .await
        .expect("open stale checkout");
    fs::remove_dir_all(&stale_path).expect("remove stale checkout directory");
    let stale_snapshot = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect stale");
    let preview = git
        .preview_worktree_cleanup(&stale_snapshot, &stale_path, &stale.head, &cancel)
        .await
        .expect("preview stale");
    assert!(
        preview
            .blockers
            .contains(&WorktreeBlocker::MissingDirectory)
    );
    assert!(matches!(
        git.remove_worktree(&stale_snapshot, &stale_path, &stale.head, &cancel)
            .await,
        Err(WorktreeError::MissingDirectory)
    ));
    let pruned = git
        .prune_stale_worktrees(&stale_snapshot, &cancel)
        .await
        .expect("prune stale registration");
    assert!(!stale_path.exists());
    assert!(
        pruned
            .worktrees
            .iter()
            .all(|worktree| worktree.branch.as_deref() != Some("feature/stale"))
    );
}

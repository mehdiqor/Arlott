use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    base: PathBuf,
    repository: PathBuf,
    global_config: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temporary root");
        let base = fs::canonicalize(temp.path()).expect("canonical temporary root");
        let repository = base.join("main checkout");
        fs::create_dir(&repository).expect("repository directory");
        let fixture = Self {
            _temp: temp,
            global_config: base.join(".gitconfig"),
            base,
            repository,
        };
        fixture.git_ok(&["init", "--initial-branch=main", "--template="]);
        fixture.git_ok(&["config", "core.autocrlf", "false"]);
        fixture
    }

    fn git_output(&self, cwd: &Path, args: &[&str]) -> Output {
        Command::new("git")
            .current_dir(cwd)
            .env("HOME", &self.base)
            .env("USERPROFILE", &self.base)
            .env("XDG_CONFIG_HOME", &self.base)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &self.global_config)
            .args([
                "-c",
                "user.name=Arlott Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args)
            .output()
            .expect("run Git")
    }

    fn git_ok_in(&self, cwd: &Path, args: &[&str]) -> String {
        let output = self.git_output(cwd, args);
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

    fn git_ok(&self, args: &[&str]) -> String {
        self.git_ok_in(&self.repository, args)
    }

    fn commit_file(&self, name: &str, content: &str) -> String {
        fs::write(self.repository.join(name), content).expect("fixture file");
        self.git_ok(&["add", "--", name]);
        self.git_ok(&["commit", "-m", "fixture: add file"]);
        self.git_ok(&["rev-parse", "HEAD"])
    }

    fn arlott_in(&self, cwd: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_arlott"))
            .current_dir(cwd)
            .env("HOME", &self.base)
            .env("USERPROFILE", &self.base)
            .env("XDG_CONFIG_HOME", &self.base)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &self.global_config)
            .stdin(Stdio::null())
            .args(args)
            .output()
            .expect("run Arlott")
    }

    fn arlott(&self, args: &[&str]) -> Output {
        self.arlott_in(&self.repository, args)
    }
}

fn contents(output: &[u8]) -> &str {
    let text = std::str::from_utf8(output).expect("UTF-8 command output");
    assert!(
        !text.contains('\u{1b}'),
        "unexpected terminal escape in redirected output"
    );
    text
}

fn json(output: &Output, exit: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(exit),
        "{}",
        contents(&output.stderr)
    );
    let data: Value = serde_json::from_str(contents(&output.stdout)).expect("one JSON result");
    assert_eq!(data["schemaVersion"], 1);
    assert_eq!(data["exitCode"], exit);
    data
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("UTF-8 fixture path")
}

fn worktree_by_branch<'a>(data: &'a Value, branch: &str) -> &'a Value {
    data["data"]["worktrees"]
        .as_array()
        .expect("worktree list")
        .iter()
        .find(|worktree| worktree["branch"].as_str() == Some(branch))
        .expect("registered worktree branch")
}

#[test]
fn worktree_open_previews_creates_and_preserves_a_dirty_sibling() {
    let fixture = Fixture::new();
    let base = fixture.commit_file("base.txt", "base\n");
    let root = fixture.base.join("worktrees");
    fs::create_dir(&root).expect("worktree root");
    let feature_path = root.join("feature");
    let root_arg = path_str(&root);
    let feature_arg = path_str(&feature_path);

    let preview = json(
        &fixture.arlott(&[
            "worktree",
            "open",
            "--root",
            root_arg,
            "--path",
            feature_arg,
            "--branch",
            "feature/demo",
            "--json",
        ]),
        0,
    );
    assert_eq!(preview["command"], "worktree open");
    assert_eq!(preview["data"]["preview"], true);
    assert_eq!(preview["data"]["changed"], false);
    assert_eq!(preview["data"]["path"], feature_arg);
    assert_eq!(preview["data"]["branch"], "feature/demo");
    assert_eq!(preview["data"]["head"], base);
    assert_eq!(
        preview["data"]["space"]["requiredBytes"],
        arlott_git::DEFAULT_MINIMUM_FREE_BYTES
    );
    assert!(
        preview["data"]["space"]["availableBytes"]
            .as_u64()
            .is_some_and(|available| available >= arlott_git::DEFAULT_MINIMUM_FREE_BYTES)
    );
    assert!(!feature_path.exists());
    let absent = fixture.git_output(
        &fixture.repository,
        &["show-ref", "--verify", "--quiet", "refs/heads/feature/demo"],
    );
    assert_eq!(absent.status.code(), Some(1));

    let opened = json(
        &fixture.arlott(&[
            "worktree",
            "open",
            "--root",
            root_arg,
            "--path",
            feature_arg,
            "--branch",
            "feature/demo",
            "--confirm",
            "--json",
        ]),
        0,
    );
    assert_eq!(opened["data"]["preview"], false);
    assert_eq!(opened["data"]["changed"], true);
    assert_eq!(opened["data"]["path"], feature_arg);
    assert_eq!(opened["data"]["branch"], "feature/demo");
    assert_eq!(opened["data"]["head"], base);
    assert_eq!(
        opened["data"]["space"]["requiredBytes"],
        arlott_git::DEFAULT_MINIMUM_FREE_BYTES
    );
    assert_eq!(
        opened["data"]["worktrees"].as_array().map(Vec::len),
        Some(2)
    );
    assert!(feature_path.is_dir());
    assert_eq!(
        fixture.git_ok_in(&feature_path, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "feature/demo"
    );

    fs::write(feature_path.join("staged.txt"), "staged\n").expect("staged file");
    fixture.git_ok_in(&feature_path, &["add", "--", "staged.txt"]);
    fs::write(feature_path.join("base.txt"), "local edit\n").expect("local edit");
    fs::write(feature_path.join("notes.tmp"), "untracked\n").expect("untracked file");
    let status_before = fixture.git_ok_in(
        &feature_path,
        &["status", "--porcelain=v1", "--untracked-files=all"],
    );
    let staged_before = fixture.git_ok_in(&feature_path, &["show", ":staged.txt"]);

    let hotfix_path = root.join("hotfix");
    let hotfix_arg = path_str(&hotfix_path);
    let hotfix = fixture.arlott(&[
        "worktree",
        "open",
        "--root",
        root_arg,
        "--path",
        hotfix_arg,
        "--branch",
        "hotfix/urgent",
        "--confirm",
    ]);
    assert_eq!(
        hotfix.status.code(),
        Some(0),
        "{}",
        contents(&hotfix.stderr)
    );
    assert_eq!(contents(&hotfix.stdout).trim(), hotfix_arg);
    assert!(hotfix.stderr.is_empty());
    assert!(hotfix_path.is_dir());
    assert_eq!(
        fs::read_to_string(feature_path.join("base.txt")).expect("preserved edit"),
        "local edit\n"
    );
    assert_eq!(
        fs::read_to_string(feature_path.join("notes.tmp")).expect("preserved untracked"),
        "untracked\n"
    );
    assert_eq!(
        fixture.git_ok_in(&feature_path, &["show", ":staged.txt"]),
        staged_before
    );
    assert_eq!(
        fixture.git_ok_in(
            &feature_path,
            &["status", "--porcelain=v1", "--untracked-files=all"],
        ),
        status_before
    );
    assert_eq!(
        fixture.git_ok(&["status", "--porcelain=v1", "--untracked-files=all"]),
        ""
    );

    let list = json(&fixture.arlott(&["worktree", "list", "--json"]), 0);
    assert_eq!(list["command"], "worktree list");
    assert_eq!(list["data"]["worktrees"].as_array().map(Vec::len), Some(3));
    let feature = worktree_by_branch(&list, "feature/demo");
    assert_eq!(feature["path"], feature_arg);
    assert_eq!(feature["head"], base);
    assert_eq!(feature["locked"], false);
    assert_eq!(feature["prunable"], false);
    assert_eq!(
        worktree_by_branch(&list, "hotfix/urgent")["path"],
        hotfix_arg
    );
    let text = fixture.arlott(&["worktree", "list"]);
    assert_eq!(text.status.code(), Some(0));
    let text = contents(&text.stdout);
    assert!(text.contains(feature_arg));
    assert!(text.contains("feature/demo"));
    assert!(text.contains("hotfix/urgent"));

    let outside = fixture.base.join("outside");
    fs::create_dir(&outside).expect("outside directory");
    let escape = outside.join("escape");
    let escaped = fixture.arlott(&[
        "worktree",
        "open",
        "--root",
        root_arg,
        "--path",
        path_str(&escape),
        "--branch",
        "feature/outside",
        "--confirm",
        "--json",
    ]);
    assert_eq!(
        json(&escaped, 4)["diagnostics"][0]["key"],
        "worktree.path_outside_root"
    );
    assert!(!escape.exists());

    let duplicate = fixture.arlott(&[
        "worktree",
        "open",
        "--root",
        root_arg,
        "--path",
        path_str(&root.join("duplicate")),
        "--branch",
        "feature/demo",
        "--confirm",
        "--json",
    ]);
    assert_eq!(
        json(&duplicate, 6)["diagnostics"][0]["key"],
        "worktree.branch_occupied"
    );
    assert!(!root.join("duplicate").exists());

    fixture.git_ok(&["branch", "existing", &base]);
    let existing = fixture.arlott(&[
        "worktree",
        "open",
        "--root",
        root_arg,
        "--path",
        path_str(&root.join("existing")),
        "--branch",
        "existing",
        "--confirm",
        "--json",
    ]);
    assert_eq!(
        json(&existing, 6)["diagnostics"][0]["key"],
        "worktree.branch_exists"
    );
    assert!(!root.join("existing").exists());

    let low_space_path = root.join("nested").join("low-space");
    let minimum = u64::MAX.to_string();
    let low_space = fixture.arlott(&[
        "worktree",
        "open",
        "--root",
        root_arg,
        "--path",
        path_str(&low_space_path),
        "--branch",
        "feature/low-space",
        "--minimum-free-bytes",
        &minimum,
        "--confirm",
        "--json",
    ]);
    let low_space = json(&low_space, 6);
    assert_eq!(
        low_space["diagnostics"][0]["key"],
        "worktree.insufficient_space"
    );
    assert_eq!(
        low_space["diagnostics"][0]["details"]["requiredBytes"],
        u64::MAX
    );
    assert!(
        low_space["diagnostics"][0]["details"]["availableBytes"]
            .as_u64()
            .is_some_and(|available| available < u64::MAX)
    );
    assert!(!low_space_path.exists());
    assert!(!root.join("nested").exists());
    assert_eq!(
        fixture.git_ok(&["branch", "--list", "feature/low-space"]),
        ""
    );
    let text = fixture.arlott(&[
        "worktree",
        "open",
        "--root",
        root_arg,
        "--path",
        path_str(&root.join("preview")),
        "--branch",
        "feature/preview",
    ]);
    assert_eq!(text.status.code(), Some(0), "{}", contents(&text.stderr));
    assert!(contents(&text.stdout).contains("bytes available, minimum"));
    assert!(!root.join("preview").exists());
}

#[test]
fn worktree_remove_previews_blockers_and_requires_the_pinned_head() {
    let fixture = Fixture::new();
    let base = fixture.commit_file("base.txt", "base\n");
    let root = fixture.base.join("worktrees");
    fs::create_dir(&root).expect("worktree root");
    let linked_path = root.join("clean");
    let linked_arg = path_str(&linked_path);
    let opened = json(
        &fixture.arlott(&[
            "worktree",
            "open",
            "--root",
            path_str(&root),
            "--path",
            linked_arg,
            "--branch",
            "feature/clean",
            "--confirm",
            "--json",
        ]),
        0,
    );
    let head = opened["data"]["head"].as_str().expect("opened head");

    fs::write(linked_path.join("untracked.txt"), "keep me\n").expect("untracked file");
    let preview = fixture.arlott(&["worktree", "remove", linked_arg, "--head", head, "--json"]);
    let blocked = json(&preview, 6);
    assert_eq!(blocked["data"]["preview"], true);
    assert_eq!(blocked["data"]["removed"], false);
    assert_eq!(blocked["data"]["removable"], false);
    assert_eq!(blocked["data"]["trackedHead"], head);
    assert_eq!(blocked["data"]["observedHead"], head);
    assert_eq!(blocked["data"]["blockers"], serde_json::json!(["dirty"]));

    let text = fixture.arlott(&["worktree", "remove", linked_arg, "--head", head]);
    assert_eq!(text.status.code(), Some(6));
    assert!(contents(&text.stdout).contains("not removable: dirty"));

    let refused = fixture.arlott(&[
        "worktree",
        "remove",
        linked_arg,
        "--head",
        head,
        "--confirm",
        "--json",
    ]);
    assert_eq!(json(&refused, 6)["diagnostics"][0]["key"], "worktree.dirty");
    assert!(linked_path.join("untracked.txt").exists());

    fs::remove_file(linked_path.join("untracked.txt")).expect("remove untracked file");
    let clean = json(
        &fixture.arlott(&["worktree", "remove", linked_arg, "--head", head, "--json"]),
        0,
    );
    assert_eq!(clean["data"]["removable"], true);
    assert_eq!(clean["data"]["blockers"], serde_json::json!([]));
    let removed = json(
        &fixture.arlott(&[
            "worktree",
            "remove",
            linked_arg,
            "--head",
            head,
            "--confirm",
            "--json",
        ]),
        0,
    );
    assert_eq!(removed["data"]["preview"], false);
    assert_eq!(removed["data"]["removed"], true);
    assert_eq!(removed["data"]["removable"], true);
    assert_eq!(
        removed["data"]["worktrees"].as_array().map(Vec::len),
        Some(1)
    );
    assert!(!linked_path.exists());

    let drift_path = root.join("drift");
    let drift_arg = path_str(&drift_path);
    let opened = json(
        &fixture.arlott(&[
            "worktree",
            "open",
            "--root",
            path_str(&root),
            "--path",
            drift_arg,
            "--branch",
            "feature/drift",
            "--confirm",
            "--json",
        ]),
        0,
    );
    let drift_head = opened["data"]["head"].as_str().expect("drift head");
    assert_eq!(drift_head, base);
    fs::write(drift_path.join("next.txt"), "next\n").expect("drift file");
    fixture.git_ok_in(&drift_path, &["add", "--", "next.txt"]);
    fixture.git_ok_in(&drift_path, &["commit", "-m", "fixture: drift"]);

    let drifted = json(
        &fixture.arlott(&[
            "worktree", "remove", drift_arg, "--head", drift_head, "--json",
        ]),
        6,
    );
    assert_eq!(
        drifted["data"]["blockers"],
        serde_json::json!(["head-drift"])
    );
    let refused = fixture.arlott(&[
        "worktree",
        "remove",
        drift_arg,
        "--head",
        drift_head,
        "--confirm",
        "--json",
    ]);
    assert_eq!(
        json(&refused, 6)["diagnostics"][0]["key"],
        "worktree.head_drift"
    );
    assert!(drift_path.join("next.txt").exists());

    let invalid = fixture.arlott(&[
        "worktree",
        "remove",
        drift_arg,
        "--head",
        "not-an-object-id",
        "--json",
    ]);
    assert_eq!(
        json(&invalid, 2)["diagnostics"][0]["key"],
        "invocation.invalid"
    );
}

#[test]
fn worktree_prune_previews_and_removes_only_stale_registrations() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n");
    let root = fixture.base.join("worktrees");
    fs::create_dir(&root).expect("worktree root");
    let stale_path = root.join("stale");
    let stale_arg = path_str(&stale_path);
    json(
        &fixture.arlott(&[
            "worktree",
            "open",
            "--root",
            path_str(&root),
            "--path",
            stale_arg,
            "--branch",
            "feature/stale",
            "--confirm",
            "--json",
        ]),
        0,
    );
    let unrelated = fixture.base.join("keep");
    fs::create_dir(&unrelated).expect("unrelated directory");
    fs::write(unrelated.join("user.txt"), "keep\n").expect("unrelated file");
    fs::remove_dir_all(&stale_path).expect("remove stale checkout directory");

    let preview = json(&fixture.arlott(&["worktree", "prune", "--json"]), 0);
    assert_eq!(preview["command"], "worktree prune");
    assert_eq!(preview["data"]["preview"], true);
    assert_eq!(preview["data"]["pruned"], false);
    let prunable = preview["data"]["prunableRegistrations"]
        .as_array()
        .expect("prunable registrations");
    assert_eq!(prunable.len(), 1);
    assert_eq!(prunable[0]["path"], stale_arg);
    assert_eq!(prunable[0]["prunable"], true);
    let listed = fixture.git_ok(&["worktree", "list", "--porcelain"]);
    assert!(listed.contains(stale_arg));

    let pruned = json(
        &fixture.arlott(&["worktree", "prune", "--confirm", "--json"]),
        0,
    );
    assert_eq!(pruned["data"]["preview"], false);
    assert_eq!(pruned["data"]["pruned"], true);
    let pruned_registrations = pruned["data"]["prunedRegistrations"]
        .as_array()
        .expect("pruned registrations");
    assert_eq!(pruned_registrations.len(), 1);
    assert_eq!(pruned_registrations[0]["path"], stale_arg);
    assert!(
        pruned["data"]["worktrees"]
            .as_array()
            .expect("remaining worktrees")
            .iter()
            .all(|worktree| worktree["path"].as_str() != Some(stale_arg))
    );
    assert!(!stale_path.exists());
    assert_eq!(
        fs::read_to_string(unrelated.join("user.txt")).expect("unrelated file"),
        "keep\n"
    );
    let listed = fixture.git_ok(&["worktree", "list", "--porcelain"]);
    assert!(!listed.contains(stale_arg));

    let text = fixture.arlott(&["worktree", "prune"]);
    assert_eq!(text.status.code(), Some(0));
    assert!(contents(&text.stdout).contains("No stale worktree registrations"));
    let repeated = json(
        &fixture.arlott(&["worktree", "prune", "--confirm", "--json"]),
        0,
    );
    assert_eq!(
        repeated["data"]["prunedRegistrations"],
        serde_json::json!([])
    );
}

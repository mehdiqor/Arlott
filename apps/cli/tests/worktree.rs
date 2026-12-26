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
        let base = dunce::canonicalize(temp.path()).expect("canonical temporary root");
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

    fn arlott_command(&self, cwd: &Path) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arlott"));
        command
            .current_dir(cwd)
            .env("ARLOTT_STATE_DIR", self.base.join("state"))
            .env("HOME", &self.base)
            .env("USERPROFILE", &self.base)
            .env("XDG_CONFIG_HOME", &self.base)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &self.global_config)
            .stdin(Stdio::null());
        command
    }

    fn arlott_in(&self, cwd: &Path, args: &[&str]) -> Output {
        self.arlott_command(cwd)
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
    let listed_feature = feature["path"].as_str().expect("listed path");
    assert_eq!(
        fs::canonicalize(listed_feature).expect("resolve Git path"),
        fs::canonicalize(&feature_path).expect("resolve fixture path")
    );
    assert_eq!(feature["head"], base);
    assert_eq!(feature["locked"], false);
    assert_eq!(feature["prunable"], false);
    assert_eq!(
        fs::canonicalize(
            worktree_by_branch(&list, "hotfix/urgent")["path"]
                .as_str()
                .expect("listed hotfix")
        )
        .expect("resolve Git path"),
        fs::canonicalize(&hotfix_path).expect("resolve fixture path")
    );
    let text = fixture.arlott(&["worktree", "list"]);
    assert_eq!(text.status.code(), Some(0));
    let text = contents(&text.stdout);
    assert!(text.contains(listed_feature));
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
    let registered = json(&fixture.arlott(&["worktree", "list", "--json"]), 0);
    let registered_path = worktree_by_branch(&registered, "feature/stale")["path"]
        .as_str()
        .expect("listed path");
    assert_eq!(
        fs::canonicalize(registered_path).expect("resolve Git path"),
        fs::canonicalize(&stale_path).expect("resolve fixture path")
    );
    fs::remove_dir_all(&stale_path).expect("remove stale checkout directory");

    let preview = json(&fixture.arlott(&["worktree", "prune", "--json"]), 0);
    assert_eq!(preview["command"], "worktree prune");
    assert_eq!(preview["data"]["preview"], true);
    assert_eq!(preview["data"]["pruned"], false);
    let prunable = preview["data"]["prunableRegistrations"]
        .as_array()
        .expect("prunable registrations");
    assert_eq!(prunable.len(), 1);
    assert_eq!(prunable[0]["path"], registered_path);
    assert_eq!(prunable[0]["prunable"], true);
    let listed = fixture.git_ok(&["worktree", "list", "--porcelain"]);
    assert!(listed.contains(registered_path));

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
    assert_eq!(pruned_registrations[0]["path"], registered_path);
    assert!(
        pruned["data"]["worktrees"]
            .as_array()
            .expect("remaining worktrees")
            .iter()
            .all(|worktree| worktree["path"].as_str() != Some(registered_path))
    );
    assert!(!stale_path.exists());
    assert_eq!(
        fs::read_to_string(unrelated.join("user.txt")).expect("unrelated file"),
        "keep\n"
    );
    let listed = fixture.git_ok(&["worktree", "list", "--porcelain"]);
    assert!(!listed.contains(registered_path));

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

#[test]
fn workflow_approves_hotfix_and_cleanup_with_durable_registry_receipts() {
    use arlott_application::{execution::StepStatus, git::ObjectId};
    use arlott_domain::operation::OperationState;
    use arlott_storage::Storage;

    let fixture = Fixture::new();
    let head = fixture.commit_file("base.txt", "base\n");
    fixture.git_ok(&["branch", "develop"]);
    let root = fixture.base.join("managed worktrees");
    fs::create_dir(&root).expect("worktree root");
    let feature = root.join("feature");
    fixture.git_ok(&["worktree", "add", "-b", "feature/dirty", path_str(&feature)]);
    fs::write(feature.join("base.txt"), "staged change\n").expect("change feature");
    fixture.git_ok_in(&feature, &["add", "base.txt"]);
    fs::write(feature.join("notes"), "keep these\n").expect("feature notes");
    let status_before = fixture.git_ok_in(&feature, &["status", "--porcelain"]);
    let index_before = fixture.git_ok_in(&feature, &["show", ":base.txt"]);

    let config = fixture.base.join("policy.yaml");
    fs::write(&config, "version: 1\nworkflow: {profile: gitflow}\n").expect("fixture policy");
    let hotfix = root.join("hotfix");
    let start = [
        "--json",
        "workflow",
        "start",
        "hotfix.start",
        "--config",
        path_str(&config),
        "--target",
        "hotfix/urgent",
        "--root",
        path_str(&root),
        "--path",
        path_str(&hotfix),
    ];
    let db = fixture.base.join("state").join("operations.sqlite3");
    let preview = json(&fixture.arlott(&start), 0)["data"].clone();
    let digest = preview["bindingDigest"].as_str().expect("approval digest");
    let id = preview["worktreeId"].as_str().expect("worktree ID");
    assert_eq!(preview["head"], head);
    assert_eq!(preview["preview"], true);
    assert!(!db.exists());
    assert!(!hotfix.exists());
    let mut approve = start.to_vec();
    approve.extend(["--approve", "changed"]);
    assert_eq!(
        json(&fixture.arlott(&approve), 6)["diagnostics"][0]["key"],
        "workflow.approval_changed"
    );
    assert!(!db.exists());
    assert!(!hotfix.exists());

    approve.pop();
    approve.push(digest);
    let common = fixture.repository.join(".git");
    let lock = arlott_git::lock_worktree_mutation(&common).expect("hold repository lock");
    assert_eq!(
        json(&fixture.arlott(&approve), 6)["diagnostics"][0]["key"],
        "worktree.busy"
    );
    assert!(!db.exists());
    drop(lock);

    let applied = json(&fixture.arlott(&approve), 0)["data"].clone();
    assert_eq!(applied["preview"], false);
    assert_eq!(applied["worktreeId"], id);
    assert_eq!(fixture.git_ok_in(&hotfix, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        fixture.git_ok_in(&feature, &["status", "--porcelain"]),
        status_before
    );
    assert_eq!(
        fixture.git_ok_in(&feature, &["show", ":base.txt"]),
        index_before
    );
    assert!(
        fixture
            .git_ok(&["worktree", "list", "--porcelain"])
            .lines()
            .all(|line| !line.starts_with("locked"))
    );
    assert_eq!(json(&fixture.arlott(&approve), 0)["data"]["worktreeId"], id);

    let store = Storage::open_read_only(&db).expect("read workflow database");
    let record = store
        .worktree(id)
        .expect("read registry")
        .expect("registered hotfix");
    assert_eq!(record.local_path, path_str(&hotfix));
    assert_eq!(
        record
            .last_head
            .as_deref()
            .and_then(ObjectId::from_hex)
            .expect("registered HEAD")
            .as_str(),
        head
    );
    assert_eq!(
        store
            .operation(id)
            .expect("read operation")
            .expect("open operation")
            .state,
        OperationState::Completed
    );
    assert_eq!(
        store
            .step(id, "open-worktree")
            .expect("read step")
            .expect("applied step")
            .status,
        StepStatus::Applied
    );
    drop(store);

    let clean = [
        "--json",
        "workflow",
        "cleanup",
        id,
        "--config",
        path_str(&config),
    ];
    let cleanup = json(&fixture.arlott(&clean), 0)["data"].clone();
    let cleanup_operation = cleanup["operationId"].as_str().expect("cleanup operation");
    let cleanup_digest = cleanup["bindingDigest"].as_str().expect("cleanup approval");
    let mut confirm = clean.to_vec();
    confirm.extend(["--approve", cleanup_digest]);
    fs::write(hotfix.join("scratch.txt"), "keep me\n").expect("untracked hotfix file");
    assert_eq!(
        json(&fixture.arlott(&confirm), 6)["diagnostics"][0]["details"]["blockers"][0],
        "dirty"
    );
    assert!(hotfix.join("scratch.txt").exists());
    fs::remove_file(hotfix.join("scratch.txt")).expect("remove fixture file");
    fixture.git_ok(&["worktree", "lock", path_str(&hotfix)]);
    assert_eq!(
        json(&fixture.arlott(&confirm), 6)["diagnostics"][0]["details"]["blockers"][0],
        "locked"
    );
    fixture.git_ok(&["worktree", "unlock", path_str(&hotfix)]);

    assert_eq!(json(&fixture.arlott(&confirm), 0)["data"]["preview"], false);
    assert!(!hotfix.exists());
    assert_eq!(fixture.git_ok(&["rev-parse", "hotfix/urgent"]), head);
    assert_eq!(
        fixture.git_ok_in(&feature, &["status", "--porcelain"]),
        status_before
    );
    let store = Storage::open_read_only(db).expect("read workflow database");
    assert!(store.worktree(id).expect("read registry").is_none());
    assert_eq!(
        store
            .step(cleanup_operation, "remove-worktree")
            .expect("read step")
            .expect("applied step")
            .status,
        StepStatus::Applied
    );
    assert_eq!(json(&fixture.arlott(&confirm), 0)["data"]["preview"], false);

    fixture.git_ok(&["branch", "-D", "hotfix/urgent"]);
    let new_preview = json(&fixture.arlott(&start), 0);
    let new_id = new_preview["data"]["worktreeId"]
        .as_str()
        .expect("new worktree ID");
    assert_ne!(new_id, id);
    let new_digest = new_preview["data"]["bindingDigest"]
        .as_str()
        .expect("new approval");
    approve.pop();
    approve.push(new_digest);
    assert_eq!(
        json(&fixture.arlott(&approve), 0)["data"]["worktreeId"],
        new_id
    );
    assert!(hotfix.is_dir());
}

#[cfg(unix)]
#[test]
fn workflow_adopts_worktree_effects_after_process_exit_without_duplicate_writes() {
    use arlott_application::execution::StepStatus;
    use arlott_storage::Storage;
    use std::{
        env,
        os::unix::{fs::PermissionsExt, process::ExitStatusExt},
    };

    let fixture = Fixture::new();
    let head = fixture.commit_file("base.txt", "base\n");
    fixture.git_ok(&["branch", "develop"]);
    let root = fixture.base.join("worktrees");
    fs::create_dir(&root).expect("worktree root");
    let config = fixture.base.join("policy.yaml");
    fs::write(&config, "version: 1\nworkflow: {profile: gitflow}\n").expect("fixture policy");
    let path = root.join("hotfix");
    let start = [
        "--json",
        "workflow",
        "start",
        "hotfix.start",
        "--config",
        path_str(&config),
        "--target",
        "hotfix/recover",
        "--root",
        path_str(&root),
        "--path",
        path_str(&path),
    ];
    let preview = json(&fixture.arlott(&start), 0);
    let operation = preview["data"]["operationId"]
        .as_str()
        .expect("operation ID");
    let digest = preview["data"]["bindingDigest"]
        .as_str()
        .expect("approval digest");
    let mut approve = start.to_vec();
    approve.extend(["--approve", digest]);

    let bin = fixture.base.join("fixture bin");
    fs::create_dir(&bin).expect("bin directory");
    let proxy = bin.join("git");
    fs::write(
        &proxy,
        r#"#!/bin/sh
if [ "$5" = worktree ] && [ "$6" = "$ARLOTT_FIXTURE_EFFECT" ]; then
    if [ "$ARLOTT_FIXTURE_CRASH" = after ]; then
        "$ARLOTT_FIXTURE_REAL_GIT" "$@" || exit $?
    fi
    kill -KILL "$PPID"
    exit 0
fi
exec "$ARLOTT_FIXTURE_REAL_GIT" "$@"
"#,
    )
    .expect("fixture Git proxy");
    fs::set_permissions(&proxy, fs::Permissions::from_mode(0o700)).expect("executable fixture");
    let git = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .expect("locate Git");
    assert!(git.status.success());
    let prefix = env::join_paths(std::iter::once(bin).chain(env::split_paths(
        &env::var_os("PATH").expect("fixture PATH"),
    )))
    .expect("prefixed PATH");
    let crash = |args: &[&str], effect: &str, point: &str| {
        let output = fixture
            .arlott_command(&fixture.repository)
            .env("PATH", &prefix)
            .env("ARLOTT_FIXTURE_REAL_GIT", contents(&git.stdout).trim())
            .env("ARLOTT_FIXTURE_EFFECT", effect)
            .env("ARLOTT_FIXTURE_CRASH", point)
            .args(args)
            .output()
            .expect("run interrupted workflow");
        assert_eq!(
            output.status.signal(),
            Some(9),
            "{}",
            contents(&output.stdout)
        );
    };
    let db = fixture.base.join("state").join("operations.sqlite3");
    crash(&approve, "add", "before");
    assert!(!path.exists());
    assert_eq!(fixture.git_ok(&["branch", "--list", "hotfix/recover"]), "");
    crash(&approve, "add", "after");
    assert_eq!(fixture.git_ok_in(&path, &["rev-parse", "HEAD"]), head);
    let store = Storage::open_read_only(&db).expect("inspect interrupted state");
    assert!(
        store
            .worktree(operation)
            .expect("worktree registry")
            .is_none()
    );
    assert_eq!(
        store
            .step(operation, "open-worktree")
            .expect("step lookup")
            .expect("prepared step")
            .status,
        StepStatus::Prepared
    );
    drop(store);
    assert_eq!(
        json(&fixture.arlott(&approve), 0)["data"]["worktreeId"],
        operation
    );
    assert_eq!(
        fixture
            .git_ok(&["branch", "--list", "hotfix/recover"])
            .lines()
            .count(),
        1
    );
    assert!(
        fixture
            .git_ok(&["worktree", "list", "--porcelain"])
            .lines()
            .all(|line| !line.starts_with("locked"))
    );

    let cleanup = [
        "--json",
        "workflow",
        "cleanup",
        operation,
        "--config",
        path_str(&config),
    ];
    let preview = json(&fixture.arlott(&cleanup), 0);
    let cleanup_operation = preview["data"]["operationId"]
        .as_str()
        .expect("cleanup operation");
    let digest = preview["data"]["bindingDigest"]
        .as_str()
        .expect("cleanup approval");
    let mut approve = cleanup.to_vec();
    approve.extend(["--approve", digest]);
    crash(&approve, "remove", "after");
    assert!(!path.exists());
    let store = Storage::open_read_only(&db).expect("inspect interrupted state");
    assert!(
        store
            .worktree(operation)
            .expect("worktree registry")
            .is_some()
    );
    drop(store);
    assert_eq!(json(&fixture.arlott(&approve), 0)["data"]["preview"], false);
    let store = Storage::open_read_only(db).expect("inspect completed state");
    assert!(
        store
            .worktree(operation)
            .expect("worktree registry")
            .is_none()
    );
    assert_eq!(
        store
            .step(cleanup_operation, "remove-worktree")
            .expect("step lookup")
            .expect("completed step")
            .status,
        StepStatus::Applied
    );
}

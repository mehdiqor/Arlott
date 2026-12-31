use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    repository: PathBuf,
    global_config: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temporary root");
        let root = dunce::canonicalize(temp.path()).expect("canonical temporary root");
        let repository = root.join("repo with space");
        fs::create_dir(&repository).expect("repository directory");
        let fixture = Self {
            _temp: temp,
            root: root.clone(),
            repository,
            global_config: root.join(".gitconfig"),
        };
        fixture.git_ok(&["init", "--initial-branch=main", "--template="]);
        fixture.git_ok(&["config", "core.autocrlf", "false"]);
        fs::create_dir_all(fixture.repository.join(".git/hooks")).expect("default hooks directory");
        fixture
    }

    fn git_output(&self, cwd: &Path, args: &[&str]) -> Output {
        Command::new("git")
            .current_dir(cwd)
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .env("XDG_CONFIG_HOME", &self.root)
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

    fn git_ok(&self, args: &[&str]) -> String {
        let output = self.git_output(&self.repository, args);
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .expect("text fixture output")
            .trim_end()
            .to_owned()
    }

    fn try_git(&self, args: &[&str]) -> Output {
        self.git_output(&self.repository, args)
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

    fn commit_file(&self, name: &str, content: &str) -> String {
        self.commit_file_in(&self.repository, name, content)
    }

    fn commit_file_in(&self, cwd: &Path, name: &str, content: &str) -> String {
        fs::write(cwd.join(name), content).expect("fixture file");
        self.git_ok_in(cwd, &["add", "--", name]);
        self.git_ok_in(cwd, &["commit", "-m", "fixture: add file"]);
        self.git_ok_in(cwd, &["rev-parse", "HEAD"])
    }

    fn local_hooks_path(&self) -> Option<String> {
        let output = self.try_git(&["config", "--local", "--get", "core.hooksPath"]);
        match output.status.code() {
            Some(0) => Some(
                String::from_utf8(output.stdout)
                    .expect("text config")
                    .trim_end_matches(['\r', '\n'])
                    .to_owned(),
            ),
            Some(1) => None,
            other => panic!("unexpected git config status {other:?}"),
        }
    }

    fn global_hooks_path(&self) -> Option<String> {
        let output = self.try_git(&["config", "--global", "--get", "core.hooksPath"]);
        match output.status.code() {
            Some(0) => Some(
                String::from_utf8(output.stdout)
                    .expect("text config")
                    .trim_end_matches(['\r', '\n'])
                    .to_owned(),
            ),
            Some(1) => None,
            other => panic!("unexpected git config status {other:?}"),
        }
    }

    fn worktree_hooks_path(&self, cwd: &Path) -> Option<String> {
        let output = self.git_output(cwd, &["config", "--worktree", "--get", "core.hooksPath"]);
        match output.status.code() {
            Some(0) => Some(
                String::from_utf8(output.stdout)
                    .expect("text config")
                    .trim_end_matches(['\r', '\n'])
                    .to_owned(),
            ),
            Some(1) => None,
            other => panic!("unexpected git worktree config status {other:?}"),
        }
    }

    fn arlott_command(&self, cwd: &Path) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arlott"));
        command
            .current_dir(cwd)
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .env("XDG_CONFIG_HOME", &self.root)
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

fn path_slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn write_hook(directory: &Path, name: &str, contents: &str) -> PathBuf {
    fs::create_dir_all(directory).expect("hook directory");
    let path = directory.join(name);
    fs::write(&path, contents).expect("hook script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .expect("executable hook mode");
    }
    path
}

fn append_hook_script(log: &Path, label: &str) -> String {
    let log = path_slash(log);
    format!("#!/bin/sh\nprintf '%s\\n' '{label}' >> '{log}'\n")
}

fn log_lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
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

#[test]
fn status_reports_uninstalled_hooks_without_writing() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n");
    let config_before = fs::read(fixture.repository.join(".git/config")).expect("config bytes");

    let status = json(&fixture.arlott(&["hooks", "status", "--json"]), 0);
    assert_eq!(status["command"], "hooks status");
    assert_eq!(status["data"]["local"]["state"], "not-installed");
    assert_eq!(status["data"]["worktree"]["state"], "not-installed");
    assert_eq!(status["data"]["global"]["state"], "not-installed");
    assert_eq!(status["data"]["managers"], serde_json::json!([]));
    assert_eq!(status["data"]["findings"], serde_json::json!([]));
    assert_eq!(status["data"]["repair"], Value::Null);
    assert_eq!(status["findings"], serde_json::json!([]));

    let text = fixture.arlott(&["hooks", "status"]);
    assert_eq!(text.status.code(), Some(0));
    assert!(contents(&text.stdout).contains("Local hooks not-installed"));
    assert!(contents(&text.stdout).contains("Findings none"));

    let doctor = json(&fixture.arlott(&["hooks", "doctor", "--json"]), 0);
    assert_eq!(doctor["command"], "hooks doctor");
    assert_eq!(doctor["data"]["healthy"], true);
    assert_eq!(doctor["findings"], serde_json::json!([]));

    let outside = fixture.arlott_in(&fixture.root, &["hooks", "status", "--json"]);
    assert_eq!(
        json(&outside, 2)["diagnostics"][0]["key"],
        "git.outside_repository"
    );
    let invalid = json(
        &fixture.arlott(&["hooks", "install", "--consent-global", "--json"]),
        2,
    );
    assert_eq!(invalid["diagnostics"][0]["key"], "invocation.invalid");
    let conflicting_scope = json(
        &fixture.arlott(&["hooks", "install", "--global", "--worktree", "--json"]),
        2,
    );
    assert_eq!(
        conflicting_scope["diagnostics"][0]["key"],
        "invocation.invalid"
    );

    assert_eq!(
        fs::read(fixture.repository.join(".git/config")).expect("config bytes"),
        config_before
    );
    assert!(!fixture.repository.join(".git/arlott").exists());
}

#[test]
fn local_install_is_idempotent_chains_hooks_and_uninstalls() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n");
    let log = fixture.root.join("hook.log");
    let default_hooks = fixture.repository.join(".git/hooks");
    write_hook(
        &default_hooks,
        "pre-commit",
        &append_hook_script(&log, "pre-commit"),
    );

    let installed = json(&fixture.arlott(&["hooks", "install", "--json"]), 0);
    assert_eq!(installed["command"], "hooks install");
    assert_eq!(installed["data"]["scope"], "local");
    assert_eq!(installed["data"]["changed"], true);
    assert_eq!(
        installed["data"]["installation"]["previousLocalHooksPath"],
        Value::Null
    );
    assert!(
        installed["data"]["installation"]["files"]
            .as_array()
            .is_some_and(|files| files.iter().any(|file| file["event"] == "pre-commit"))
    );
    assert!(fixture.local_hooks_path().is_some());

    fixture.commit_file("one.txt", "one\n");
    assert_eq!(log_lines(&log), ["pre-commit"]);

    let repeated = json(&fixture.arlott(&["hooks", "install", "--json"]), 0);
    assert_eq!(repeated["data"]["changed"], false);
    fixture.commit_file("two.txt", "two\n");
    assert_eq!(log_lines(&log), ["pre-commit", "pre-commit"]);

    let status = json(&fixture.arlott(&["hooks", "status", "--json"]), 0);
    assert_eq!(status["data"]["local"]["state"], "installed");
    assert!(
        status["data"]["existingHooks"]
            .as_array()
            .is_some_and(|hooks| hooks.iter().any(|hook| hook == "pre-commit"))
    );
    assert_eq!(status["data"]["findings"], serde_json::json!([]));
    let doctor = json(&fixture.arlott(&["hooks", "doctor", "--json"]), 0);
    assert_eq!(doctor["data"]["healthy"], true);

    let text = fixture.arlott(&["hooks", "status"]);
    assert_eq!(text.status.code(), Some(0));
    assert!(contents(&text.stdout).contains("Local hooks installed"));

    let uninstalled = json(&fixture.arlott(&["hooks", "uninstall", "--json"]), 0);
    assert_eq!(uninstalled["data"]["removed"], true);
    assert_eq!(uninstalled["data"]["restoredHooksPath"], Value::Null);
    assert_eq!(fixture.local_hooks_path(), None);
    assert!(!fixture.repository.join(".git/arlott").exists());

    let repeated_uninstall = json(&fixture.arlott(&["hooks", "uninstall", "--json"]), 0);
    assert_eq!(repeated_uninstall["data"]["removed"], false);

    fixture.commit_file("three.txt", "three\n");
    assert_eq!(
        log_lines(&log),
        ["pre-commit", "pre-commit", "pre-commit"],
        "uninstall restores the pre-existing default hook"
    );
}

#[test]
fn install_resumes_verified_partial_wrappers_in_each_scope() {
    for (flag, base, lock) in [
        ("--local", ".git/arlott", ".git/config.lock"),
        (
            "--worktree",
            ".git/arlott/worktree",
            ".git/config.worktree.lock",
        ),
        ("--global", "../arlott", "../.gitconfig.lock"),
    ] {
        let fixture = Fixture::new();
        fixture.git_ok(&["config", "extensions.worktreeConfig", "true"]);
        fixture.commit_file("base.txt", "base\n");
        let prior = fixture.repository.join("prior hooks");
        let log = fixture.repository.join("hook.log");
        write_hook(&prior, "pre-commit", &append_hook_script(&log, flag));
        let prior_path = path_slash(&prior);
        fixture.git_ok(&["config", flag, "core.hooksPath", &prior_path]);
        let mut install = vec!["hooks", "install", "--json"];
        let mut uninstall = vec!["hooks", "uninstall", "--json"];
        if flag != "--local" {
            install.push(flag);
            uninstall.push(flag);
        }
        if flag == "--global" {
            install.push("--consent-global");
        }
        let lock = fixture.repository.join(lock);
        fs::write(&lock, []).expect("simulate competing Git config writer");
        assert!(!fixture.arlott(&install).status.success());
        fs::remove_file(lock).expect("release Git config lock");
        let base = fixture.repository.join(base);
        let pending = base.join("hook-installing.json");
        assert!(pending.is_file());
        assert!(!base.join("hook-installation.json").exists());
        let edited = base.join("hooks/commit-msg");
        let original = fs::read(&edited).expect("staged wrapper");
        let missing = base.join("hooks/pre-commit");
        fs::remove_file(&missing).expect("simulate interrupted wrapper staging");
        fs::write(&edited, b"# external edit\n").expect("edit staged wrapper");

        fixture.commit_file("during.txt", "during\n");
        assert_eq!(log_lines(&log), [flag]);
        let doctor = json(&fixture.arlott(&["hooks", "doctor", "--json"]), 1);
        assert!(
            doctor["findings"]
                .as_array()
                .expect("findings")
                .iter()
                .any(|finding| finding["ruleId"] == "hook.install_pending")
        );
        assert_eq!(
            json(&fixture.arlott(&uninstall), 6)["diagnostics"][0]["key"],
            "hooks.ownership_conflict"
        );
        assert_eq!(
            json(&fixture.arlott(&install), 6)["diagnostics"][0]["key"],
            "hooks.ownership_conflict"
        );
        assert_eq!(
            fs::read(&edited).expect("preserved edit"),
            b"# external edit\n"
        );
        assert!(!missing.exists());

        fs::write(edited, original).expect("restore matching staged wrapper");
        assert_eq!(json(&fixture.arlott(&install), 0)["data"]["changed"], true);
        assert_eq!(json(&fixture.arlott(&install), 0)["data"]["changed"], false);
        assert!(!pending.exists());
        assert!(missing.is_file());
        fixture.commit_file("after.txt", "after\n");
        assert_eq!(log_lines(&log), [flag, flag]);
    }
}

#[test]
fn repair_digest_binds_exact_wrapper_bytes() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n");
    json(&fixture.arlott(&["hooks", "install", "--json"]), 0);
    let wrapper = fixture.repository.join(".git/arlott/hooks/pre-commit");
    fs::write(&wrapper, b"# edit\n").expect("edit wrapper");
    let before = json(&fixture.arlott(&["hooks", "doctor", "--json"]), 1);
    let digest = before["data"]["repair"]["digest"]
        .as_str()
        .expect("repair digest");

    fs::write(&wrapper, b"# edit\r\n").expect("change exact bytes only");
    let after = json(&fixture.arlott(&["hooks", "doctor", "--json"]), 1);
    let fresh = after["data"]["repair"]["digest"]
        .as_str()
        .expect("fresh digest");
    assert_ne!(digest, fresh);
    assert_eq!(
        before["data"]["repair"]["changes"][0]["diff"],
        after["data"]["repair"]["changes"][0]["diff"]
    );
    let stale = json(
        &fixture.arlott(&["hooks", "repair", "--digest", digest, "--json"]),
        6,
    );
    assert_eq!(stale["diagnostics"][0]["key"], "hooks.stale_repair_plan");
    assert_eq!(fs::read(wrapper).expect("preserved edit"), b"# edit\r\n");
    assert_eq!(
        json(
            &fixture.arlott(&["hooks", "repair", "--digest", fresh, "--json"]),
            0
        )["data"]["repaired"],
        true
    );
}

#[cfg(unix)]
fn hook_crash(fixture: &Fixture, args: &[&str], script: &str, environment: &[(&str, &str)]) {
    use std::{
        env,
        os::unix::{fs::PermissionsExt, process::ExitStatusExt},
    };

    let git = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .expect("locate Git");
    assert!(git.status.success());
    let bin = fixture.root.join("fixture bin");
    fs::create_dir(&bin).expect("Git proxy directory");
    let proxy = bin.join("git");
    fs::write(&proxy, script).expect("Git crash proxy");
    fs::set_permissions(proxy, fs::Permissions::from_mode(0o700)).expect("executable proxy");
    let path = env::join_paths(std::iter::once(bin).chain(env::split_paths(
        &env::var_os("PATH").expect("fixture PATH"),
    )))
    .expect("prefixed PATH");
    let output = fixture
        .arlott_command(&fixture.repository)
        .env("PATH", path)
        .env("ARLOTT_FIXTURE_REAL_GIT", contents(&git.stdout).trim())
        .envs(environment.iter().copied())
        .args(args)
        .output()
        .expect("run interrupted hook command");
    assert_eq!(
        output.status.signal(),
        Some(9),
        "{}",
        contents(&output.stderr)
    );
}

#[cfg(unix)]
#[test]
fn install_resumes_after_process_death_before_and_after_git_activation() {
    for point in ["before", "after"] {
        let fixture = Fixture::new();
        fixture.commit_file("base.txt", "base\n");
        let log = fixture.repository.join("hook.log");
        write_hook(
            &fixture.repository.join(".git/hooks"),
            "pre-commit",
            &append_hook_script(&log, point),
        );
        let args = ["hooks", "install", "--json"];
        let staged = fixture.root.join("config-staged");
        let script = r#"#!/bin/sh
if [ "$1" = config ] && [ "$2" = --file ]; then
    if [ "$ARLOTT_FIXTURE_CRASH" = before ]; then
        kill -KILL "$PPID"
        exit 0
    fi
    "$ARLOTT_FIXTURE_REAL_GIT" "$@" || exit $?
    : > "$ARLOTT_FIXTURE_STAGED"
    exit 0
fi
if [ "$ARLOTT_FIXTURE_CRASH" = after ] && [ -f "$ARLOTT_FIXTURE_STAGED" ] && [ "$1" = config ] && [ "$2" = --local ] && [ "$3" = --get-all ]; then
    kill -KILL "$PPID"
    exit 0
fi
exec "$ARLOTT_FIXTURE_REAL_GIT" "$@"
"#;
        hook_crash(
            &fixture,
            &args,
            script,
            &[
                ("ARLOTT_FIXTURE_CRASH", point),
                (
                    "ARLOTT_FIXTURE_STAGED",
                    staged.to_str().expect("staged marker path"),
                ),
            ],
        );

        let base = fixture.repository.join(".git/arlott");
        assert!(base.join("hook-installing.json").is_file());
        assert!(!base.join("hook-installation.json").exists());
        assert_eq!(fixture.local_hooks_path().is_some(), point == "after");
        fixture.commit_file("during.txt", "during\n");
        assert_eq!(log_lines(&log), [point]);
        assert_eq!(json(&fixture.arlott(&args), 0)["data"]["changed"], true);
        assert_eq!(json(&fixture.arlott(&args), 0)["data"]["changed"], false);
        assert!(base.join("hook-installation.json").is_file());
        assert!(!base.join("hook-installing.json").exists());
    }
}

#[cfg(unix)]
#[test]
fn repair_resumes_original_approval_after_process_death_between_wrappers() {
    for use_fresh_approval in [false, true] {
        let fixture = Fixture::new();
        fixture.commit_file("base.txt", "base\n");
        json(
            &fixture.arlott(&["hooks", "install", "--global", "--consent-global", "--json"]),
            0,
        );
        json(&fixture.arlott(&["hooks", "install", "--json"]), 0);
        let first = fixture.repository.join(".git/arlott/hooks/commit-msg");
        let second = fixture.root.join("arlott/hooks/pre-commit");
        let original_first = fs::read(&first).expect("commit-msg wrapper");
        let original_second = fs::read(&second).expect("pre-commit wrapper");
        fs::remove_file(&first).expect("missing first wrapper");
        fs::remove_file(&second).expect("missing second wrapper");
        let preview = json(&fixture.arlott(&["hooks", "doctor", "--json"]), 1);
        let digest = preview["data"]["repair"]["digest"]
            .as_str()
            .expect("approved digest");
        let args = ["hooks", "repair", "--digest", digest, "--json"];
        let script = r#"#!/bin/sh
if [ -f "$ARLOTT_FIXTURE_FIRST" ] && [ ! -e "$ARLOTT_FIXTURE_SECOND" ]; then
    kill -KILL "$PPID"
    exit 0
fi
exec "$ARLOTT_FIXTURE_REAL_GIT" "$@"
"#;
        hook_crash(
            &fixture,
            &args,
            script,
            &[
                (
                    "ARLOTT_FIXTURE_FIRST",
                    first.to_str().expect("first wrapper path"),
                ),
                (
                    "ARLOTT_FIXTURE_SECOND",
                    second.to_str().expect("second wrapper path"),
                ),
            ],
        );

        let journal = fixture.repository.join(".git/arlott-hook-repair.json");
        assert!(journal.is_file());
        assert_eq!(
            fs::read(&first).expect("first repaired wrapper"),
            original_first
        );
        assert!(!second.exists());
        let pending = json(&fixture.arlott(&["hooks", "doctor", "--json"]), 1);
        assert_eq!(pending["data"]["repair"]["digest"], digest);
        assert_eq!(
            pending["data"]["repair"]["changes"]
                .as_array()
                .expect("remaining changes")
                .len(),
            1
        );
        assert!(
            pending["findings"]
                .as_array()
                .expect("findings")
                .iter()
                .any(|finding| finding["ruleId"] == "hook.repair_pending")
        );

        fs::write(&second, b"# external edit\n").expect("external wrapper edit");
        assert_eq!(
            json(&fixture.arlott(&args), 6)["diagnostics"][0]["key"],
            "hooks.stale_repair_plan"
        );
        assert_eq!(
            fs::read(&second).expect("preserved external edit"),
            b"# external edit\n"
        );
        let replacement = json(&fixture.arlott(&["hooks", "doctor", "--json"]), 1);
        let fresh = replacement["data"]["repair"]["digest"]
            .as_str()
            .expect("replacement digest");
        assert_ne!(fresh, digest);
        assert!(
            replacement["findings"]
                .as_array()
                .expect("findings")
                .iter()
                .any(|finding| finding["ruleId"] == "hook.repair_stale")
        );
        let approval = if use_fresh_approval {
            fresh
        } else {
            fs::remove_file(&second).expect("restore approved missing state");
            digest
        };
        let confirmed = ["hooks", "repair", "--digest", approval, "--json"];
        assert_eq!(
            json(&fixture.arlott(&confirmed), 0)["data"]["repaired"],
            true
        );
        assert!(!journal.exists());
        assert_eq!(
            fs::read(first).expect("first owned wrapper"),
            original_first
        );
        assert_eq!(
            fs::read(second).expect("second owned wrapper"),
            original_second
        );
        assert_eq!(json(&fixture.arlott(&args), 0)["data"]["repaired"], false);
    }
}

#[test]
fn interrupted_removals_keep_hooks_active_then_resume_in_each_scope() {
    for (scope, scope_flag, install_args, config_lock, base) in [
        (
            "local",
            "--local",
            &["hooks", "install", "--json"][..],
            ".git/config.lock",
            ".git/arlott",
        ),
        (
            "worktree",
            "--worktree",
            &["hooks", "install", "--worktree", "--json"][..],
            ".git/config.worktree.lock",
            ".git/arlott/worktree",
        ),
        (
            "global",
            "--global",
            &["hooks", "install", "--global", "--consent-global", "--json"][..],
            "../.gitconfig.lock",
            "../arlott",
        ),
    ] {
        let fixture = Fixture::new();
        fixture.git_ok(&["config", "extensions.worktreeConfig", "true"]);
        fixture.commit_file("base.txt", "base\n");
        let prior = fixture.repository.join("prior hooks");
        let log = fixture.repository.join("hook.log");
        write_hook(&prior, "pre-commit", &append_hook_script(&log, scope));
        let prior_path = path_slash(&prior);
        fixture.git_ok(&["config", scope_flag, "core.hooksPath", &prior_path]);
        json(&fixture.arlott(install_args), 0);
        let base = fixture.repository.join(base);
        let pending = base.join("hook-removal.json");
        let wrapper = base.join("hooks/pre-commit");
        let bytes = fs::read(&wrapper).expect("dispatcher bytes");

        let config_lock = fixture.repository.join(config_lock);
        fs::write(&config_lock, []).expect("simulate competing Git config writer");
        let mut uninstall = vec!["hooks", "uninstall", "--json"];
        if scope != "local" {
            uninstall.push(scope_flag);
        }
        let failed = fixture.arlott(&uninstall);
        assert!(!failed.status.success(), "locked Git config in {scope}");
        assert!(pending.is_file(), "{scope} removal keeps durable intent");
        assert!(!base.join("hook-installation.json").exists());
        assert_eq!(fs::read(&wrapper).expect("active wrapper"), bytes);
        fs::remove_file(config_lock).expect("release Git config lock");
        fixture.commit_file("during.txt", "during\n");
        assert_eq!(log_lines(&log), [scope]);

        let doctor = json(&fixture.arlott(&["hooks", "doctor", "--json"]), 1);
        assert_eq!(doctor["data"][scope]["state"], "ownership-conflict");
        assert_eq!(doctor["findings"][0]["ruleId"], "hook.removal_pending");
        assert_eq!(doctor["data"]["repair"], Value::Null);
        let blocked = json(&fixture.arlott(install_args), 6);
        assert_eq!(blocked["diagnostics"][0]["key"], "hooks.ownership_conflict");

        // Recreate the state after Git restored the setting and one wrapper was removed.
        fixture.git_ok(&["config", scope_flag, "core.hooksPath", &prior_path]);
        fs::remove_file(base.join("hooks/commit-msg")).expect("partially remove the dispatcher");
        let removed = json(&fixture.arlott(&uninstall), 0);
        assert_eq!(removed["data"]["removed"], true);
        assert_eq!(removed["data"]["restoredHooksPath"], prior_path);
        assert!(!base.exists());
        assert_eq!(
            json(&fixture.arlott(&uninstall), 0)["data"]["removed"],
            false
        );
        fixture.commit_file("after.txt", "after\n");
        assert_eq!(log_lines(&log), [scope, scope]);
    }
}

#[test]
fn uninstall_refuses_a_competing_arlott_hook_mutation() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n");
    json(&fixture.arlott(&["hooks", "install", "--json"]), 0);
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(fixture.repository.join(".git/arlott-hooks.lock"))
        .expect("hook mutation lock");
    lock.try_lock().expect("lock hook mutations");
    let configured = fixture.local_hooks_path().expect("installed setting");
    let base = fixture.repository.join(".git/arlott");

    let blocked = json(&fixture.arlott(&["hooks", "uninstall", "--json"]), 6);

    assert_eq!(blocked["diagnostics"][0]["key"], "hooks.ownership_conflict");
    assert_eq!(
        fixture.local_hooks_path().as_deref(),
        Some(configured.as_str())
    );
    assert!(base.join("hook-installation.json").is_file());
    assert!(!base.join("hook-removal.json").exists());
    drop(lock);
    assert_eq!(
        json(&fixture.arlott(&["hooks", "uninstall", "--json"]), 0)["data"]["removed"],
        true
    );
}

#[cfg(unix)]
#[test]
fn hook_uninstall_resumes_after_process_death_before_and_after_git_restoration() {
    use std::{
        env,
        os::unix::{fs::PermissionsExt, process::ExitStatusExt},
    };

    let git = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .expect("locate Git");
    assert!(git.status.success());
    for point in ["before", "after"] {
        let fixture = Fixture::new();
        fixture.commit_file("base.txt", "base\n");
        let log = fixture.repository.join("hook.log");
        write_hook(
            &fixture.repository.join(".git/hooks"),
            "pre-commit",
            &append_hook_script(&log, point),
        );
        json(&fixture.arlott(&["hooks", "install", "--json"]), 0);
        let installed_path = fixture.local_hooks_path().expect("installed path");
        let bin = fixture.root.join("fixture bin");
        fs::create_dir(&bin).expect("Git proxy directory");
        let proxy = bin.join("git");
        let staged = fixture.root.join("config-staged");
        fs::write(&proxy, r#"#!/bin/sh
if [ "$1" = config ] && [ "$2" = --file ]; then
    if [ "$ARLOTT_FIXTURE_CRASH" = before ]; then
        kill -KILL "$PPID"
        exit 0
    fi
    "$ARLOTT_FIXTURE_REAL_GIT" "$@" || exit $?
    : > "$ARLOTT_FIXTURE_STAGED"
    exit 0
fi
if [ "$ARLOTT_FIXTURE_CRASH" = after ] && [ -f "$ARLOTT_FIXTURE_STAGED" ] && [ "$1" = config ] && [ "$2" = --local ] && [ "$3" = --get-all ]; then
    kill -KILL "$PPID"
    exit 0
fi
exec "$ARLOTT_FIXTURE_REAL_GIT" "$@"
"#).expect("Git crash proxy");
        fs::set_permissions(proxy, fs::Permissions::from_mode(0o700)).expect("executable proxy");
        let path = env::join_paths(std::iter::once(bin).chain(env::split_paths(
            &env::var_os("PATH").expect("fixture PATH"),
        )))
        .expect("prefixed PATH");
        let uninstall = ["hooks", "uninstall", "--json"];

        let crashed = fixture
            .arlott_command(&fixture.repository)
            .env("PATH", path)
            .env("ARLOTT_FIXTURE_CRASH", point)
            .env("ARLOTT_FIXTURE_REAL_GIT", contents(&git.stdout).trim())
            .env("ARLOTT_FIXTURE_STAGED", &staged)
            .args(uninstall)
            .output()
            .expect("run interrupted uninstall");

        assert_eq!(
            crashed.status.signal(),
            Some(9),
            "{}",
            contents(&crashed.stderr)
        );
        assert_eq!(
            fixture.local_hooks_path().as_deref(),
            (point == "before").then_some(installed_path.as_str())
        );
        let base = fixture.repository.join(".git/arlott");
        assert!(base.join("hook-removal.json").is_file());
        assert!(base.join("hooks/pre-commit").is_file());
        fixture.commit_file("between.txt", "between\n");
        assert_eq!(log_lines(&log), [point]);
        assert_eq!(
            json(&fixture.arlott(&uninstall), 0)["data"]["removed"],
            true
        );
        assert_eq!(fixture.local_hooks_path(), None);
        assert!(!base.exists());
    }
}

#[test]
fn pending_removal_preserves_an_external_config_change() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n");
    json(&fixture.arlott(&["hooks", "install", "--json"]), 0);
    let base = fixture.repository.join(".git/arlott");
    let pending = base.join("hook-removal.json");
    fs::rename(base.join("hook-installation.json"), &pending).expect("record removal intent");
    let external = fixture.repository.join("external hooks");
    let external_path = path_slash(&external);
    fixture.git_ok(&["config", "--local", "core.hooksPath", &external_path]);
    let wrapper = base.join("hooks/pre-commit");
    let bytes = fs::read(&wrapper).expect("owned wrapper");

    let blocked = json(&fixture.arlott(&["hooks", "uninstall", "--json"]), 6);

    assert_eq!(blocked["diagnostics"][0]["key"], "hooks.ownership_conflict");
    assert_eq!(
        fixture.local_hooks_path().as_deref(),
        Some(external_path.as_str())
    );
    assert_eq!(fs::read(wrapper).expect("preserved wrapper"), bytes);
    assert!(pending.is_file());
}

#[test]
fn pending_cleanup_preserves_an_edited_wrapper() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n");
    json(&fixture.arlott(&["hooks", "install", "--json"]), 0);
    let base = fixture.repository.join(".git/arlott");
    let pending = base.join("hook-removal.json");
    fs::rename(base.join("hook-installation.json"), &pending).expect("record removal intent");
    fixture.git_ok(&["config", "--local", "--unset-all", "core.hooksPath"]);
    let wrapper = base.join("hooks/pre-commit");
    fs::write(&wrapper, b"# external edit\n").expect("edit dispatcher");

    let blocked = json(&fixture.arlott(&["hooks", "uninstall", "--json"]), 6);

    assert_eq!(blocked["diagnostics"][0]["key"], "hooks.ownership_conflict");
    assert_eq!(fixture.local_hooks_path(), None);
    assert_eq!(
        fs::read(wrapper).expect("preserved edit"),
        b"# external edit\n"
    );
    assert!(base.join("hooks/commit-msg").is_file());
    assert!(pending.is_file());
}

#[test]
fn manager_conflict_requires_explicit_chaining_consent() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n");
    fs::create_dir(fixture.repository.join(".husky")).expect("husky directory");
    fs::write(fixture.repository.join(".husky/pre-commit"), "#!/bin/sh\n")
        .expect("husky hook file");

    let refused = json(&fixture.arlott(&["hooks", "install", "--json"]), 4);
    assert_eq!(refused["diagnostics"][0]["key"], "hooks.manager_conflict");
    assert_eq!(fixture.local_hooks_path(), None);
    assert!(!fixture.repository.join(".git/arlott").exists());

    let installed = json(
        &fixture.arlott(&["hooks", "install", "--chain", "husky", "--json"]),
        0,
    );
    assert_eq!(installed["data"]["changed"], true);
    let status = json(&fixture.arlott(&["hooks", "status", "--json"]), 0);
    assert_eq!(status["data"]["managers"][0]["manager"], "husky");
    assert!(
        status["data"]["managers"][0]["evidence"]
            .as_array()
            .is_some_and(|evidence| evidence.iter().any(|item| item == ".husky"))
    );
    let doctor = json(&fixture.arlott(&["hooks", "doctor", "--json"]), 0);
    assert_eq!(doctor["data"]["healthy"], true);
    assert!(doctor["findings"].as_array().is_some_and(|findings| {
        findings.iter().any(|finding| {
            finding["ruleId"] == "hook.manager_detected" && finding["severity"] == "warning"
        })
    }));

    let text = fixture.arlott(&["hooks", "doctor"]);
    assert_eq!(text.status.code(), Some(0));
    assert!(contents(&text.stdout).contains("Managers husky"));
    assert!(contents(&text.stdout).contains("hook.manager_detected"));

    let uninstalled = json(&fixture.arlott(&["hooks", "uninstall", "--json"]), 0);
    assert_eq!(uninstalled["data"]["removed"], true);
}

#[test]
fn doctor_previews_and_repairs_changed_wrappers_only_with_a_fresh_digest() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n");
    let installed = json(&fixture.arlott(&["hooks", "install", "--json"]), 0);
    let dispatcher = PathBuf::from(
        installed["data"]["installation"]["dispatcherDirectory"]
            .as_str()
            .expect("dispatcher path"),
    );
    let wrapper = dispatcher.join("pre-commit");
    let original = fs::read_to_string(&wrapper).expect("owned wrapper");
    fs::write(&wrapper, format!("{original}# external edit\n")).expect("modified wrapper");

    let doctor = json(&fixture.arlott(&["hooks", "doctor", "--json"]), 1);
    assert_eq!(doctor["data"]["healthy"], false);
    assert_eq!(doctor["data"]["local"]["state"], "ownership-conflict");
    assert_eq!(doctor["findings"][0]["ruleId"], "hook.dispatcher_modified");
    assert_eq!(doctor["findings"][0]["severity"], "error");
    let digest = doctor["data"]["repair"]["digest"]
        .as_str()
        .expect("repair digest")
        .to_owned();
    assert!(
        doctor["data"]["repair"]["changes"][0]["diff"]
            .as_str()
            .is_some_and(|diff| diff.contains("external edit"))
    );

    let text = fixture.arlott(&["hooks", "doctor"]);
    assert_eq!(text.status.code(), Some(1));
    assert!(contents(&text.stdout).contains("hook.dispatcher_modified"));
    assert!(contents(&text.stdout).contains(&format!("Repair digest {digest}")));

    let stale = json(
        &fixture.arlott(&["hooks", "repair", "--digest", "stale", "--json"]),
        6,
    );
    assert_eq!(stale["diagnostics"][0]["key"], "hooks.stale_repair_plan");
    assert!(
        fs::read_to_string(&wrapper)
            .expect("modified wrapper preserved")
            .contains("external edit")
    );

    let repaired = json(
        &fixture.arlott(&["hooks", "repair", "--digest", &digest, "--json"]),
        0,
    );
    assert_eq!(repaired["data"]["repaired"], true);
    assert_eq!(repaired["data"]["healthy"], true);
    assert_eq!(
        fs::read_to_string(&wrapper).expect("restored wrapper"),
        original
    );
    let healthy = json(&fixture.arlott(&["hooks", "doctor", "--json"]), 0);
    assert_eq!(healthy["data"]["healthy"], true);
    assert_eq!(healthy["data"]["findings"], serde_json::json!([]));
}

#[test]
fn global_install_requires_consent_and_restores_prior_setting() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n");
    let custom = fixture.root.join("global hooks");
    write_hook(&custom, "pre-commit", "#!/bin/sh\nexit 0\n");
    let custom_value = path_slash(&custom);
    fixture.git_ok(&["config", "--global", "core.hooksPath", &custom_value]);
    let global_config_before =
        fs::read(&fixture.global_config).expect("global config before global install");

    let refused = json(
        &fixture.arlott(&["hooks", "install", "--global", "--json"]),
        4,
    );
    assert_eq!(
        refused["diagnostics"][0]["key"],
        "hooks.global_consent_required"
    );
    assert_eq!(
        fs::read(&fixture.global_config).expect("global config unchanged"),
        global_config_before
    );
    assert!(!fixture.root.join("arlott").exists());

    let installed = json(
        &fixture.arlott(&["hooks", "install", "--global", "--consent-global", "--json"]),
        0,
    );
    assert_eq!(installed["data"]["scope"], "global");
    assert_eq!(installed["data"]["changed"], true);
    assert_eq!(
        installed["data"]["installation"]["previousGlobalHooksPath"],
        custom_value
    );
    assert_ne!(
        fixture.global_hooks_path().as_deref(),
        Some(custom_value.as_str())
    );

    let status = json(&fixture.arlott(&["hooks", "status", "--json"]), 0);
    assert_eq!(status["data"]["global"]["state"], "installed");
    assert_eq!(status["data"]["local"]["state"], "not-installed");
    assert_eq!(
        status["data"]["global"]["chainedHooksDirectory"],
        custom_value
    );

    let uninstalled = json(
        &fixture.arlott(&["hooks", "uninstall", "--global", "--json"]),
        0,
    );
    assert_eq!(uninstalled["data"]["scope"], "global");
    assert_eq!(uninstalled["data"]["removed"], true);
    assert_eq!(uninstalled["data"]["restoredHooksPath"], custom_value);
    assert_eq!(
        fixture.global_hooks_path().as_deref(),
        Some(custom_value.as_str())
    );
    assert!(!fixture.root.join("arlott").exists());

    let repeated = json(
        &fixture.arlott(&["hooks", "uninstall", "--global", "--json"]),
        0,
    );
    assert_eq!(repeated["data"]["removed"], false);
}

#[test]
fn worktree_install_is_isolated_and_restores_previous_setting() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n");
    let linked = fixture.root.join("linked worktree");
    let linked_arg = path_slash(&linked);
    fixture.git_ok(&["worktree", "add", "-b", "feature/demo", &linked_arg]);
    let log = fixture.root.join("hook.log");
    let custom = fixture.root.join("worktree hooks");
    write_hook(
        &custom,
        "pre-commit",
        &append_hook_script(&log, "worktree-custom"),
    );
    let custom_value = path_slash(&custom);

    let missing_extension = json(
        &fixture.arlott_in(&linked, &["hooks", "install", "--worktree", "--json"]),
        6,
    );
    assert_eq!(
        missing_extension["diagnostics"][0]["key"],
        "hooks.worktree_config_required"
    );
    assert_eq!(fixture.local_hooks_path(), None);

    fixture.git_ok(&["config", "extensions.worktreeConfig", "true"]);
    fixture.git_ok_in(
        &linked,
        &["config", "--worktree", "core.hooksPath", &custom_value],
    );
    let installed = json(
        &fixture.arlott_in(&linked, &["hooks", "install", "--worktree", "--json"]),
        0,
    );
    assert_eq!(installed["command"], "hooks install");
    assert_eq!(installed["data"]["scope"], "worktree");
    assert_eq!(installed["data"]["changed"], true);
    assert_eq!(
        installed["data"]["installation"]["previousWorktreeHooksPath"],
        custom_value
    );
    assert_eq!(
        installed["data"]["installation"]["chainedHooksDirectory"],
        custom_value
    );
    let configured = installed["data"]["installation"]["configuredHooksPath"]
        .as_str()
        .expect("worktree dispatcher path")
        .to_owned();
    assert_eq!(
        installed["data"]["installation"]["dispatcherDirectory"],
        configured
    );
    let dispatcher = PathBuf::from(&configured);
    let state_path = dispatcher
        .parent()
        .expect("dispatcher parent")
        .join("hook-installation.json");
    assert!(dispatcher.is_dir());
    assert!(state_path.is_file());
    assert_eq!(
        fixture.worktree_hooks_path(&linked).as_deref(),
        Some(configured.as_str())
    );
    assert_eq!(fixture.worktree_hooks_path(&fixture.repository), None);

    let main_status = json(&fixture.arlott(&["hooks", "status", "--json"]), 0);
    assert_eq!(main_status["data"]["worktree"]["state"], "not-installed");
    let linked_status = json(
        &fixture.arlott_in(&linked, &["hooks", "status", "--json"]),
        0,
    );
    assert_eq!(linked_status["data"]["worktree"]["state"], "installed");
    assert_eq!(linked_status["data"]["local"]["state"], "not-installed");
    assert_eq!(linked_status["data"]["global"]["state"], "not-installed");
    assert_eq!(linked_status["data"]["findings"], serde_json::json!([]));
    assert_eq!(linked_status["findings"], serde_json::json!([]));
    assert!(
        linked_status["data"]["existingHooks"]
            .as_array()
            .is_some_and(|hooks| hooks.iter().any(|hook| hook == "pre-commit"))
    );
    let text = fixture.arlott_in(&linked, &["hooks", "status"]);
    assert_eq!(text.status.code(), Some(0));
    assert!(contents(&text.stdout).contains("Worktree hooks installed"));
    let doctor = json(
        &fixture.arlott_in(&linked, &["hooks", "doctor", "--json"]),
        0,
    );
    assert_eq!(doctor["data"]["healthy"], true);
    assert_eq!(doctor["findings"], serde_json::json!([]));

    fixture.commit_file("main.txt", "main\n");
    assert_eq!(log_lines(&log), Vec::<String>::new());
    fixture.commit_file_in(&linked, "linked.txt", "linked\n");
    assert_eq!(log_lines(&log), ["worktree-custom"]);

    let state_before = fs::read(&state_path).expect("worktree installation state");
    let repeated = json(
        &fixture.arlott_in(&linked, &["hooks", "install", "--worktree", "--json"]),
        0,
    );
    assert_eq!(repeated["data"]["changed"], false);
    assert_eq!(
        fs::read(&state_path).expect("state unchanged"),
        state_before
    );
    fixture.commit_file_in(&linked, "second.txt", "second\n");
    assert_eq!(log_lines(&log), ["worktree-custom", "worktree-custom"]);

    let uninstalled = json(
        &fixture.arlott_in(&linked, &["hooks", "uninstall", "--worktree", "--json"]),
        0,
    );
    assert_eq!(uninstalled["command"], "hooks uninstall");
    assert_eq!(uninstalled["data"]["scope"], "worktree");
    assert_eq!(uninstalled["data"]["removed"], true);
    assert_eq!(uninstalled["data"]["restoredHooksPath"], custom_value);
    assert_eq!(
        fixture.worktree_hooks_path(&linked).as_deref(),
        Some(custom_value.as_str())
    );
    assert!(!state_path.exists());
    assert!(!dispatcher.exists());
    fixture.commit_file_in(&linked, "third.txt", "third\n");
    assert_eq!(
        log_lines(&log),
        ["worktree-custom", "worktree-custom", "worktree-custom"]
    );

    let repeated_uninstall = json(
        &fixture.arlott_in(&linked, &["hooks", "uninstall", "--worktree", "--json"]),
        0,
    );
    assert_eq!(repeated_uninstall["data"]["removed"], false);
    assert_eq!(
        fixture.worktree_hooks_path(&linked).as_deref(),
        Some(custom_value.as_str())
    );
}

#[test]
fn worktree_doctor_and_repair_require_extension_and_fresh_digest() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n");
    fixture.git_ok(&["config", "extensions.worktreeConfig", "true"]);
    let installed = json(
        &fixture.arlott(&["hooks", "install", "--worktree", "--json"]),
        0,
    );
    assert_eq!(installed["data"]["scope"], "worktree");
    assert_eq!(installed["data"]["changed"], true);
    assert_eq!(
        installed["data"]["installation"]["previousWorktreeHooksPath"],
        Value::Null
    );
    let dispatcher = PathBuf::from(
        installed["data"]["installation"]["dispatcherDirectory"]
            .as_str()
            .expect("worktree dispatcher path"),
    );
    let state_path = dispatcher
        .parent()
        .expect("dispatcher parent")
        .join("hook-installation.json");
    let wrapper = dispatcher.join("pre-commit");
    let original = fs::read(&wrapper).expect("owned worktree wrapper");
    fs::write(&wrapper, b"#!/bin/sh\nexit 9\n").expect("modified worktree wrapper");
    fs::remove_file(dispatcher.join("commit-msg")).expect("missing worktree wrapper");

    let doctor = json(&fixture.arlott(&["hooks", "doctor", "--json"]), 1);
    assert_eq!(doctor["data"]["healthy"], false);
    assert_eq!(doctor["data"]["worktree"]["state"], "ownership-conflict");
    let findings = doctor["findings"].as_array().expect("hook findings");
    assert!(findings.iter().any(|finding| {
        finding["ruleId"] == "hook.dispatcher_modified"
            && finding["scope"] == "worktree"
            && finding["severity"] == "error"
    }));
    assert!(findings.iter().any(|finding| {
        finding["ruleId"] == "hook.dispatcher_missing" && finding["scope"] == "worktree"
    }));
    let digest = doctor["data"]["repair"]["digest"]
        .as_str()
        .expect("worktree repair digest")
        .to_owned();
    assert!(
        doctor["data"]["repair"]["changes"]
            .as_array()
            .is_some_and(|changes| changes.len() == 2
                && changes.iter().all(|change| change["scope"] == "worktree"))
    );

    let text = fixture.arlott(&["hooks", "doctor"]);
    assert_eq!(text.status.code(), Some(1));
    assert!(contents(&text.stdout).contains("Worktree hooks ownership-conflict"));
    assert!(contents(&text.stdout).contains("hook.dispatcher_modified"));
    assert!(contents(&text.stdout).contains(&format!("Repair digest {digest}")));

    let stale = json(
        &fixture.arlott(&["hooks", "repair", "--digest", "stale", "--json"]),
        6,
    );
    assert_eq!(stale["diagnostics"][0]["key"], "hooks.stale_repair_plan");
    assert_eq!(
        fs::read(&wrapper).expect("modified wrapper preserved"),
        b"#!/bin/sh\nexit 9\n"
    );

    let repaired = json(
        &fixture.arlott(&["hooks", "repair", "--digest", &digest, "--json"]),
        0,
    );
    assert_eq!(repaired["data"]["repaired"], true);
    assert_eq!(repaired["data"]["healthy"], true);
    assert_eq!(repaired["data"]["status"]["worktree"]["state"], "installed");
    assert_eq!(
        fs::read(&wrapper).expect("restored worktree wrapper"),
        original
    );
    assert!(dispatcher.join("commit-msg").is_file());
    let healthy = json(&fixture.arlott(&["hooks", "doctor", "--json"]), 0);
    assert_eq!(healthy["data"]["healthy"], true);
    assert_eq!(healthy["findings"], serde_json::json!([]));

    fixture.git_ok(&["config", "extensions.worktreeConfig", "false"]);
    let disabled = json(&fixture.arlott(&["hooks", "doctor", "--json"]), 1);
    assert_eq!(disabled["data"]["worktree"]["state"], "invalid-state");
    assert_eq!(disabled["data"]["repair"], Value::Null);
    assert!(
        disabled["findings"]
            .as_array()
            .is_some_and(|findings| findings.iter().any(|finding| finding["ruleId"]
                == "hook.worktree_config_disabled"
                && finding["scope"] == "worktree"))
    );
    assert!(state_path.is_file());

    let refused_uninstall = json(
        &fixture.arlott(&["hooks", "uninstall", "--worktree", "--json"]),
        6,
    );
    assert_eq!(
        refused_uninstall["diagnostics"][0]["key"],
        "hooks.ownership_conflict"
    );
    assert!(wrapper.is_file());
    assert!(state_path.is_file());

    let refused_install = json(
        &fixture.arlott(&["hooks", "install", "--worktree", "--json"]),
        6,
    );
    assert_eq!(
        refused_install["diagnostics"][0]["key"],
        "hooks.worktree_config_required"
    );

    fixture.git_ok(&["config", "extensions.worktreeConfig", "true"]);
    let uninstalled = json(
        &fixture.arlott(&["hooks", "uninstall", "--worktree", "--json"]),
        0,
    );
    assert_eq!(uninstalled["data"]["removed"], true);
    assert_eq!(uninstalled["data"]["restoredHooksPath"], Value::Null);
    assert!(!state_path.exists());
    assert!(!dispatcher.exists());
}

fn shell_executable() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        let mut candidates = Vec::new();
        if let Some(path) = std::env::var_os("PATH") {
            candidates.extend(std::env::split_paths(&path).map(|directory| directory.join("sh")));
        }
        candidates.push(PathBuf::from("/bin/sh"));
        candidates.into_iter().find(|path| path.is_file())
    }
    #[cfg(windows)]
    {
        let output = Command::new("git").args(["--exec-path"]).output().ok()?;
        if !output.status.success() {
            return None;
        }
        let exec_path = PathBuf::from(String::from_utf8(output.stdout).ok()?.trim());
        let git_root = exec_path.parent()?.parent()?.parent()?;
        for candidate in [
            git_root.join("usr").join("bin").join("sh.exe"),
            git_root.join("bin").join("sh.exe"),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }
}

#[test]
fn pre_push_wrapper_forwards_stdin_arguments_and_blocking_exit() {
    let fixture = Fixture::new();
    let head = fixture.commit_file("base.txt", "base\n");
    let remote = fixture.root.join("remote with space.git");
    fs::create_dir(&remote).expect("remote directory");
    fixture.git_ok_in(
        &remote,
        &["init", "--bare", "--initial-branch=main", "--template="],
    );
    let remote_text = path_slash(&remote);
    fixture.git_ok(&["remote", "add", "origin", &remote_text]);

    let args_file = fixture.root.join("pre-push-args.txt");
    let stdin_file = fixture.root.join("pre-push-stdin.txt");
    let count_file = fixture.root.join("pre-push-count.txt");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$1\" \"$2\" \"$#\" > '{}'\ncat > '{}'\nprintf 'ran\\n' >> '{}'\nprintf 'hook-stdout\\n'\nprintf 'hook-stderr\\n' >&2\nexit 7\n",
        path_slash(&args_file),
        path_slash(&stdin_file),
        path_slash(&count_file),
    );
    write_hook(&fixture.repository.join(".git/hooks"), "pre-push", &script);
    json(&fixture.arlott(&["hooks", "install", "--json"]), 0);

    let push = fixture.try_git(&["push", "origin", "main"]);
    assert!(!push.status.success(), "blocking pre-push must fail push");
    let stderr = contents(&push.stderr);
    assert!(contents(&push.stdout).contains("hook-stdout"));
    assert!(stderr.contains("hook-stderr"), "stderr was: {stderr}");
    let args = log_lines(&args_file);
    assert_eq!(args, ["origin", remote_text.as_str(), "2"]);
    let stdin = fs::read_to_string(&stdin_file).expect("forwarded pre-push stdin");
    let lines = stdin
        .lines()
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>();
    assert_eq!(lines.len(), 1, "stdin was: {stdin}");
    let fields = lines[0].split(' ').collect::<Vec<_>>();
    assert_eq!(fields.len(), 4, "stdin was: {stdin}");
    assert_eq!(fields[0], "refs/heads/main");
    assert_eq!(fields[1], head);
    assert_eq!(fields[2], "refs/heads/main");
    assert_eq!(fields[3], "0000000000000000000000000000000000000000");
    assert_eq!(
        log_lines(&count_file),
        ["ran"],
        "the original hook must be forwarded exactly once"
    );
}

#[test]
fn hooks_run_denies_untrusted_tasks_and_skips_recursion() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n");
    fs::write(
        fixture.repository.join("arlott.yaml"),
        "version: 1\nworkflow: {profile: gitflow}\nhooks:\n  pre-commit:\n    - id: mutate\n      executable: git\n      args: [tag, should-not-exist]\n",
    )
    .expect("hook config");

    let denied_output = fixture.arlott(&["hooks", "run", "pre-commit", "--json"]);
    let exit = denied_output.status.code().expect("hook run exit");
    assert!(
        matches!(exit, 3 | 4),
        "unexpected hook run exit {exit}: {}",
        contents(&denied_output.stderr)
    );
    let denied = json(&denied_output, exit);
    assert_eq!(denied["command"], "hooks run");
    assert_eq!(denied["data"]["tasks"][0]["id"], "mutate");
    let expected = if exit == 4 {
        "trust_denied"
    } else {
        "trust_unavailable"
    };
    assert_eq!(denied["data"]["tasks"][0]["status"], expected);
    assert_eq!(fixture.git_ok(&["tag", "--list"]), "");

    let recursion = fixture
        .arlott_command(&fixture.repository)
        .env("ARLOTT_HOOK_ACTIVE", "1")
        .args(["hooks", "run", "pre-commit", "--json"])
        .output()
        .expect("recursion run");
    let recursion = json(&recursion, 0);
    assert_eq!(recursion["data"]["skippedRecursion"], true);
    assert_eq!(recursion["data"]["tasks"], serde_json::json!([]));
    assert_eq!(fixture.git_ok(&["tag", "--list"]), "");
}

#[test]
fn hooks_run_executes_configured_builtin_tasks() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n");
    fs::write(
        fixture.repository.join("arlott.yaml"),
        "version: 1\nworkflow: {profile: gitflow}\nhooks:\n  pre-commit:\n    - id: invalid\n      builtin: validate-branch\n      args: [\"feat/Invalid\"]\n    - id: valid\n      builtin: validate-branch\n      args: [\"feat/valid\"]\n",
    )
    .expect("hook config");

    let failed = json(
        &fixture.arlott(&["hooks", "run", "pre-commit", "--json"]),
        1,
    );
    assert_eq!(failed["command"], "hooks run");
    assert_eq!(failed["data"]["event"], "pre-commit");
    assert_eq!(failed["data"]["forwarded"], false);
    assert_eq!(failed["data"]["tasks"][0]["id"], "invalid");
    assert_eq!(failed["data"]["tasks"][0]["status"], "failed");
    assert_eq!(
        failed["data"]["tasks"][0]["findings"][0]["ruleId"],
        "branch.name"
    );
    assert_eq!(failed["data"]["tasks"][1]["id"], "valid");
    assert_eq!(failed["data"]["tasks"][1]["status"], "success");
}

#[test]
fn commit_message_editor_runs_are_serialized() {
    let Some(shell) = shell_executable() else {
        return;
    };
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n");
    let log = fixture.root.join("editor.log");
    let script_path = fixture.root.join("forward.sh");
    let script = format!(
        "#!/bin/sh\nprintf 'start\\n' >> '{}'\nsleep 1\nprintf 'end\\n' >> '{}'\n",
        path_slash(&log),
        path_slash(&log),
    );
    fs::write(&script_path, script).expect("forward script");
    let shell_text = shell.to_string_lossy().into_owned();
    let script_text = script_path.to_string_lossy().into_owned();
    let log_text = log.to_string_lossy().into_owned();
    let spawn = || {
        fixture
            .arlott_command(&fixture.repository)
            .args([
                "hooks",
                "run",
                "commit-msg",
                "--forward",
                &shell_text,
                &script_text,
                &log_text,
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn commit-msg hook")
    };
    let mut first = spawn();
    for _ in 0..200 {
        if log_lines(&log).first().is_some_and(|line| line == "start") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    assert_eq!(log_lines(&log), ["start"]);
    let second = spawn();
    let first_status = first.wait().expect("wait first editor run");
    let second_output = second.wait_with_output().expect("wait second editor run");
    assert!(first_status.success(), "first commit-msg run failed");
    assert!(
        second_output.status.success(),
        "second commit-msg run failed: {}",
        contents(&second_output.stderr)
    );
    assert_eq!(log_lines(&log), ["start", "end", "start", "end"]);
}

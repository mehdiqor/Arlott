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
        let root = fs::canonicalize(temp.path()).expect("canonical temporary root");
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

    fn commit_file(&self, name: &str, content: &str) -> String {
        fs::write(self.repository.join(name), content).expect("fixture file");
        self.git_ok(&["add", "--", name]);
        self.git_ok(&["commit", "-m", "fixture: add file"]);
        self.git_ok(&["rev-parse", "HEAD"])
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

    fn arlott_in(&self, cwd: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_arlott"))
            .current_dir(cwd)
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .env("XDG_CONFIG_HOME", &self.root)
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
    format!("#!/bin/sh\nprintf '{label}\\n' >> '{log}'\n")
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

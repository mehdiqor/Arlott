use arlott_git::{CancellationToken, Git, HookError};
use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{Mutex, MutexGuard, OnceLock},
    time::Duration,
};
use tempfile::TempDir;

static ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

struct Fixture {
    _guard: MutexGuard<'static, ()>,
    temp: TempDir,
    _home: TempDir,
    repository: PathBuf,
    saved_home: Option<OsString>,
    saved_userprofile: Option<OsString>,
    saved_xdg_config_home: Option<OsString>,
}

impl Fixture {
    fn new() -> Self {
        let guard = ENV_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let temp = tempfile::tempdir().expect("temporary checkout");
        let home = tempfile::tempdir().expect("isolated home");
        let saved_home = env::var_os("HOME");
        let saved_userprofile = env::var_os("USERPROFILE");
        let saved_xdg_config_home = env::var_os("XDG_CONFIG_HOME");
        restore_var("HOME", home.path());
        restore_var("USERPROFILE", home.path());
        restore_var("XDG_CONFIG_HOME", home.path().join(".config"));

        let repository = temp.path().join("repo with space");
        fs::create_dir(&repository).expect("repository directory");
        let fixture = Self {
            _guard: guard,
            temp,
            _home: home,
            repository,
            saved_home,
            saved_userprofile,
            saved_xdg_config_home,
        };
        fixture.run(&["init", "--initial-branch=main", "--template="]);
        fixture.run(&["config", "core.autocrlf", "false"]);
        fixture.run(&["config", "user.name", "Arlott Fixture"]);
        fixture.run(&["config", "user.email", "fixture@example.invalid"]);
        fixture
    }

    fn run(&self, args: &[&str]) -> String {
        self.run_in(&self.repository, args)
    }

    fn run_in(&self, cwd: &Path, args: &[&str]) -> String {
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

    fn try_run(&self, args: &[&str]) -> Output {
        self.git_output(&self.repository, args)
    }

    fn git_output(&self, cwd: &Path, args: &[&str]) -> Output {
        Command::new("git")
            .current_dir(cwd)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self._home.path().join("empty-global"))
            .env("GIT_AUTHOR_NAME", "Arlott Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Arlott Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .args(["-c", "commit.gpgSign=false"])
            .args(args)
            .output()
            .expect("run Git")
    }

    fn commit_file(&self, name: &str, content: &str, message: &str) -> String {
        fs::write(self.repository.join(name), content).expect("fixture file");
        self.run(&["add", "--", name]);
        self.run(&["commit", "-m", message]);
        self.run(&["rev-parse", "HEAD"])
    }

    fn local_hooks_path(&self) -> Option<String> {
        let output = self.git_output(
            &self.repository,
            &["config", "--local", "--get", "core.hooksPath"],
        );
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

    fn managed_base(&self) -> PathBuf {
        self.repository.join(".git").join("arlott")
    }

    fn managed_hooks(&self) -> PathBuf {
        self.managed_base().join("hooks")
    }

    fn state_path(&self) -> PathBuf {
        self.managed_base().join("hook-installation.json")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        restore_saved("HOME", &self.saved_home);
        restore_saved("USERPROFILE", &self.saved_userprofile);
        restore_saved("XDG_CONFIG_HOME", &self.saved_xdg_config_home);
    }
}

fn restore_var(name: &str, value: impl AsRef<std::ffi::OsStr>) {
    // SAFETY: hook integration tests serialize environment mutation with ENV_LOCK.
    unsafe {
        env::set_var(name, value);
    }
}

fn restore_saved(name: &str, value: &Option<OsString>) {
    // SAFETY: hook integration tests serialize environment mutation with ENV_LOCK.
    unsafe {
        match value {
            Some(value) => env::set_var(name, value),
            None => env::remove_var(name),
        }
    }
}

fn path_slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn same_directory(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn write_hook(directory: &Path, name: &str, contents: &str) {
    fs::create_dir_all(directory).expect("hook directory");
    let path = directory.join(name);
    fs::write(&path, contents).expect("hook script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .expect("executable hook mode");
    }
}

fn log_lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn append_hook_script(log: &Path, label: &str) -> String {
    let log = path_slash(log);
    format!("#!/bin/sh\nprintf '{label}\\n' >> '{log}'\n")
}

fn configure_existing_hooks(fixture: &Fixture, log: &Path) -> (PathBuf, String) {
    let custom = fixture.temp.path().join("custom hooks");
    write_hook(
        &custom,
        "pre-commit",
        &append_hook_script(log, "pre-commit"),
    );
    write_hook(
        &custom,
        "commit-msg",
        &format!(
            "#!/bin/sh\n[ -n \"$1\" ] || exit 1\nprintf 'commit-msg:%s\\n' \"$#\" >> '{}'\n",
            path_slash(log)
        ),
    );
    fs::write(custom.join("pre-commit.sample"), "sample\n").expect("sample hook");
    fs::write(custom.join("README.txt"), "unrelated\n").expect("unrelated hook file");
    let value = path_slash(&custom);
    fixture.run(&["config", "--local", "core.hooksPath", &value]);
    fixture.run(&["config", "--local", "arlott.fixture", "keep me"]);
    (custom, value)
}

#[tokio::test]
async fn installs_idempotently_chains_existing_hooks_and_restores_local_setting() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n", "fixture: base");
    let log = fixture.temp.path().join("hook.log");
    let (custom, custom_value) = configure_existing_hooks(&fixture, &log);
    let unrelated_before = fs::read(custom.join("README.txt")).expect("unrelated hook file");
    let sample_before = fs::read(custom.join("pre-commit.sample")).expect("sample hook");
    let pre_commit_before = fs::read(custom.join("pre-commit")).expect("existing hook");
    let commit_msg_before = fs::read(custom.join("commit-msg")).expect("existing hook");

    let git = Git::default();
    let cancel = CancellationToken::new();
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before install");
    let first = git
        .install_hooks(&expected, &cancel)
        .await
        .expect("first install");
    assert!(first.changed);
    assert_eq!(
        first.installation.previous_local_hooks_path.as_deref(),
        Some(custom_value.as_str())
    );
    assert!(
        same_directory(
            Path::new(&first.installation.chained_hooks_directory),
            &custom
        ),
        "{} should chain {}",
        first.installation.chained_hooks_directory,
        custom.display()
    );
    assert_eq!(
        first.installation.configured_hooks_path,
        first.installation.dispatcher_directory
    );
    let managed_value = first.installation.configured_hooks_path.clone();
    assert_eq!(
        fixture.local_hooks_path().as_deref(),
        Some(managed_value.as_str())
    );
    assert_eq!(
        fixture.run(&["config", "--local", "arlott.fixture"]),
        "keep me"
    );
    assert!(
        first
            .installation
            .files
            .iter()
            .any(|file| file.event == "pre-commit")
    );
    assert!(
        first
            .installation
            .files
            .iter()
            .any(|file| file.event == "commit-msg")
    );
    assert!(
        !first
            .installation
            .files
            .iter()
            .any(|file| file.event == "pre-commit.sample")
    );
    assert!(fixture.managed_hooks().join("pre-commit").is_file());
    assert!(!fixture.managed_hooks().join("pre-commit.sample").exists());
    assert_eq!(log_lines(&log), Vec::<String>::new());

    fixture.commit_file("one.txt", "one\n", "fixture: one");
    assert_eq!(
        log_lines(&log),
        ["pre-commit", "commit-msg:1"],
        "existing hooks run once through the dispatcher"
    );

    let state_before = fs::read(fixture.state_path()).expect("installation state");
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before repeat");
    let second = git
        .install_hooks(&expected, &cancel)
        .await
        .expect("repeat install");
    assert!(!second.changed);
    assert_eq!(second.installation, first.installation);
    assert_eq!(
        fs::read(fixture.state_path()).expect("state unchanged"),
        state_before
    );

    fixture.commit_file("two.txt", "two\n", "fixture: two");
    assert_eq!(
        log_lines(&log),
        ["pre-commit", "commit-msg:1", "pre-commit", "commit-msg:1"],
        "repeated install does not duplicate chaining"
    );

    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before removal");
    let removal = git
        .uninstall_hooks(&expected, &cancel)
        .await
        .expect("remove owned dispatcher");
    assert!(removal.removed);
    assert_eq!(
        removal.restored_local_hooks_path.as_deref(),
        Some(custom_value.as_str())
    );
    assert_eq!(
        fixture.local_hooks_path().as_deref(),
        Some(custom_value.as_str())
    );
    assert!(!fixture.managed_hooks().exists());
    assert!(!fixture.state_path().exists());
    assert!(!fixture.managed_base().exists());
    assert_eq!(
        fixture.run(&["config", "--local", "arlott.fixture"]),
        "keep me"
    );
    assert_eq!(
        fs::read(custom.join("README.txt")).expect("unrelated hook file"),
        unrelated_before
    );
    assert_eq!(
        fs::read(custom.join("pre-commit.sample")).expect("sample hook"),
        sample_before
    );
    assert_eq!(
        fs::read(custom.join("pre-commit")).expect("existing hook"),
        pre_commit_before
    );
    assert_eq!(
        fs::read(custom.join("commit-msg")).expect("existing hook"),
        commit_msg_before
    );

    fixture.commit_file("three.txt", "three\n", "fixture: three");
    assert_eq!(
        log_lines(&log),
        [
            "pre-commit",
            "commit-msg:1",
            "pre-commit",
            "commit-msg:1",
            "pre-commit",
            "commit-msg:1"
        ],
        "restored hooks still chain normally"
    );

    let before_second_uninstall = log_lines(&log);
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before second removal");
    let second_removal = git
        .uninstall_hooks(&expected, &cancel)
        .await
        .expect("second uninstall is a no-op");
    assert!(!second_removal.removed);
    assert_eq!(second_removal.restored_local_hooks_path, None);
    assert_eq!(
        fixture.local_hooks_path().as_deref(),
        Some(custom_value.as_str())
    );
    assert_eq!(log_lines(&log), before_second_uninstall);
}

#[tokio::test]
async fn restores_absence_when_default_hooks_directory_was_chained() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n", "fixture: base");
    let log = fixture.temp.path().join("hook.log");
    let default_hooks = fixture.repository.join(".git").join("hooks");
    write_hook(
        &default_hooks,
        "pre-commit",
        &append_hook_script(&log, "default-pre-commit"),
    );
    assert_eq!(fixture.local_hooks_path(), None);

    let git = Git::default();
    let cancel = CancellationToken::new();
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before install");
    let installed = git
        .install_hooks(&expected, &cancel)
        .await
        .expect("install without prior local setting");
    assert!(installed.changed);
    assert_eq!(installed.installation.previous_local_hooks_path, None);
    assert!(
        same_directory(
            Path::new(&installed.installation.chained_hooks_directory),
            &default_hooks
        ),
        "{} should chain {}",
        installed.installation.chained_hooks_directory,
        default_hooks.display()
    );

    fixture.commit_file("one.txt", "one\n", "fixture: one");
    assert_eq!(log_lines(&log), ["default-pre-commit"]);

    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before removal");
    let removal = git
        .uninstall_hooks(&expected, &cancel)
        .await
        .expect("remove dispatcher");
    assert!(removal.removed);
    assert_eq!(removal.restored_local_hooks_path, None);
    assert_eq!(fixture.local_hooks_path(), None);
    assert!(!fixture.managed_base().exists());

    fixture.commit_file("two.txt", "two\n", "fixture: two");
    assert_eq!(
        log_lines(&log),
        ["default-pre-commit", "default-pre-commit"]
    );
}

#[tokio::test]
async fn preserves_external_configuration_and_dispatcher_edits() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n", "fixture: base");
    let log = fixture.temp.path().join("hook.log");
    let (_custom, custom_value) = configure_existing_hooks(&fixture, &log);
    let git = Git::default();
    let cancel = CancellationToken::new();
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before install");
    let installed = git
        .install_hooks(&expected, &cancel)
        .await
        .expect("install dispatcher");
    let managed_value = installed.installation.configured_hooks_path.clone();
    let external_value = path_slash(&fixture.temp.path().join("other hooks"));

    fixture.run(&["config", "--local", "core.hooksPath", &external_value]);
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect after external config change");
    assert!(matches!(
        git.uninstall_hooks(&expected, &cancel).await,
        Err(HookError::OwnershipConflict(_))
    ));
    assert_eq!(
        fixture.local_hooks_path().as_deref(),
        Some(external_value.as_str())
    );
    assert!(fixture.managed_hooks().join("pre-commit").is_file());
    assert!(fixture.state_path().is_file());
    assert!(matches!(
        git.install_hooks(&expected, &cancel).await,
        Err(HookError::OwnershipConflict(_))
    ));
    assert_eq!(
        fixture.local_hooks_path().as_deref(),
        Some(external_value.as_str())
    );

    fixture.run(&["config", "--local", "core.hooksPath", &managed_value]);
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect after config restore");
    let wrapper = fixture.managed_hooks().join("pre-commit");
    let original_wrapper = fs::read(&wrapper).expect("managed wrapper");
    fs::write(&wrapper, b"#!/bin/sh\nexit 1\n# external edit\n").expect("external wrapper edit");
    assert!(matches!(
        git.uninstall_hooks(&expected, &cancel).await,
        Err(HookError::OwnershipConflict(_))
    ));
    assert_eq!(
        fs::read(&wrapper).expect("edited wrapper preserved"),
        b"#!/bin/sh\nexit 1\n# external edit\n"
    );
    assert_eq!(
        fixture.local_hooks_path().as_deref(),
        Some(managed_value.as_str())
    );
    assert!(fixture.state_path().is_file());

    fs::write(&wrapper, &original_wrapper).expect("restore wrapper");
    fs::write(fixture.managed_hooks().join("extra"), "external\n").expect("extra dispatcher file");
    assert!(matches!(
        git.uninstall_hooks(&expected, &cancel).await,
        Err(HookError::OwnershipConflict(_))
    ));
    assert!(fixture.managed_hooks().join("extra").is_file());
    assert!(fixture.state_path().is_file());

    fs::remove_file(fixture.managed_hooks().join("extra")).expect("remove extra file");
    let removal = git
        .uninstall_hooks(&expected, &cancel)
        .await
        .expect("remove after restoring owned files");
    assert!(removal.removed);
    assert_eq!(
        removal.restored_local_hooks_path.as_deref(),
        Some(custom_value.as_str())
    );
    assert_eq!(
        fixture.local_hooks_path().as_deref(),
        Some(custom_value.as_str())
    );
    assert!(!fixture.managed_base().exists());
}

#[tokio::test]
async fn missing_state_and_unavailable_git_do_not_mutate_repository_state() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n", "fixture: base");
    let log = fixture.temp.path().join("hook.log");
    let (_custom, custom_value) = configure_existing_hooks(&fixture, &log);
    let git = Git::default();
    let cancel = CancellationToken::new();
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before install");

    let missing = Git::new(
        fixture.temp.path().join("missing-git"),
        Duration::from_secs(2),
    );
    assert!(matches!(
        missing.install_hooks(&expected, &cancel).await,
        Err(HookError::Git(_))
    ));
    assert!(!fixture.managed_base().exists());
    assert_eq!(
        fixture.local_hooks_path().as_deref(),
        Some(custom_value.as_str())
    );

    git.install_hooks(&expected, &cancel)
        .await
        .expect("install with real Git");
    let state_before = fs::read(fixture.state_path()).expect("installation state");
    let wrapper_before =
        fs::read(fixture.managed_hooks().join("pre-commit")).expect("managed wrapper");
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect after install");
    let managed_value = fixture
        .local_hooks_path()
        .expect("managed local hooks path");

    assert!(matches!(
        missing.uninstall_hooks(&expected, &cancel).await,
        Err(HookError::Git(_))
    ));
    assert_eq!(
        fixture.local_hooks_path().as_deref(),
        Some(managed_value.as_str())
    );
    assert_eq!(
        fs::read(fixture.state_path()).expect("state preserved"),
        state_before
    );
    assert_eq!(
        fs::read(fixture.managed_hooks().join("pre-commit")).expect("wrapper preserved"),
        wrapper_before
    );

    fs::remove_file(fixture.state_path()).expect("remove state");
    assert!(matches!(
        git.uninstall_hooks(&expected, &cancel).await,
        Err(HookError::MissingState)
    ));
    assert_eq!(
        fixture.local_hooks_path().as_deref(),
        Some(managed_value.as_str())
    );
    assert!(fixture.managed_hooks().join("pre-commit").is_file());
    assert!(matches!(
        git.install_hooks(&expected, &cancel).await,
        Err(HookError::DispatcherExists(_))
    ));
    assert_eq!(
        fixture.local_hooks_path().as_deref(),
        Some(managed_value.as_str())
    );
}

#[tokio::test]
async fn blocks_install_when_worktree_config_overrides_the_local_scope() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n", "fixture: base");
    fixture.run(&["config", "extensions.worktreeConfig", "true"]);
    let worktree_hooks = fixture.temp.path().join("worktree hooks");
    let log = fixture.temp.path().join("hook.log");
    write_hook(
        &worktree_hooks,
        "pre-commit",
        &append_hook_script(&log, "worktree-pre-commit"),
    );
    let worktree_value = path_slash(&worktree_hooks);
    fixture.run(&["config", "--worktree", "core.hooksPath", &worktree_value]);
    let git = Git::default();
    let cancel = CancellationToken::new();
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before install");

    assert!(matches!(
        git.install_hooks(&expected, &cancel).await,
        Err(HookError::OwnershipConflict(_))
    ));
    assert_eq!(fixture.local_hooks_path(), None);
    assert_eq!(
        fixture.run(&["config", "--worktree", "--get", "core.hooksPath"]),
        worktree_value
    );
    assert!(!fixture.managed_base().exists());

    fixture.commit_file("one.txt", "one\n", "fixture: one");
    assert_eq!(log_lines(&log), ["worktree-pre-commit"]);
}

#[tokio::test]
async fn preserves_blocking_exit_status_through_dispatcher() {
    let fixture = Fixture::new();
    let base = fixture.commit_file("base.txt", "base\n", "fixture: base");
    let custom = fixture.temp.path().join("blocking hooks");
    write_hook(
        &custom,
        "commit-msg",
        "#!/bin/sh\nprintf 'existing hook blocked\\n' >&2\nexit 7\n",
    );
    fixture.run(&["config", "--local", "core.hooksPath", &path_slash(&custom)]);
    let git = Git::default();
    let cancel = CancellationToken::new();
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before install");
    git.install_hooks(&expected, &cancel)
        .await
        .expect("install blocking hook dispatcher");
    fs::write(fixture.repository.join("new.txt"), "new\n").expect("new file");
    fixture.run(&["add", "--", "new.txt"]);
    let commit = fixture.try_run(&["commit", "-m", "fixture: blocked"]);
    assert!(!commit.status.success());
    assert!(
        String::from_utf8_lossy(&commit.stderr).contains("existing hook blocked"),
        "stderr: {}",
        String::from_utf8_lossy(&commit.stderr)
    );
    assert_eq!(
        fixture.run(&["rev-parse", "HEAD"]),
        base,
        "blocking hook prevents commit"
    );
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before removal");
    let removal = git
        .uninstall_hooks(&expected, &cancel)
        .await
        .expect("remove blocking dispatcher");
    assert!(removal.removed);
}

use arlott_git::{
    CancellationToken, Git, GlobalHookConsent, HookError, HookInstallOptions, HookManager,
    HookScope, HookSeverity, HookState,
};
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
    saved_git_config_global: Option<OsString>,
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
        let saved_git_config_global = env::var_os("GIT_CONFIG_GLOBAL");
        restore_var("HOME", home.path());
        restore_var("USERPROFILE", home.path());
        restore_var("XDG_CONFIG_HOME", home.path().join(".config"));
        restore_saved("GIT_CONFIG_GLOBAL", &None);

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
            saved_git_config_global,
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
        self.commit_file_in(&self.repository, name, content, message)
    }

    fn commit_file_in(&self, cwd: &Path, name: &str, content: &str, message: &str) -> String {
        fs::write(cwd.join(name), content).expect("fixture file");
        self.run_in(cwd, &["add", "--", name]);
        self.run_in(cwd, &["commit", "-m", message]);
        self.run_in(cwd, &["rev-parse", "HEAD"])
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

    fn global_base(&self) -> PathBuf {
        self._home.path().join(".config").join("arlott")
    }

    fn global_state_path(&self) -> PathBuf {
        self.global_base().join("hook-installation.json")
    }

    fn global_hooks_path(&self) -> Option<String> {
        let output = self.git_output(
            &self.repository,
            &["config", "--global", "--get", "core.hooksPath"],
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
}

impl Drop for Fixture {
    fn drop(&mut self) {
        restore_saved("HOME", &self.saved_home);
        restore_saved("USERPROFILE", &self.saved_userprofile);
        restore_saved("XDG_CONFIG_HOME", &self.saved_xdg_config_home);
        restore_saved("GIT_CONFIG_GLOBAL", &self.saved_git_config_global);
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

#[cfg(unix)]
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(unix)]
fn racing_git_proxy(fixture: &Fixture, scope: &str, external: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let real_git = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .expect("locate Git");
    assert!(real_git.status.success());
    let real_git = String::from_utf8(real_git.stdout)
        .expect("utf8 Git path")
        .trim()
        .to_owned();
    let bin = fixture.temp.path().join("racing bin");
    fs::create_dir_all(&bin).expect("Git proxy directory");
    let proxy = bin.join("git");
    let marker = fixture.temp.path().join("raced-config");
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = config ] && [ \"$2\" = --file ] && [ ! -f {marker} ]; then\n    : > {marker}\n    {real_git} config {scope} core.hooksPath {external} || exit $?\nfi\nexec {real_git} \"$@\"\n",
        marker = shell_quote(&path_slash(&marker)),
        real_git = shell_quote(&real_git),
        external = shell_quote(external),
    );
    fs::write(&proxy, script).expect("racing Git proxy");
    fs::set_permissions(&proxy, fs::Permissions::from_mode(0o700)).expect("executable proxy");
    proxy
}

#[cfg(unix)]
fn scope_hooks_path(fixture: &Fixture, scope: &str) -> Option<String> {
    match scope {
        "--local" => fixture.local_hooks_path(),
        "--worktree" => fixture.worktree_hooks_path(&fixture.repository),
        "--global" => fixture.global_hooks_path(),
        _ => panic!("unknown hook scope {scope}"),
    }
}

#[cfg(unix)]
fn scope_base(fixture: &Fixture, scope: &str) -> PathBuf {
    match scope {
        "--local" => fixture.managed_base(),
        "--worktree" => fixture.managed_base().join("worktree"),
        "--global" => fixture.global_base(),
        _ => panic!("unknown hook scope {scope}"),
    }
}

#[cfg(unix)]
fn configure_scope_previous(fixture: &Fixture, scope: &str, previous: bool) -> Option<String> {
    if scope == "--worktree" {
        fixture.run(&["config", "extensions.worktreeConfig", "true"]);
    }
    if !previous {
        let hooks = fixture.repository.join(".git/hooks");
        write_hook(&hooks, "pre-commit", "#!/bin/sh\nexit 0\n");
        return None;
    }
    let prior = fixture.temp.path().join("prior hooks");
    let log = fixture.temp.path().join("prior.log");
    write_hook(&prior, "pre-commit", &append_hook_script(&log, "prior"));
    let value = path_slash(&prior);
    let flag = match scope {
        "--local" => "--local",
        "--worktree" => "--worktree",
        "--global" => "--global",
        _ => panic!("unknown hook scope {scope}"),
    };
    fixture.run(&["config", flag, "core.hooksPath", &value]);
    Some(value)
}

#[cfg(unix)]
async fn install_for_scope(
    git: &Git,
    fixture: &Fixture,
    scope: &str,
    cancel: &CancellationToken,
) -> Result<(), HookError> {
    let expected = Git::default()
        .inspect(&fixture.repository, cancel)
        .await
        .expect("inspect repository");
    match scope {
        "--local" => git.install_hooks(&expected, cancel).await.map(|_| ()),
        "--worktree" => git
            .install_worktree_hooks(&expected, &HookInstallOptions::default(), cancel)
            .await
            .map(|_| ()),
        "--global" => git
            .install_global_hooks(
                &fixture.repository,
                GlobalHookConsent::explicit_user_consent(),
                cancel,
            )
            .await
            .map(|_| ()),
        _ => panic!("unknown hook scope {scope}"),
    }
}

#[cfg(unix)]
async fn uninstall_for_scope(
    git: &Git,
    fixture: &Fixture,
    scope: &str,
    cancel: &CancellationToken,
) -> Result<(), HookError> {
    let expected = Git::default()
        .inspect(&fixture.repository, cancel)
        .await
        .expect("inspect repository");
    match scope {
        "--local" => git.uninstall_hooks(&expected, cancel).await.map(|_| ()),
        "--worktree" => git
            .uninstall_worktree_hooks(&expected, cancel)
            .await
            .map(|_| ()),
        "--global" => git
            .uninstall_global_hooks(&fixture.repository, cancel)
            .await
            .map(|_| ()),
        _ => panic!("unknown hook scope {scope}"),
    }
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

#[tokio::test]
async fn detects_other_managers_and_requires_explicit_chaining_consent() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n", "fixture: base");
    let log = fixture.temp.path().join("manager.log");
    let husky = fixture.repository.join(".husky");
    write_hook(
        &husky,
        "pre-commit",
        &append_hook_script(&log, "husky-pre-commit"),
    );
    fs::write(fixture.repository.join("lefthook.yml"), "pre-commit: {}\n")
        .expect("lefthook fixture");
    fs::write(
        fixture.repository.join(".pre-commit-config.yaml"),
        "repos: []\n",
    )
    .expect("pre-commit fixture");
    let git = Git::default();
    let cancel = CancellationToken::new();
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before manager status");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("inspect manager files");
    assert_eq!(
        status
            .managers
            .iter()
            .map(|manager| manager.manager)
            .collect::<Vec<_>>(),
        [
            HookManager::Husky,
            HookManager::Lefthook,
            HookManager::PreCommit
        ]
    );
    assert!(
        status
            .managers
            .iter()
            .find(|manager| manager.manager == HookManager::Husky)
            .is_some_and(|manager| manager.evidence.iter().any(|entry| entry == ".husky"))
    );

    let husky_value = path_slash(&husky);
    fixture.run(&["config", "--local", "core.hooksPath", &husky_value]);
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before status");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("inspect hooks");
    assert!(
        status
            .findings
            .iter()
            .any(|finding| finding.code == "hook.manager_detected"
                && finding.severity == HookSeverity::Warning)
    );
    assert_eq!(status.local.state, HookState::NotInstalled);
    assert!(!fixture.managed_base().exists());

    assert!(matches!(
        git.install_hooks(&expected, &cancel).await,
        Err(HookError::ExistingManagerConflict(list))
            if list.contains("husky")
                && list.contains("lefthook")
                && list.contains("pre-commit")
    ));
    assert_eq!(
        fixture.local_hooks_path().as_deref(),
        Some(husky_value.as_str())
    );
    assert!(!fixture.managed_base().exists());

    let partial = HookInstallOptions::chain([HookManager::Husky]);
    assert!(matches!(
        git.install_hooks_with_options(&expected, &partial, &cancel)
            .await,
        Err(HookError::ExistingManagerConflict(list))
            if !list.contains("husky")
                && list.contains("lefthook")
                && list.contains("pre-commit")
    ));

    let options = HookInstallOptions::chain([
        HookManager::Husky,
        HookManager::Lefthook,
        HookManager::PreCommit,
    ]);
    let installed = git
        .install_hooks_with_options(&expected, &options, &cancel)
        .await
        .expect("install with manager consent");
    assert!(installed.changed);
    assert!(same_directory(
        Path::new(&installed.installation.chained_hooks_directory),
        &husky
    ));
    fixture.commit_file("one.txt", "one\n", "fixture: one");
    assert_eq!(log_lines(&log), ["husky-pre-commit"]);

    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before removal");
    let removal = git
        .uninstall_hooks(&expected, &cancel)
        .await
        .expect("remove dispatcher");
    assert!(removal.removed);
    assert_eq!(
        fixture.local_hooks_path().as_deref(),
        Some(husky_value.as_str())
    );
}

#[tokio::test]
async fn global_install_requires_consent_and_preserves_unrelated_repositories() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n", "fixture: base");
    let other = fixture.temp.path().join("unrelated repo");
    fs::create_dir(&other).expect("unrelated repository directory");
    fixture.run_in(&other, &["init", "--initial-branch=main", "--template="]);
    fixture.run_in(&other, &["config", "user.name", "Arlott Fixture"]);
    fixture.run_in(&other, &["config", "user.email", "fixture@example.invalid"]);
    let default_log = fixture.temp.path().join("default.log");
    write_hook(
        &other.join(".git").join("hooks"),
        "pre-commit",
        &append_hook_script(&default_log, "default"),
    );
    fs::write(other.join("other.txt"), "other\n").expect("unrelated file");
    fixture.run_in(&other, &["add", "--", "other.txt"]);
    fixture.run_in(&other, &["commit", "-m", "fixture: other"]);
    assert_eq!(log_lines(&default_log), ["default"]);
    fs::write(&default_log, "").expect("reset log");

    let git = Git::default();
    let cancel = CancellationToken::new();
    let consent = GlobalHookConsent::explicit_user_consent();
    let installed = git
        .install_global_hooks(&fixture.repository, consent, &cancel)
        .await
        .expect("install global dispatcher");
    assert!(installed.changed);
    assert_eq!(installed.installation.previous_global_hooks_path, None);
    assert_eq!(
        fixture.global_hooks_path().as_deref(),
        Some(installed.installation.configured_hooks_path.as_str())
    );

    fs::write(other.join("second.txt"), "second\n").expect("unrelated file");
    fixture.run_in(&other, &["add", "--", "second.txt"]);
    fixture.run_in(&other, &["commit", "-m", "fixture: second"]);
    assert_eq!(log_lines(&default_log), ["default"]);
    assert!(!other.join(".git").join("arlott").exists());

    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect after global install");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("inspect global hooks");
    assert_eq!(status.global.state, HookState::Installed);
    assert_eq!(status.local.state, HookState::NotInstalled);
    assert!(
        status
            .findings
            .iter()
            .all(|finding| finding.severity != HookSeverity::Error)
    );

    let state_before = fs::read(fixture.global_state_path()).expect("global state");
    let repeat = git
        .install_global_hooks(&fixture.repository, consent, &cancel)
        .await
        .expect("repeat global install");
    assert!(!repeat.changed);
    assert_eq!(
        fs::read(fixture.global_state_path()).expect("state unchanged"),
        state_before
    );

    let wrapper = fixture.global_base().join("hooks").join("pre-commit");
    let original = fs::read(&wrapper).expect("global wrapper");
    fs::write(&wrapper, b"#!/bin/sh\nexit 1\n").expect("modified global wrapper");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("inspect modified global wrapper");
    assert!(
        status
            .findings
            .iter()
            .any(|finding| finding.code == "hook.dispatcher_modified"
                && finding.scope == HookScope::Global)
    );
    let plan = status.repair.clone().expect("global repair plan");
    let repaired = git
        .apply_hook_repair(&expected, &plan, &cancel)
        .await
        .expect("repair global wrapper");
    assert_eq!(repaired.global.state, HookState::Installed);
    assert_eq!(
        fs::read(&wrapper).expect("global wrapper restored"),
        original
    );

    let external = path_slash(&fixture.temp.path().join("external global hooks"));
    fixture.run(&["config", "--global", "core.hooksPath", &external]);
    assert!(matches!(
        git.uninstall_global_hooks(&fixture.repository, &cancel)
            .await,
        Err(HookError::OwnershipConflict(_))
    ));
    assert_eq!(
        fixture.global_hooks_path().as_deref(),
        Some(external.as_str())
    );
    assert!(
        fixture
            .global_base()
            .join("hooks")
            .join("pre-commit")
            .is_file()
    );

    fixture.run(&[
        "config",
        "--global",
        "core.hooksPath",
        &installed.installation.configured_hooks_path,
    ]);
    let removal = git
        .uninstall_global_hooks(&fixture.repository, &cancel)
        .await
        .expect("remove global dispatcher");
    assert!(removal.removed);
    assert_eq!(removal.restored_global_hooks_path, None);
    assert_eq!(fixture.global_hooks_path(), None);
    assert!(!fixture.global_base().join("hooks").exists());
    assert!(!fixture.global_state_path().exists());

    fs::write(&default_log, "").expect("reset log");
    fs::write(other.join("third.txt"), "third\n").expect("unrelated file");
    fixture.run_in(&other, &["add", "--", "third.txt"]);
    fixture.run_in(&other, &["commit", "-m", "fixture: third"]);
    assert_eq!(log_lines(&default_log), ["default"]);
}

#[tokio::test]
async fn global_install_chains_and_restores_previous_global_hooks() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n", "fixture: base");
    let previous = fixture.temp.path().join("previous global hooks");
    let log = fixture.temp.path().join("previous.log");
    write_hook(
        &previous,
        "pre-commit",
        &append_hook_script(&log, "previous-global"),
    );
    let previous_value = path_slash(&previous);
    fixture.run(&["config", "--global", "core.hooksPath", &previous_value]);

    let git = Git::default();
    let cancel = CancellationToken::new();
    let installed = git
        .install_global_hooks(
            &fixture.repository,
            GlobalHookConsent::explicit_user_consent(),
            &cancel,
        )
        .await
        .expect("install global dispatcher");
    assert_eq!(
        installed.installation.previous_global_hooks_path.as_deref(),
        Some(previous_value.as_str())
    );
    fixture.commit_file("one.txt", "one\n", "fixture: one");
    assert_eq!(log_lines(&log), ["previous-global"]);

    let removal = git
        .uninstall_global_hooks(&fixture.repository, &cancel)
        .await
        .expect("remove global dispatcher");
    assert!(removal.removed);
    assert_eq!(
        removal.restored_global_hooks_path.as_deref(),
        Some(previous_value.as_str())
    );
    assert_eq!(
        fixture.global_hooks_path().as_deref(),
        Some(previous_value.as_str())
    );
    fixture.commit_file("two.txt", "two\n", "fixture: two");
    assert_eq!(log_lines(&log), ["previous-global", "previous-global"]);
}

#[tokio::test]
async fn doctor_reports_and_repairs_changed_dispatcher_files_only_for_fresh_plans() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n", "fixture: base");
    let log = fixture.temp.path().join("hook.log");
    let (custom, _) = configure_existing_hooks(&fixture, &log);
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
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect after install");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("healthy status");
    assert_eq!(status.local.state, HookState::Installed);
    assert!(
        status
            .findings
            .iter()
            .all(|finding| finding.severity != HookSeverity::Error)
    );
    assert!(status.repair.is_none());

    let pre_commit = fixture.managed_hooks().join("pre-commit");
    let original_pre_commit = fs::read(&pre_commit).expect("managed wrapper");
    fs::remove_file(&pre_commit).expect("missing wrapper");
    let commit_msg = fixture.managed_hooks().join("commit-msg");
    fs::write(&commit_msg, b"#!/bin/sh\nexit 9\n").expect("modified wrapper");
    let state_before = fs::read(fixture.state_path()).expect("state before status");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("broken status");
    assert_eq!(status.local.state, HookState::OwnershipConflict);
    assert!(
        status
            .findings
            .iter()
            .any(|finding| finding.code == "hook.dispatcher_missing")
    );
    assert!(
        status
            .findings
            .iter()
            .any(|finding| finding.code == "hook.dispatcher_modified")
    );
    let plan = status.repair.clone().expect("repair plan");
    assert_eq!(plan.changes.len(), 2);
    assert!(
        plan.changes
            .iter()
            .any(|change| change.event == "commit-msg"
                && change.diff.contains("-#!/bin/sh")
                && change.diff.contains("+#!/bin/sh"))
    );
    assert_eq!(
        fs::read(fixture.state_path()).expect("state unchanged"),
        state_before
    );
    assert!(!pre_commit.exists());

    let repaired = git
        .apply_hook_repair(&expected, &plan, &cancel)
        .await
        .expect("apply repair");
    assert_eq!(repaired.local.state, HookState::Installed);
    assert!(repaired.repair.is_none());
    assert_eq!(
        fs::read(&pre_commit).expect("wrapper restored"),
        original_pre_commit
    );
    assert!(
        repaired
            .findings
            .iter()
            .all(|finding| finding.severity != HookSeverity::Error)
    );

    fs::write(&commit_msg, b"#!/bin/sh\nexit 8\n").expect("modified again");
    assert!(matches!(
        git.apply_hook_repair(&expected, &plan, &cancel).await,
        Err(HookError::StaleRepairPlan)
    ));
    assert_eq!(
        fs::read(&commit_msg).expect("edited wrapper preserved"),
        b"#!/bin/sh\nexit 8\n"
    );

    fixture.run(&["config", "--local", "core.hooksPath", &path_slash(&custom)]);
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("external config status");
    assert_eq!(status.local.state, HookState::OwnershipConflict);
    assert!(
        status
            .findings
            .iter()
            .any(|finding| finding.code == "hook.config_changed")
    );
    assert!(status.repair.is_none());
    assert!(matches!(
        git.apply_hook_repair(&expected, &plan, &cancel).await,
        Err(HookError::StaleRepairPlan) | Err(HookError::RepairUnavailable(_))
    ));

    fixture.run(&[
        "config",
        "--local",
        "core.hooksPath",
        &installed.installation.configured_hooks_path,
    ]);
    fs::remove_file(fixture.state_path()).expect("remove state");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("missing state status");
    assert_eq!(status.local.state, HookState::MissingState);
    assert!(
        status
            .findings
            .iter()
            .any(|finding| finding.code == "hook.missing_state")
    );
    assert!(status.repair.is_none());
}

#[tokio::test]
async fn doctor_reports_unexpected_files_broken_chains_and_stale_state() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n", "fixture: base");
    let log = fixture.temp.path().join("hook.log");
    let (custom, _) = configure_existing_hooks(&fixture, &log);
    let git = Git::default();
    let cancel = CancellationToken::new();
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before install");
    git.install_hooks(&expected, &cancel)
        .await
        .expect("install dispatcher");
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect after install");

    fs::write(fixture.managed_hooks().join("extra"), "external\n").expect("extra dispatcher file");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("unexpected file status");
    assert_eq!(status.local.state, HookState::OwnershipConflict);
    assert!(
        status
            .findings
            .iter()
            .any(|finding| finding.code == "hook.dispatcher_unexpected")
    );
    assert!(status.repair.is_none());
    fs::remove_file(fixture.managed_hooks().join("extra")).expect("remove extra file");

    fs::remove_dir_all(&custom).expect("remove chained directory");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("broken chain status");
    assert!(
        status
            .findings
            .iter()
            .any(|finding| finding.code == "hook.chained_directory_missing")
    );
    assert!(status.repair.is_none());

    let state = fs::read_to_string(fixture.state_path()).expect("state text");
    let mut value: serde_json::Value = serde_json::from_str(&state).expect("state JSON");
    value["version"] = serde_json::json!(99);
    fs::write(
        fixture.state_path(),
        serde_json::to_vec_pretty(&value).expect("state bytes"),
    )
    .expect("stale state");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("stale state status");
    assert_eq!(status.local.state, HookState::InvalidState);
    assert!(
        status
            .findings
            .iter()
            .any(|finding| finding.code == "hook.stale_version")
    );
    assert!(status.repair.is_none());
}

#[tokio::test]
async fn doctor_reports_unavailable_recorded_tool_without_offering_repair() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n", "fixture: base");
    fs::create_dir_all(fixture.repository.join(".git/hooks")).expect("default hooks directory");
    let tool = fixture.temp.path().join("arlott-tool");
    fs::write(&tool, "#!/bin/sh\nexit 0\n").expect("recorded tool");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).expect("executable tool");
    }
    let git = Git::default();
    let cancel = CancellationToken::new();
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before install");
    git.install_hooks_with_options(
        &expected,
        &HookInstallOptions::default().with_tool_path(&tool),
        &cancel,
    )
    .await
    .expect("install dispatcher with recorded tool");
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect after install");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("healthy tool status");
    assert!(
        status
            .findings
            .iter()
            .all(|finding| finding.severity != HookSeverity::Error)
    );
    assert!(status.repair.is_none());

    fs::remove_file(&tool).expect("remove recorded tool");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("unavailable tool status");
    assert!(
        status
            .findings
            .iter()
            .any(|finding| finding.scope == HookScope::Local
                && finding.code == "hook.tool_unavailable"
                && finding.severity == HookSeverity::Error)
    );
    assert!(status.repair.is_none());
}

#[tokio::test]
async fn doctor_repairs_missing_dispatcher_directory_and_non_executable_wrappers() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n", "fixture: base");
    let git = Git::default();
    let cancel = CancellationToken::new();
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before install");
    git.install_hooks(&expected, &cancel)
        .await
        .expect("install dispatcher");
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect after install");

    let hooks_dir = fixture.managed_hooks();
    fs::remove_dir_all(&hooks_dir).expect("remove dispatcher directory");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("missing directory status");
    assert_eq!(status.local.state, HookState::OwnershipConflict);
    assert!(
        status
            .findings
            .iter()
            .any(|finding| finding.code == "hook.dispatcher_missing")
    );
    let plan = status
        .repair
        .clone()
        .expect("repair plan for missing directory");
    assert_eq!(plan.changes.len(), status.local.managed_files.len());
    let repaired = git
        .apply_hook_repair(&expected, &plan, &cancel)
        .await
        .expect("repair missing directory");
    assert_eq!(repaired.local.state, HookState::Installed);
    assert!(hooks_dir.is_dir());
    assert!(repaired.repair.is_none());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let wrapper = hooks_dir.join("pre-commit");
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o644))
            .expect("remove execute permission");
        let status = git
            .inspect_hooks(&expected, &cancel)
            .await
            .expect("non-executable wrapper status");
        assert_eq!(status.local.state, HookState::OwnershipConflict);
        assert!(
            status
                .findings
                .iter()
                .any(|finding| finding.code == "hook.dispatcher_modified")
        );
        let plan = status.repair.clone().expect("repair plan for file mode");
        let repaired = git
            .apply_hook_repair(&expected, &plan, &cancel)
            .await
            .expect("repair file mode");
        assert_eq!(repaired.local.state, HookState::Installed);
        assert!(repaired.repair.is_none());
        assert_ne!(
            fs::metadata(&wrapper)
                .expect("repaired wrapper")
                .permissions()
                .mode()
                & 0o111,
            0
        );
    }
}

#[tokio::test]
async fn worktree_install_requires_extension_and_isolates_linked_checkout() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n", "fixture: base");
    let linked = fixture.temp.path().join("linked checkout");
    let linked_arg = path_slash(&linked);
    fixture.run(&["worktree", "add", "-b", "feature/demo", &linked_arg]);
    let log = fixture.temp.path().join("hook.log");
    let custom = fixture.temp.path().join("worktree hooks");
    write_hook(
        &custom,
        "pre-commit",
        &append_hook_script(&log, "worktree-custom"),
    );
    let git = Git::default();
    let cancel = CancellationToken::new();
    let expected = git
        .inspect(&linked, &cancel)
        .await
        .expect("inspect linked checkout before extension");

    assert!(matches!(
        git.install_worktree_hooks(&expected, &HookInstallOptions::default(), &cancel)
            .await,
        Err(HookError::WorktreeConfigRequired)
    ));
    assert_eq!(fixture.local_hooks_path(), None);
    assert!(!expected.location.git_dir.join("arlott").exists());

    fixture.run(&["config", "extensions.worktreeConfig", "true"]);
    let custom_value = path_slash(&custom);
    fixture.run_in(
        &linked,
        &["config", "--worktree", "core.hooksPath", &custom_value],
    );
    let expected = git
        .inspect(&linked, &cancel)
        .await
        .expect("inspect linked checkout after extension");
    let installed = git
        .install_worktree_hooks(&expected, &HookInstallOptions::default(), &cancel)
        .await
        .expect("install worktree dispatcher");
    assert!(installed.changed);
    assert_eq!(
        installed
            .installation
            .previous_worktree_hooks_path
            .as_deref(),
        Some(custom_value.as_str())
    );
    assert!(same_directory(
        Path::new(&installed.installation.chained_hooks_directory),
        &custom
    ));
    assert_eq!(
        installed.installation.configured_hooks_path,
        installed.installation.dispatcher_directory
    );
    let managed_value = installed.installation.configured_hooks_path.clone();
    assert_eq!(
        fixture.worktree_hooks_path(&linked).as_deref(),
        Some(managed_value.as_str())
    );
    assert_eq!(fixture.worktree_hooks_path(&fixture.repository), None);
    let state_path = expected
        .location
        .git_dir
        .join("arlott")
        .join("worktree")
        .join("hook-installation.json");
    assert!(state_path.is_file());

    let main_expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect main checkout");
    let main_status = git
        .inspect_hooks(&main_expected, &cancel)
        .await
        .expect("inspect main hooks");
    assert_eq!(main_status.worktree.state, HookState::NotInstalled);
    let linked_status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("inspect linked hooks");
    assert_eq!(linked_status.worktree.state, HookState::Installed);
    assert_eq!(linked_status.local.state, HookState::NotInstalled);
    assert_eq!(linked_status.global.state, HookState::NotInstalled);
    assert!(
        linked_status
            .findings
            .iter()
            .all(|finding| finding.severity != HookSeverity::Error)
    );

    fixture.commit_file("main.txt", "main\n", "fixture: main");
    assert_eq!(log_lines(&log), Vec::<String>::new());
    fixture.commit_file_in(&linked, "linked.txt", "linked\n", "fixture: linked");
    assert_eq!(log_lines(&log), ["worktree-custom"]);

    let state_before = fs::read(&state_path).expect("worktree installation state");
    let expected = git
        .inspect(&linked, &cancel)
        .await
        .expect("inspect before repeat");
    let repeated = git
        .install_worktree_hooks(&expected, &HookInstallOptions::default(), &cancel)
        .await
        .expect("repeat worktree install");
    assert!(!repeated.changed);
    assert_eq!(
        fs::read(&state_path).expect("state unchanged"),
        state_before
    );
    fixture.commit_file_in(&linked, "second.txt", "second\n", "fixture: second");
    assert_eq!(log_lines(&log), ["worktree-custom", "worktree-custom"]);

    let expected = git
        .inspect(&linked, &cancel)
        .await
        .expect("inspect before worktree removal");
    let removal = git
        .uninstall_worktree_hooks(&expected, &cancel)
        .await
        .expect("remove worktree dispatcher");
    assert!(removal.removed);
    assert_eq!(
        removal.restored_worktree_hooks_path.as_deref(),
        Some(custom_value.as_str())
    );
    assert_eq!(
        fixture.worktree_hooks_path(&linked).as_deref(),
        Some(custom_value.as_str())
    );
    assert!(!state_path.exists());
    fixture.commit_file_in(&linked, "third.txt", "third\n", "fixture: third");
    assert_eq!(
        log_lines(&log),
        ["worktree-custom", "worktree-custom", "worktree-custom"]
    );

    let expected = git
        .inspect(&linked, &cancel)
        .await
        .expect("inspect before repeated removal");
    let repeated_removal = git
        .uninstall_worktree_hooks(&expected, &cancel)
        .await
        .expect("repeated worktree uninstall");
    assert!(!repeated_removal.removed);
    assert_eq!(repeated_removal.restored_worktree_hooks_path, None);
    assert_eq!(
        fixture.worktree_hooks_path(&linked).as_deref(),
        Some(custom_value.as_str())
    );
}

#[tokio::test]
async fn worktree_doctor_repairs_files_and_reports_disabled_extension() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n", "fixture: base");
    fixture.run(&["config", "extensions.worktreeConfig", "true"]);
    let git = Git::default();
    let cancel = CancellationToken::new();
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before worktree install");
    let installed = git
        .install_worktree_hooks(&expected, &HookInstallOptions::default(), &cancel)
        .await
        .expect("install worktree dispatcher");
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect after worktree install");
    let state_path = expected
        .location
        .git_dir
        .join("arlott")
        .join("worktree")
        .join("hook-installation.json");
    let dispatcher = PathBuf::from(&installed.installation.dispatcher_directory);
    let pre_commit = dispatcher.join("pre-commit");
    let original_pre_commit = fs::read(&pre_commit).expect("worktree wrapper");
    fs::write(&pre_commit, b"#!/bin/sh\nexit 9\n").expect("modified worktree wrapper");
    fs::remove_file(dispatcher.join("commit-msg")).expect("missing worktree wrapper");

    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("broken worktree status");
    assert_eq!(status.worktree.state, HookState::OwnershipConflict);
    assert!(status.findings.iter().any(|finding| {
        finding.scope == HookScope::Worktree && finding.code == "hook.dispatcher_modified"
    }));
    assert!(status.findings.iter().any(|finding| {
        finding.scope == HookScope::Worktree && finding.code == "hook.dispatcher_missing"
    }));
    let plan = status.repair.clone().expect("worktree repair plan");
    assert_eq!(plan.changes.len(), 2);
    assert!(
        plan.changes
            .iter()
            .all(|change| change.scope == HookScope::Worktree)
    );
    let repaired = git
        .apply_hook_repair(&expected, &plan, &cancel)
        .await
        .expect("repair worktree dispatcher");
    assert_eq!(repaired.worktree.state, HookState::Installed);
    assert!(repaired.repair.is_none());
    assert_eq!(
        fs::read(&pre_commit).expect("restored worktree wrapper"),
        original_pre_commit
    );

    fs::write(&pre_commit, b"#!/bin/sh\nexit 8\n").expect("modified worktree wrapper again");
    assert!(matches!(
        git.apply_hook_repair(&expected, &plan, &cancel).await,
        Err(HookError::StaleRepairPlan)
    ));
    assert_eq!(
        fs::read(&pre_commit).expect("newer edit preserved"),
        b"#!/bin/sh\nexit 8\n"
    );
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("fresh worktree status");
    let fresh_plan = status.repair.clone().expect("fresh repair plan");
    git.apply_hook_repair(&expected, &fresh_plan, &cancel)
        .await
        .expect("restore newer edit");
    assert_eq!(
        fs::read(&pre_commit).expect("restored worktree wrapper again"),
        original_pre_commit
    );

    let state_before = fs::read(&state_path).expect("worktree state before disabling");
    fixture.run(&["config", "extensions.worktreeConfig", "false"]);
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect with disabled worktree config");
    let disabled = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("disabled worktree status");
    assert_eq!(disabled.worktree.state, HookState::InvalidState);
    assert!(disabled.findings.iter().any(|finding| {
        finding.scope == HookScope::Worktree && finding.code == "hook.worktree_config_disabled"
    }));
    assert!(disabled.repair.is_none());
    assert!(matches!(
        git.uninstall_worktree_hooks(&expected, &cancel).await,
        Err(HookError::OwnershipConflict(_))
    ));
    assert_eq!(
        fs::read(&state_path).expect("disabled state preserved"),
        state_before
    );
    assert!(pre_commit.is_file());
    assert!(matches!(
        git.install_worktree_hooks(&expected, &HookInstallOptions::default(), &cancel)
            .await,
        Err(HookError::WorktreeConfigRequired)
    ));

    fixture.run(&["config", "extensions.worktreeConfig", "true"]);
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect after re-enabling worktree config");
    let removal = git
        .uninstall_worktree_hooks(&expected, &cancel)
        .await
        .expect("remove worktree dispatcher");
    assert!(removal.removed);
    assert_eq!(removal.restored_worktree_hooks_path, None);
    assert!(!state_path.exists());
    assert!(!dispatcher.exists());
}

#[tokio::test]
async fn worktree_install_requires_manager_chaining_consent() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n", "fixture: base");
    fixture.run(&["config", "extensions.worktreeConfig", "true"]);
    let log = fixture.temp.path().join("manager.log");
    let husky = fixture.repository.join(".husky");
    write_hook(
        &husky,
        "pre-commit",
        &append_hook_script(&log, "husky-pre-commit"),
    );
    let husky_value = path_slash(&husky);
    fixture.run(&["config", "--worktree", "core.hooksPath", &husky_value]);
    let git = Git::default();
    let cancel = CancellationToken::new();
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before worktree manager install");
    assert!(matches!(
        git.install_worktree_hooks(&expected, &HookInstallOptions::default(), &cancel)
            .await,
        Err(HookError::ExistingManagerConflict(list)) if list.contains("husky")
    ));
    assert_eq!(
        fixture.worktree_hooks_path(&fixture.repository).as_deref(),
        Some(husky_value.as_str())
    );
    assert!(!expected.location.git_dir.join("arlott").exists());

    let options = HookInstallOptions::chain([HookManager::Husky]);
    let installed = git
        .install_worktree_hooks(&expected, &options, &cancel)
        .await
        .expect("install worktree dispatcher with consent");
    assert!(installed.changed);
    assert!(same_directory(
        Path::new(&installed.installation.chained_hooks_directory),
        &husky
    ));
    fixture.commit_file("one.txt", "one\n", "fixture: one");
    assert_eq!(log_lines(&log), ["husky-pre-commit"]);

    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect after worktree manager install");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("inspect worktree manager status");
    assert_eq!(status.worktree.state, HookState::Installed);
    assert!(
        status
            .managers
            .iter()
            .any(|manager| manager.manager == HookManager::Husky)
    );
    let removal = git
        .uninstall_worktree_hooks(&expected, &cancel)
        .await
        .expect("remove worktree manager dispatcher");
    assert!(removal.removed);
    assert_eq!(
        removal.restored_worktree_hooks_path.as_deref(),
        Some(husky_value.as_str())
    );
    assert_eq!(
        fixture.worktree_hooks_path(&fixture.repository).as_deref(),
        Some(husky_value.as_str())
    );
}

#[tokio::test]
async fn worktree_uninstall_preserves_external_configuration_and_dispatcher_edits() {
    let fixture = Fixture::new();
    fixture.commit_file("base.txt", "base\n", "fixture: base");
    fixture.run(&["config", "extensions.worktreeConfig", "true"]);
    let git = Git::default();
    let cancel = CancellationToken::new();
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect before worktree install");
    let installed = git
        .install_worktree_hooks(&expected, &HookInstallOptions::default(), &cancel)
        .await
        .expect("install worktree dispatcher");
    let dispatcher = PathBuf::from(&installed.installation.dispatcher_directory);
    let state_path = expected
        .location
        .git_dir
        .join("arlott")
        .join("worktree")
        .join("hook-installation.json");
    let wrapper = dispatcher.join("pre-commit");
    let original_wrapper = fs::read(&wrapper).expect("owned worktree wrapper");
    let original_state = fs::read(&state_path).expect("worktree state");

    fs::write(&wrapper, b"#!/bin/sh\nexit 5\n").expect("external wrapper edit");
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect after wrapper edit");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("modified worktree status");
    assert_eq!(status.worktree.state, HookState::OwnershipConflict);
    assert!(status.findings.iter().any(|finding| {
        finding.scope == HookScope::Worktree && finding.code == "hook.dispatcher_modified"
    }));
    assert!(matches!(
        git.uninstall_worktree_hooks(&expected, &cancel).await,
        Err(HookError::OwnershipConflict(_))
    ));
    assert_eq!(
        fs::read(&wrapper).expect("external wrapper edit preserved"),
        b"#!/bin/sh\nexit 5\n"
    );
    assert_eq!(
        fs::read(&state_path).expect("state preserved after wrapper edit"),
        original_state
    );
    let plan = status.repair.expect("worktree repair plan");
    git.apply_hook_repair(&expected, &plan, &cancel)
        .await
        .expect("repair worktree wrapper");
    assert_eq!(
        fs::read(&wrapper).expect("restored worktree wrapper"),
        original_wrapper
    );

    let unexpected = dispatcher.join("post-applypatch");
    fs::write(&unexpected, b"#!/bin/sh\nexit 0\n").expect("unexpected dispatcher file");
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect after unexpected entry");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("unexpected worktree entry status");
    assert_eq!(status.worktree.state, HookState::OwnershipConflict);
    assert!(status.findings.iter().any(|finding| {
        finding.scope == HookScope::Worktree && finding.code == "hook.dispatcher_unexpected"
    }));
    assert!(status.repair.is_none());
    assert!(matches!(
        git.uninstall_worktree_hooks(&expected, &cancel).await,
        Err(HookError::OwnershipConflict(_))
    ));
    assert!(unexpected.is_file());
    assert_eq!(
        fs::read(&state_path).expect("state preserved after unexpected entry"),
        original_state
    );
    fs::remove_file(&unexpected).expect("remove unexpected entry");

    let external = fixture.temp.path().join("external worktree hooks");
    fs::create_dir(&external).expect("external hooks directory");
    let external_value = path_slash(&external);
    fixture.run(&["config", "--worktree", "core.hooksPath", &external_value]);
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect after external config change");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("externally changed worktree status");
    assert_eq!(status.worktree.state, HookState::OwnershipConflict);
    assert!(status.findings.iter().any(|finding| {
        finding.scope == HookScope::Worktree && finding.code == "hook.config_changed"
    }));
    assert!(status.repair.is_none());
    assert!(matches!(
        git.uninstall_worktree_hooks(&expected, &cancel).await,
        Err(HookError::OwnershipConflict(_))
    ));
    assert_eq!(
        fixture.worktree_hooks_path(&fixture.repository).as_deref(),
        Some(external_value.as_str())
    );
    assert_eq!(
        fs::read(&state_path).expect("state preserved after config change"),
        original_state
    );
    assert!(wrapper.is_file());

    fixture.run(&[
        "config",
        "--worktree",
        "core.hooksPath",
        &installed.installation.configured_hooks_path,
    ]);
    let expected = git
        .inspect(&fixture.repository, &cancel)
        .await
        .expect("inspect after restoring worktree config");
    let status = git
        .inspect_hooks(&expected, &cancel)
        .await
        .expect("restored worktree status");
    assert_eq!(status.worktree.state, HookState::Installed);
    let removal = git
        .uninstall_worktree_hooks(&expected, &cancel)
        .await
        .expect("remove worktree dispatcher");
    assert!(removal.removed);
    assert_eq!(removal.restored_worktree_hooks_path, None);
    assert!(!state_path.exists());
    assert!(!dispatcher.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn competing_git_write_is_preserved_during_install_in_every_scope() {
    for scope in ["--local", "--worktree", "--global"] {
        for previous in [false, true] {
            let fixture = Fixture::new();
            fixture.commit_file("base.txt", "base\n", "fixture: base");
            configure_scope_previous(&fixture, scope, previous);
            let external = path_slash(&fixture.temp.path().join("external hooks"));
            let proxy = racing_git_proxy(&fixture, scope, &external);
            let git = Git::new(proxy, Duration::from_secs(15));
            let cancel = CancellationToken::new();
            match install_for_scope(&git, &fixture, scope, &cancel).await {
                Err(HookError::OwnershipConflict(_)) => {}
                Ok(()) => panic!("{scope} previous={previous} install unexpectedly succeeded"),
                Err(error) => {
                    panic!("{scope} previous={previous} unexpected install error: {error:?}")
                }
            }
            assert_eq!(
                scope_hooks_path(&fixture, scope).as_deref(),
                Some(external.as_str()),
                "{scope} previous={previous} must preserve the competing write"
            );
            let base = scope_base(&fixture, scope);
            assert!(base.join("hook-installing.json").is_file());
            assert!(!base.join("hook-installation.json").exists());
            assert!(base.join("hooks").join("pre-commit").is_file());
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn competing_git_write_is_preserved_during_removal_in_every_scope() {
    for scope in ["--local", "--worktree", "--global"] {
        for previous in [false, true] {
            let fixture = Fixture::new();
            fixture.commit_file("base.txt", "base\n", "fixture: base");
            configure_scope_previous(&fixture, scope, previous);
            let cancel = CancellationToken::new();
            install_for_scope(&Git::default(), &fixture, scope, &cancel)
                .await
                .unwrap_or_else(|error| {
                    panic!("{scope} previous={previous} initial install failed: {error:?}")
                });
            let external = path_slash(&fixture.temp.path().join("external hooks"));
            let proxy = racing_git_proxy(&fixture, scope, &external);
            let git = Git::new(proxy, Duration::from_secs(15));
            match uninstall_for_scope(&git, &fixture, scope, &cancel).await {
                Err(HookError::OwnershipConflict(_)) => {}
                Ok(()) => panic!("{scope} previous={previous} removal unexpectedly succeeded"),
                Err(error) => {
                    panic!("{scope} previous={previous} unexpected removal error: {error:?}")
                }
            }
            assert_eq!(
                scope_hooks_path(&fixture, scope).as_deref(),
                Some(external.as_str()),
                "{scope} previous={previous} must preserve the competing write"
            );
            let base = scope_base(&fixture, scope);
            assert!(base.join("hook-removal.json").is_file());
            assert!(!base.join("hook-installation.json").exists());
            assert!(base.join("hooks").join("pre-commit").is_file());
        }
    }
}

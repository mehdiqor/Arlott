use arlott_application::{
    git::RepositoryLocation,
    hooks::{
        HookEvent, HookTask, HookTaskAccess, HookTaskAuthorizationError, HookTaskAuthorizer,
        HookValidation,
    },
};
use arlott_git::{
    CancellationToken, Git, HookTaskStatus, forward_hook, parse_pre_push_records,
    read_bounded_input, run_hook_tasks,
};
use std::{
    fs::{self, OpenOptions},
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    process::{Command as StdCommand, Stdio},
    sync::Arc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    repository: PathBuf,
    location: RepositoryLocation,
    git: Git,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temporary root");
        let root = dunce::canonicalize(temp.path()).expect("canonical root");
        let repository = root.join("repo with space");
        fs::create_dir(&repository).expect("repository directory");
        let fixture = Self {
            _temp: temp,
            root,
            repository: repository.clone(),
            location: RepositoryLocation {
                git_dir: repository.join(".git"),
                common_dir: repository.join(".git"),
                worktree: Some(repository.clone()),
            },
            git: Git::new("git", Duration::from_secs(20)),
        };
        fixture.git_ok(&["init", "--initial-branch=main", "--template="]);
        fixture.git_ok(&["config", "core.autocrlf", "false"]);
        fixture.git_ok(&["config", "user.name", "Arlott Fixture"]);
        fixture.git_ok(&["config", "user.email", "fixture@example.invalid"]);
        fixture.commit_file("base.txt", "base\n", "feat: add base fixture");
        fixture
    }

    fn git_ok(&self, args: &[&str]) -> String {
        let output = StdCommand::new("git")
            .current_dir(&self.repository)
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .env("XDG_CONFIG_HOME", &self.root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.root.join(".gitconfig"))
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
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .expect("text Git output")
            .trim_end()
            .to_owned()
    }

    fn commit_file(&self, name: &str, content: &str, message: &str) -> String {
        let path = self.repository.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("fixture directory");
        }
        fs::write(path, content).expect("fixture file");
        self.git_ok(&["add", "--", name]);
        self.git_ok(&["commit", "-m", message]);
        self.git_ok(&["rev-parse", "HEAD"])
    }

    fn marker(&self, name: &str) -> PathBuf {
        self.root.join("markers").join(name)
    }
}

fn worker_exe() -> String {
    std::env::current_exe()
        .expect("test executable")
        .to_string_lossy()
        .into_owned()
}

fn worker_task(id: &str, actions: &[impl AsRef<str>]) -> HookTask {
    let mut args = vec![
        "hook_worker".to_owned(),
        "--exact".to_owned(),
        "--nocapture".to_owned(),
        "--".to_owned(),
    ];
    args.extend(actions.iter().map(|action| action.as_ref().to_owned()));
    HookTask {
        id: id.to_owned(),
        builtin: None,
        executable: Some(worker_exe()),
        args,
        include: Vec::new(),
        exclude: Vec::new(),
        after: Vec::new(),
        timeout_seconds: Some(15),
        working_directory: None,
        access: HookTaskAccess::Write,
    }
}

struct Allow;

impl HookTaskAuthorizer for Allow {
    fn authorize(
        &self,
        _event: HookEvent,
        _task: &HookTask,
        _event_args: &[String],
    ) -> Result<(), HookTaskAuthorizationError> {
        Ok(())
    }
}

struct Deny;

impl HookTaskAuthorizer for Deny {
    fn authorize(
        &self,
        _event: HookEvent,
        _task: &HookTask,
        _event_args: &[String],
    ) -> Result<(), HookTaskAuthorizationError> {
        Err(HookTaskAuthorizationError::Denied("not approved".into()))
    }
}

struct Unavailable;

impl HookTaskAuthorizer for Unavailable {
    fn authorize(
        &self,
        _event: HookEvent,
        _task: &HookTask,
        _event_args: &[String],
    ) -> Result<(), HookTaskAuthorizationError> {
        Err(HookTaskAuthorizationError::Unavailable(
            "store unavailable".into(),
        ))
    }
}

fn millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis())
}

fn append_line(path: &str, line: &str) {
    let path = Path::new(path);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).expect("append directory");
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .expect("append file");
    writeln!(file, "{line}").expect("append line");
    file.flush().expect("flush append");
}

/// Helper executed as a hook task process by re-invoking this test binary.
#[test]
fn hook_worker() {
    let raw: Vec<String> = std::env::args().collect();
    let Some(index) = raw.iter().position(|argument| argument == "--") else {
        return;
    };
    let actions = &raw[index + 1..];
    if actions.is_empty() {
        return;
    }
    for action in actions {
        if let Some(path) = action.strip_prefix("stdin:") {
            let mut bytes = Vec::new();
            std::io::stdin()
                .read_to_end(&mut bytes)
                .expect("read forwarded stdin");
            fs::write(path, bytes).expect("write stdin capture");
        } else if let Some(specification) = action.strip_prefix("append:") {
            let (path, text) = specification.split_once('|').expect("append path|text");
            append_line(path, text);
        } else if let Some(specification) = action.strip_prefix("logtime:") {
            let (path, label) = specification.split_once('|').expect("logtime path|label");
            append_line(path, &format!("{}|{label}", millis()));
        } else if let Some(milliseconds) = action.strip_prefix("sleep:") {
            thread::sleep(Duration::from_millis(
                milliseconds.parse().expect("sleep milliseconds"),
            ));
        } else if let Some(specification) = action.strip_prefix("spawn-sleeper:") {
            let (milliseconds, marker) = specification
                .split_once('|')
                .expect("spawn-sleeper milliseconds|marker");
            let mut child = StdCommand::new(std::env::current_exe().expect("worker executable"))
                .args([
                    "hook_worker",
                    "--exact",
                    "--nocapture",
                    "--",
                    &format!("sleep:{milliseconds}"),
                    &format!("append:{marker}|child-finished"),
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn sleeper child");
            let _ = child.wait();
        } else if let Some(text) = action.strip_prefix("stdout:") {
            let mut stdout = std::io::stdout().lock();
            writeln!(stdout, "{text}").expect("write stdout");
            stdout.flush().expect("flush stdout");
        } else if let Some(text) = action.strip_prefix("stderr:") {
            let mut stderr = std::io::stderr().lock();
            writeln!(stderr, "{text}").expect("write stderr");
            stderr.flush().expect("flush stderr");
        } else if let Some(code) = action.strip_prefix("exit:") {
            std::io::stdout().flush().expect("flush stdout");
            std::io::stderr().flush().expect("flush stderr");
            std::process::exit(code.parse().expect("exit code"));
        }
    }
}

fn timeline(path: &Path) -> (u128, u128) {
    let content = fs::read_to_string(path).expect("timeline log");
    let times = content
        .lines()
        .map(|line| {
            line.split_once('|')
                .expect("time|label")
                .0
                .parse::<u128>()
                .expect("milliseconds")
        })
        .collect::<Vec<_>>();
    assert_eq!(times.len(), 2, "expected start and end entries");
    (times[0], times[1])
}

#[test]
fn parses_bounded_pre_push_records_and_reads_bounded_input() {
    let zero = "0".repeat(40);
    let first = "1".repeat(40);
    let second = "a".repeat(40);
    let input = format!(
        "refs/heads/main {first} refs/heads/main {zero}\r\nrefs/heads/feature {second} refs/heads/feature {first}\n"
    );
    let records = parse_pre_push_records(input.as_bytes()).expect("valid records");
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].local_ref, "refs/heads/main");
    assert_eq!(records[0].remote_oid, zero);
    assert_eq!(records[1].local_oid, second);
    assert_eq!(records[1].remote_oid, first);

    for invalid in [
        "too few fields\n",
        "refs/heads/main not-an-oid refs/heads/main 0000000000000000000000000000000000000000\n",
        "refs/heads/main 1111111111111111111111111111111111111111 refs/heads/main 0000000000000000000000000000000000000000 extra\n",
    ] {
        assert!(parse_pre_push_records(invalid.as_bytes()).is_err());
    }

    let oversized = vec![b'x'; 1024 * 1024 + 1];
    assert!(read_bounded_input(oversized.as_slice()).is_err());
    assert_eq!(
        read_bounded_input(&b"bounded"[..]).expect("bounded input"),
        b"bounded"
    );
}

#[tokio::test]
async fn runs_read_only_tasks_concurrently_with_a_bound_and_reports_declaration_order() {
    let fixture = Fixture::new();
    let mut tasks = Vec::new();
    for id in ["a", "b", "c", "d", "e"] {
        let relative = format!("work/{id}");
        fs::create_dir_all(fixture.repository.join(&relative)).expect("work directory");
        let mut task = worker_task(
            id,
            &[
                "logtime:time.log|start".to_owned(),
                format!("stdout:token-{id}"),
                "sleep:500".to_owned(),
                "logtime:time.log|end".to_owned(),
            ],
        );
        task.access = HookTaskAccess::ReadOnly;
        task.working_directory = Some(relative);
        tasks.push(task);
    }

    let started = std::time::Instant::now();
    let outcome = run_hook_tasks(
        &fixture.git,
        &fixture.location,
        HookEvent::PreCommit,
        tasks,
        &HookValidation::default_policy(),
        &[],
        &[],
        Arc::new(Allow),
        &CancellationToken::new(),
    )
    .await
    .expect("hook run");
    let elapsed = started.elapsed();
    assert_eq!(outcome.exit_code, 0);
    assert_eq!(
        outcome
            .tasks
            .iter()
            .map(|task| task.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "b", "c", "d", "e"]
    );
    for (index, task) in outcome.tasks.iter().enumerate() {
        assert_eq!(task.status, HookTaskStatus::Success);
        let id = ["a", "b", "c", "d", "e"][index];
        assert!(
            String::from_utf8_lossy(&task.stdout).contains(&format!("token-{id}")),
            "stdout for {id}: {}",
            String::from_utf8_lossy(&task.stdout)
        );
    }
    let intervals = ["a", "b", "c", "d", "e"]
        .map(|id| timeline(&fixture.repository.join(format!("work/{id}/time.log"))));
    let mut events = Vec::new();
    for (start, end) in intervals {
        events.push((start, 1));
        events.push((end, -1));
    }
    events.sort_by_key(|event| (event.0, event.1));
    let mut active = 0i32;
    let mut peak = 0i32;
    for (_, delta) in events {
        active += delta;
        peak = peak.max(active);
    }
    assert_eq!(
        peak, 4,
        "read-only concurrency must be bounded to four tasks"
    );
    assert!(
        elapsed < Duration::from_millis(2_100),
        "five 500ms tasks with four slots should finish in about two waves, took {elapsed:?}"
    );
}

#[tokio::test]
async fn serializes_writer_tasks() {
    let fixture = Fixture::new();
    let mut tasks = Vec::new();
    for id in ["writer-a", "writer-b"] {
        let relative = format!("work/{id}");
        fs::create_dir_all(fixture.repository.join(&relative)).expect("writer directory");
        let mut task = worker_task(
            id,
            &[
                "logtime:time.log|start".to_owned(),
                "sleep:350".to_owned(),
                "logtime:time.log|end".to_owned(),
            ],
        );
        task.working_directory = Some(relative);
        tasks.push(task);
    }
    let outcome = run_hook_tasks(
        &fixture.git,
        &fixture.location,
        HookEvent::PreCommit,
        tasks,
        &HookValidation::default_policy(),
        &[],
        &[],
        Arc::new(Allow),
        &CancellationToken::new(),
    )
    .await
    .expect("hook run");
    assert_eq!(outcome.exit_code, 0);
    let first = timeline(&fixture.repository.join("work/writer-a/time.log"));
    let second = timeline(&fixture.repository.join("work/writer-b/time.log"));
    assert!(
        first.1 <= second.0 || second.1 <= first.0,
        "writer intervals overlap: {first:?} and {second:?}"
    );
}

#[tokio::test]
async fn times_out_and_terminates_the_process_tree() {
    let fixture = Fixture::new();
    let marker = fixture.marker("grandchild-finished");
    let mut task = worker_task(
        "timeout",
        &[
            format!(
                "spawn-sleeper:1200|{}",
                marker.to_string_lossy().replace('\\', "/")
            ),
            "sleep:10000".to_owned(),
        ],
    );
    task.timeout_seconds = Some(1);
    let started = std::time::Instant::now();
    let outcome = run_hook_tasks(
        &fixture.git,
        &fixture.location,
        HookEvent::PreCommit,
        vec![task],
        &HookValidation::default_policy(),
        &[],
        &[],
        Arc::new(Allow),
        &CancellationToken::new(),
    )
    .await
    .expect("hook run");
    assert_eq!(outcome.exit_code, 1);
    assert_eq!(outcome.tasks[0].status, HookTaskStatus::TimedOut);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "timeout must not wait for the task to finish"
    );
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(
        !marker.exists(),
        "timed out task must terminate its whole process tree"
    );
}

#[tokio::test]
async fn cancellation_drains_running_tasks_and_skips_dependents() {
    let fixture = Fixture::new();
    let marker = fixture.marker("finished");
    let dependent_marker = fixture.marker("dependent");
    let mut slow = worker_task(
        "slow",
        &[
            format!(
                "append:{}|started",
                marker.to_string_lossy().replace('\\', "/")
            ),
            "sleep:10000".to_owned(),
            format!(
                "append:{}|finished",
                marker.to_string_lossy().replace('\\', "/")
            ),
        ],
    );
    slow.timeout_seconds = Some(30);
    let mut dependent = worker_task(
        "dependent",
        &[format!(
            "append:{}|ran",
            dependent_marker.to_string_lossy().replace('\\', "/")
        )],
    );
    dependent.after = vec!["slow".to_owned()];
    dependent.access = HookTaskAccess::ReadOnly;

    let cancel = CancellationToken::new();
    let run_cancel = cancel.clone();
    let git = fixture.git.clone();
    let location = fixture.location.clone();
    let running = tokio::spawn(async move {
        run_hook_tasks(
            &git,
            &location,
            HookEvent::PreCommit,
            vec![slow, dependent],
            &HookValidation::default_policy(),
            &[],
            &[],
            Arc::new(Allow),
            &run_cancel,
        )
        .await
    });
    for _ in 0..200 {
        if marker.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(marker.exists(), "slow task did not start");
    cancel.cancel();
    let outcome = running
        .await
        .expect("join hook run")
        .expect("hook run result");
    assert_eq!(outcome.exit_code, 130);
    assert_eq!(outcome.tasks.len(), 2);
    assert!(
        outcome
            .tasks
            .iter()
            .all(|task| task.status == HookTaskStatus::Cancelled)
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !fs::read_to_string(&marker)
            .expect("marker content")
            .contains("finished"),
        "cancelled task process tree must be terminated"
    );
    assert!(!dependent_marker.exists(), "dependent must not execute");
}

#[tokio::test]
async fn reports_parallel_output_in_declaration_order_and_skips_blocked_dependents() {
    let fixture = Fixture::new();
    let mut first = worker_task("first", &["stdout:ONE", "sleep:150"]);
    first.access = HookTaskAccess::ReadOnly;
    let second = worker_task("second", &["stderr:BAD", "exit:3"]);
    let mut dependent = worker_task("dependent", &["stdout:NO"]);
    dependent.after = vec!["second".to_owned()];
    let mut chain = worker_task("chain", &["stdout:NO"]);
    chain.after = vec!["dependent".to_owned()];
    let other = worker_task("other", &["stdout:TWO"]);
    let outcome = run_hook_tasks(
        &fixture.git,
        &fixture.location,
        HookEvent::PreCommit,
        vec![first, second, dependent, chain, other],
        &HookValidation::default_policy(),
        &[],
        &[],
        Arc::new(Allow),
        &CancellationToken::new(),
    )
    .await
    .expect("hook run");
    assert_eq!(outcome.exit_code, 1);
    let statuses = outcome
        .tasks
        .iter()
        .map(|task| (task.id.as_str(), task.status))
        .collect::<Vec<_>>();
    assert_eq!(
        statuses,
        [
            ("first", HookTaskStatus::Success),
            ("second", HookTaskStatus::Failed),
            ("dependent", HookTaskStatus::Skipped),
            ("chain", HookTaskStatus::Skipped),
            ("other", HookTaskStatus::Success),
        ]
    );
    assert!(String::from_utf8_lossy(&outcome.tasks[0].stdout).contains("ONE"));
    assert!(String::from_utf8_lossy(&outcome.tasks[1].stderr).contains("BAD"));
    assert_eq!(outcome.tasks[1].exit_code, Some(3));
    assert!(outcome.tasks[2].stdout.is_empty());
    assert!(outcome.tasks[3].stdout.is_empty());
    assert!(String::from_utf8_lossy(&outcome.tasks[4].stdout).contains("TWO"));
}

#[tokio::test]
async fn filters_pre_push_tasks_using_all_records_and_pre_commit_tasks_using_staged_paths() {
    let fixture = Fixture::new();
    let base = fixture.git_ok(&["rev-parse", "HEAD"]);
    let first = fixture.commit_file("docs/readme.md", "docs\n", "docs: add readme");
    let second = fixture.commit_file("src/app.rs", "fn main() {}\n", "feat: add app");
    let zero = "0".repeat(40);
    let stdin = format!(
        "refs/heads/a {first} refs/heads/a {base}\nrefs/heads/b {second} refs/heads/b {first}\nrefs/heads/delete {zero} refs/heads/delete {base}\n"
    );
    let mut tasks = Vec::new();
    for (id, pattern) in [
        ("docs", "docs/**"),
        ("src", "src/**"),
        ("other", "other/**"),
    ] {
        let relative = format!("work/{id}");
        fs::create_dir_all(fixture.repository.join(&relative)).expect("filter directory");
        let mut task = worker_task(id, &["append:ran.log|ran"]);
        task.include = vec![pattern.to_owned()];
        task.working_directory = Some(relative);
        tasks.push(task);
    }
    let outcome = run_hook_tasks(
        &fixture.git,
        &fixture.location,
        HookEvent::PrePush,
        tasks,
        &HookValidation::default_policy(),
        &[],
        stdin.as_bytes(),
        Arc::new(Allow),
        &CancellationToken::new(),
    )
    .await
    .expect("pre-push run");
    assert_eq!(outcome.exit_code, 0);
    assert_eq!(outcome.pre_push_records.len(), 3);
    let statuses = outcome
        .tasks
        .iter()
        .map(|task| task.status)
        .collect::<Vec<_>>();
    assert_eq!(
        statuses,
        [
            HookTaskStatus::Success,
            HookTaskStatus::Success,
            HookTaskStatus::Filtered,
        ]
    );
    assert!(fixture.repository.join("work/docs/ran.log").is_file());
    assert!(fixture.repository.join("work/src/ran.log").is_file());
    assert!(!fixture.repository.join("work/other/ran.log").exists());

    // Partial staging: only the staged path is selected, not unstaged edits or untracked files.
    fs::create_dir_all(fixture.repository.join("src")).expect("src directory");
    fs::write(fixture.repository.join("src/app.rs"), "staged\n").expect("staged edit");
    fixture.git_ok(&["add", "--", "src/app.rs"]);
    fs::write(fixture.repository.join("src/app.rs"), "unstaged\n").expect("unstaged edit");
    fs::write(fixture.repository.join("docs/untracked.md"), "untracked\n").expect("untracked");
    let mut staged_src = worker_task("staged-src", &["append:ran.log|ran"]);
    staged_src.include = vec!["src/**".to_owned()];
    staged_src.working_directory = Some("work/staged-src".to_owned());
    fs::create_dir_all(fixture.repository.join("work/staged-src")).expect("staged-src dir");
    let mut unstaged_docs = worker_task("unstaged-docs", &["append:ran.log|ran"]);
    unstaged_docs.include = vec!["docs/untracked.md".to_owned()];
    unstaged_docs.working_directory = Some("work/unstaged-docs".to_owned());
    fs::create_dir_all(fixture.repository.join("work/unstaged-docs")).expect("unstaged-docs dir");
    let outcome = run_hook_tasks(
        &fixture.git,
        &fixture.location,
        HookEvent::PreCommit,
        vec![staged_src, unstaged_docs],
        &HookValidation::default_policy(),
        &[],
        &[],
        Arc::new(Allow),
        &CancellationToken::new(),
    )
    .await
    .expect("pre-commit run");
    assert_eq!(
        outcome
            .tasks
            .iter()
            .map(|task| task.status)
            .collect::<Vec<_>>(),
        [HookTaskStatus::Success, HookTaskStatus::Filtered]
    );
    assert!(fixture.repository.join("work/staged-src/ran.log").is_file());
    assert!(
        !fixture
            .repository
            .join("work/unstaged-docs/ran.log")
            .exists()
    );
}

#[tokio::test]
async fn trust_denial_and_unavailability_block_side_effects_with_distinct_exits() {
    let fixture = Fixture::new();
    let marker = fixture.marker("trust-side-effect");
    let actions = [format!(
        "append:{}|ran",
        marker.to_string_lossy().replace('\\', "/")
    )];
    let outcome = run_hook_tasks(
        &fixture.git,
        &fixture.location,
        HookEvent::PreCommit,
        vec![worker_task("mutate", &actions)],
        &HookValidation::default_policy(),
        &[],
        &[],
        Arc::new(Deny),
        &CancellationToken::new(),
    )
    .await
    .expect("denied run");
    assert_eq!(outcome.exit_code, 4);
    assert_eq!(outcome.tasks[0].status, HookTaskStatus::TrustDenied);
    assert!(!marker.exists(), "denied task must not run");

    let outcome = run_hook_tasks(
        &fixture.git,
        &fixture.location,
        HookEvent::PreCommit,
        vec![worker_task("mutate", &actions)],
        &HookValidation::default_policy(),
        &[],
        &[],
        Arc::new(Unavailable),
        &CancellationToken::new(),
    )
    .await
    .expect("unavailable run");
    assert_eq!(outcome.exit_code, 3);
    assert_eq!(outcome.tasks[0].status, HookTaskStatus::TrustUnavailable);
    assert!(
        !marker.exists(),
        "task must not run without trust infrastructure"
    );
}

#[tokio::test]
async fn forwards_original_arguments_and_stdin_and_preserves_nonzero_exit() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.root.join("markers")).expect("marker directory");
    let stdin_path = fixture.marker("stdin");
    let log = fixture.marker("forwarded");
    let executable = worker_exe();
    let args = vec![
        "hook_worker".to_owned(),
        "--exact".to_owned(),
        "--nocapture".to_owned(),
        "--".to_owned(),
        format!("stdin:{}", stdin_path.display()),
        format!("append:{}|forwarded", log.display()),
        "exit:7".to_owned(),
    ];
    let outcome = forward_hook(
        Path::new(&executable),
        &args,
        b"payload\r\nwith two lines\n",
        HookEvent::PrePush,
        &CancellationToken::new(),
    )
    .await
    .expect("forwarded hook");
    assert_eq!(outcome.exit_code, 7);
    assert_eq!(
        fs::read(&stdin_path).expect("forwarded stdin capture"),
        b"payload\r\nwith two lines\n"
    );
    assert_eq!(
        fs::read_to_string(&log).expect("forwarded log"),
        "forwarded\n"
    );

    let missing = forward_hook(
        &fixture.marker("missing-hook"),
        &[],
        b"",
        HookEvent::PreCommit,
        &CancellationToken::new(),
    )
    .await
    .expect("missing forwarded hook");
    assert_eq!(missing.exit_code, 0);
}

#[tokio::test]
async fn missing_executable_fails_the_task_and_blocks_dependents() {
    let fixture = Fixture::new();
    let mut missing = worker_task("missing", &["stdout:never"]);
    missing.executable = Some(
        fixture
            .root
            .join("missing-task-binary")
            .to_string_lossy()
            .into_owned(),
    );
    let marker = fixture.marker("missing-dependent");
    let mut dependent = worker_task(
        "dependent",
        &[format!(
            "append:{}|ran",
            marker.to_string_lossy().replace('\\', "/")
        )],
    );
    dependent.after = vec!["missing".to_owned()];
    let outcome = run_hook_tasks(
        &fixture.git,
        &fixture.location,
        HookEvent::PreCommit,
        vec![missing, dependent],
        &HookValidation::default_policy(),
        &[],
        &[],
        Arc::new(Allow),
        &CancellationToken::new(),
    )
    .await
    .expect("missing executable run");
    assert_eq!(outcome.exit_code, 1);
    assert_eq!(outcome.tasks[0].status, HookTaskStatus::Failed);
    assert!(
        outcome.tasks[0]
            .message
            .as_deref()
            .is_some_and(|message| message.contains("could not start"))
    );
    assert_eq!(outcome.tasks[1].status, HookTaskStatus::Skipped);
    assert!(!marker.exists());
}

#[tokio::test]
async fn executes_builtin_validation_and_skips_dependents_on_findings() {
    let fixture = Fixture::new();
    let invalid = HookTask {
        id: "branch".to_owned(),
        builtin: Some(arlott_application::hooks::BuiltinHookTask::ValidateBranch),
        executable: None,
        args: vec!["feat/Invalid".to_owned()],
        include: Vec::new(),
        exclude: Vec::new(),
        after: Vec::new(),
        timeout_seconds: None,
        working_directory: None,
        access: HookTaskAccess::ReadOnly,
    };
    let dependent_marker = fixture.marker("builtin-dependent");
    let mut dependent = worker_task(
        "dependent",
        &[format!(
            "append:{}|ran",
            dependent_marker.to_string_lossy().replace('\\', "/")
        )],
    );
    dependent.after = vec!["branch".to_owned()];
    let outcome = run_hook_tasks(
        &fixture.git,
        &fixture.location,
        HookEvent::PreCommit,
        vec![invalid, dependent],
        &HookValidation::default_policy(),
        &[],
        &[],
        Arc::new(Allow),
        &CancellationToken::new(),
    )
    .await
    .expect("builtin run");
    assert_eq!(outcome.exit_code, 1);
    assert_eq!(outcome.tasks[0].status, HookTaskStatus::Failed);
    assert!(!outcome.tasks[0].findings.is_empty());
    assert_eq!(outcome.tasks[1].status, HookTaskStatus::Skipped);
    assert!(!dependent_marker.exists());
}

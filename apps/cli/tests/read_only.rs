use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output, Stdio},
};
use tempfile::TempDir;

fn arlott(directory: &Path, args: &[&str], missing_git: bool) -> Output {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_arlott"));
    cli.current_dir(directory)
        .env("HOME", directory)
        .env("USERPROFILE", directory)
        .env("XDG_CONFIG_HOME", directory)
        .stdin(Stdio::null())
        .args(args);
    if missing_git {
        cli.env("PATH", directory);
    }
    cli.output().expect("run Arlott")
}

fn git(directory: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(directory)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", directory.join(".gitconfig"))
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
        .expect("run Git");
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned()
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

fn detached() -> (TempDir, String) {
    let temp = tempfile::tempdir().expect("disposable repository");
    git(
        temp.path(),
        &["init", "--initial-branch=main", "--template="],
    );
    fs::write(temp.path().join("tracked ü.txt"), "initial").expect("fixture file");
    git(temp.path(), &["add", "--", "tracked ü.txt"]);
    git(temp.path(), &["commit", "-m", "fixture: initial commit"]);
    let head = git(temp.path(), &["rev-parse", "HEAD"]);
    git(temp.path(), &["checkout", "--detach", &head]);
    (temp, head)
}

#[test]
fn invalid_invocations_fail_and_help_needs_no_git() {
    let temp = tempfile::tempdir().expect("disposable directory");
    let typo = arlott(temp.path(), &["valdiate", "branch"], true);
    assert_eq!(typo.status.code(), Some(2));
    assert!(contents(&typo.stderr).contains("validate"));
    assert!(typo.stdout.is_empty());

    let flag = arlott(
        temp.path(),
        &["validate", "branch", "--unknown", "--json"],
        true,
    );
    assert_eq!(
        json(&flag, 2)["diagnostics"][0]["key"],
        "invocation.invalid"
    );

    for args in [
        &["--help"][..],
        &["help", "validate"][..],
        &["--version"][..],
        &[][..],
    ] {
        let help = arlott(temp.path(), args, true);
        assert_eq!(help.status.code(), Some(0));
        assert!(!contents(&help.stdout).is_empty());
        assert!(help.stderr.is_empty());
    }
}

#[test]
fn missing_context_or_git_fails_and_explicit_ci_branch_is_checked() {
    let temp = tempfile::tempdir().expect("disposable directory");
    let outside = arlott(temp.path(), &["validate", "branch", "--json"], false);
    assert_eq!(
        json(&outside, 2)["diagnostics"][0]["key"],
        "git.outside_repository"
    );

    let missing = arlott(temp.path(), &["validate", "branch", "--json"], true);
    assert_eq!(
        json(&missing, 3)["diagnostics"][0]["key"],
        "git.unavailable"
    );

    let (checkout, _) = detached();
    let detached = arlott(checkout.path(), &["validate", "branch", "--json"], false);
    assert_eq!(
        json(&detached, 2)["diagnostics"][0]["key"],
        "git.detached_head"
    );

    let supplied = arlott(
        checkout.path(),
        &["validate", "branch", "Payment", "--json"],
        false,
    );
    let finding = &json(&supplied, 1)["findings"][0];
    assert_eq!(finding["ruleId"], "branch.name");
    assert_eq!(finding["actual"], "Payment");
    assert_eq!(finding["suggestion"], "payment");

    let text = arlott(checkout.path(), &["validate", "branch", "Payment"], false);
    assert_eq!(text.status.code(), Some(1));
    assert!(contents(&text.stdout).contains("branch.name"));
    assert!(contents(&text.stdout).contains("Payment"));

    let good = arlott(
        temp.path(),
        &["validate", "branch", "feature/payment", "--json"],
        true,
    );
    assert_eq!(json(&good, 0)["findings"], serde_json::json!([]));
}

#[test]
fn doctor_and_status_agree_in_text_and_json_without_writing_files() {
    let (temp, commit) = detached();
    let directory = temp.path();
    let global = directory.join(".gitconfig");
    fs::write(&global, "[core]\n\tautocrlf = false\n").expect("isolated config");
    let paths = [
        ".git/HEAD",
        ".git/index",
        ".git/config",
        ".gitconfig",
        "tracked ü.txt",
    ];
    let before = paths.map(|path| fs::read(directory.join(path)).expect("read fixture bytes"));

    let doctor = arlott(directory, &["doctor", "--json"], false);
    let data = json(&doctor, 0);
    let version = data["data"]["gitVersion"].as_str().expect("Git version");
    assert!(version.starts_with("git version "));
    assert!(contents(&arlott(directory, &["doctor"], false).stdout).contains(version));

    let outside = tempfile::tempdir().expect("disposable outside directory");
    let repo = directory.to_str().expect("UTF-8 fixture path");
    let status = arlott(outside.path(), &["status", "--repo", repo, "--json"], false);
    let data = json(&status, 0);
    assert_eq!(data["data"]["head"]["kind"], "detached");
    assert_eq!(data["data"]["head"]["commit"], commit);
    assert_eq!(data["data"]["indexEntries"], 1);
    let text = arlott(directory, &["status"], false);
    assert_eq!(text.status.code(), Some(0));
    assert!(contents(&text.stdout).contains(&format!("HEAD detached {commit}")));
    assert!(contents(&text.stdout).contains("Index entries 1"));

    let after = paths.map(|path| fs::read(directory.join(path)).expect("read fixture bytes"));
    assert_eq!(before, after);
}

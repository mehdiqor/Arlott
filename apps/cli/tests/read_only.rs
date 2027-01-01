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

#[test]
fn equivalent_yaml_and_json_resolve_to_identical_policy_with_sources() {
    let temp = tempfile::tempdir().expect("disposable directory");
    let root = temp.path();
    fs::write(
        root.join("arlott.yaml"),
        "version: 1\nworkflow:\n  profile: gitflow\n  production: main\n  development: develop\n\
validation:\n  branchName: error\n  commitMessage: error\n  issueReference: warning\n\
commits:\n  convention: conventional\n  requireScope: true\n  maxSubjectLength: 72\n\
merge:\n  feature:\n    target: develop\n    mode: pull-request\n    strategy: squash\n\
release:\n  versioning: semver\n  tagPrefix: v\n\
hooks:\n  commit-msg:\n    - builtin: validate-commit\n",
    )
    .expect("write YAML fixture");
    fs::write(
        root.join("arlott.json"),
        r#"{
        "version": 1,
        "workflow": {"profile":"gitflow","production":"main","development":"develop"},
        "validation": {"branchName":"error","commitMessage":"error","issueReference":"warning"},
        "commits": {"convention":"conventional","requireScope":true,"maxSubjectLength":72},
        "merge": {"feature":{"target":"develop","mode":"pull-request","strategy":"squash"}},
        "release": {"versioning":"semver","tagPrefix":"v"},
        "hooks": {"commit-msg":[{"builtin":"validate-commit"}]}
    }"#,
    )
    .expect("write JSON fixture");

    let mut reports = Vec::new();
    for name in ["arlott.yaml", "arlott.json"] {
        let output = arlott(
            root,
            &["config", "show", "--file", name, "--explain", "--json"],
            true,
        );
        let value = json(&output, 0);
        let tagged = &value["data"]["provenance"]["/workflow/profile"];
        assert_eq!(tagged["file"], name);
        assert!(tagged["line"].as_u64().is_some_and(|line| line > 1));
        assert_eq!(
            value["data"]["provenance"]["/execution/mode"]["file"],
            "<built-in>"
        );
        reports.push(value);
    }
    assert_eq!(reports[0]["data"]["policy"], reports[1]["data"]["policy"]);
    assert_eq!(reports[0]["data"]["digest"], reports[1]["data"]["digest"]);

    git(root, &["init", "--initial-branch=main", "--template="]);
    let ambiguous = arlott(root, &["config", "validate", "--json"], false);
    assert_eq!(json(&ambiguous, 2)["diagnostics"][0]["key"], "config.read");
    fs::rename(root.join("arlott.json"), root.join("fixture.json")).expect("one discovered file");
    let nested = root.join("nested");
    fs::create_dir(&nested).expect("subdirectory");
    let discovered = arlott(&nested, &["config", "validate", "--json"], false);
    assert_eq!(
        json(&discovered, 0)["data"]["digest"],
        reports[0]["data"]["digest"]
    );
}

#[test]
fn invalid_documents_fail_with_source_and_remedy() {
    let temp = tempfile::tempdir().expect("disposable directory");
    let root = temp.path();
    let cases = [
        (
            "bad.yaml",
            "version: 1\nworkflow:\n  profile: gitflow\n  misspelled: true\n",
            "/workflow/misspelled",
            4,
        ),
        (
            "bad.json",
            r#"{"version":1,"workflow":{"profile":"gitflow","profile":"trunk"}}"#,
            "/workflow/profile",
            1,
        ),
        (
            "bad.yaml",
            "version: 1\nworkflow:\n  profile: null\n",
            "/workflow/profile",
            3,
        ),
        (
            "bad.yaml",
            "version: 1\nworkflow: &workflow\n  profile: gitflow\n",
            "/workflow",
            2,
        ),
        (
            "bad.yaml",
            "version: 1\nworkflow:\n  profile: !profile gitflow\n",
            "/workflow/profile",
            3,
        ),
        (
            "bad.yaml",
            "version: 1\nworkflow:\n  profile: gitflow\n---\nversion: 1\n",
            "",
            4,
        ),
        (
            "bad.yaml",
            "version: 1\nworkflow: {profile: gitflow}\nexecution: {worktreePath: ../outside}\n",
            "/execution/worktreePath",
            3,
        ),
        (
            "bad.yaml",
            "version: 1\nworkflow: {profile: gitflow}\nhooks:\n  pre-commit:\n    - {id: a, builtin: validate-branch, after: [b]}\n    - {id: b, builtin: validate-branch, after: [a]}\n",
            "/hooks/pre-commit/0/after",
            5,
        ),
        (
            "bad.yaml",
            "version: 1\nworkflow:\n  profile: custom\n  roles:\n    one: {prefix: feature/}\n    two: {prefix: feature/ui}\n",
            "/workflow/roles/one",
            5,
        ),
        (
            "bad.yaml",
            "version: 1\nworkflow: {profile: gitflow}\nmerge:\n  feature: {target: develop, mode: auto-merge, strategy: fast-forward-only}\n",
            "/merge/feature",
            4,
        ),
        (
            "bad.yaml",
            "version: 1\nworkflow: {profile: future}\n",
            "/workflow/profile",
            2,
        ),
        (
            "bad.yaml",
            "version: 2\nworkflow: {profile: gitflow}\n",
            "/version",
            1,
        ),
    ];
    for (name, content, pointer, line) in cases {
        fs::write(root.join(name), content).expect("invalid file fixture");
        let output = arlott(
            root,
            &["config", "validate", "--file", name, "--json"],
            true,
        );
        let data = json(&output, 2);
        let detail = &data["diagnostics"][0]["details"];
        assert_eq!(detail["file"], name);
        assert_eq!(detail["path"], pointer, "{content}");
        assert_eq!(detail["line"], line, "{content}");
        assert!(
            detail["remedy"]
                .as_str()
                .is_some_and(|message| !message.is_empty())
        );
    }
}

#[test]
fn configuration_precedence_protects_trusted_fields_and_migration_is_read_only() {
    let temp = tempfile::tempdir().expect("disposable directory");
    let root = temp.path();
    fs::write(root.join("trusted.yaml"), "version: 1\nworkflow: {profile: gitflow}\n\
validation: {branchName: error}\n\
commits: {maxSubjectLength: 80}\n\
merge:\n  feature: {target: develop, mode: pull-request, strategy: squash, requiredChecks: [build]}\n").expect("write trusted fixture");
    fs::write(
        root.join("project.yaml"),
        "version: 1\nworkflow: {profile: gitflow}\ncommits: {maxSubjectLength: 72}\n",
    )
    .expect("write project fixture");
    fs::write(
        root.join("overlay.yaml"),
        "commits: {maxSubjectLength: 60}\n",
    )
    .expect("write override fixture");
    let args = [
        "config",
        "show",
        "--file",
        "project.yaml",
        "--trusted",
        "trusted.yaml",
        "--overlay",
        "overlay.yaml",
        "--explain",
        "--json",
    ];
    let show = json(&arlott(root, &args, true), 0);
    assert_eq!(show["data"]["policy"]["commits"]["maxSubjectLength"], 60);
    assert_eq!(
        show["data"]["provenance"]["/commits/maxSubjectLength"]["file"],
        "overlay.yaml"
    );
    assert_eq!(
        show["data"]["provenance"]["/merge/feature/target"]["file"],
        "trusted.yaml"
    );

    fs::write(root.join("overlay.yaml"), "validation: {branchName: off}\n")
        .expect("weakened fixture");
    let blocked = json(&arlott(root, &args, true), 4);
    assert_eq!(
        blocked["diagnostics"][0]["details"]["path"],
        "/validation/branchName"
    );
    assert!(
        blocked["diagnostics"][0]["details"]["trustedSource"]
            .as_str()
            .is_some_and(|value| value.starts_with("trusted.yaml:"))
    );

    let legacy = "# Preserve this comment\nversion: 0\nworkflow: {profile: classic}\n";
    let path = root.join("legacy.yaml");
    fs::write(&path, legacy).expect("migration fixture");
    let migration = json(
        &arlott(
            root,
            &["config", "migrate", "--file", "legacy.yaml", "--json"],
            true,
        ),
        0,
    );
    assert_eq!(
        migration["data"]["changes"],
        serde_json::json!([
            { "field": "/version", "previous": 0, "proposed": 1 },
            { "field": "/workflow/profile", "previous": "classic", "proposed": "gitflow" },
        ])
    );
    assert_eq!(
        fs::read_to_string(path).expect("unchanged migration fixture"),
        legacy
    );
}

#[test]
fn config_show_replaces_arrays_and_redacts_executable_arguments_and_plugin_options() {
    let temp = tempfile::tempdir().expect("disposable directory");
    let root = temp.path();
    fs::write(
        root.join("global.yaml"),
        "commits: {maxSubjectLength: 100, types: [feature, fix]}\n",
    )
    .expect("global preferences");
    fs::write(root.join("project.json"), r#"{
        "version": 1,
        "workflow": {"profile": "gitflow"},
        "commits": {"maxSubjectLength": 80},
        "hooks": {"pre-commit": [{"executable": "fixture", "args": ["synthetic-arg"]}]},
        "plugins": [{"package":"fixture","version":"1","source":"https://example.invalid","rules":{"option":"\uD83D\uDE80"}}]
    }"#).expect("project fixture");
    fs::write(root.join("overlay.yaml"), "commits: {types: [release]}\n")
        .expect("local preference");
    let output = arlott(
        root,
        &[
            "config",
            "show",
            "--file",
            "project.json",
            "--global-preferences",
            "global.yaml",
            "--overlay",
            "overlay.yaml",
            "--json",
            "--explain",
        ],
        true,
    );
    let policy = json(&output, 0);
    assert_eq!(policy["data"]["policy"]["commits"]["maxSubjectLength"], 80);
    assert_eq!(
        policy["data"]["policy"]["commits"]["types"],
        serde_json::json!(["release"])
    );
    assert!(
        policy["data"]["provenance"]
            .get("/commits/types/1")
            .is_none()
    );
    assert_eq!(
        policy["data"]["policy"]["hooks"]["pre-commit"][0]["args"],
        "[redacted]"
    );
    assert_eq!(
        policy["data"]["policy"]["plugins"][0]["rules"],
        "[redacted]"
    );
    assert!(!contents(&output.stdout).contains("synthetic-arg"));
}

#[test]
fn validates_commit_files_offline_and_reports_explicitly_stricter_rules() {
    let directory = tempfile::tempdir().expect("disposable directory");
    let root = directory.path();
    let message = root.join("commit.txt");
    let input = "feat!: تغییر قرارداد\r\n";
    fs::write(&message, input).expect("message fixture");
    let args = ["validate", "commit", "--file", "commit.txt", "--json"];
    let normal = json(&arlott(root, &args, true), 0);
    assert_eq!(normal["data"]["breakingHeader"], true);
    assert_eq!(normal["data"]["breakingFooter"], false);

    fs::write(
        root.join("policy.yaml"),
        "version: 1\nworkflow: {profile: gitflow}\n\
commits: {requireScope: true, breaking: both, requireIssue: true, issuePattern: 'ARL-[0-9]+'}\n",
    )
    .expect("strict policy fixture");
    let strict = [
        "validate",
        "commit",
        "--file",
        "commit.txt",
        "--config",
        "policy.yaml",
        "--json",
    ];
    let report = json(&arlott(root, &strict, true), 1);
    assert_eq!(report["findings"][0]["ruleId"], "commit.scope.required");
    assert_eq!(report["findings"][1]["ruleId"], "commit.breaking.forms");
    assert_eq!(report["findings"][2]["ruleId"], "commit.issue");
    assert_eq!(
        fs::read_to_string(&message).expect("unchanged fixture"),
        input
    );

    fs::write(
        &message,
        "feat(api)!: تغییر قرارداد\n\nBREAKING CHANGE: replace the endpoint\nRefs: ARL-42\n",
    )
    .expect("full strict fixture");
    let accepted = json(&arlott(root, &strict, true), 0);
    assert_eq!(accepted["data"]["scopes"], serde_json::json!(["api"]));
    assert_eq!(accepted["data"]["breakingFooter"], true);
}

#[test]
fn previews_a_commit_from_staged_scope_without_mutating_the_checkout() {
    let (checkout, _) = detached();
    let root = checkout.path();
    fs::create_dir(root.join("checkout")).expect("source directory");
    fs::write(root.join("checkout/new file.txt"), "fixture").expect("candidate file");
    fs::write(root.join("arlott.yaml"), "version: 1\nworkflow: {profile: gitflow}\ncommits: {inferScope: true, requireScope: true, breaking: both}\n").expect("policy");
    git(root, &["add", "--", "checkout/new file.txt"]);
    let index = fs::read(root.join(".git/index")).expect("read initial index");
    let head = fs::read(root.join(".git/HEAD")).expect("read initial HEAD");
    let arguments = [
        "commit",
        "--preview",
        "--type",
        "feat",
        "--subject",
        "improve checkout",
        "--issue",
        "#17",
        "--breaking",
        "use the new checkout path",
        "--json",
    ];
    let preview = json(&arlott(root, &arguments, false), 0);
    assert_eq!(preview["data"]["scopes"], serde_json::json!(["checkout"]));
    assert_eq!(
        preview["data"]["message"],
        "feat(checkout)!: improve checkout\n\nBREAKING CHANGE: use the new checkout path\nRefs: #17"
    );
    assert_eq!(
        fs::read(root.join(".git/index")).expect("read final index"),
        index
    );
    assert_eq!(
        fs::read(root.join(".git/HEAD")).expect("read final HEAD"),
        head
    );
    let no_prompt = arlott(root, &["commit", "--preview", "--json"], false);
    assert_eq!(
        json(&no_prompt, 2)["diagnostics"][0]["key"],
        "invocation.invalid"
    );

    let no_preview = arlott(
        root,
        &[
            "commit",
            "--type",
            "feat",
            "--subject",
            "improve checkout",
            "--json",
        ],
        false,
    );
    assert_eq!(
        json(&no_preview, 2)["diagnostics"][0]["key"],
        "invocation.invalid"
    );
}

#[test]
fn redirected_preview_escapes_controls_and_json_preserves_the_message() {
    let root = tempfile::tempdir().expect("standalone preview");
    let body = "روش\n\tmarker \u{1b}\u{85}\r next";
    let args = [
        "commit",
        "--preview",
        "--no-color",
        "--type",
        "feat",
        "--subject",
        "check output",
        "--body",
        body,
    ];
    let text = arlott(root.path(), &args, true);
    assert_eq!(text.status.code(), Some(0));
    assert!(text.stderr.is_empty());
    assert_eq!(
        contents(&text.stdout),
        "feat: check output\n\nروش\n\tmarker \\u{1b}\\u{85}\\r next\n"
    );
    let mut args = args.to_vec();
    args.push("--json");
    let structured = arlott(root.path(), &args, true);
    assert_eq!(
        json(&structured, 0)["data"]["message"],
        format!("feat: check output\n\n{body}")
    );
}

#[test]
fn history_preserves_empty_commit_messages_and_distinguishes_an_empty_range() {
    let (checkout, base) = detached();
    let root = checkout.path();
    let empty_at_start = empty_commit(root);
    let mixed = "fix(cli): تغییر قرارداد\r\n\r\nExplain the message across lines.\r\n";
    fs::write(root.join("message.txt"), mixed).expect("write CRLF message");
    git(
        root,
        &[
            "commit",
            "--allow-empty",
            "--cleanup=verbatim",
            "-F",
            "message.txt",
        ],
    );
    let valid = git(root, &["rev-parse", "HEAD"]);
    let empty_in_middle = empty_commit(root);
    git(
        root,
        &[
            "commit",
            "--allow-empty",
            "-m",
            "feat: continue the fixture",
        ],
    );
    let empty_at_end = empty_commit(root);
    let empty = json(
        &arlott(
            root,
            &[
                "validate", "history", "--base", &base, "--head", &base, "--json",
            ],
            false,
        ),
        0,
    );
    assert_eq!(empty["data"]["emptyRange"], true);
    assert_eq!(empty["data"]["commitsChecked"], 0);

    for (head, expected) in [
        (empty_at_start.as_str(), vec![&empty_at_start]),
        (valid.as_str(), vec![&empty_at_start]),
        (
            empty_at_end.as_str(),
            vec![&empty_at_start, &empty_in_middle, &empty_at_end],
        ),
    ] {
        let result = arlott(
            root,
            &[
                "validate", "history", "--base", &base, "--head", head, "--json",
            ],
            false,
        );
        let data = json(&result, 1);
        assert_eq!(data["data"]["emptyRange"], false);
        let findings = data["findings"].as_array().expect("commit findings");
        assert_eq!(findings.len(), expected.len());
        for (finding, commit) in findings.iter().zip(expected) {
            assert_eq!(finding["ruleId"], "commit.empty");
            assert_eq!(finding["commit"], commit.as_str());
        }
    }
}

fn empty_commit(root: &Path) -> String {
    git(
        root,
        &["commit", "--allow-empty", "--allow-empty-message", "-m", ""],
    );
    git(root, &["rev-parse", "HEAD"])
}

#[test]
fn history_fails_closed_for_shallow_missing_zero_and_unreachable_push_bases() {
    let (checkout, base) = detached();
    let root = checkout.path();
    let invalid = empty_commit(root);
    git(root, &["commit", "--allow-empty", "-m", "feat: valid tip"]);
    git(root, &["branch", "fixture"]);
    let head = git(root, &["rev-parse", "HEAD"]);
    let shallow_host = tempfile::tempdir().expect("shallow root");
    let checkout_path = root.to_str().expect("fixture path");
    git(
        shallow_host.path(),
        &[
            "clone",
            "--depth=1",
            "--no-local",
            "--branch",
            "fixture",
            checkout_path,
            "shallow",
        ],
    );
    let shallow = shallow_host.path().join("shallow");

    let args = [
        "validate",
        "history",
        "--base",
        &base,
        "--head",
        &head,
        "--require-ancestor",
        "--json",
    ];
    let data = json(&arlott(root, &args, false), 1);
    assert_eq!(data["findings"][0]["commit"], invalid);
    let blocked = json(&arlott(&shallow, &args, false), 4);
    assert_eq!(blocked["diagnostics"][0]["key"], "history.incomplete");
    assert!(
        blocked["diagnostics"][0]["message"]
            .as_str()
            .expect("diagnostic text")
            .contains("shallow")
    );
    git(root, &["checkout", "--detach", &base]);
    git(
        root,
        &["commit", "--allow-empty", "-m", "fix: divergent previous"],
    );
    let divergent = git(root, &["rev-parse", "HEAD"]);
    for invalid_base in [
        "0000000000000000000000000000000000000000",
        "refs/heads/missing",
        &divergent,
    ] {
        let blocked = json(
            &arlott(
                root,
                &[
                    "validate",
                    "history",
                    "--base",
                    invalid_base,
                    "--head",
                    &head,
                    "--require-ancestor",
                    "--json",
                ],
                false,
            ),
            4,
        );
        assert_eq!(blocked["diagnostics"][0]["key"], "history.incomplete");
    }
}

#[test]
fn history_flags_only_forbidden_commits_outside_the_intended_base() {
    let (checkout, shared) = detached();
    let root = checkout.path();
    git(root, &["checkout", "-b", "intended", &shared]);
    git(
        root,
        &[
            "commit",
            "--allow-empty",
            "-m",
            "feat: advance intended branch",
        ],
    );
    let intended = git(root, &["rev-parse", "HEAD"]);
    git(root, &["checkout", "-b", "forbidden", &shared]);
    git(
        root,
        &[
            "commit",
            "--allow-empty",
            "-m",
            "feat: advance unrelated branch",
        ],
    );
    let forbidden = git(root, &["rev-parse", "HEAD"]);
    git(root, &["checkout", "-b", "feature", &intended]);
    git(
        root,
        &[
            "merge",
            "--no-ff",
            "-m",
            "feat: merge histories",
            &forbidden,
        ],
    );
    let head = git(root, &["rev-parse", "HEAD"]);
    let valid = arlott(
        root,
        &[
            "validate",
            "history",
            "--base",
            &intended,
            "--head",
            &head,
            "--forbid-from",
            &shared,
            "--json",
        ],
        false,
    );
    assert_eq!(json(&valid, 0)["data"]["commitsChecked"], 2);
    let invalid = arlott(
        root,
        &[
            "validate",
            "history",
            "--base",
            &intended,
            "--head",
            &head,
            "--forbid-from",
            &forbidden,
            "--json",
        ],
        false,
    );
    let data = json(&invalid, 1);
    assert_eq!(data["findings"][0]["ruleId"], "history.forbidden_ancestry");
    assert_eq!(data["findings"][0]["commit"], forbidden);
}

#[test]
fn review_target_and_title_survive_an_exact_trusted_source_exception() {
    let root = tempfile::tempdir().expect("disposable policy directory");
    let directory = root.path();
    let standard = "version: 1\nworkflow: {profile: github-flow, production: stable}\nmerge:\n  feature: {target: stable, mode: pull-request, strategy: squash}\n";
    fs::write(directory.join("project.yaml"), standard).expect("project config");
    let exception = "exceptions:\n  - {ruleId: branch.name, context: review, subject: Legacy, reason: 'Existing team branch', expiresAt: '2099-01-01T00:00:00Z'}\n";
    fs::write(
        directory.join("trusted.yaml"),
        format!("{standard}{exception}"),
    )
    .expect("trusted config");
    let rule_ids = |output: &Output| {
        json(output, 1)["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .map(|finding| finding["ruleId"].as_str().expect("rule ID").to_owned())
            .collect::<Vec<_>>()
    };

    let trusted = [
        "validate",
        "pr",
        "--source",
        "Legacy",
        "--target",
        "wrong",
        "--title",
        "invalid title",
        "--config",
        "project.yaml",
        "--trusted",
        "trusted.yaml",
        "--json",
    ];
    let output = arlott(directory, &trusted, true);
    assert_eq!(rule_ids(&output), ["review.target", "commit.header"]);
    let checked = json(&output, 1);
    assert_eq!(checked["data"]["expectedTarget"], "stable");
    assert_eq!(
        checked["data"]["appliedExceptions"][0]["ruleId"],
        "branch.name"
    );

    let mut other = trusted;
    other[3] = "Another";
    assert_eq!(
        rule_ids(&arlott(directory, &other, true)),
        ["branch.name", "review.target", "commit.header"]
    );

    fs::write(
        directory.join("trusted.yaml"),
        format!("{standard}{}", exception.replace("2099", "2000")),
    )
    .expect("expired exception fixture");
    assert_eq!(
        rule_ids(&arlott(directory, &trusted, true)),
        ["branch.name", "review.target", "commit.header"]
    );

    fs::write(
        directory.join("project.yaml"),
        format!("{standard}validation: {{commitMessage: off}}\n"),
    )
    .expect("candidate weakening policy");
    let candidate = json(&arlott(directory, &trusted, true), 4);
    assert_eq!(candidate["diagnostics"][0]["key"], "config.protected");

    fs::write(
        directory.join("project.yaml"),
        format!("{standard}{exception}"),
    )
    .expect("untrusted exception fixture");
    let local = [
        "validate",
        "pr",
        "--source",
        "Legacy",
        "--target",
        "wrong",
        "--title",
        "invalid title",
        "--config",
        "project.yaml",
        "--json",
    ];
    assert_eq!(
        rule_ids(&arlott(directory, &local, true)),
        ["branch.name", "review.target", "commit.header"]
    );
}

#[test]
fn review_uses_renamed_profile_targets_without_requiring_unrelated_branches() {
    let root = tempfile::tempdir().expect("disposable metadata directory");
    let directory = root.path();
    for (profile, target, extra) in [
        ("gitflow", "integration", "development: integration, "),
        ("github-flow", "stable", ""),
    ] {
        fs::write(directory.join("project.yaml"), format!(
            "version: 1\nworkflow: {{{extra}profile: {profile}, production: stable}}\nmerge:\n  feature: {{target: {target}, mode: pull-request, strategy: squash}}\n"
        )).expect("write renamed policy");
        let output = arlott(
            directory,
            &[
                "validate",
                "pr",
                "--source",
                "feature/change",
                "--target",
                target,
                "--title",
                "feat: provide a new flow",
                "--config",
                "project.yaml",
                "--json",
            ],
            true,
        );
        assert_eq!(json(&output, 0)["data"]["expectedTarget"], target);
    }
}

#[test]
fn workflow_presets_plan_expected_routes_and_reject_wrong_source_roles() {
    let (checkout, commit) = detached();
    let root = checkout.path();
    git(root, &["branch", "stable", &commit]);
    git(root, &["branch", "integration", &commit]);
    git(root, &["branch", "testing", &commit]);
    git(root, &["branch", "feature/ready", &commit]);
    git(
        root,
        &[
            "remote",
            "add",
            "publisher",
            "https://example.invalid/fixture.git",
        ],
    );

    for (preset, branch, blocked, extra) in [
        ("gitflow", "integration", "stable", ""),
        ("github-flow", "stable", "integration", ""),
        (
            "gitlab-flow",
            "stable",
            "integration",
            ", roles: {environment: {name: testing}}",
        ),
        ("trunk", "stable", "integration", ""),
    ] {
        let development = if preset == "gitflow" {
            ", development: integration"
        } else {
            ""
        };
        let configuration = format!(
            "version: 1\nworkflow: {{profile: {preset}, production: stable{development}{extra}}}\n"
        );
        fs::write(root.join("policy.yaml"), configuration).expect("write preset");
        let listed = json(
            &arlott(
                root,
                &["workflow", "list", "--config", "policy.yaml", "--json"],
                false,
            ),
            0,
        );
        assert_eq!(listed["data"]["profile"], preset);

        git(root, &["checkout", branch]);
        let head_before = fs::read(root.join(".git/HEAD")).expect("HEAD before");
        let index_before = fs::read(root.join(".git/index")).expect("index before");
        let args = [
            "workflow",
            "plan",
            "feature.start",
            "--target",
            "feature/payment",
            "--config",
            "policy.yaml",
            "--json",
        ];
        let preview = json(&arlott(root, &args, false), 0);
        let data = &preview["data"];
        assert_eq!(data["source"], branch);
        assert_eq!(data["target"], "feature/payment");
        assert_eq!(data["steps"][0]["action"], "create-branch");
        assert_eq!(data["steps"][1]["dependsOn"][0], data["steps"][0]["id"]);
        assert!(
            data["expectedRefs"]
                .as_array()
                .expect("pinned refs")
                .iter()
                .any(|entry| entry["ref"] == "refs/heads/feature/payment"
                    && entry["current"].is_null())
        );
        assert_eq!(
            fs::read(root.join(".git/HEAD")).expect("HEAD after"),
            head_before
        );
        assert_eq!(
            fs::read(root.join(".git/index")).expect("index after"),
            index_before
        );
        assert_eq!(git(root, &["branch", "--list", "feature/payment"]), "");

        if preset == "gitlab-flow" {
            let result = json(
                &arlott(
                    root,
                    &[
                        "workflow",
                        "plan",
                        "promote",
                        "--config",
                        "policy.yaml",
                        "--json",
                    ],
                    false,
                ),
                0,
            );
            assert_eq!(result["data"]["target"], "testing");
            assert_eq!(result["data"]["remote"], "publisher");
            assert_eq!(result["data"]["steps"][0]["branch"], "stable");
            assert_eq!(result["data"]["steps"][3]["guards"][0], "approved-review");
        }

        git(root, &["checkout", blocked]);
        let blocked = json(&arlott(root, &args, false), 4);
        assert_eq!(blocked["diagnostics"][0]["key"], "workflow.source_role");
    }
}

#[test]
fn classic_hotfix_plans_the_single_active_release_and_refuses_ambiguity() {
    let (checkout, commit) = detached();
    let root = checkout.path();
    for branch in ["stable", "integration", "release/1.2.0"] {
        git(root, &["branch", branch, &commit]);
    }
    git(root, &["checkout", "-b", "hotfix/payment"]);
    git(
        root,
        &[
            "remote",
            "add",
            "publisher",
            "https://example.invalid/fixture.git",
        ],
    );
    fs::write(
        root.join("policy.yaml"),
        "version: 1\nworkflow: {profile: gitflow, production: stable, development: integration}\n",
    )
    .expect("classic policy");
    let args = [
        "workflow",
        "plan",
        "hotfix.finish",
        "--config",
        "policy.yaml",
        "--json",
    ];
    let output = json(&arlott(root, &args, false), 0);
    let steps = output["data"]["steps"].as_array().expect("steps");
    let actions: Vec<_> = steps
        .iter()
        .map(|step| step["action"].as_str().expect("step action"))
        .collect();
    assert_eq!(
        actions,
        [
            "push",
            "open-review",
            "verify-review",
            "merge",
            "verify-landing",
            "tag",
            "back-merge"
        ]
    );
    assert_eq!(steps[6]["branch"], "release/1.2.0");
    git(root, &["branch", "release/2.0.0", &commit]);
    assert_eq!(
        json(&arlott(root, &args, false), 4)["diagnostics"][0]["key"],
        "workflow.follow_up_ambiguous"
    );
}

#[test]
fn custom_matchers_require_priority_and_submit_uses_the_most_specific_role() {
    let (checkout, commit) = detached();
    let root = checkout.path();
    git(root, &["branch", "stable", &commit]);
    git(root, &["checkout", "-b", "work/ui-payment"]);
    git(
        root,
        &[
            "remote",
            "add",
            "publisher",
            "https://example.invalid/fixture.git",
        ],
    );
    let definition = r#"version: 1
workflow:
  profile: custom
  roles:
    stable: {name: stable}
    work: {prefix: work/}
    ui: {prefix: work/ui-, priority: 10}
  transitions:
    - {action: submit, source: ui, destination: stable, guards: [valid-history], steps: [push, open-review]}
"#;
    fs::write(root.join("policy.yaml"), definition).expect("custom policy");
    let args = [
        "workflow",
        "plan",
        "submit",
        "--config",
        "policy.yaml",
        "--json",
    ];
    let data = json(&arlott(root, &args, false), 0);
    assert_eq!(data["data"]["target"], "stable");
    assert_eq!(data["data"]["steps"][0]["branch"], "work/ui-payment");
    assert_eq!(data["data"]["steps"][1]["branch"], "stable");
    git(root, &["checkout", "-b", "work/backend"]);
    assert_eq!(
        json(&arlott(root, &args, false), 4)["diagnostics"][0]["key"],
        "workflow.source_role"
    );
    fs::write(
        root.join("policy.yaml"),
        definition.replace("priority: 10", "priority: 0"),
    )
    .expect("overlap policy");
    assert_eq!(
        json(&arlott(root, &args, false), 2)["diagnostics"][0]["key"],
        "config.invalid"
    );
}

#[test]
fn direct_trunk_requires_explicit_enablement_and_staged_content() {
    let (checkout, _) = detached();
    let root = checkout.path();
    git(root, &["checkout", "main"]);
    fs::write(
        root.join("policy.yaml"),
        "version: 1\nworkflow: {profile: trunk}\n",
    )
    .expect("trunk policy");
    let args = [
        "workflow",
        "plan",
        "trunk.commit",
        "--config",
        "policy.yaml",
        "--json",
    ];
    assert_eq!(
        json(&arlott(root, &args, false), 4)["diagnostics"][0]["key"],
        "workflow.unknown_action"
    );
    fs::write(
        root.join("policy.yaml"),
        "version: 1\nworkflow: {profile: trunk, allowDirectTrunk: true}\n",
    )
    .expect("direct trunk policy");
    assert_eq!(
        json(&arlott(root, &args, false), 4)["diagnostics"][0]["key"],
        "workflow.guard_blocked"
    );
    fs::write(root.join("feature.txt"), "staged feature").expect("new file");
    git(root, &["add", "--", "feature.txt"]);
    let index = fs::read(root.join(".git/index")).expect("index before");
    let plan = json(&arlott(root, &args, false), 0);
    assert_eq!(plan["data"]["steps"][0]["action"], "commit");
    assert_eq!(plan["data"]["target"], "main");
    assert_eq!(
        fs::read(root.join(".git/index")).expect("index after"),
        index
    );
}

#[test]
fn trust_inspection_binds_files_without_storing_or_printing_environment_credentials() {
    let (checkout, _) = detached();
    let root = checkout.path();
    fs::write(root.join("fixture.lock"), "first resolved dependency\n")
        .expect("dependency fixture");
    let digest = "8".repeat(64);
    let executable = env!("CARGO_BIN_EXE_arlott");
    let args = [
        "trust",
        "inspect",
        "--task",
        "fixture",
        "--policy-digest",
        &digest,
        "--executable",
        "git",
        "--dependency",
        "fixture.lock",
        "--allow-env",
        "ARLOTT_TEST_TOKEN",
        "--json",
    ];
    let execute = |extra: &[&str]| {
        Command::new(executable)
            .current_dir(root)
            .env("ARLOTT_TEST_TOKEN", "unique-arlott-fixture-secret")
            .args(args)
            .args(extra)
            .output()
            .expect("run trust inspection")
    };
    let before = execute(&[]);
    let value = json(&before, 0);
    let observed = value["data"]["manifest"]["digest"]
        .as_str()
        .expect("manifest digest");
    assert_eq!(
        value["data"]["manifest"]["environmentNames"],
        serde_json::json!(["ARLOTT_TEST_TOKEN"])
    );
    assert!(!contents(&before.stdout).contains("unique-arlott-fixture-secret"));

    let reject = execute(&["--argument", "unique-arlott-fixture-secret"]);
    assert_eq!(
        json(&reject, 2)["diagnostics"][0]["key"],
        "trust.invalid_manifest"
    );
    assert!(!contents(&reject.stderr).contains("unique-arlott-fixture-secret"));
    assert!(!contents(&reject.stdout).contains("unique-arlott-fixture-secret"));

    fs::write(root.join("fixture.lock"), "second resolved dependency\n").expect("edit dependency");
    let after = json(&execute(&[]), 0);
    assert_ne!(after["data"]["manifest"]["digest"], observed);
}

#[test]
fn release_preview_picks_reachable_annotated_baselines_and_keeps_tag_namespace() {
    let (checkout, base) = detached();
    let root = checkout.path();
    git(
        root,
        &["tag", "-a", "product/v1.2.0", "-m", "fixture release"],
    );
    let annotation = git(root, &["rev-parse", "refs/tags/product/v1.2.0"]);
    git(root, &["tag", "product/v2.0.0"]);
    git(root, &["tag", "other/v9.0.0"]);
    git(root, &["checkout", "-b", "unrelated"]);
    git(
        root,
        &["commit", "--allow-empty", "-m", "feat: unrelated release"],
    );
    git(root, &["tag", "product/v1.99.0"]);
    git(root, &["checkout", "--detach", &base]);
    git(
        root,
        &[
            "commit",
            "--allow-empty",
            "-m",
            "feat(release): calculate the next version",
        ],
    );
    git(
        root,
        &["commit", "--allow-empty", "-m", "fix: keep <tags> visible"],
    );
    let head = git(root, &["rev-parse", "HEAD"]);
    fs::write(
        root.join("policy.yaml"),
        "version: 1\nworkflow: {profile: gitflow}\nrelease: {tagPrefix: product/v}\n",
    )
    .expect("release policy");
    let before = git(root, &["show-ref"]);
    let args = [
        "release",
        "preview",
        "--line",
        "1",
        "--config",
        "policy.yaml",
        "--json",
    ];
    let data = json(&arlott(root, &args, false), 0);
    assert_eq!(data["data"]["head"], head);
    assert_eq!(data["data"]["baseline"]["commit"], base);
    assert_eq!(data["data"]["baseline"]["annotation"], annotation);
    assert_eq!(data["data"]["version"], "1.3.0");
    assert_eq!(data["data"]["tag"], "product/v1.3.0");
    assert_eq!(data["data"]["bump"], "minor");
    let markdown = data["data"]["changelog"].as_str().expect("changelog");
    assert!(markdown.contains("### Features"));
    assert!(markdown.contains("### Fixes"));
    assert!(markdown.contains("&lt;tags&gt;"));
    let output = arlott(
        root,
        &[
            "changelog",
            "generate",
            "--line",
            "1",
            "--config",
            "policy.yaml",
        ],
        false,
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(contents(&output.stdout).trim_end(), markdown);
    assert_eq!(git(root, &["show-ref"]), before);
}

#[test]
fn release_prereleases_use_numeric_order_and_stable_previews_skip_channels() {
    let (checkout, _) = detached();
    let root = checkout.path();
    git(root, &["tag", "v1.2.0"]);
    git(
        root,
        &["commit", "--allow-empty", "-m", "feat: add release notes"],
    );
    git(root, &["tag", "v1.3.0-rc.9"]);
    git(
        root,
        &[
            "commit",
            "--allow-empty",
            "-m",
            "fix: maintain the first candidate",
        ],
    );
    git(root, &["tag", "v1.3.0-rc.10"]);
    git(root, &["tag", "v2.0.0-beta.1"]);
    git(
        root,
        &["commit", "--allow-empty", "-m", "fix: finish the candidate"],
    );

    let stable = json(&arlott(root, &["release", "preview", "--json"], false), 0);
    assert_eq!(stable["data"]["baseline"]["version"], "1.2.0");
    assert_eq!(stable["data"]["version"], "1.3.0");
    let candidate = json(
        &arlott(
            root,
            &["release", "preview", "--channel", "rc", "--json"],
            false,
        ),
        0,
    );
    assert_eq!(candidate["data"]["baseline"]["version"], "1.3.0-rc.10");
    assert_eq!(candidate["data"]["version"], "1.3.0-rc.11");
    assert_eq!(candidate["data"]["stableBaseline"]["version"], "1.2.0");

    let repeat = json(
        &arlott(
            root,
            &[
                "release",
                "preview",
                "--channel",
                "rc",
                "--head",
                "refs/tags/v1.3.0-rc.10",
                "--json",
            ],
            false,
        ),
        0,
    );
    assert_eq!(repeat["data"]["releaseRequired"], false);
}

#[test]
fn release_checks_first_version_manual_versions_calendar_counters_and_tag_collisions() {
    let (checkout, base) = detached();
    let root = checkout.path();
    let first = arlott(root, &["release", "preview", "--json"], false);
    assert_eq!(
        json(&first, 4)["diagnostics"][0]["key"],
        "release.initial_version"
    );
    let seeded = json(
        &arlott(
            root,
            &["release", "preview", "--initial-version", "0.1.0", "--json"],
            false,
        ),
        0,
    );
    assert_eq!(seeded["data"]["version"], "0.1.0");
    assert!(seeded["data"]["baseline"].is_null());

    git(root, &["tag", "v1.5.0"]);
    git(root, &["tag", "calendar/2026.12.22.4"]);
    git(root, &["checkout", "-b", "other-line"]);
    git(
        root,
        &["commit", "--allow-empty", "-m", "feat: independent release"],
    );
    git(root, &["tag", "v1.6.0"]);
    git(root, &["checkout", "--detach", &base]);
    git(
        root,
        &[
            "commit",
            "--allow-empty",
            "-m",
            "feat: first project change",
        ],
    );
    fs::write(
        root.join("policy.yaml"),
        "version: 1\nworkflow: {profile: gitflow}\nrelease: {versioning: manual}\n",
    )
    .expect("manual policy");
    let collide = arlott(
        root,
        &[
            "release",
            "preview",
            "--config",
            "policy.yaml",
            "--version",
            "1.6.0",
            "--json",
        ],
        false,
    );
    assert_eq!(
        json(&collide, 4)["diagnostics"][0]["key"],
        "release.tag_exists"
    );
    let backwards = arlott(
        root,
        &[
            "release",
            "preview",
            "--config",
            "policy.yaml",
            "--version",
            "1.4.9",
            "--json",
        ],
        false,
    );
    assert_eq!(
        json(&backwards, 4)["diagnostics"][0]["key"],
        "release.lower_version"
    );
    let manual = json(
        &arlott(
            root,
            &[
                "release",
                "preview",
                "--config",
                "policy.yaml",
                "--version",
                "1.7.0",
                "--json",
            ],
            false,
        ),
        0,
    );
    assert_eq!(manual["data"]["version"], "1.7.0");

    fs::write(root.join("policy.yaml"), "version: 1\nworkflow: {profile: gitflow}\nrelease: {versioning: calendar, tagPrefix: calendar/, calendarZone: Asia/Tehran}\n").expect("calendar policy");
    for (date, version) in [
        ("2026-12-22", "2026.12.22.5"),
        ("2026-12-23", "2026.12.23.1"),
    ] {
        let calendar = json(
            &arlott(
                root,
                &[
                    "release",
                    "preview",
                    "--config",
                    "policy.yaml",
                    "--date",
                    date,
                    "--json",
                ],
                false,
            ),
            0,
        );
        assert_eq!(calendar["data"]["version"], version);
    }
    let backwards = arlott(
        root,
        &[
            "release",
            "preview",
            "--config",
            "policy.yaml",
            "--date",
            "2026-12-21",
            "--json",
        ],
        false,
    );
    assert_eq!(
        json(&backwards, 4)["diagnostics"][0]["key"],
        "release.lower_version"
    );
}

#[test]
fn release_refuses_equal_precedence_tags_in_the_selected_line() {
    let (checkout, _) = detached();
    let root = checkout.path();
    git(root, &["tag", "v1.0.0+linux"]);
    git(root, &["tag", "v1.0.0+mac"]);
    let blocked = arlott(root, &["release", "preview", "--json"], false);
    assert_eq!(
        json(&blocked, 4)["diagnostics"][0]["key"],
        "release.ambiguous_tag"
    );
}

#[test]
fn monorepo_propagates_ranges_for_independent_grouped_and_fixed_strategies() {
    let (checkout, _) = detached();
    let root = checkout.path();
    for (name, manifest) in [
        ("shared", r#"{"name":"shared","version":"1.2.0"}"#),
        (
            "web",
            r#"{"name":"web","version":"2.4.1","dependencies":{"shared":"^1.2.0"}}"#,
        ),
        (
            "worker",
            r#"{"name":"worker","version":"5.0.0","dependencies":{"shared":"^1.2.0"}}"#,
        ),
        ("unrelated", r#"{"name":"unrelated","version":"1.0.0"}"#),
    ] {
        fs::create_dir(root.join(name)).expect("project directory");
        fs::write(root.join(name).join("package.json"), manifest).expect("project manifest");
    }
    git(root, &["add", "--", "shared", "web", "worker", "unrelated"]);
    git(
        root,
        &["commit", "-m", "chore: establish project baselines"],
    );
    for tag in [
        "shared/v1.2.0",
        "web/v2.4.1",
        "worker/v5.0.0",
        "unrelated/v1.0.0",
    ] {
        git(root, &["tag", "-a", tag, "-m", "fixture baseline"]);
    }
    fs::write(root.join("shared/change.txt"), "breaking change").expect("first change");
    git(root, &["add", "--", "shared/change.txt"]);
    git(
        root,
        &["commit", "-m", "feat(shared)!: change the public API"],
    );
    // Keep proposal inputs pinned. The preview must leave this dirty edit intact.
    let dirty = r#"{"name":"shared","version":"99.0.0"}"#;
    fs::write(root.join("shared/package.json"), dirty).expect("uncommitted version edit");
    let refs = git(root, &["show-ref"]);

    for (strategy, worker, unrelated) in [
        ("independent", "5.0.1", None),
        ("grouped", "6.0.0", None),
        ("fixed", "6.0.0", Some("2.0.0")),
    ] {
        let policy = format!(
            r#"version: 1
workflow: {{profile: gitflow}}
monorepo:
  strategy: {strategy}
  projects:
    - {{name: shared, path: shared, versionFile: package.json, tagPattern: 'shared/v{{version}}', group: core}}
    - {{name: web, path: web, versionFile: package.json, tagPattern: 'web/v{{version}}'}}
    - {{name: worker, path: worker, versionFile: package.json, tagPattern: 'worker/v{{version}}', group: core}}
    - {{name: unrelated, path: unrelated, versionFile: package.json, tagPattern: 'unrelated/v{{version}}'}}
"#
        );
        fs::write(root.join("policy.yaml"), policy).expect("project graph policy");
        let data = json(
            &arlott(
                root,
                &[
                    "release",
                    "preview",
                    "--config",
                    "policy.yaml",
                    "--project",
                    "shared",
                    "--json",
                ],
                false,
            ),
            0,
        );
        let projects = data["data"]["projects"]
            .as_array()
            .expect("planned projects");
        let proposed = |name| {
            projects
                .iter()
                .find(|project| project["name"] == name)
                .and_then(|project| project["proposed"].as_str())
        };
        assert_eq!(proposed("shared"), Some("2.0.0"));
        assert_eq!(proposed("worker"), Some(worker));
        assert_eq!(proposed("unrelated"), unrelated);
        assert_eq!(
            proposed("web"),
            Some(if strategy == "fixed" {
                "3.0.0"
            } else {
                "2.4.2"
            })
        );
        let position = |name| {
            projects
                .iter()
                .position(|project| project["name"] == name)
                .expect("project is planned")
        };
        assert!(position("shared") < position("web"));
        assert!(position("shared") < position("worker"));
        let edits = data["data"]["dependencyUpdates"]
            .as_array()
            .expect("dependency proposals");
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[0]["previous"], "^1.2.0");
        assert_eq!(edits[0]["proposed"], "^2.0.0");
        assert_eq!(edits[0]["manifest"], "web/package.json#dependencies.shared");
        assert!(
            projects[position("worker")]["reasons"]
                .as_array()
                .expect("why")
                .iter()
                .any(|reason| reason["kind"] == "dependency-range")
        );
        if strategy != "independent" {
            assert!(
                projects[position("worker")]["reasons"]
                    .as_array()
                    .expect("why")
                    .iter()
                    .any(|reason| reason["kind"] == "shared-version-group")
            );
        }
        assert!(
            data["data"]["changelog"]
                .as_str()
                .expect("changelog")
                .contains("change the public API")
        );
    }
    assert_eq!(git(root, &["show-ref"]), refs);
    assert_eq!(
        fs::read_to_string(root.join("shared/package.json")).expect("dirty file"),
        dirty
    );
}

#[test]
fn monorepo_reports_dependency_cycles_with_the_project_path() {
    let (checkout, _) = detached();
    let root = checkout.path();
    for (name, dependency) in [("left", "right"), ("right", "left")] {
        fs::create_dir(root.join(name)).expect("fixture project");
        let data = serde_json::json!({"name": name, "version": "1.0.0", "dependencies": {dependency:"^1.0.0"}});
        fs::write(root.join(name).join("package.json"), data.to_string()).expect("cycle fixture");
    }
    git(root, &["add", "--", "left", "right"]);
    git(root, &["commit", "-m", "feat: add a cyclic fixture"]);
    let policy = r#"version: 1
workflow: {profile: gitflow}
monorepo:
  strategy: independent
  projects:
    - {name: left, path: left, versionFile: package.json, tagPattern: 'left/v{version}'}
    - {name: right, path: right, versionFile: package.json, tagPattern: 'right/v{version}'}
"#;
    fs::write(root.join("policy.yaml"), policy).expect("cycle graph policy");
    let data = json(
        &arlott(
            root,
            &["release", "preview", "--config", "policy.yaml", "--json"],
            false,
        ),
        4,
    );
    assert_eq!(data["diagnostics"][0]["key"], "monorepo.dependency_cycle");
    assert_eq!(
        data["diagnostics"][0]["details"]["cycle"],
        serde_json::json!(["left", "right", "left"])
    );
}

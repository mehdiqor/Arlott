use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Barrier};

use arlott_application::execution::{
    Approval, AutomatedGrant, EffectDraft, EffectError, EffectIntent, EffectObservation,
    ExecutionError, ExecutionOutcome, ExecutionPlan, ExecutionStep, LocalEffects, NewStep,
    PlanConsent, ReservationRequest, RunOptions, StepConsent, StepPreparation, StepResultUpdate,
    StepStatus, execute, preview,
};
use arlott_application::journal::NewOperation;
use arlott_application::workflow::{self, Effect as WorkflowEffect};
use arlott_domain::execution::ExecutionMode;
use arlott_domain::operation::OperationState;
use arlott_domain::workflow::{Guard, Profile, Step as WorkflowStep};
use arlott_storage::{Storage, StorageError};

fn digest(bytes: &[u8]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn base_expected() -> BTreeMap<String, Option<String>> {
    BTreeMap::from([("main".to_owned(), Some("a".repeat(40)))])
}

fn step(id: &str, branch: &str, resources: &[&str]) -> ExecutionStep {
    ExecutionStep {
        id: id.to_owned(),
        effect: "write".to_owned(),
        branch: branch.to_owned(),
        depends_on: Vec::new(),
        guards: vec!["trusted-policy".to_owned()],
        resources: resources.iter().map(|value| (*value).to_owned()).collect(),
        strategy: None,
        protected_target: false,
    }
}

fn plan_with(operation_id: &str, policy: &str, steps: Vec<ExecutionStep>) -> ExecutionPlan {
    ExecutionPlan::new(
        operation_id,
        "repo-1",
        "feature.start",
        "feature/demo",
        "/worktree",
        policy,
        base_expected(),
        steps,
    )
    .expect("valid plan")
}

#[test]
fn rejects_self_dependent_steps() {
    let mut invalid = step("write", "main", &[]);
    invalid.depends_on.push(invalid.id.clone());
    assert!(
        ExecutionPlan::new(
            "operation",
            "repo",
            "action",
            "main",
            "/worktree",
            "policy",
            base_expected(),
            vec![invalid]
        )
        .is_err()
    );
}

fn single_plan(operation_id: &str, policy: &str) -> ExecutionPlan {
    plan_with(
        operation_id,
        policy,
        vec![step("write-1", "main", &["resource:write-1"])],
    )
}

fn two_step_plan(operation_id: &str) -> ExecutionPlan {
    plan_with(
        operation_id,
        "policy-v1",
        vec![
            step("write-1", "main", &["resource:write-1"]),
            step("write-2", "main", &["resource:write-2"]),
        ],
    )
}

#[derive(Clone, Copy)]
enum CrashPoint {
    BeforeWrite,
    AfterWrite,
}

struct FileEffects {
    entries: BTreeMap<String, (PathBuf, String)>,
    log: PathBuf,
    crash: Option<CrashPoint>,
    fail_observe: bool,
    applied: Vec<String>,
}

impl FileEffects {
    fn new(
        entries: impl IntoIterator<Item = (String, PathBuf, String)>,
        log: PathBuf,
        crash: Option<CrashPoint>,
    ) -> Self {
        Self {
            entries: entries
                .into_iter()
                .map(|(step, path, desired)| (step, (path, desired)))
                .collect(),
            log,
            crash,
            fail_observe: false,
            applied: Vec::new(),
        }
    }

    fn current(&self, target: &str) -> Option<String> {
        fs::read(target).ok().map(|bytes| digest(&bytes))
    }

    fn append_log(&self, step: &str) -> Result<(), EffectError> {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log)
            .map_err(|_| EffectError::Failed)?;
        writeln!(file, "{step}").map_err(|_| EffectError::Failed)
    }
}

impl LocalEffects for FileEffects {
    fn prepare(
        &mut self,
        _plan: &ExecutionPlan,
        step: &ExecutionStep,
    ) -> Result<EffectDraft, EffectError> {
        let (path, desired) = self.entries.get(&step.id).ok_or(EffectError::Failed)?;
        Ok(EffectDraft {
            target: path.to_string_lossy().into_owned(),
            expected_before: self.current(&path.to_string_lossy()),
            intended_after: Some(digest(desired.as_bytes())),
        })
    }

    fn observe(&mut self, intent: &EffectIntent) -> Result<EffectObservation, EffectError> {
        if self.fail_observe {
            return Err(EffectError::Unavailable);
        }
        let current = self.current(&intent.target);
        if current.is_some() && current == intent.intended_after {
            return Ok(EffectObservation::Applied {
                evidence: format!("adopted:{}", current.unwrap_or_default()),
            });
        }
        if current == intent.expected_before {
            return Ok(EffectObservation::Absent);
        }
        Ok(EffectObservation::Conflict {
            evidence: format!("current:{current:?}"),
        })
    }

    fn apply(&mut self, intent: &EffectIntent) -> Result<String, EffectError> {
        if self.current(&intent.target) != intent.expected_before {
            return Err(EffectError::Conflict);
        }
        if matches!(self.crash, Some(CrashPoint::BeforeWrite)) {
            std::process::exit(86);
        }
        let (_, desired) = self
            .entries
            .get(&intent.step_id)
            .ok_or(EffectError::Failed)?;
        fs::write(&intent.target, desired.as_bytes()).map_err(|_| EffectError::Failed)?;
        self.append_log(&intent.step_id)?;
        self.applied.push(intent.step_id.clone());
        if matches!(self.crash, Some(CrashPoint::AfterWrite)) {
            std::process::exit(87);
        }
        Ok(format!(
            "applied:{}",
            self.current(&intent.target)
                .unwrap_or_else(|| "missing".to_owned())
        ))
    }
}

fn options(mode: ExecutionMode, approval: Option<Approval>) -> RunOptions {
    RunOptions {
        mode,
        owner: "worker-1".to_owned(),
        now: 100,
        lease_expires_at: 200,
        approval,
    }
}

fn log_lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn preview_is_pure_and_safe_mode_requires_matching_consent() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let db = directory.path().join("journal.sqlite3");
    let target = directory.path().join("target.txt");
    let log = directory.path().join("writes.log");
    let plan = single_plan("op-safe", "policy-v1");

    let previewed = preview(&plan);
    assert_eq!(previewed.binding_digest, plan.binding_digest);
    assert_eq!(previewed.plan_digest, plan.plan_digest);
    assert_eq!(previewed.steps.len(), 1);
    assert!(!target.exists());

    let mut storage = Storage::open(&db).expect("storage");
    assert!(storage.operation("op-safe").expect("query").is_none());
    let mut effects = FileEffects::new(
        [(
            "write-1".to_owned(),
            target.clone(),
            "reviewed content".to_owned(),
        )],
        log.clone(),
        None,
    );

    let outcome = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(ExecutionMode::Safe, None),
        &(),
    )
    .expect("waiting");
    assert!(matches!(
        outcome,
        ExecutionOutcome::NeedsApproval {
            step_id: None,
            generation: 3,
            ..
        }
    ));
    assert!(!target.exists());
    let operation = storage
        .operation("op-safe")
        .expect("query")
        .expect("operation");
    assert_eq!(operation.state, OperationState::WaitingForApproval);
    assert_eq!(operation.generation, 3);
    assert_eq!(
        storage
            .step("op-safe", "write-1")
            .expect("step")
            .unwrap()
            .status,
        StepStatus::Pending
    );

    let stale = Approval::Plan(PlanConsent {
        binding_digest: "stale".to_owned(),
    });
    let outcome = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(ExecutionMode::Safe, Some(stale)),
        &(),
    )
    .expect("stale consent waits");
    assert!(matches!(
        outcome,
        ExecutionOutcome::NeedsApproval {
            step_id: None,
            generation: 3,
            ..
        }
    ));
    assert!(!target.exists());
    assert!(log_lines(&log).is_empty());

    let approval = Approval::Plan(PlanConsent::for_plan(&plan));
    let outcome = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(ExecutionMode::Safe, Some(approval.clone())),
        &(),
    )
    .expect("execute");
    assert!(matches!(
        outcome,
        ExecutionOutcome::Completed { generation: 6, .. }
    ));
    assert_eq!(
        fs::read_to_string(&target).expect("written target"),
        "reviewed content"
    );
    assert_eq!(log_lines(&log), vec!["write-1"]);
    assert_eq!(effects.applied, vec!["write-1"]);
    let step = storage.step("op-safe", "write-1").expect("step").unwrap();
    assert_eq!(step.status, StepStatus::Applied);
    assert_eq!(step.attempt, 1);
    assert_eq!(
        storage.operation("op-safe").expect("query").unwrap().state,
        OperationState::Completed
    );

    let outcome = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(ExecutionMode::Safe, Some(approval)),
        &(),
    )
    .expect("idempotent rerun");
    assert!(matches!(outcome, ExecutionOutcome::Completed { .. }));
    assert_eq!(log_lines(&log), vec!["write-1"]);
    assert_eq!(effects.applied, vec!["write-1"]);
}

#[test]
fn interactive_mode_pauses_between_steps() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let db = directory.path().join("journal.sqlite3");
    let first = directory.path().join("first.txt");
    let second = directory.path().join("second.txt");
    let log = directory.path().join("writes.log");
    let plan = two_step_plan("op-interactive");
    let mut storage = Storage::open(&db).expect("storage");
    let mut effects = FileEffects::new(
        [
            ("write-1".to_owned(), first.clone(), "one".to_owned()),
            ("write-2".to_owned(), second.clone(), "two".to_owned()),
        ],
        log.clone(),
        None,
    );

    let outcome = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(ExecutionMode::Interactive, None),
        &(),
    )
    .expect("wait for first step");
    assert!(matches!(
        outcome,
        ExecutionOutcome::NeedsApproval {
            step_id: Some(ref step),
            ..
        } if step == "write-1"
    ));
    assert!(!first.exists());
    assert!(!second.exists());

    let first_consent = Approval::Step(StepConsent::for_step(&plan, "write-1"));
    let outcome = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(ExecutionMode::Interactive, Some(first_consent.clone())),
        &(),
    )
    .expect("first step then pause");
    assert!(matches!(
        outcome,
        ExecutionOutcome::NeedsApproval {
            step_id: Some(ref step),
            ..
        } if step == "write-2"
    ));
    assert_eq!(fs::read_to_string(&first).expect("first written"), "one");
    assert!(!second.exists());
    assert_eq!(log_lines(&log), vec!["write-1"]);
    assert_eq!(
        storage
            .step("op-interactive", "write-1")
            .expect("first step")
            .unwrap()
            .status,
        StepStatus::Applied
    );
    assert_eq!(
        storage
            .step("op-interactive", "write-2")
            .expect("second step")
            .unwrap()
            .status,
        StepStatus::Pending
    );
    assert_eq!(
        storage
            .operation("op-interactive")
            .expect("operation")
            .unwrap()
            .state,
        OperationState::WaitingForApproval
    );

    let outcome = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(ExecutionMode::Interactive, Some(first_consent)),
        &(),
    )
    .expect("stale step consent still waits");
    assert!(matches!(
        outcome,
        ExecutionOutcome::NeedsApproval {
            step_id: Some(ref step),
            ..
        } if step == "write-2"
    ));
    assert!(!second.exists());
    assert_eq!(log_lines(&log), vec!["write-1"]);

    let second_consent = Approval::Step(StepConsent::for_step(&plan, "write-2"));
    let outcome = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(ExecutionMode::Interactive, Some(second_consent)),
        &(),
    )
    .expect("complete");
    assert!(matches!(outcome, ExecutionOutcome::Completed { .. }));
    assert_eq!(fs::read_to_string(&second).expect("second written"), "two");
    assert_eq!(log_lines(&log), vec!["write-1", "write-2"]);
    assert_eq!(effects.applied, vec!["write-1", "write-2"]);
}

#[test]
fn automated_mode_fails_without_a_specific_grant_then_runs() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let db = directory.path().join("journal.sqlite3");
    let target = directory.path().join("target.txt");
    let log = directory.path().join("writes.log");
    let plan = single_plan("op-automated", "policy-v1");
    let mut storage = Storage::open(&db).expect("storage");
    let mut effects = FileEffects::new(
        [(
            "write-1".to_owned(),
            target.clone(),
            "automated content".to_owned(),
        )],
        log.clone(),
        None,
    );

    let error = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(ExecutionMode::Automated, None),
        &(),
    )
    .expect_err("missing grant");
    assert!(matches!(error, ExecutionError::MissingAuthorization));
    assert!(!target.exists());
    assert!(log_lines(&log).is_empty());
    assert_eq!(
        storage
            .operation("op-automated")
            .expect("operation")
            .unwrap()
            .state,
        OperationState::Failed
    );

    let wrong_mode = Approval::Plan(PlanConsent::for_plan(&plan));
    let error = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(ExecutionMode::Automated, Some(wrong_mode)),
        &(),
    )
    .expect_err("wrong approval kind");
    assert!(matches!(error, ExecutionError::InvalidAuthorization));

    let mut wrong_grant = AutomatedGrant::for_plan("grant-1", &plan);
    wrong_grant.target = "other-branch".to_owned();
    let error = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(
            ExecutionMode::Automated,
            Some(Approval::Automated(wrong_grant)),
        ),
        &(),
    )
    .expect_err("mismatched grant");
    assert!(matches!(error, ExecutionError::MissingAuthorization));
    assert!(!target.exists());

    let grant = Approval::Automated(AutomatedGrant::for_plan("grant-1", &plan));
    let outcome = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(ExecutionMode::Automated, Some(grant)),
        &(),
    )
    .expect("automated run");
    assert!(matches!(outcome, ExecutionOutcome::Completed { .. }));
    assert_eq!(
        fs::read_to_string(&target).expect("target"),
        "automated content"
    );
    assert_eq!(log_lines(&log), vec!["write-1"]);
    assert_eq!(
        storage
            .operation("op-automated")
            .expect("operation")
            .unwrap()
            .state,
        OperationState::Completed
    );
}

#[test]
fn cancellation_before_start_and_between_steps_stops_cleanly() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let db = directory.path().join("journal.sqlite3");
    let target = directory.path().join("target.txt");
    let log = directory.path().join("writes.log");
    let plan = single_plan("op-cancel-initial", "policy-v1");
    let mut storage = Storage::open(&db).expect("storage");
    let mut effects = FileEffects::new(
        [("write-1".to_owned(), target.clone(), "never".to_owned())],
        log.clone(),
        None,
    );
    let cancelled = AtomicBool::new(true);
    let outcome = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(
            ExecutionMode::Safe,
            Some(Approval::Plan(PlanConsent::for_plan(&plan))),
        ),
        &cancelled,
    )
    .expect("cancelled");
    assert!(matches!(
        outcome,
        ExecutionOutcome::Cancelled {
            generation: None,
            ..
        }
    ));
    assert!(
        storage
            .operation("op-cancel-initial")
            .expect("query")
            .is_none()
    );
    assert!(!target.exists());
    assert!(log_lines(&log).is_empty());

    let second_db = directory.path().join("journal-2.sqlite3");
    let first_target = directory.path().join("first.txt");
    let second_target = directory.path().join("second.txt");
    let second_log = directory.path().join("writes-2.log");
    let plan = two_step_plan("op-cancel-between");
    let mut storage = Storage::open(&second_db).expect("storage");
    let mut effects = FileEffects::new(
        [
            ("write-1".to_owned(), first_target.clone(), "one".to_owned()),
            (
                "write-2".to_owned(),
                second_target.clone(),
                "two".to_owned(),
            ),
        ],
        second_log.clone(),
        None,
    );
    let outcome = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(
            ExecutionMode::Interactive,
            Some(Approval::Step(StepConsent::for_step(&plan, "write-1"))),
        ),
        &(),
    )
    .expect("pause after first step");
    assert!(matches!(outcome, ExecutionOutcome::NeedsApproval { .. }));
    assert_eq!(fs::read_to_string(&first_target).expect("first"), "one");
    assert!(!second_target.exists());

    let cancelled = AtomicBool::new(true);
    let outcome = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(
            ExecutionMode::Interactive,
            Some(Approval::Step(StepConsent::for_step(&plan, "write-2"))),
        ),
        &cancelled,
    )
    .expect("cancelled between steps");
    assert!(matches!(
        outcome,
        ExecutionOutcome::Cancelled {
            generation: Some(_),
            ..
        }
    ));
    assert!(!second_target.exists());
    assert_eq!(log_lines(&second_log), vec!["write-1"]);
    assert_eq!(
        storage
            .operation("op-cancel-between")
            .expect("operation")
            .unwrap()
            .state,
        OperationState::Aborted
    );
}

#[test]
fn changed_plan_is_rejected_before_any_write() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let db = directory.path().join("journal.sqlite3");
    let target = directory.path().join("target.txt");
    let log = directory.path().join("writes.log");
    let original = single_plan("op-changed", "policy-v1");
    let mut storage = Storage::open(&db).expect("storage");
    let mut effects = FileEffects::new(
        [("write-1".to_owned(), target.clone(), "content".to_owned())],
        log.clone(),
        None,
    );
    execute(
        &mut storage,
        &mut effects,
        &original,
        &options(ExecutionMode::Safe, None),
        &(),
    )
    .expect("waiting");
    assert!(!target.exists());

    let changed = plan_with(
        "op-changed",
        "policy-v2",
        vec![step("write-1", "main", &["resource:write-1"])],
    );
    let error = execute(
        &mut storage,
        &mut effects,
        &changed,
        &options(
            ExecutionMode::Safe,
            Some(Approval::Plan(PlanConsent::for_plan(&changed))),
        ),
        &(),
    )
    .expect_err("changed plan");
    assert!(matches!(error, ExecutionError::PlanChanged));
    assert!(!target.exists());
    assert!(log_lines(&log).is_empty());
}

#[test]
fn user_edit_after_interruption_is_preserved() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let db = directory.path().join("journal.sqlite3");
    let target = directory.path().join("target.txt");
    let log = directory.path().join("writes.log");
    let plan = single_plan("op-user-edit", "policy-v1");
    spawn_crash_helper(&db, &target, &log, "op-user-edit", "before");
    assert!(!target.exists());

    fs::write(&target, "my own edit").expect("user edit");
    let mut storage = Storage::open(&db).expect("storage");
    let mut effects = FileEffects::new(
        [(
            "write-1".to_owned(),
            target.clone(),
            "planned content".to_owned(),
        )],
        log.clone(),
        None,
    );
    let error = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(
            ExecutionMode::Safe,
            Some(Approval::Plan(PlanConsent::for_plan(&plan))),
        ),
        &(),
    )
    .expect_err("preserve user edit");
    assert!(matches!(
        error,
        ExecutionError::Conflict { ref step_id, .. } if step_id == "write-1"
    ));
    assert_eq!(
        fs::read_to_string(&target).expect("user edit preserved"),
        "my own edit"
    );
    assert!(log_lines(&log).is_empty());
    assert_eq!(effects.applied, Vec::<String>::new());
    let step = storage
        .step("op-user-edit", "write-1")
        .expect("step")
        .unwrap();
    assert_eq!(step.status, StepStatus::Conflict);
    assert_eq!(
        storage
            .operation("op-user-edit")
            .expect("operation")
            .unwrap()
            .state,
        OperationState::ConflictDetected
    );
}

fn spawn_crash_helper(db: &Path, target: &Path, log: &Path, operation_id: &str, point: &str) {
    let status = Command::new(std::env::current_exe().expect("test executable"))
        .arg("--exact")
        .arg("crash_write_helper")
        .arg("--nocapture")
        .env("ARLOTT_EXEC_CRASH_DB", db)
        .env("ARLOTT_EXEC_CRASH_TARGET", target)
        .env("ARLOTT_EXEC_CRASH_LOG", log)
        .env("ARLOTT_EXEC_CRASH_OP", operation_id)
        .env("ARLOTT_EXEC_CRASH_POINT", point)
        .status()
        .expect("spawn crash helper");
    let expected = if point == "before" { 86 } else { 87 };
    assert_eq!(
        status.code(),
        Some(expected),
        "helper must exit at the injected crash point"
    );
}

#[test]
fn crash_write_helper() {
    let Ok(db) = std::env::var("ARLOTT_EXEC_CRASH_DB") else {
        return;
    };
    let target = PathBuf::from(std::env::var("ARLOTT_EXEC_CRASH_TARGET").expect("target"));
    let log = PathBuf::from(std::env::var("ARLOTT_EXEC_CRASH_LOG").expect("log"));
    let operation_id =
        std::env::var("ARLOTT_EXEC_CRASH_OP").unwrap_or_else(|_| "op-crash".to_owned());
    let point = std::env::var("ARLOTT_EXEC_CRASH_POINT").expect("point");
    let crash = match point.as_str() {
        "before" => CrashPoint::BeforeWrite,
        "after" => CrashPoint::AfterWrite,
        other => panic!("unknown crash point {other}"),
    };
    let plan = single_plan(&operation_id, "policy-v1");
    let mut storage = Storage::open(&db).expect("storage");
    let mut effects = FileEffects::new(
        [("write-1".to_owned(), target, "child content".to_owned())],
        log,
        Some(crash),
    );
    let _ = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(
            ExecutionMode::Safe,
            Some(Approval::Plan(PlanConsent::for_plan(&plan))),
        ),
        &(),
    );
    panic!("crash helper returned without crashing");
}

#[test]
fn crash_before_and_after_local_write_recovers_without_duplicate_effect() {
    for (point, expected_exit) in [("before", 86), ("after", 87)] {
        let directory = tempfile::tempdir().expect("temporary directory");
        let db = directory.path().join("journal.sqlite3");
        let target = directory.path().join("target.txt");
        let log = directory.path().join("writes.log");
        let operation_id = format!("op-crash-{point}");
        let plan = single_plan(&operation_id, "policy-v1");

        spawn_crash_helper(&db, &target, &log, &operation_id, point);
        let _ = expected_exit;

        let mut storage = Storage::open(&db).expect("storage");
        let step = storage
            .step(&operation_id, "write-1")
            .expect("step")
            .expect("prepared step");
        assert_eq!(step.status, StepStatus::Prepared);
        assert_eq!(step.attempt, 1);
        assert!(step.effect_key.is_some());
        assert_eq!(
            storage
                .operation(&operation_id)
                .expect("operation")
                .unwrap()
                .state,
            OperationState::Running
        );
        if point == "before" {
            assert!(!target.exists(), "crash must happen before the write");
        } else {
            assert_eq!(
                fs::read_to_string(&target).expect("written before crash"),
                "child content"
            );
            assert_eq!(log_lines(&log), vec!["write-1"]);
        }

        let mut effects = FileEffects::new(
            [(
                "write-1".to_owned(),
                target.clone(),
                "child content".to_owned(),
            )],
            log.clone(),
            None,
        );
        let outcome = execute(
            &mut storage,
            &mut effects,
            &plan,
            &RunOptions {
                mode: ExecutionMode::Safe,
                owner: "worker-parent".to_owned(),
                now: 300,
                lease_expires_at: 400,
                approval: Some(Approval::Plan(PlanConsent::for_plan(&plan))),
            },
            &(),
        )
        .expect("recover");
        assert!(matches!(outcome, ExecutionOutcome::Completed { .. }));
        assert_eq!(
            fs::read_to_string(&target).expect("final content"),
            "child content"
        );
        assert_eq!(log_lines(&log), vec!["write-1"], "{point}");
        if point == "before" {
            assert_eq!(effects.applied, vec!["write-1"]);
        } else {
            assert!(effects.applied.is_empty());
        }
        let step = storage
            .step(&operation_id, "write-1")
            .expect("step")
            .unwrap();
        assert_eq!(step.status, StepStatus::Applied);
        assert_eq!(step.attempt, 1);
        let events = storage.events(&operation_id).expect("events");
        assert_eq!(
            events.last().expect("last event").next_state,
            OperationState::Completed
        );

        let outcome = execute(
            &mut storage,
            &mut effects,
            &plan,
            &options(
                ExecutionMode::Safe,
                Some(Approval::Plan(PlanConsent::for_plan(&plan))),
            ),
            &(),
        )
        .expect("rerun completed");
        assert!(matches!(outcome, ExecutionOutcome::Completed { .. }));
        assert_eq!(log_lines(&log), vec!["write-1"]);
    }
}

#[test]
fn inconclusive_observation_stops_without_retrying() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let db = directory.path().join("journal.sqlite3");
    let target = directory.path().join("target.txt");
    let log = directory.path().join("writes.log");
    let plan = single_plan("op-inconclusive", "policy-v1");
    let mut storage = Storage::open(&db).expect("storage");
    let mut effects = FileEffects::new(
        [(
            "write-1".to_owned(),
            target.clone(),
            "must not be written".to_owned(),
        )],
        log.clone(),
        None,
    );
    effects.fail_observe = true;
    let approval = Approval::Plan(PlanConsent::for_plan(&plan));
    let error = execute(
        &mut storage,
        &mut effects,
        &plan,
        &options(ExecutionMode::Safe, Some(approval.clone())),
        &(),
    )
    .expect_err("observation unavailable");
    assert!(matches!(
        error,
        ExecutionError::Effect {
            error: EffectError::Unavailable,
            ..
        }
    ));
    assert!(!target.exists());
    assert!(log_lines(&log).is_empty());
    let step = storage
        .step("op-inconclusive", "write-1")
        .expect("step")
        .unwrap();
    assert_eq!(step.status, StepStatus::Failed);
    assert_eq!(
        storage
            .operation("op-inconclusive")
            .expect("operation")
            .unwrap()
            .state,
        OperationState::Failed
    );

    let mut retry_effects = FileEffects::new(
        [(
            "write-1".to_owned(),
            target.clone(),
            "must not be written".to_owned(),
        )],
        log.clone(),
        None,
    );
    let error = execute(
        &mut storage,
        &mut retry_effects,
        &plan,
        &options(ExecutionMode::Safe, Some(approval)),
        &(),
    )
    .expect_err("inconclusive evidence blocks retry");
    assert!(matches!(
        error,
        ExecutionError::StepFailed { ref step_id, .. } if step_id == "write-1"
    ));
    assert!(!target.exists());
    assert!(log_lines(&log).is_empty());
    assert!(retry_effects.applied.is_empty());
    assert_eq!(
        storage
            .operation("op-inconclusive")
            .expect("operation")
            .unwrap()
            .state,
        OperationState::Failed
    );
}

#[test]
fn reservations_lock_in_stable_order_and_expire() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let db = directory.path().join("journal.sqlite3");
    let target = directory.path().join("target.txt");
    let log = directory.path().join("writes.log");
    let mut storage = Storage::open(&db).expect("storage");
    let request = |owner: &str, now: i64, lease_expires_at: i64| ReservationRequest {
        resource_key: "ref:main".to_owned(),
        owner: owner.to_owned(),
        now,
        lease_expires_at,
    };

    let first = storage
        .acquire_reservation(&request("worker-a", 100, 110))
        .expect("first lock");
    assert_eq!(first.generation, 1);
    let locked = storage
        .acquire_reservation(&request("worker-b", 105, 200))
        .expect_err("unexpired lock");
    assert!(matches!(
        locked,
        StorageError::Locked { ref resource_key, ref owner }
            if resource_key == "ref:main" && owner == "worker-a"
    ));
    let renewed = storage
        .acquire_reservation(&request("worker-a", 109, 300))
        .expect("same owner renewal");
    assert_eq!(renewed.generation, 2);
    assert!(matches!(
        storage.release_reservation("ref:main", "worker-a", 1),
        Err(arlott_storage::StorageError::ReservationMismatch)
    ));
    storage
        .release_reservation("ref:main", "worker-a", 2)
        .expect("release");

    let expired = storage
        .acquire_reservation(&request("worker-a", 100, 110))
        .expect("lock to expire");
    assert_eq!(expired.generation, 1);
    let takeover = storage
        .acquire_reservation(&request("worker-b", 120, 220))
        .expect("expired takeover");
    assert_eq!(takeover.generation, 2);
    assert_eq!(takeover.owner, "worker-b");
    assert!(matches!(
        storage.release_reservation("ref:main", "worker-a", 1),
        Err(arlott_storage::StorageError::ReservationMismatch)
    ));
    storage
        .release_reservation("ref:main", "worker-b", 2)
        .expect("release takeover");

    let plan = plan_with(
        "op-lock",
        "policy-v1",
        vec![step("write-1", "main", &["resource:b", "resource:a"])],
    );
    let mut effects = FileEffects::new(
        [("write-1".to_owned(), target.clone(), "blocked".to_owned())],
        log.clone(),
        None,
    );
    storage
        .acquire_reservation(&ReservationRequest {
            resource_key: "resource:a".to_owned(),
            owner: "other-worker".to_owned(),
            now: 400,
            lease_expires_at: 500,
        })
        .expect("hold sorted first resource");
    let error = execute(
        &mut storage,
        &mut effects,
        &plan,
        &RunOptions {
            mode: ExecutionMode::Safe,
            owner: "worker-main".to_owned(),
            now: 401,
            lease_expires_at: 501,
            approval: Some(Approval::Plan(PlanConsent::for_plan(&plan))),
        },
        &(),
    )
    .expect_err("locked resource");
    assert!(matches!(
        error,
        ExecutionError::Locked { ref resource_key, ref owner }
            if resource_key == "resource:a" && owner == "other-worker"
    ));
    assert!(!target.exists());
    storage
        .acquire_reservation(&ReservationRequest {
            resource_key: "resource:b".to_owned(),
            owner: "third-worker".to_owned(),
            now: 402,
            lease_expires_at: 502,
        })
        .expect("failed acquisition must not leave later resources locked");
}

#[test]
fn concurrent_reservation_acquisition_has_one_winner() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let db = directory.path().join("journal.sqlite3");
    Storage::open(&db).expect("initialize");
    let barrier = Arc::new(Barrier::new(2));
    let handles: Vec<_> = ["worker-a", "worker-b"]
        .into_iter()
        .map(|owner| {
            let db = db.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let mut storage = Storage::open(&db).expect("storage");
                barrier.wait();
                storage.acquire_reservation(&ReservationRequest {
                    resource_key: "worktree:main".to_owned(),
                    owner: owner.to_owned(),
                    now: 100,
                    lease_expires_at: 200,
                })
            })
        })
        .collect();
    let results: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().expect("thread"))
        .collect();
    let winners = results.iter().filter(|result| result.is_ok()).count();
    let locked = results
        .iter()
        .filter(|result| matches!(result, Err(StorageError::Locked { .. })))
        .count();
    assert_eq!(winners, 1, "{results:?}");
    assert_eq!(locked, 1, "{results:?}");
}

#[test]
fn operation_plans_are_immutable_and_conflict_steps_reopen_once() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let mut storage = Storage::open(directory.path().join("journal.sqlite3")).expect("storage");
    assert_eq!(storage.operation_plan("op-1").expect("missing plan"), None);
    let encoded = r#"{"operationId":"op-1","steps":[]}"#;
    storage
        .save_operation_plan("op-1", encoded)
        .expect("save plan");
    storage
        .save_operation_plan("op-1", encoded)
        .expect("idempotent save plan");
    assert_eq!(
        storage.operation_plan("op-1").expect("plan").as_deref(),
        Some(encoded)
    );
    assert!(matches!(
        storage.save_operation_plan("op-1", r#"{"operationId":"other"}"#),
        Err(StorageError::InvalidInput("operation plan"))
    ));

    storage
        .create_operation(&NewOperation {
            operation_id: "op-1".to_owned(),
            repository_id: "repo-1".to_owned(),
            kind: "feature.finish".to_owned(),
            schema_version: 1,
            plan_digest: "plan-digest".to_owned(),
            policy_digest: "policy-digest".to_owned(),
            created_at: 10,
            updated_at: 10,
        })
        .expect("operation");
    storage
        .insert_step(&NewStep {
            operation_id: "op-1".to_owned(),
            step_id: "step-1".to_owned(),
            dependencies: Vec::new(),
            action: "merge".to_owned(),
            expected_refs: BTreeMap::new(),
            updated_at: 10,
        })
        .expect("step");
    storage
        .prepare_step(&StepPreparation {
            operation_id: "op-1".to_owned(),
            step_id: "step-1".to_owned(),
            effect_key: "effect-1".to_owned(),
            intent: "{}".to_owned(),
            updated_at: 11,
        })
        .expect("prepare");
    storage
        .finish_step(&StepResultUpdate {
            operation_id: "op-1".to_owned(),
            step_id: "step-1".to_owned(),
            status: StepStatus::Conflict,
            evidence: "unresolved file".to_owned(),
            updated_at: 12,
        })
        .expect("conflict");
    let reopened = storage
        .reopen_conflict_step("op-1", "step-1", 13)
        .expect("reopen");
    assert_eq!(reopened.status, StepStatus::Pending);
    assert_eq!(reopened.evidence, None);
    assert_eq!(reopened.updated_at, 13);
    assert!(matches!(
        storage.reopen_conflict_step("op-1", "step-1", 14),
        Err(StorageError::InvalidInput("step status"))
    ));
}

#[test]
fn workflow_plan_binds_consent_and_derives_resources() {
    let commit = arlott_application::git::ObjectId::from_hex(&"a".repeat(40)).expect("object id");
    let workflow_plan = workflow::Plan {
        profile: Profile::Gitflow,
        action: "feature.start".to_owned(),
        source: "develop".to_owned(),
        target: "feature/demo".to_owned(),
        repository: PathBuf::from("/repo"),
        worktree: PathBuf::from("/worktree"),
        remote: Some("origin".to_owned()),
        policy_digest: "policy-v1".to_owned(),
        expected_refs: vec![
            workflow::ExpectedRef {
                branch: "develop".to_owned(),
                current: Some(commit.clone()),
            },
            workflow::ExpectedRef {
                branch: "feature/demo".to_owned(),
                current: None,
            },
        ],
        guards: vec![Guard::FreshRefs, Guard::TrustedPolicy],
        steps: vec![
            workflow::PlannedStep {
                id: "1-create-branch".to_owned(),
                effect: WorkflowEffect::Builtin(WorkflowStep::CreateBranch),
                depends_on: None,
                guards: vec![],
                branch: "feature/demo".to_owned(),
                strategy: None,
            },
            workflow::PlannedStep {
                id: "2-push".to_owned(),
                effect: WorkflowEffect::Builtin(WorkflowStep::Push),
                depends_on: Some("1-create-branch".to_owned()),
                guards: vec![],
                branch: "feature/demo".to_owned(),
                strategy: None,
            },
        ],
        merge: None,
        protected_targets: Vec::new(),
    };
    let first = ExecutionPlan::from_workflow("op-workflow", "repo-1", &workflow_plan)
        .expect("execution plan");
    let second = ExecutionPlan::from_workflow("op-workflow", "repo-1", &workflow_plan)
        .expect("execution plan");
    assert_eq!(first.plan_digest, second.plan_digest);
    assert_eq!(first.binding_digest, second.binding_digest);
    assert_eq!(
        first.expected_refs.get("develop"),
        Some(&Some("a".repeat(40)))
    );
    assert_eq!(first.expected_refs.get("feature/demo"), Some(&None));
    assert_eq!(first.steps[0].resources, vec!["ref:feature/demo"]);
    assert!(
        first.steps[1]
            .resources
            .contains(&"remote:origin".to_owned())
    );
    assert!(
        first.steps[1]
            .resources
            .contains(&"ref:feature/demo".to_owned())
    );
    let previewed = preview(&first);
    assert_eq!(previewed.steps.len(), 2);
    assert_eq!(previewed.steps[1].depends_on, vec!["1-create-branch"]);
    assert_eq!(
        ExecutionMode::parse("automated"),
        Some(ExecutionMode::Automated)
    );
}

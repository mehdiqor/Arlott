use arlott_application::execution::{EffectError, EffectIntent, EffectObservation, LocalEffects};
use arlott_git::{
    CancellationToken,
    manifest_effect::{ManifestEffects, ManifestWrite, digest},
};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temporary directory");
        let root = dunce::canonicalize(temp.path()).expect("canonical temporary directory");
        Self { _temp: temp, root }
    }

    fn write(&self, name: &str, content: &str) -> ManifestWrite {
        self.write_for(name, content, "replacement")
    }

    fn write_for(&self, name: &str, before: &str, after: &str) -> ManifestWrite {
        let path = self.root.join(name);
        fs::write(&path, before).expect("fixture file");
        let expected_before = before.as_bytes().to_vec();
        let intended_after = after.as_bytes().to_vec();
        ManifestWrite {
            step_id: format!("step-{name}"),
            display: name.to_owned(),
            expected_hash: digest(&expected_before),
            intended_hash: digest(&intended_after),
            path,
            expected_before,
            intended_after,
        }
    }

    fn file(&self, name: &str) -> String {
        fs::read_to_string(self.root.join(name)).expect("read fixture file")
    }
}

fn intent(write: &ManifestWrite) -> EffectIntent {
    EffectIntent {
        operation_id: "operation".into(),
        step_id: write.step_id.clone(),
        effect_key: "effect".into(),
        action: "edit-manifest".into(),
        target: write.path.to_string_lossy().into_owned(),
        expected_before: Some(write.expected_hash.clone()),
        intended_after: Some(write.intended_hash.clone()),
        source: String::new(),
        strategy: None,
        protected_target: false,
        message: None,
    }
}

#[test]
fn applies_an_atomic_replacement_after_observing_the_expected_state() {
    let fixture = Fixture::new();
    let write = fixture.write("package.json", "before\n");
    let intent = intent(&write);
    let (mut effects, handles) =
        ManifestEffects::new(vec![write.clone()], CancellationToken::new());
    assert_eq!(
        effects.observe(&intent).expect("observe before"),
        EffectObservation::Absent
    );
    assert_eq!(
        effects.apply(&intent).expect("apply"),
        format!("applied:{}", write.intended_hash)
    );
    assert_eq!(fixture.file("package.json"), "replacement");
    assert_eq!(
        effects.observe(&intent).expect("observe after"),
        EffectObservation::Applied {
            evidence: format!("applied:{}", write.intended_hash),
        }
    );
    assert_eq!(handles.rollback().restored, vec!["package.json"]);
    assert_eq!(fixture.file("package.json"), "before\n");
    let leftovers: Vec<_> = fs::read_dir(&fixture.root)
        .expect("directory")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.starts_with(".arlott-manifest-"))
        .collect();
    assert!(leftovers.is_empty(), "staged files remain: {leftovers:?}");
}

#[test]
fn rejects_changed_content_and_never_overwrites_it() {
    let fixture = Fixture::new();
    let write = fixture.write("package.json", "before\n");
    let intent = intent(&write);
    fs::write(&write.path, "user edit\n").expect("user edit");
    let (mut effects, handles) =
        ManifestEffects::new(vec![write.clone()], CancellationToken::new());
    assert!(
        matches!(
            effects.observe(&intent).expect("observe"),
            EffectObservation::Conflict { .. }
        ),
        "observed conflict"
    );
    assert_eq!(
        effects.apply(&intent).expect_err("rejects changed content"),
        EffectError::Conflict
    );
    assert_eq!(fixture.file("package.json"), "user edit\n");
    assert!(handles.rollback().restored.is_empty());
}

#[test]
fn rejects_mismatched_intents_before_touching_files() {
    let fixture = Fixture::new();
    let write = fixture.write("package.json", "before\n");
    let mut wrong_target = intent(&write);
    wrong_target.target = fixture
        .root
        .join("other.json")
        .to_string_lossy()
        .into_owned();
    let mut wrong_hash = intent(&write);
    wrong_hash.expected_before = Some(digest(b"different"));
    let (mut effects, _) = ManifestEffects::new(vec![write], CancellationToken::new());
    for intent in [wrong_target, wrong_hash] {
        assert!(matches!(
            effects.observe(&intent).expect("observe"),
            EffectObservation::Conflict { .. }
        ));
        assert_eq!(
            effects.apply(&intent).expect_err("rejects mismatch"),
            EffectError::Conflict
        );
    }
    assert_eq!(fixture.file("package.json"), "before\n");
}

#[test]
fn rollback_restores_only_files_that_still_match_the_tool_write() {
    let fixture = Fixture::new();
    let first = fixture.write_for("first.json", "before-1", "after-1");
    let second = fixture.write_for("second.json", "before-2", "after-2");
    let untouched = fixture.write_for("third.json", "before-3", "after-3");
    let (mut effects, handles) = ManifestEffects::new(
        vec![first.clone(), second.clone(), untouched.clone()],
        CancellationToken::new(),
    );
    effects.apply(&intent(&first)).expect("apply first");
    effects.apply(&intent(&second)).expect("apply second");
    fs::write(&second.path, "user wrote this").expect("user edit");
    let rollback = handles.rollback();
    assert_eq!(rollback.restored, vec!["first.json"]);
    assert_eq!(rollback.preserved, vec!["second.json"]);
    assert_eq!(fixture.file("first.json"), "before-1");
    assert_eq!(fixture.file("second.json"), "user wrote this");
    assert_eq!(fixture.file("third.json"), "before-3");
}

#[test]
fn rollback_includes_earlier_adopted_writes_and_observed_applied_steps() {
    let fixture = Fixture::new();
    let adopted = fixture.write_for("adopted.json", "before-a", "after-a");
    let observed = fixture.write_for("observed.json", "before-o", "after-o");
    let (mut effects, handles) = ManifestEffects::new(
        vec![adopted.clone(), observed.clone()],
        CancellationToken::new(),
    );
    // Simulate a prior attempt that already wrote one file.
    fs::write(&adopted.path, "after-a").expect("prior write");
    effects.seed_applied([adopted.step_id.clone()]);
    // Simulate a file already at the intended content from another writer.
    fs::write(&observed.path, "after-o").expect("already applied");
    assert_eq!(
        effects.observe(&intent(&observed)).expect("observe"),
        EffectObservation::Applied {
            evidence: format!("applied:{}", observed.intended_hash),
        }
    );
    let rollback = handles.rollback();
    assert_eq!(rollback.restored, vec!["observed.json", "adopted.json"]);
    assert_eq!(fixture.file("adopted.json"), "before-a");
    assert_eq!(fixture.file("observed.json"), "before-o");
}

#[test]
fn rejects_symlinks_and_missing_files_as_conflicts() {
    let fixture = Fixture::new();
    let write = fixture.write("package.json", "before\n");
    let intent = intent(&write);
    fs::remove_file(&write.path).expect("remove file");
    let (mut effects, _) = ManifestEffects::new(vec![write.clone()], CancellationToken::new());
    assert!(matches!(
        effects.observe(&intent).expect("observe missing"),
        EffectObservation::Conflict { .. }
    ));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(fixture.root.join("target"), &write.path).expect("symlink");
        assert!(matches!(
            effects.observe(&intent).expect("observe symlink"),
            EffectObservation::Conflict { .. }
        ));
    }
}

#[test]
fn cancellation_prevents_observation_and_writes() {
    let fixture = Fixture::new();
    let write = fixture.write("package.json", "before\n");
    let intent = intent(&write);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let (mut effects, _) = ManifestEffects::new(vec![write.clone()], cancel);
    assert_eq!(
        effects.observe(&intent).expect_err("cancelled observe"),
        EffectError::Cancelled
    );
    assert_eq!(
        effects.apply(&intent).expect_err("cancelled apply"),
        EffectError::Cancelled
    );
    assert_eq!(fixture.file("package.json"), "before\n");
}

#[cfg(unix)]
#[test]
fn apply_preserves_file_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let write = fixture.write("package.json", "before\n");
    fs::set_permissions(&write.path, fs::Permissions::from_mode(0o640)).expect("mode");
    let (mut effects, _) = ManifestEffects::new(vec![write.clone()], CancellationToken::new());
    effects.apply(&intent(&write)).expect("apply");
    assert_eq!(
        fs::metadata(&write.path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777,
        0o640
    );
}

#[allow(dead_code)]
fn _assert_path(_: &Path) {}

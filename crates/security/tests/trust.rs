use arlott_application::security::{Namespace, ProtectedStore, StoreError};
use arlott_security::{
    Capability, CredentialBinding, EnvCredential, ManifestInput, Redactor, SecurityError,
    authorize, capture, grant, resolve_credential, revoke,
};
use secrecy::{ExposeSecret, SecretString};
use std::{cell::RefCell, collections::BTreeMap, fs, path::PathBuf};

#[derive(Default)]
struct FixtureStore(RefCell<BTreeMap<String, SecretString>>);

impl ProtectedStore for FixtureStore {
    fn read(&self, namespace: Namespace, key: &str) -> Result<Option<SecretString>, StoreError> {
        Ok(self
            .0
            .borrow()
            .get(&format!("{namespace:?}/{key}"))
            .cloned())
    }

    fn write(
        &self,
        namespace: Namespace,
        key: &str,
        value: &SecretString,
    ) -> Result<(), StoreError> {
        self.0
            .borrow_mut()
            .insert(format!("{namespace:?}/{key}"), value.clone());
        Ok(())
    }

    fn delete(&self, namespace: Namespace, key: &str) -> Result<(), StoreError> {
        self.0.borrow_mut().remove(&format!("{namespace:?}/{key}"));
        Ok(())
    }
}

fn inputs(root: PathBuf) -> ManifestInput {
    let repository = root.join(".git");
    fs::create_dir(&repository).expect("fixture repository directory");
    fs::write(root.join("script.sh"), "exit 0\n").expect("script");
    fs::write(root.join("fixture.lock"), "fixture resolved dependency\n").expect("dependency");
    let executable = root.join("fixture-worker");
    fs::write(&executable, "fixture executable bytes").expect("write executable fixture");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).expect("fixture mode");
    }
    ManifestInput {
        repository,
        worktree: root,
        working_directory: ".".into(),
        principal: "fixture".into(),
        task: "commit-msg".into(),
        policy_digest: "8".repeat(64),
        executable,
        arguments: vec!["check".into()],
        environment_names: vec!["ARLOTT_TEST_TOKEN".into()],
        scripts: vec!["script.sh".into()],
        dependencies: vec!["fixture.lock".into()],
        capabilities: vec![Capability::NativeProcess, Capability::ReadWorktree],
    }
}

#[test]
fn external_grants_require_exact_content_scope_expiry_and_reviewed_digest() {
    let temp = tempfile::tempdir().expect("disposable worktree");
    let mut input = inputs(temp.path().into());
    let store = FixtureStore::default();
    let redactor = Redactor::default();
    let observed = capture(&input, &redactor).expect("inspect original");
    let digest = observed.digest();
    assert!(matches!(
        authorize(&store, &input, &redactor, 10),
        Err(SecurityError::MissingGrant)
    ));
    assert!(matches!(
        grant(&store, &input, &redactor, digest, 20, 10, || true),
        Err(SecurityError::Cancelled)
    ));
    assert!(store.0.borrow().is_empty());
    assert!(matches!(
        grant(&store, &input, &redactor, &"0".repeat(64), 20, 10, || false),
        Err(SecurityError::DigestMismatch)
    ));
    grant(&store, &input, &redactor, digest, 20, 10, || false).expect("approve original digest");
    assert_eq!(
        authorize(&store, &input, &redactor, 10)
            .expect("authorize unchanged")
            .digest(),
        digest
    );

    fs::write(temp.path().join("script.sh"), "echo changed\n").expect("change script");
    assert!(matches!(
        authorize(&store, &input, &redactor, 10),
        Err(SecurityError::DigestMismatch)
    ));
    fs::write(temp.path().join("script.sh"), "exit 0\n").expect("restore script");
    fs::write(temp.path().join("fixture.lock"), "new dependency bytes\n")
        .expect("change dependency");
    assert!(matches!(
        authorize(&store, &input, &redactor, 10),
        Err(SecurityError::DigestMismatch)
    ));
    fs::write(
        temp.path().join("fixture.lock"),
        "fixture resolved dependency\n",
    )
    .expect("restore dependency");
    input.capabilities.push(Capability::Network);
    assert!(matches!(
        authorize(&store, &input, &redactor, 10),
        Err(SecurityError::DigestMismatch)
    ));
    input.capabilities.pop();
    input.principal = "different".into();
    assert!(matches!(
        authorize(&store, &input, &redactor, 10),
        Err(SecurityError::MissingGrant)
    ));
    input.principal = "fixture".into();
    assert!(matches!(
        authorize(&store, &input, &redactor, 20),
        Err(SecurityError::ExpiredGrant)
    ));
    revoke(&store, &input.repository, &input.principal, &input.task).expect("external revocation");
    assert!(matches!(
        authorize(&store, &input, &redactor, 10),
        Err(SecurityError::MissingGrant)
    ));
}

#[cfg(unix)]
#[test]
fn changed_script_cannot_reach_a_reviewed_execution_call() {
    let temp = tempfile::tempdir().expect("disposable worktree");
    let mut input = inputs(temp.path().into());
    input.executable = "/bin/sh".into();
    input.arguments = vec!["script.sh".into()];
    let store = FixtureStore::default();
    let redact = Redactor::default();
    let checked = capture(&input, &redact).expect("capture before grant");
    grant(&store, &input, &redact, checked.digest(), 20, 10, || false)
        .expect("grant original script");

    let run_fixture = || {
        authorize(&store, &input, &redact, 10)?;
        let status = std::process::Command::new(&input.executable)
            .current_dir(&input.worktree)
            .args(&input.arguments)
            .status()
            .expect("run harmless fixture");
        assert!(status.success());
        Ok::<_, SecurityError>(())
    };
    run_fixture().expect("run unchanged fixture");
    fs::write(temp.path().join("script.sh"), "touch sentinel\n").expect("change script contents");
    assert!(matches!(run_fixture(), Err(SecurityError::DigestMismatch)));
    assert!(!temp.path().join("sentinel").exists());
}

#[cfg(unix)]
#[test]
fn retargeted_symlinks_and_replaced_repository_identity_invalidate_review() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().expect("disposable worktree");
    let mut input = inputs(temp.path().into());
    fs::write(temp.path().join("other.sh"), "exit 0\n").expect("same bytes elsewhere");
    symlink("script.sh", temp.path().join("runner.sh")).expect("initial link");
    input.scripts = vec!["runner.sh".into()];
    let store = FixtureStore::default();
    let redact = Redactor::default();
    let original = capture(&input, &redact).expect("review symlink");
    grant(&store, &input, &redact, original.digest(), 20, 10, || false).expect("grant symlink");
    fs::remove_file(temp.path().join("runner.sh")).expect("remove fixture link");
    symlink("other.sh", temp.path().join("runner.sh")).expect("retarget link");
    assert!(matches!(
        authorize(&store, &input, &redact, 10),
        Err(SecurityError::DigestMismatch)
    ));
    fs::remove_file(temp.path().join("runner.sh")).expect("remove fixture link");
    symlink("../outside.sh", temp.path().join("runner.sh")).expect("outside fixture link");
    assert!(capture(&input, &redact).is_err());
    fs::remove_file(temp.path().join("runner.sh")).expect("remove fixture link");
    symlink("script.sh", temp.path().join("runner.sh")).expect("restore link");
    fs::rename(&input.repository, temp.path().join("previous-repository"))
        .expect("move previous repository");
    fs::create_dir(&input.repository).expect("replace repository at same path");
    assert!(matches!(
        authorize(&store, &input, &redact, 10),
        Err(SecurityError::MissingGrant)
    ));
}

#[test]
fn environment_credentials_are_destination_bound_and_absent_from_output_and_grants() {
    let store = FixtureStore::default();
    let endpoint = CredentialBinding::create(
        "https://example.invalid/api",
        "fixture",
        "operator",
        "read-review",
    )
    .expect("credential destination");
    let env =
        EnvCredential::create("ARLOTT_TEST_TOKEN", &endpoint).expect("named environment source");
    let rotated = CredentialBinding::create(
        "https://example.invalid/new-api",
        "fixture",
        "operator",
        "read-review",
    )
    .expect("new path");
    let canary = "canary/arlott-unique";
    let secret = resolve_credential(&store, &endpoint, Some(&env), |_| {
        Some(SecretString::from(canary))
    })
    .expect("bound environment credential");
    assert_eq!(secret.expose_secret(), canary);
    assert!(!format!("{secret:?}").contains(canary));
    assert!(matches!(
        resolve_credential(&store, &rotated, Some(&env), |_| panic!(
            "unbound credential request must not read environment"
        )),
        Err(SecurityError::InvalidCredential)
    ));
    assert!(store.0.borrow().is_empty());
    assert!(
        CredentialBinding::create(
            "https://user:password@example.invalid/",
            "fixture",
            "operator",
            "read"
        )
        .is_err()
    );

    let redact = Redactor::new([secret]);
    let text = redact.text(&format!("Authorization: Bearer {canary}\nhttps://user:pass@example.invalid/?token=raw-value\ncanary%2Farlott-unique"));
    for denied in [canary, "user:pass", "raw-value", "canary%2Farlott-unique"] {
        assert!(!text.contains(denied), "token was redacted");
    }
    let temp = tempfile::tempdir().expect("disposable worktree");
    let mut input = inputs(temp.path().into());
    input.arguments.push(canary.into());
    assert!(matches!(
        capture(&input, &redact),
        Err(SecurityError::InvalidManifest)
    ));
    input.arguments.pop();
    let observed = capture(&input, &redact).expect("inspect safe arguments");
    assert!(!observed.presentation().to_string().contains(canary));
    grant(&store, &input, &redact, observed.digest(), 20, 10, || false)
        .expect("store digest and expiry");
    assert!(
        store
            .0
            .borrow()
            .values()
            .all(|entry| !entry.expose_secret().contains(canary))
    );
}

use arlott_application::worktree::{
    NewRepositoryRecord, NewWorktreeRecord, RegistryError, WorktreeRegistry,
};
use arlott_storage::{Storage, StorageError};

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
const NEXT: &str = "89abcdef0123456789abcdef0123456789abcdef";

fn repository(clone_id: &str, common_directory: &str) -> NewRepositoryRecord {
    NewRepositoryRecord {
        clone_id: clone_id.to_owned(),
        remote_identity: "example.invalid/owner/repo".to_owned(),
        common_directory: common_directory.to_owned(),
        created_at: 100,
    }
}

fn worktree(worktree_id: &str, clone_id: &str, local_path: &str) -> NewWorktreeRecord {
    NewWorktreeRecord {
        worktree_id: worktree_id.to_owned(),
        clone_id: clone_id.to_owned(),
        local_path: local_path.to_owned(),
        last_head: Some(HEAD.to_owned()),
        observed_at: 100,
    }
}

#[test]
fn registers_repository_and_worktrees_with_identity_checks() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("journal.sqlite3");
    let mut storage = Storage::open(&path).expect("storage");
    let registry: &mut dyn WorktreeRegistry = &mut storage;

    let registered = registry
        .register_repository(&repository("clone-1", "/repos/one/.git"))
        .expect("register repository");
    assert_eq!(registered.clone_id, "clone-1");
    assert_eq!(
        registry
            .repository("clone-1")
            .expect("query repository")
            .expect("repository exists"),
        registered
    );
    assert_eq!(
        registry
            .repository_by_common_dir("/repos/one/.git")
            .expect("query common dir")
            .expect("repository exists"),
        registered
    );
    assert!(
        registry
            .repository("missing")
            .expect("query missing repository")
            .is_none()
    );

    assert_eq!(
        registry
            .register_repository(&repository("clone-1", "/repos/one/.git"))
            .expect("idempotent registration"),
        registered
    );
    let mut changed = repository("clone-1", "/repos/one/.git");
    changed.remote_identity = "example.invalid/other/repo".to_owned();
    assert_eq!(
        registry.register_repository(&changed).unwrap_err(),
        RegistryError::IdentityMismatch {
            clone_id: "clone-1".to_owned()
        }
    );
    assert_eq!(
        registry
            .register_repository(&repository("clone-2", "/repos/one/.git"))
            .unwrap_err(),
        RegistryError::PathOccupied {
            local_path: "/repos/one/.git".to_owned()
        }
    );
    assert_eq!(
        registry
            .register_repository(&repository("", "/repos/empty/.git"))
            .unwrap_err(),
        RegistryError::InvalidInput("clone_id")
    );

    let first = registry
        .register_worktree(&worktree("worktree-1", "clone-1", "/work/feature"))
        .expect("register worktree");
    assert_eq!(first.last_head.as_deref(), Some(HEAD));
    assert_eq!(
        registry
            .register_worktree(&worktree("worktree-1", "clone-1", "/work/feature"))
            .expect("idempotent worktree registration"),
        first
    );
    assert_eq!(
        registry
            .register_worktree(&worktree("worktree-1", "clone-1", "/work/other"))
            .unwrap_err(),
        RegistryError::Exists {
            entity: "worktree",
            id: "worktree-1".to_owned()
        }
    );
    assert_eq!(
        registry
            .register_worktree(&worktree("worktree-2", "clone-1", "/work/feature"))
            .unwrap_err(),
        RegistryError::PathOccupied {
            local_path: "/work/feature".to_owned()
        }
    );
    assert_eq!(
        registry
            .register_worktree(&worktree("worktree-3", "missing", "/work/missing"))
            .unwrap_err(),
        RegistryError::NotFound {
            entity: "repository",
            id: "missing".to_owned()
        }
    );
    let mut invalid_head = worktree("worktree-4", "clone-1", "/work/bad-head");
    invalid_head.last_head = Some("not-an-object".to_owned());
    assert_eq!(
        registry.register_worktree(&invalid_head).unwrap_err(),
        RegistryError::InvalidInput("last_head")
    );

    registry
        .register_repository(&repository("clone-2", "/repos/two/.git"))
        .expect("second repository");
    registry
        .register_worktree(&worktree("worktree-2", "clone-2", "/work/other"))
        .expect("second worktree");
    assert_eq!(
        registry
            .worktrees("clone-1")
            .expect("clone worktrees")
            .iter()
            .map(|record| record.worktree_id.as_str())
            .collect::<Vec<_>>(),
        ["worktree-1"]
    );
    assert_eq!(
        registry
            .worktrees("clone-2")
            .expect("second clone worktrees")
            .iter()
            .map(|record| record.worktree_id.as_str())
            .collect::<Vec<_>>(),
        ["worktree-2"]
    );
}

#[test]
fn compare_and_swap_head_updates_and_persists_after_reopen() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("journal.sqlite3");
    {
        let mut storage = Storage::open(&path).expect("storage");
        let registry: &mut dyn WorktreeRegistry = &mut storage;
        registry
            .register_repository(&repository("clone-1", "/repos/one/.git"))
            .expect("register repository");
        registry
            .register_worktree(&worktree("worktree-1", "clone-1", "/work/feature"))
            .expect("register worktree");

        assert_eq!(
            registry
                .update_worktree_head("worktree-1", Some(NEXT), Some(NEXT), 200)
                .unwrap_err(),
            RegistryError::WorktreeChanged {
                worktree_id: "worktree-1".to_owned()
            }
        );
        let updated = registry
            .update_worktree_head("worktree-1", Some(HEAD), Some(NEXT), 200)
            .expect("compare-and-swap head");
        assert_eq!(updated.last_head.as_deref(), Some(NEXT));
        assert_eq!(updated.observed_at, 200);
        assert_eq!(
            registry
                .update_worktree_head("worktree-1", Some(HEAD), Some(HEAD), 300)
                .unwrap_err(),
            RegistryError::WorktreeChanged {
                worktree_id: "worktree-1".to_owned()
            }
        );
        assert_eq!(
            registry
                .update_worktree_head("missing", None, None, 300)
                .unwrap_err(),
            RegistryError::NotFound {
                entity: "worktree",
                id: "missing".to_owned()
            }
        );
        assert_eq!(
            registry
                .update_worktree_head("worktree-1", Some(NEXT), Some("bad"), 300)
                .unwrap_err(),
            RegistryError::InvalidInput("last_head")
        );
    }

    let mut storage = Storage::open(&path).expect("reopen storage");
    let registry: &mut dyn WorktreeRegistry = &mut storage;
    let persisted = registry
        .worktree("worktree-1")
        .expect("query worktree")
        .expect("persisted worktree");
    assert_eq!(persisted.last_head.as_deref(), Some(NEXT));
    assert_eq!(persisted.observed_at, 200);
    registry
        .remove_worktree("worktree-1")
        .expect("remove worktree record");
    assert!(
        registry
            .worktree("worktree-1")
            .expect("query removed worktree")
            .is_none()
    );
    assert_eq!(
        registry.remove_worktree("worktree-1").unwrap_err(),
        RegistryError::NotFound {
            entity: "worktree",
            id: "worktree-1".to_owned()
        }
    );

    let mut inherent = Storage::open_in_memory().expect("in-memory storage");
    assert!(matches!(
        inherent.register_worktree(&worktree("worktree-2", "missing", "/work/x")),
        Err(StorageError::RegistryMissing {
            entity: "repository",
            ..
        })
    ));
}

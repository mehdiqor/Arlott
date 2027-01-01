use crate::{
    commit,
    output::{Diagnostic, Report},
    release::EditOptions,
};
use arlott_application::{
    execution::{
        self, Approval, Cancellation, EffectError, ExecutionError, ExecutionOutcome, ExecutionPlan,
        PlanConsent, RunOptions, StepStatus,
    },
    git::Head,
    monorepo::FileChange,
    release::TagSnapshot,
};
use arlott_domain::{execution::ExecutionMode, operation::OperationState, release::Scheme};
use arlott_git::{
    CancellationToken, Git, GitError, ProcessError,
    manifest_effect::{ManifestEffects, ManifestWrite, digest as content_digest},
};
use arlott_manifests::{
    Format,
    edit::{Change, apply as apply_edit},
};
use arlott_storage::Storage;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

struct PlannedFile {
    project: String,
    path: String,
    format: Format,
    before: Vec<u8>,
    after: Vec<u8>,
    before_hash: String,
    after_hash: String,
    changes: Vec<Change>,
    diff: String,
    dependency_edit: bool,
}

struct Built {
    plan: Option<ExecutionPlan>,
    files: Vec<PlannedFile>,
    data: Value,
    tags_digest: String,
    blocked: Vec<String>,
    worktree: PathBuf,
    common: PathBuf,
}

struct LockEntry {
    required: bool,
    manifests: BTreeSet<String>,
}

struct SavedFile {
    step_id: String,
    project: String,
    path: String,
    changes: Vec<Change>,
}

struct Saved {
    plan: ExecutionPlan,
    tags_digest: String,
    data: Value,
    files: Vec<SavedFile>,
}

pub(super) async fn run(
    options: EditOptions,
    cwd: &Path,
    git: &Git,
    cancel: &CancellationToken,
) -> Report {
    let result = async {
        if let Some(approval) = options.approve.as_deref()
            && let Some(saved) = load_saved(approval)?
        {
            return apply_saved(&options, &saved, cwd, git, cancel).await;
        }
        let attempt = crate::workflow::worktree::approval_attempt(options.approve.as_deref())?;
        let built = build_plan(&options, cwd, git, cancel, attempt.as_deref()).await?;
        let Some(plan) = built.plan.as_ref() else {
            if options.approve.is_some() {
                return Err(Diagnostic::release_edit_issue(
                    "release.edit_empty",
                    "There are no manifest edits to apply.",
                    None,
                ));
            }
            return Ok(built.data);
        };
        if options.approve.is_none() {
            return Ok(built.data);
        }
        if options.approve.as_deref() != Some(plan.binding_digest.as_str()) {
            return Err(plan_changed());
        }
        if !built.blocked.is_empty() {
            return Err(Diagnostic::release_lockfile_blocked(json!({
                "lockfiles": built.blocked,
                "edits": built.files.iter().map(|file| file.path.clone()).collect::<Vec<_>>(),
            })));
        }
        let saved = Saved {
            plan: plan.clone(),
            tags_digest: built.tags_digest,
            data: built.data.clone(),
            files: saved_files_from_planned(&built.files, plan)?,
        };
        let writes = writes_from_planned(&built.files, plan, &built.worktree)?;
        let approval = options.approve.clone().ok_or_else(plan_changed)?;
        run_transaction(&saved, writes, &built.common, approval, cancel).await?;
        let paths: Vec<String> = built.files.iter().map(|file| file.path.clone()).collect();
        Ok(finish_data(built.data, &paths))
    }
    .await;
    match result {
        Ok(data) => Report::Release {
            command: "release edit",
            data,
        },
        Err(error) => Report::error(Some("release edit"), error),
    }
}

async fn build_plan(
    raw: &EditOptions,
    cwd: &Path,
    git: &Git,
    cancel: &CancellationToken,
    attempt: Option<&str>,
) -> Result<Built, Diagnostic> {
    let resolved = commit::policy(&raw.settings, cwd, git, cancel).await?;
    let config = resolved.config.as_ref().ok_or_else(|| {
        Diagnostic::invocation(
            "Select a repository configuration or pass --config PATH for manifest edits.".into(),
        )
    })?;
    let policy = config
        .release_policy()
        .map_err(|error| Diagnostic::config(&error))?;
    if policy.scheme != Scheme::Semver {
        return Err(Diagnostic::invocation(
            "Use a stable semantic release policy for monorepo manifest edits.".into(),
        ));
    }
    let specification = config
        .monorepo()
        .map_err(|error| Diagnostic::config(&error))?
        .ok_or_else(|| {
            Diagnostic::invocation("Configure a monorepo before editing manifests.".into())
        })?;
    let snapshot = git
        .inspect(cwd, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    let worktree = snapshot
        .location
        .worktree
        .as_deref()
        .ok_or_else(|| Diagnostic::invocation("Run release edit inside a working tree.".into()))
        .and_then(|worktree| {
            fs::canonicalize(worktree).map_err(|_| {
                Diagnostic::invocation("The selected working tree is unavailable.".into())
            })
        })?;
    let worktree_text = worktree
        .to_str()
        .ok_or_else(|| Diagnostic::invocation("Use a UTF-8 working tree path.".into()))?
        .to_owned();
    let common = fs::canonicalize(&snapshot.location.common_dir)
        .map_err(|_| Diagnostic::invocation("The selected repository is unavailable.".into()))?;
    let repository = common
        .to_str()
        .ok_or_else(|| Diagnostic::invocation("Use a UTF-8 repository path.".into()))?
        .to_owned();
    let tags = git
        .release_tags(&snapshot.location, &raw.head, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    let current = match &snapshot.head {
        Head::Branch { commit, .. } | Head::Detached { commit } => Some(commit.as_str()),
        Head::Unborn { .. } => None,
    };
    if current != Some(tags.head.as_str()) {
        return Err(Diagnostic::release_edit_issue(
            "release.edit_head",
            "Check out the revision selected by --head before editing manifests.",
            Some(json!({
                "head": tags.head.as_str(),
                "current": current,
                "path": snapshot.location.worktree.as_deref().map(|path| path.to_string_lossy().into_owned()),
            })),
        ));
    }
    let tags_digest = tag_digest(&tags);
    let plan_data = crate::monorepo::plan(
        crate::monorepo::Request {
            specification,
            policy: &policy,
            messages: &resolved.policy,
            selected: &raw.project,
            digest: Some(config.digest.as_str()),
            tags: &tags,
            location: &snapshot.location,
        },
        git,
        cancel,
    )
    .await?;
    let specs = config
        .monorepo()
        .map_err(|error| Diagnostic::config(&error))?
        .ok_or_else(|| {
            Diagnostic::invocation("Configure a monorepo before editing manifests.".into())
        })?;
    let projects_array = plan_data
        .get("projects")
        .and_then(Value::as_array)
        .ok_or_else(plan_incomplete)?;
    let dependency_array = plan_data
        .get("dependencyUpdates")
        .and_then(Value::as_array)
        .ok_or_else(plan_incomplete)?;
    let mut project_by_path = BTreeMap::<String, String>::new();
    let mut changes_by_path = BTreeMap::<String, BTreeMap<String, Change>>::new();
    for entry in projects_array {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(plan_incomplete)?;
        let spec = specs
            .projects
            .iter()
            .find(|spec| spec.name == name)
            .ok_or_else(plan_incomplete)?;
        let current = entry
            .get("current")
            .and_then(Value::as_str)
            .ok_or_else(plan_incomplete)?;
        let proposed = entry
            .get("proposed")
            .and_then(Value::as_str)
            .ok_or_else(plan_incomplete)?;
        if current == proposed {
            continue;
        }
        let path = spec.manifest_path();
        register_path(&mut project_by_path, &mut changes_by_path, &path, name)?;
        insert_change(&mut changes_by_path, &path, "version", current, proposed)?;
    }
    for entry in dependency_array {
        let project = entry
            .get("project")
            .and_then(Value::as_str)
            .ok_or_else(plan_incomplete)?;
        let dependency = entry
            .get("dependency")
            .and_then(Value::as_str)
            .ok_or_else(plan_incomplete)?;
        let manifest = entry
            .get("manifest")
            .and_then(Value::as_str)
            .ok_or_else(plan_incomplete)?;
        let previous = entry
            .get("previous")
            .and_then(Value::as_str)
            .ok_or_else(plan_incomplete)?;
        let Some(replacement) = entry.get("proposed").and_then(Value::as_str) else {
            return Err(Diagnostic::release_edit_issue(
                "monorepo.edit_unsupported",
                "The dependency constraint has no unambiguous minimal replacement.",
                Some(json!({
                    "project": project,
                    "dependency": dependency,
                    "manifest": manifest,
                    "previous": previous,
                    "requiredVersion": entry.get("requiredVersion").cloned().unwrap_or(Value::Null),
                })),
            ));
        };
        let spec = specs
            .projects
            .iter()
            .find(|spec| spec.name == project)
            .ok_or_else(plan_incomplete)?;
        let (path, location) = manifest.rsplit_once('#').ok_or_else(|| {
            edit_invalid(
                "The dependency location is malformed.",
                json!({"project": project, "manifest": manifest}),
            )
        })?;
        if path != spec.manifest_path() {
            return Err(edit_invalid(
                "The dependency location does not match the project manifest.",
                json!({"project": project, "manifest": manifest}),
            ));
        }
        register_path(&mut project_by_path, &mut changes_by_path, path, project)?;
        insert_change(&mut changes_by_path, path, location, previous, replacement)?;
    }
    if changes_by_path.is_empty() {
        let data = json!({
            "preview": raw.approve.is_none(),
            "head": tags.head.as_str(),
            "policyDigest": config.digest.clone(),
            "strategy": plan_data.get("strategy").cloned().unwrap_or(Value::Null),
            "projects": plan_data.get("projects").cloned().unwrap_or(Value::Null),
            "dependencyUpdates": plan_data.get("dependencyUpdates").cloned().unwrap_or(Value::Null),
            "unmatchedPaths": plan_data.get("unmatchedPaths").cloned().unwrap_or(Value::Null),
            "changelog": plan_data.get("changelog").cloned().unwrap_or(Value::Null),
            "releaseRequired": false,
            "edits": [],
            "lockfiles": [],
            "blockers": [],
            "canApply": false,
            "operationId": Value::Null,
            "bindingDigest": Value::Null,
            "applied": [],
        });
        return Ok(Built {
            plan: None,
            files: Vec::new(),
            data,
            tags_digest,
            blocked: Vec::new(),
            worktree,
            common,
        });
    }
    let mut files = Vec::with_capacity(changes_by_path.len());
    for (path, changes) in changes_by_path {
        let project = project_by_path
            .get(&path)
            .cloned()
            .ok_or_else(plan_incomplete)?;
        let spec = specs
            .projects
            .iter()
            .find(|spec| spec.name == project)
            .ok_or_else(plan_incomplete)?;
        let changes: Vec<Change> = changes.into_values().collect();
        let before = git
            .release_blob(&snapshot.location, &tags.head, &path, cancel)
            .await
            .map_err(|error| match error {
                GitError::Process(ProcessError::Failed { .. }) => Diagnostic::release_edit_issue(
                    "monorepo.manifest_missing",
                    "The configured version file is unavailable at the pinned revision.",
                    Some(json!({"project": project, "path": path})),
                ),
                other => commit::git_diagnostic(other),
            })?;
        let (format, _) = arlott_manifests::read(spec, &before).map_err(|error| {
            edit_invalid(
                &error.to_string(),
                json!({"project": project, "path": path}),
            )
        })?;
        let working = checked_worktree_bytes(&worktree, &path)
            .map_err(|reason| conflict_diag(&project, &path, reason))?;
        if working != before {
            return Err(conflict_diag(&project, &path, "changed"));
        }
        let patch = apply_edit(spec, &before, &changes).map_err(|error| {
            edit_invalid(
                &error.to_string(),
                json!({"project": project, "path": path}),
            )
        })?;
        let before_text = std::str::from_utf8(&before).map_err(|_| {
            edit_invalid(
                "The manifest is not valid UTF-8.",
                json!({"project": project, "path": path}),
            )
        })?;
        let after_text = std::str::from_utf8(&patch.bytes).map_err(|_| {
            edit_invalid(
                "The edited manifest is not valid UTF-8.",
                json!({"project": project, "path": path}),
            )
        })?;
        let diff = arlott_manifests::diff::unified(&path, before_text, after_text);
        let before_hash = content_digest(&before);
        let after_hash = content_digest(&patch.bytes);
        let dependency_edit = patch
            .changes
            .iter()
            .any(|change| change.location != "version");
        files.push(PlannedFile {
            project,
            path,
            format,
            before,
            after: patch.bytes,
            before_hash,
            after_hash,
            changes: patch.changes,
            diff,
            dependency_edit,
        });
    }
    let mut lock_map = BTreeMap::<String, LockEntry>::new();
    for file in &files {
        for candidate in arlott_manifests::lockfile_paths(file.format, &file.path) {
            if lockfile_exists(&worktree, &candidate) {
                let entry = lock_map.entry(candidate).or_insert_with(|| LockEntry {
                    required: false,
                    manifests: BTreeSet::new(),
                });
                entry.required |= file.dependency_edit;
                entry.manifests.insert(file.path.clone());
            }
        }
    }
    let mut lockfiles = Vec::with_capacity(lock_map.len());
    let mut blocked = Vec::new();
    let mut blockers = Vec::new();
    for (path, entry) in &lock_map {
        let status = if entry.required {
            blocked.push(path.clone());
            blockers.push(json!({
                "kind": "lockfile",
                "path": path,
                "reason": "content-trust-unavailable",
            }));
            "blocked"
        } else {
            "unchanged"
        };
        lockfiles.push(json!({
            "path": path,
            "manifests": entry.manifests.clone(),
            "required": entry.required,
            "status": status,
            "reason": entry.required.then_some("content-trust-unavailable"),
        }));
    }
    let file_changes: Vec<FileChange> = files
        .iter()
        .map(|file| FileChange {
            path: file.path.clone(),
            before_hash: file.before_hash.clone(),
            after_hash: file.after_hash.clone(),
        })
        .collect();
    let plan = arlott_application::monorepo::edit_plan(
        &repository,
        &config.digest,
        tags.head.as_str(),
        &worktree_text,
        &file_changes,
        attempt,
    )
    .map_err(Diagnostic::workflow_execution)?;
    let edits: Vec<Value> = files
        .iter()
        .map(|file| {
            json!({
                "path": file.path.clone(),
                "format": file.format.name(),
                "beforeHash": file.before_hash.clone(),
                "afterHash": file.after_hash.clone(),
                "changes": file.changes.iter().map(|change| json!({
                    "location": change.location.clone(),
                    "previous": change.previous.clone(),
                    "replacement": change.replacement.clone(),
                })).collect::<Vec<_>>(),
                "diff": file.diff.clone(),
            })
        })
        .collect();
    let data = json!({
        "preview": raw.approve.is_none(),
        "head": tags.head.as_str(),
        "policyDigest": config.digest.clone(),
        "strategy": plan_data.get("strategy").cloned().unwrap_or(Value::Null),
        "projects": plan_data.get("projects").cloned().unwrap_or(Value::Null),
        "dependencyUpdates": plan_data.get("dependencyUpdates").cloned().unwrap_or(Value::Null),
        "unmatchedPaths": plan_data.get("unmatchedPaths").cloned().unwrap_or(Value::Null),
        "changelog": plan_data.get("changelog").cloned().unwrap_or(Value::Null),
        "releaseRequired": true,
        "edits": edits,
        "lockfiles": lockfiles,
        "blockers": blockers,
        "canApply": blocked.is_empty(),
        "operationId": plan.operation_id.clone(),
        "bindingDigest": plan.binding_digest.clone(),
        "applied": [],
    });
    Ok(Built {
        plan: Some(plan),
        files,
        data,
        tags_digest,
        blocked,
        worktree,
        common,
    })
}

async fn apply_saved(
    options: &EditOptions,
    saved: &Saved,
    cwd: &Path,
    git: &Git,
    cancel: &CancellationToken,
) -> Result<Value, Diagnostic> {
    let resolved = commit::policy(&options.settings, cwd, git, cancel).await?;
    let config = resolved.config.as_ref().ok_or_else(plan_changed)?;
    if saved.plan.policy_digest != config.digest {
        return Err(plan_changed());
    }
    let snapshot = git
        .inspect(cwd, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    let common = fs::canonicalize(&snapshot.location.common_dir).map_err(|_| plan_changed())?;
    if common.to_str() != Some(saved.plan.repository_id.as_str()) {
        return Err(plan_changed());
    }
    let worktree = snapshot
        .location
        .worktree
        .as_deref()
        .ok_or_else(plan_changed)
        .and_then(|worktree| fs::canonicalize(worktree).map_err(|_| plan_changed()))?;
    if worktree.to_str() != Some(saved.plan.worktree.as_str()) {
        return Err(plan_changed());
    }
    let pinned = saved
        .plan
        .expected_refs
        .get("HEAD")
        .and_then(Option::as_deref)
        .ok_or_else(plan_changed)?;
    let current = match &snapshot.head {
        Head::Branch { commit, .. } | Head::Detached { commit } => Some(commit.as_str()),
        Head::Unborn { .. } => None,
    };
    if current != Some(pinned) {
        return Err(plan_changed());
    }
    let tags = git
        .release_tags(&snapshot.location, pinned, cancel)
        .await
        .map_err(commit::git_diagnostic)?;
    if tag_digest(&tags) != saved.tags_digest {
        return Err(plan_changed());
    }
    let specs = config
        .monorepo()
        .map_err(|error| Diagnostic::config(&error))?
        .ok_or_else(plan_changed)?;
    if operation_completed(&saved.plan.operation_id)? {
        let paths: Vec<String> = saved.files.iter().map(|file| file.path.clone()).collect();
        return Ok(finish_data(saved.data.clone(), &paths));
    }
    let mut writes = Vec::with_capacity(saved.files.len());
    let mut blocked = BTreeSet::new();
    for file in &saved.files {
        let spec = specs
            .projects
            .iter()
            .find(|spec| spec.name == file.project)
            .ok_or_else(plan_changed)?;
        if spec.manifest_path() != file.path {
            return Err(plan_changed());
        }
        let before = git
            .release_blob(&snapshot.location, &tags.head, &file.path, cancel)
            .await
            .map_err(commit::git_diagnostic)?;
        let (format, _) = arlott_manifests::read(spec, &before)
            .map_err(|_| Diagnostic::internal("The saved manifest edit no longer reads."))?;
        if file
            .changes
            .iter()
            .any(|change| change.location != "version")
        {
            for candidate in arlott_manifests::lockfile_paths(format, &file.path) {
                if lockfile_exists(&worktree, &candidate) {
                    blocked.insert(candidate);
                }
            }
        }
        let patch = apply_edit(spec, &before, &file.changes)
            .map_err(|_| Diagnostic::internal("The saved manifest edit no longer validates."))?;
        let before_hash = content_digest(&before);
        let after_hash = content_digest(&patch.bytes);
        let step = saved
            .plan
            .steps
            .iter()
            .find(|step| step.id == file.step_id)
            .ok_or_else(plan_changed)?;
        let guard = |prefix: &str, value: &str| {
            step.guards
                .iter()
                .any(|guard| guard == &format!("{prefix}{value}"))
        };
        if !guard("path:", &file.path)
            || !guard("before:", &before_hash)
            || !guard("after:", &after_hash)
        {
            return Err(plan_changed());
        }
        writes.push(ManifestWrite {
            step_id: file.step_id.clone(),
            path: join_worktree(&worktree, &file.path)?,
            display: file.path.clone(),
            expected_before: before,
            intended_after: patch.bytes,
            expected_hash: before_hash,
            intended_hash: after_hash,
        });
    }
    if !blocked.is_empty() {
        return Err(Diagnostic::release_lockfile_blocked(json!({
            "lockfiles": blocked.into_iter().collect::<Vec<_>>(),
            "edits": saved.files.iter().map(|file| file.path.clone()).collect::<Vec<_>>(),
        })));
    }
    let approval = options.approve.clone().ok_or_else(plan_changed)?;
    run_transaction(saved, writes, &common, approval, cancel).await?;
    let paths: Vec<String> = saved.files.iter().map(|file| file.path.clone()).collect();
    Ok(finish_data(saved.data.clone(), &paths))
}

async fn run_transaction(
    saved: &Saved,
    writes: Vec<ManifestWrite>,
    common: &Path,
    approval: String,
    cancel: &CancellationToken,
) -> Result<(), Diagnostic> {
    let _lock = arlott_git::lock_worktree_mutation(common).map_err(Diagnostic::worktree)?;
    let mut store = crate::workflow::worktree::open_state()?;
    let encoded =
        serde_json::to_string(&saved_to_json(saved)).map_err(|_| Diagnostic::workflow_state())?;
    if store
        .operation_plan(&saved.plan.operation_id)
        .map_err(|_| Diagnostic::workflow_state())?
        .is_none()
    {
        store
            .save_operation_plan(&saved.plan.operation_id, &encoded)
            .map_err(|_| Diagnostic::workflow_state())?;
    }
    if let Some(operation) = store
        .operation(&saved.plan.operation_id)
        .map_err(|_| Diagnostic::workflow_state())?
    {
        match operation.state {
            OperationState::Completed
            | OperationState::Created
            | OperationState::Validating
            | OperationState::Running
            | OperationState::WaitingForApproval => {}
            _ => return Err(Diagnostic::release_edit_retry()),
        }
    }
    let now = crate::workflow::worktree::timestamp()?;
    let applied: Vec<String> = store
        .steps(&saved.plan.operation_id)
        .map_err(|_| Diagnostic::workflow_state())?
        .into_iter()
        .filter(|record| record.status == StepStatus::Applied)
        .map(|record| record.step_id)
        .collect();
    let (mut effects, handles) = ManifestEffects::new(writes, cancel.clone());
    effects.seed_applied(applied);
    let plan = saved.plan.clone();
    let outcome = {
        let cancel = cancel.clone();
        tokio::task::spawn_blocking(move || {
            let approval = Some(Approval::Plan(PlanConsent {
                binding_digest: approval,
            }));
            let options = RunOptions {
                mode: ExecutionMode::Safe,
                owner: plan.repository_id.clone(),
                now,
                lease_expires_at: now.saturating_add(120),
                approval,
            };
            execution::execute(
                &mut store,
                &mut effects,
                &plan,
                &options,
                &RunCancellation(&cancel),
            )
        })
        .await
        .map_err(|_| Diagnostic::workflow_state())?
    };
    match outcome {
        Ok(ExecutionOutcome::Completed { .. }) => Ok(()),
        Ok(ExecutionOutcome::Cancelled { .. }) => {
            let rolled = handles.rollback();
            Err(Diagnostic::release_edit_execution(
                ExecutionError::Effect {
                    step_id: "cancelled".into(),
                    error: EffectError::Cancelled,
                },
                rolled.restored,
                rolled.preserved,
            ))
        }
        Ok(ExecutionOutcome::NeedsApproval { .. }) => {
            let rolled = handles.rollback();
            Err(Diagnostic::release_edit_execution(
                ExecutionError::MissingAuthorization,
                rolled.restored,
                rolled.preserved,
            ))
        }
        Err(error) => {
            let rolled = handles.rollback();
            Err(Diagnostic::release_edit_execution(
                error,
                rolled.restored,
                rolled.preserved,
            ))
        }
    }
}

struct RunCancellation<'a>(&'a CancellationToken);

impl Cancellation for RunCancellation<'_> {
    fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }
}

fn operation_completed(operation_id: &str) -> Result<bool, Diagnostic> {
    let path = crate::workflow::worktree::state_path()?;
    if !path.is_file() {
        return Ok(false);
    }
    let store = Storage::open_read_only(&path).map_err(|_| Diagnostic::workflow_state())?;
    Ok(store
        .operation(operation_id)
        .map_err(|_| Diagnostic::workflow_state())?
        .is_some_and(|operation| operation.state == OperationState::Completed))
}

fn load_saved(approval: &str) -> Result<Option<Saved>, Diagnostic> {
    let Some((_, operation_id)) = approval.split_once('.') else {
        return Ok(None);
    };
    if operation_id.is_empty() {
        return Ok(None);
    }
    let path = crate::workflow::worktree::state_path()?;
    if !path.is_file() {
        return Ok(None);
    }
    let store = Storage::open_read_only(&path).map_err(|_| Diagnostic::workflow_state())?;
    let Some(encoded) = store
        .operation_plan(operation_id)
        .map_err(|_| Diagnostic::workflow_state())?
    else {
        return Ok(None);
    };
    let value: Value = serde_json::from_str(&encoded).map_err(|_| Diagnostic::workflow_state())?;
    parse_saved(value, approval, operation_id).map(Some)
}

fn parse_saved(value: Value, approval: &str, operation_id: &str) -> Result<Saved, Diagnostic> {
    if value.get("kind").and_then(Value::as_str) != Some("release.edit") {
        return Err(plan_changed());
    }
    let plan_value = value.get("plan").cloned().ok_or_else(plan_changed)?;
    let plan: ExecutionPlan = serde_json::from_value(plan_value).map_err(|_| plan_changed())?;
    if plan.operation_id != operation_id
        || plan.binding_digest != approval
        || plan.action != "release.edit"
    {
        return Err(plan_changed());
    }
    let tags_digest = value
        .get("tagsDigest")
        .and_then(Value::as_str)
        .ok_or_else(plan_changed)?
        .to_owned();
    let data = value
        .get("data")
        .cloned()
        .filter(Value::is_object)
        .ok_or_else(plan_changed)?;
    let files_value = value
        .get("files")
        .and_then(Value::as_array)
        .ok_or_else(plan_changed)?;
    if files_value.is_empty() || files_value.len() != plan.steps.len() {
        return Err(plan_changed());
    }
    let mut files = Vec::with_capacity(files_value.len());
    for item in files_value {
        let step_id = item
            .get("step")
            .and_then(Value::as_str)
            .ok_or_else(plan_changed)?
            .to_owned();
        let project = item
            .get("project")
            .and_then(Value::as_str)
            .ok_or_else(plan_changed)?
            .to_owned();
        let path = item
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(plan_changed)?
            .to_owned();
        let changes_value = item
            .get("changes")
            .and_then(Value::as_array)
            .ok_or_else(plan_changed)?;
        if changes_value.is_empty() {
            return Err(plan_changed());
        }
        let mut changes = Vec::with_capacity(changes_value.len());
        for change in changes_value {
            let location = change
                .get("location")
                .and_then(Value::as_str)
                .ok_or_else(plan_changed)?
                .to_owned();
            let previous = change
                .get("previous")
                .and_then(Value::as_str)
                .ok_or_else(plan_changed)?
                .to_owned();
            let replacement = change
                .get("replacement")
                .and_then(Value::as_str)
                .ok_or_else(plan_changed)?
                .to_owned();
            changes.push(Change {
                location,
                previous,
                replacement,
            });
        }
        files.push(SavedFile {
            step_id,
            project,
            path,
            changes,
        });
    }
    Ok(Saved {
        plan,
        tags_digest,
        data,
        files,
    })
}

fn saved_to_json(saved: &Saved) -> Value {
    json!({
        "kind": "release.edit",
        "plan": &saved.plan,
        "tagsDigest": saved.tags_digest.clone(),
        "data": saved.data.clone(),
        "files": saved.files.iter().map(|file| json!({
            "step": file.step_id.clone(),
            "project": file.project.clone(),
            "path": file.path.clone(),
            "changes": file.changes.iter().map(|change| json!({
                "location": change.location.clone(),
                "previous": change.previous.clone(),
                "replacement": change.replacement.clone(),
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

fn saved_files_from_planned(
    files: &[PlannedFile],
    plan: &ExecutionPlan,
) -> Result<Vec<SavedFile>, Diagnostic> {
    files
        .iter()
        .map(|file| {
            let step = step_for_path(plan, &file.path).ok_or_else(|| {
                Diagnostic::internal("The manifest edit plan has no matching step.")
            })?;
            Ok(SavedFile {
                step_id: step.id.clone(),
                project: file.project.clone(),
                path: file.path.clone(),
                changes: file.changes.clone(),
            })
        })
        .collect()
}

fn writes_from_planned(
    files: &[PlannedFile],
    plan: &ExecutionPlan,
    worktree: &Path,
) -> Result<Vec<ManifestWrite>, Diagnostic> {
    files
        .iter()
        .map(|file| {
            let step = step_for_path(plan, &file.path).ok_or_else(|| {
                Diagnostic::internal("The manifest edit plan has no matching step.")
            })?;
            Ok(ManifestWrite {
                step_id: step.id.clone(),
                path: join_worktree(worktree, &file.path)?,
                display: file.path.clone(),
                expected_before: file.before.clone(),
                intended_after: file.after.clone(),
                expected_hash: file.before_hash.clone(),
                intended_hash: file.after_hash.clone(),
            })
        })
        .collect()
}

fn step_for_path<'a>(
    plan: &'a ExecutionPlan,
    path: &str,
) -> Option<&'a arlott_application::execution::ExecutionStep> {
    let guard = format!("path:{path}");
    plan.steps
        .iter()
        .find(|step| step.guards.iter().any(|value| value == &guard))
}

fn finish_data(mut data: Value, applied: &[String]) -> Value {
    data["preview"] = json!(false);
    data["applied"] = json!(applied);
    data
}

fn tag_digest(tags: &TagSnapshot) -> String {
    let mut entries: Vec<String> = tags
        .reachable
        .iter()
        .map(|tag| {
            format!(
                "{}\0{}\0{}",
                tag.name,
                tag.commit.as_str(),
                tag.annotation
                    .as_ref()
                    .map_or("", |annotation| annotation.as_str())
            )
        })
        .collect();
    entries.sort();
    let mut text = tags.head.as_str().to_owned();
    for entry in entries {
        text.push('\n');
        text.push_str(&entry);
    }
    content_digest(text.as_bytes())
}

fn safe_relative(raw: &str) -> Option<PathBuf> {
    if raw.is_empty() || raw.starts_with('/') || raw.contains(['\0', '\\']) {
        return None;
    }
    let mut path = PathBuf::new();
    for part in raw.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return None;
        }
        path.push(part);
    }
    Some(path)
}

fn relative_path(raw: &str) -> Result<PathBuf, Diagnostic> {
    safe_relative(raw).ok_or_else(|| {
        Diagnostic::release_edit_issue(
            "release.edit_path",
            "Use a relative manifest path within the working tree.",
            Some(json!({ "path": raw })),
        )
    })
}

fn join_worktree(root: &Path, raw: &str) -> Result<PathBuf, Diagnostic> {
    Ok(root.join(relative_path(raw)?))
}

fn checked_worktree_bytes(root: &Path, raw: &str) -> Result<Vec<u8>, &'static str> {
    let relative = safe_relative(raw).ok_or("invalid")?;
    let path = root.join(relative);
    let metadata = fs::symlink_metadata(&path).map_err(|_| "missing")?;
    if !metadata.file_type().is_file() {
        return Err("not-regular");
    }
    let canonical = fs::canonicalize(&path).map_err(|_| "missing")?;
    if !canonical.starts_with(root) {
        return Err("outside");
    }
    fs::read(&canonical).map_err(|_| "unreadable")
}

fn lockfile_exists(root: &Path, raw: &str) -> bool {
    let Some(relative) = safe_relative(raw) else {
        return false;
    };
    fs::symlink_metadata(root.join(relative)).is_ok_and(|metadata| metadata.file_type().is_file())
}

fn register_path(
    projects: &mut BTreeMap<String, String>,
    changes: &mut BTreeMap<String, BTreeMap<String, Change>>,
    path: &str,
    project: &str,
) -> Result<(), Diagnostic> {
    if let Some(existing) = projects.get(path) {
        if existing != project {
            return Err(Diagnostic::release_edit_issue(
                "monorepo.edit_ambiguous",
                "More than one project owns the same manifest file.",
                Some(json!({ "path": path, "projects": [existing, project] })),
            ));
        }
    } else {
        projects.insert(path.to_owned(), project.to_owned());
        changes.entry(path.to_owned()).or_default();
    }
    Ok(())
}

fn insert_change(
    changes: &mut BTreeMap<String, BTreeMap<String, Change>>,
    path: &str,
    location: &str,
    previous: &str,
    replacement: &str,
) -> Result<(), Diagnostic> {
    let entry = changes.get_mut(path).ok_or_else(plan_incomplete)?;
    if entry.contains_key(location) {
        return Err(Diagnostic::release_edit_issue(
            "monorepo.edit_ambiguous",
            "More than one planned edit targets the same manifest location.",
            Some(json!({ "path": path, "location": location })),
        ));
    }
    entry.insert(
        location.to_owned(),
        Change {
            location: location.to_owned(),
            previous: previous.to_owned(),
            replacement: replacement.to_owned(),
        },
    );
    Ok(())
}

fn edit_invalid(message: &str, details: Value) -> Diagnostic {
    Diagnostic::release_edit_issue("monorepo.edit_invalid", message, Some(details))
}

fn conflict_diag(project: &str, path: &str, reason: &str) -> Diagnostic {
    Diagnostic::release_edit_issue(
        "monorepo.edit_conflict",
        "The working tree manifest differs from the pinned revision. Commit or restore it before editing manifests.",
        Some(json!({ "project": project, "path": path, "reason": reason })),
    )
}

fn plan_incomplete() -> Diagnostic {
    Diagnostic::internal("The release plan data is incomplete.")
}

fn plan_changed() -> Diagnostic {
    Diagnostic::release_edit_execution(ExecutionError::PlanChanged, Vec::new(), Vec::new())
}

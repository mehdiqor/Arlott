use crate::{commit, output::Diagnostic};
use arlott_application::{
    git::RepositoryLocation,
    monorepo::{Manifest, ProjectSpec, Specification},
    release::{Tag, TagSnapshot},
};
use arlott_domain::{
    commit::{Policy as CommitPolicy, Severity},
    monorepo::{self, Edge, Project, Reason, Version},
    release::{Bump, Policy},
};
use arlott_git::{CancellationToken, Git, GitError};
use arlott_manifests::Format;
use arlott_security::Redactor;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

pub(super) struct Request<'a> {
    pub specification: Specification,
    pub policy: &'a Policy,
    pub messages: &'a CommitPolicy,
    pub selected: &'a [String],
    pub digest: Option<&'a str>,
    pub tags: &'a TagSnapshot,
    pub location: &'a RepositoryLocation,
}

struct Discovered<'a> {
    spec: &'a ProjectSpec,
    format: Format,
    manifest: Manifest,
    baseline: Option<&'a Tag>,
}

const MAX_PROJECTS: usize = 128;

pub(super) async fn plan(
    request: Request<'_>,
    git: &Git,
    cancel: &CancellationToken,
) -> Result<Value, Diagnostic> {
    let specs = &request.specification;
    if specs.projects.is_empty() || specs.projects.len() > MAX_PROJECTS {
        return Err(Diagnostic::invocation(
            "Configure between 1 and 128 projects for a monorepo preview.".into(),
        ));
    }
    for selected in request.selected {
        if !specs
            .projects
            .iter()
            .any(|project| &project.name == selected)
        {
            return Err(project_failure(
                "monorepo.unknown_project",
                "Select a configured project name.",
                json!({ "project": selected }),
            ));
        }
    }
    for tag in &request.tags.reachable {
        if specs
            .projects
            .iter()
            .filter(|spec| spec.tag_version(&tag.name).is_some())
            .take(2)
            .count()
            > 1
        {
            return Err(project_failure(
                "monorepo.tag_namespace",
                "A reachable tag matches more than one project.",
                json!({ "tag": tag.name }),
            ));
        }
    }

    let mut discovered = Vec::new();
    for spec in &specs.projects {
        let manifest_path = spec.manifest_path();
        let bytes = git
            .release_blob(request.location, &request.tags.head, &manifest_path, cancel)
            .await
            .map_err(|error| match error {
                GitError::Process(arlott_git::ProcessError::Failed { .. }) => project_failure(
                    "monorepo.manifest_missing",
                    "The configured version file is unavailable at the pinned revision.",
                    json!({ "project": spec.name, "path": manifest_path }),
                ),
                other => commit::git_diagnostic(other),
            })?;
        let (format, manifest) = arlott_manifests::read(spec, &bytes).map_err(|error| {
            project_failure(
                "monorepo.manifest_invalid",
                &error.to_string(),
                json!({ "project": spec.name, "path": manifest_path }),
            )
        })?;
        let baseline = baseline(spec, &request.tags.reachable, &manifest.version)?;
        discovered.push(Discovered {
            spec,
            manifest,
            format,
            baseline,
        });
    }

    let edges = discover_edges(&discovered)?;
    let mut projects = Vec::new();
    let mut notes = BTreeMap::new();
    let mut cached: BTreeMap<String, Vec<Vec<u8>>> = BTreeMap::new();
    let mut unmatched = BTreeSet::new();
    for project in &discovered {
        let mut level = Bump::None;
        let mut changes = Vec::new();
        if request.selected.is_empty() || request.selected.contains(&project.spec.name) {
            let history = git
                .release_commits(
                    request.location,
                    project.baseline.map(|tag| &tag.commit),
                    &request.tags.head,
                    cancel,
                )
                .await
                .map_err(commit::git_diagnostic)?;
            for record in history {
                let key = record.id.as_str().to_owned();
                if !cached.contains_key(&key) {
                    let paths = git
                        .release_paths(request.location, &record.id, cancel)
                        .await
                        .map_err(commit::git_diagnostic)?;
                    cached.insert(key.clone(), paths);
                }
                let mut owns = false;
                for path in &cached[&key] {
                    match specs.owner(path) {
                        Some(owner) => owns |= owner.name == project.spec.name,
                        None => {
                            unmatched.insert(String::from_utf8_lossy(path).into_owned());
                        }
                    }
                }
                if owns {
                    let (bump, change) = explain_change(
                        &record,
                        request.messages,
                        request.policy,
                        project.manifest.version.major,
                    )?;
                    level = level.max(bump);
                    changes.push(change);
                }
            }
        }
        notes.insert(project.spec.name.as_str(), changes);
        projects.push(Project {
            name: project.spec.name.clone(),
            version: project.manifest.version.clone(),
            group: project.spec.group.clone(),
            changes: level,
        });
    }

    let plan = monorepo::plan(&projects, &edges, specs.strategy).map_err(domain_error)?;
    let mut updates = Vec::new();
    let mut tags = BTreeSet::new();
    let mut output = String::new();
    for update in &plan.projects {
        let project = discovered
            .iter()
            .find(|project| project.spec.name == update.name)
            .ok_or_else(|| domain_error(monorepo::Error::UnknownProject(update.name.clone())))?;
        let tag = project.spec.tag(&update.proposed);
        if !tags.insert(tag.clone())
            || git
                .tag_exists(request.location, &tag, cancel)
                .await
                .map_err(commit::git_diagnostic)?
        {
            return Err(project_failure(
                "monorepo.tag_exists",
                "A planned project tag already exists or has another owner.",
                json!({ "project": update.name, "tag": tag }),
            ));
        }
        let reasons: Vec<_> = update.reasons.iter().map(reason).collect();
        let changes = &notes[update.name.as_str()];
        let _ = write!(
            output,
            "\n\n## {} {}",
            crate::release::markdown_text(&update.name),
            update.proposed
        );
        for change in changes {
            let section = change["section"].as_str().unwrap_or_default();
            let subject =
                crate::release::markdown_text(change["subject"].as_str().unwrap_or_default());
            let id = change["commit"].as_str().unwrap_or_default();
            let _ = write!(output, "\n- {section}: {subject} (`{id}`)");
        }
        updates.push(json!({
            "name": update.name,
            "current": update.current.to_string(),
            "proposed": update.proposed.to_string(),
            "bump": update.bump.name(),
            "tag": tag,
            "baseline": project.baseline.map(|baseline| baseline.name.as_str()),
            "versionFile": project.spec.manifest_path(),
            "reasons": reasons,
            "changes": changes,
        }));
    }
    let range_updates: Vec<_> = plan
        .range_updates
        .into_iter()
        .map(|edit| {
            let proposed = discovered
                .iter()
                .find(|project| project.spec.name == edit.consumer)
                .and_then(|project| {
                    arlott_manifests::suggest(project.format, &edit.previous, &edit.required)
                });
            json!({
                "project": edit.consumer, "dependency": edit.dependency,
                "manifest": edit.manifest,
                "previous": edit.previous, "proposed": proposed,
                "requiredVersion": edit.required.to_string(),
            })
        })
        .collect();
    if git
        .release_tags(request.location, request.tags.head.as_str(), cancel)
        .await
        .map_err(commit::git_diagnostic)?
        != *request.tags
    {
        return Err(commit::git_diagnostic(GitError::Changed));
    }

    Ok(json!({
        "head": request.tags.head.as_str(),
        "policyDigest": request.digest,
        "strategy": specs.strategy.name(),
        "projects": updates,
        "dependencyUpdates": range_updates,
        "unmatchedPaths": unmatched,
        "changelog": output.trim_start(),
        "releaseRequired": !updates.is_empty(),
        "preview": true,
    }))
}

fn baseline<'a>(
    spec: &ProjectSpec,
    tags: &'a [Tag],
    observed: &Version,
) -> Result<Option<&'a Tag>, Diagnostic> {
    let candidates: Vec<_> = tags
        .iter()
        .filter_map(|tag| {
            let version = spec.tag_version(&tag.name)?;
            version.pre.is_empty().then_some((tag, version))
        })
        .collect();
    let Some((selected, version)) = candidates
        .iter()
        .max_by(|left, right| left.1.cmp_precedence(&right.1))
    else {
        return Ok(None);
    };
    if candidates.iter().any(|(tag, candidate)| {
        tag.name != selected.name && candidate.cmp_precedence(version).is_eq()
    }) {
        return Err(project_failure(
            "monorepo.baseline_ambiguous",
            "The project has equal-precedence reachable tags.",
            json!({ "project": spec.name }),
        ));
    }
    if !observed.cmp_precedence(version).is_eq() {
        return Err(project_failure(
            "monorepo.baseline_mismatch",
            "The pinned manifest version differs from the latest reachable project tag.",
            json!({
                "project": spec.name, "tag": selected.name, "versionFile": spec.manifest_path(), "observedVersion": observed.to_string(),
            }),
        ));
    }
    Ok(Some(selected))
}

fn discover_edges(projects: &[Discovered<'_>]) -> Result<Vec<Edge>, Diagnostic> {
    let key = |format, name: &str| match format {
        Format::Python => ("python", name.to_ascii_lowercase().replace(['_', '.'], "-")),
        Format::Dotnet => ("dotnet", name.to_ascii_lowercase()),
        Format::Cargo | Format::Toml => ("cargo", name.into()),
        Format::Node | Format::Json => ("node", name.into()),
    };
    let mut aliases = BTreeMap::new();
    for project in projects {
        let name = project
            .manifest
            .package
            .as_deref()
            .unwrap_or(&project.spec.name);
        if aliases
            .insert(key(project.format, name), project.spec.name.as_str())
            .is_some()
        {
            return Err(project_failure(
                "monorepo.package_identity",
                "A package identity is declared by multiple projects.",
                json!({ "package": name }),
            ));
        }
    }

    let mut edges = Vec::new();
    for project in projects {
        for dependency in &project.manifest.dependencies {
            let Some(name) = aliases.get(&key(project.format, &dependency.package)) else {
                continue;
            };
            let path = format!("{}#{}", project.spec.manifest_path(), dependency.location);
            let range = dependency
                .constraint
                .as_deref()
                .map(|text| arlott_manifests::requirement(project.format, text))
                .transpose()
                .map_err(|error| {
                    project_failure(
                        "monorepo.constraint",
                        &error.to_string(),
                        json!({
                            "project": project.spec.name, "dependency": name, "location": path,
                        }),
                    )
                })?;
            edges.push(Edge {
                consumer: project.spec.name.clone(),
                dependency: (*name).into(),
                requirement: range,
                previous: dependency.constraint.clone(),
                manifest: path,
            });
        }
        for dependency in &project.spec.depends_on {
            edges.push(Edge {
                consumer: project.spec.name.clone(),
                dependency: dependency.clone(),
                requirement: None,
                previous: None,
                manifest: project.spec.manifest_path(),
            });
        }
    }
    Ok(edges)
}

fn explain_change(
    record: &arlott_application::history::CommitRecord,
    messages: &CommitPolicy,
    policy: &Policy,
    major: u64,
) -> Result<(Bump, Value), Diagnostic> {
    let invalid = || Diagnostic::release_message(&record.id);
    let raw = std::str::from_utf8(&record.message).map_err(|_| invalid())?;
    let checked = messages.validate(raw);
    if checked
        .findings
        .iter()
        .any(|finding| finding.severity == Severity::Error)
    {
        return Err(invalid());
    }
    let message = checked.message.ok_or_else(invalid)?;
    let (bump, section) = policy.classify(&message, major);
    Ok((
        bump,
        json!({ "commit": record.id.as_str(), "subject": Redactor::default().text(message.subject), "section": section.name() }),
    ))
}

fn reason(reason: &Reason) -> Value {
    match reason {
        Reason::CommitChanges => json!({ "kind": "commit-changes" }),
        Reason::SharedVersionGroup(name) => {
            json!({ "kind": "shared-version-group", "group": name })
        }
        Reason::DependencyRange(name) => json!({ "kind": "dependency-range", "dependency": name }),
    }
}

fn domain_error(error: monorepo::Error) -> Diagnostic {
    let (key, message, details) = match error {
        monorepo::Error::DuplicateProject(name) => (
            "monorepo.duplicate_project",
            "Project names must be unique.",
            json!({ "project": name }),
        ),
        monorepo::Error::UnknownProject(name) => (
            "monorepo.unknown_project",
            "An edge references an unknown project.",
            json!({ "project": name }),
        ),
        monorepo::Error::InvalidRange {
            consumer,
            dependency,
        } => (
            "monorepo.incompatible_baseline",
            "A current internal dependency range excludes the pinned project version.",
            json!({ "project": consumer, "dependency": dependency }),
        ),
        monorepo::Error::Cycle(projects) => (
            "monorepo.dependency_cycle",
            "The internal project graph contains a dependency cycle.",
            json!({ "cycle": projects }),
        ),
        monorepo::Error::Overflow(name) => (
            "monorepo.version_overflow",
            "The proposed project version exceeds the supported range.",
            json!({ "project": name }),
        ),
    };
    project_failure(key, message, details)
}

fn project_failure(key: &'static str, message: &str, details: Value) -> Diagnostic {
    Diagnostic::project_issue(key, message.into(), details)
}

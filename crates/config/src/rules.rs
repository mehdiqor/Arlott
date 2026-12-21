use crate::{ConfigError, EffectiveConfig, Location, location, pointer};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

struct Context<'a> {
    sources: &'a BTreeMap<String, Location>,
    file: &'a Path,
}

impl Context<'_> {
    fn error(&self, path: &str, issue: &'static str, remedy: &'static str) -> ConfigError {
        ConfigError::invalid(location(self.sources, path, self.file), path, issue, remedy)
    }
}

pub(crate) fn validate(
    value: &Value,
    sources: &BTreeMap<String, Location>,
    file: &Path,
) -> Result<(), ConfigError> {
    let context = Context { sources, file };
    workflow(value, &context)?;
    if value.pointer("/commits/convention").and_then(Value::as_str) == Some("gitmoji")
        && value.pointer("/commits/breaking").and_then(Value::as_str) == Some("both")
    {
        return Err(context.error(
            "/commits/breaking",
            "Gitmoji uses footer-only breaking changes",
            "Use either for the Gitmoji preset or select a preset with a header marker.",
        ));
    }
    hooks(value, &context)?;
    paths(value, &context)?;
    for (name, merge) in value
        .get("merge")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let mode = merge["mode"].as_str();
        let strategy = merge["strategy"].as_str();
        let provider_only = merge["approvalThreshold"].as_u64().unwrap_or(0) > 0
            || merge["requiredChecks"]
                .as_array()
                .is_some_and(|checks| !checks.is_empty());
        if mode == Some("local") && provider_only
            || matches!(mode, Some("pull-request" | "auto-merge"))
                && matches!(strategy, Some("fast-forward-only" | "no-fast-forward"))
        {
            return Err(context.error(
                &pointer("/merge", name),
                "incompatible merge mode or strategy",
                "Select a mode that can enforce the configured strategy and gates.",
            ));
        }
    }
    Ok(())
}

fn workflow(value: &Value, context: &Context<'_>) -> Result<(), ConfigError> {
    let model = &value["workflow"];
    let roles = model["roles"].as_object();
    if model["profile"] == "custom" && roles.is_none_or(|roles| roles.is_empty()) {
        return Err(context.error(
            "/workflow/roles",
            "custom profile requires branch roles",
            "Define at least one named or prefix role.",
        ));
    }
    if let Some(roles) = roles {
        for (index, (name, role)) in roles.iter().enumerate() {
            let priority = role["priority"].as_i64().unwrap_or(0);
            if roles.iter().skip(index + 1).any(|(_, other)| {
                priority == other["priority"].as_i64().unwrap_or(0) && overlaps(role, other)
            }) {
                return Err(context.error(
                    &pointer("/workflow/roles", name),
                    "overlapping branch role matchers",
                    "Give overlapping roles distinct priorities or separate their matchers.",
                ));
            }
        }
    }
    let mut actions = BTreeSet::new();
    for (index, transition) in model["transitions"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let path = format!("/workflow/transitions/{index}");
        if let Some(action) = transition["action"].as_str()
            && !actions.insert(action)
        {
            return Err(context.error(
                &format!("{path}/action"),
                "duplicate workflow action",
                "Use distinct action names.",
            ));
        }
        for field in ["source", "destination"] {
            let role_exists = transition[field].as_str().is_some_and(|name| {
                roles.is_some_and(|roles| roles.contains_key(name))
                    || matches!(name, "production" | "development") && model[name].is_string()
            });
            if !role_exists {
                return Err(context.error(
                    &pointer(&path, field),
                    "unknown branch role",
                    "Define the role in workflow.roles or select an existing role.",
                ));
            }
        }
    }
    Ok(())
}

fn overlaps(left: &Value, right: &Value) -> bool {
    match (
        left["name"].as_str(),
        right["name"].as_str(),
        left["prefix"].as_str(),
        right["prefix"].as_str(),
    ) {
        (Some(left), Some(right), _, _) => left == right,
        (Some(name), _, _, Some(prefix)) | (_, Some(name), Some(prefix), _) => {
            name.starts_with(prefix)
        }
        (_, _, Some(left), Some(right)) => left.starts_with(right) || right.starts_with(left),
        _ => false,
    }
}

fn hooks(value: &Value, context: &Context<'_>) -> Result<(), ConfigError> {
    for (event, tasks) in value["hooks"].as_object().into_iter().flatten() {
        let Some(tasks) = tasks.as_array() else {
            continue;
        };
        let path = pointer("/hooks", event);
        let mut ids = BTreeMap::new();
        for (index, task) in tasks.iter().enumerate() {
            if let Some(id) = task["id"].as_str()
                && ids.insert(id, index).is_some()
            {
                return Err(context.error(
                    &format!("{path}/{index}/id"),
                    "duplicate hook task ID",
                    "Give each hook task a distinct ID.",
                ));
            }
        }
        let mut dependents = vec![Vec::new(); tasks.len()];
        let mut remaining = vec![0; tasks.len()];
        for (index, task) in tasks.iter().enumerate() {
            for dependency in strings(&task["after"]) {
                let Some(&prerequisite) = ids.get(dependency) else {
                    return Err(context.error(
                        &format!("{path}/{index}/after"),
                        "unknown hook dependency",
                        "Use an ID declared in the same hook event.",
                    ));
                };
                dependents[prerequisite].push(index);
                remaining[index] += 1;
            }
        }
        let mut ready: Vec<usize> = remaining
            .iter()
            .enumerate()
            .filter_map(|(index, count)| (*count == 0).then_some(index))
            .collect();
        while let Some(task) = ready.pop() {
            for &dependent in &dependents[task] {
                remaining[dependent] -= 1;
                if remaining[dependent] == 0 {
                    ready.push(dependent);
                }
            }
        }
        if let Some(index) = remaining.iter().position(|count| *count > 0) {
            return Err(context.error(
                &format!("{path}/{index}/after"),
                "recursive hook dependency",
                "Remove or reorder dependencies so the tasks form an acyclic graph.",
            ));
        }
    }
    Ok(())
}

fn paths(value: &Value, context: &Context<'_>) -> Result<(), ConfigError> {
    check_path(value, "/execution/worktreePath", context)?;
    let mut namespaces = BTreeSet::new();
    let mut projects = BTreeSet::new();
    for (index, project) in value
        .pointer("/monorepo/projects")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let path = format!("/monorepo/projects/{index}");
        check_path(value, &format!("{path}/path"), context)?;
        check_path(value, &format!("{path}/versionFile"), context)?;
        if let Some(name) = project["name"].as_str()
            && !projects.insert(name)
        {
            return Err(context.error(
                &format!("{path}/name"),
                "duplicate project name",
                "Use distinct project names.",
            ));
        }
        if let Some(pattern) = project["tagPattern"].as_str() {
            let Some((prefix, suffix)) = pattern.split_once("{version}") else {
                return Err(context.error(
                    &format!("{path}/tagPattern"),
                    "missing version placeholder",
                    "Add one {version} placeholder to the tag pattern.",
                ));
            };
            if suffix.contains("{version}") || !namespaces.insert((prefix, suffix)) {
                return Err(context.error(
                    &format!("{path}/tagPattern"),
                    "ambiguous tag namespace",
                    "Use a distinct tag pattern with one {version} placeholder per project.",
                ));
            }
        }
    }
    for (event, tasks) in value["hooks"].as_object().into_iter().flatten() {
        for (index, _) in tasks.as_array().into_iter().flatten().enumerate() {
            check_path(
                value,
                &format!("{}/{index}/workingDirectory", pointer("/hooks", event)),
                context,
            )?;
        }
    }
    Ok(())
}

fn check_path(value: &Value, path: &str, context: &Context<'_>) -> Result<(), ConfigError> {
    if value
        .pointer(path)
        .and_then(Value::as_str)
        .is_some_and(|value| {
            value.starts_with(['/', '\\'])
                || value.contains([':', '\0'])
                || value.split(['/', '\\']).any(|component| component == "..")
        })
    {
        return Err(context.error(
            path,
            "path escapes the configured root",
            "Use a relative path without parent traversal.",
        ));
    }
    Ok(())
}

pub(crate) fn protect(
    value: &Value,
    sources: &BTreeMap<String, Location>,
    baseline: &EffectiveConfig,
    file: &Path,
) -> Result<(), ConfigError> {
    let trusted = baseline.value();
    let reject = |path: &str| ConfigError::Protected {
        location: location(sources, path, file),
        baseline: location(&baseline.provenance, path, file),
        path: path.into(),
    };
    for (rule, previous) in trusted["validation"].as_object().into_iter().flatten() {
        let path = pointer("/validation", rule);
        if severity(value.pointer(&path)) < severity(Some(previous)) {
            return Err(reject(&path));
        }
    }
    for path in [
        "/workflow",
        "/hooks",
        "/plugins",
        "/execution/mode",
        "/exceptions",
        "/release",
        "/monorepo",
    ] {
        if value.pointer(path) != trusted.pointer(path) {
            return Err(reject(path));
        }
    }
    for (name, previous) in trusted["merge"].as_object().into_iter().flatten() {
        let path = pointer("/merge", name);
        let current = &value["merge"][name];
        for field in ["target", "mode", "strategy"] {
            if current[field] != previous[field] {
                return Err(reject(&pointer(&path, field)));
            }
        }
        if current["approvalThreshold"].as_u64().unwrap_or(0)
            < previous["approvalThreshold"].as_u64().unwrap_or(0)
        {
            return Err(reject(&pointer(&path, "approvalThreshold")));
        }
        let current: BTreeSet<&str> = strings(&current["requiredChecks"]).collect();
        if strings(&previous["requiredChecks"]).any(|check| !current.contains(check)) {
            return Err(reject(&pointer(&path, "requiredChecks")));
        }
    }
    for path in ["/commits/convention", "/commits/issuePattern"] {
        if value.pointer(path) != trusted.pointer(path) {
            return Err(reject(path));
        }
    }
    for field in ["types", "scopes"] {
        let path = pointer("/commits", field);
        let allowed: BTreeSet<&str> = strings(&trusted["commits"][field]).collect();
        let current: BTreeSet<&str> = strings(&value["commits"][field]).collect();
        if !allowed.is_empty() && (current.is_empty() || !current.is_subset(&allowed)) {
            return Err(reject(&path));
        }
    }
    let trailers: BTreeSet<&str> = strings(&value["commits"]["requiredTrailers"]).collect();
    if strings(&trusted["commits"]["requiredTrailers"]).any(|trailer| !trailers.contains(trailer)) {
        return Err(reject("/commits/requiredTrailers"));
    }
    for (path, weakened) in [
        (
            "/commits/requireBody",
            trusted["commits"]["requireBody"] == true && value["commits"]["requireBody"] != true,
        ),
        (
            "/commits/breaking",
            trusted["commits"]["breaking"] == "both" && value["commits"]["breaking"] != "both",
        ),
        (
            "/commits/requireScope",
            trusted["commits"]["requireScope"] == true && value["commits"]["requireScope"] != true,
        ),
        (
            "/commits/requireIssue",
            trusted["commits"]["requireIssue"] == true && value["commits"]["requireIssue"] != true,
        ),
        (
            "/commits/maxSubjectLength",
            value["commits"]["maxSubjectLength"]
                .as_u64()
                .unwrap_or(u64::MAX)
                > trusted["commits"]["maxSubjectLength"]
                    .as_u64()
                    .unwrap_or(u64::MAX),
        ),
    ] {
        if weakened {
            return Err(reject(path));
        }
    }
    Ok(())
}

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn severity(value: Option<&Value>) -> u8 {
    match value.and_then(Value::as_str) {
        Some("error") => 3,
        Some("warning") => 2,
        Some("info") => 1,
        _ => 0,
    }
}

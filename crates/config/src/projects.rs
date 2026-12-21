use crate::{ConfigError, EffectiveConfig, location};
use arlott_application::monorepo::{ProjectSpec, Specification};
use arlott_domain::monorepo::Strategy;
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};

impl EffectiveConfig {
    pub fn monorepo(&self) -> Result<Option<Specification>, ConfigError> {
        let Some(settings) = self.value().get("monorepo") else {
            return Ok(None);
        };
        let strategy = match settings["strategy"].as_str() {
            Some("fixed") => Strategy::Fixed,
            Some("grouped") => Strategy::Grouped,
            _ => Strategy::Independent,
        };
        let mut roots = BTreeSet::new();
        let mut projects = Vec::new();
        for (index, project) in settings["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let root = clean(&project["path"]);
            let version_file = clean(&project["versionFile"]);
            let root_key = format!("/monorepo/projects/{index}/path");
            let version_key = format!("/monorepo/projects/{index}/versionFile");
            let invalid = |key: &str, issue| {
                ConfigError::invalid(
                    location(&self.provenance, key, Path::new("arlott.yaml")),
                    key,
                    issue,
                    "Use one distinct, worktree-relative project root and version file.",
                )
            };
            if root.is_empty() || !roots.insert(root.clone()) {
                return Err(invalid(&root_key, "invalid or duplicate project root"));
            }
            if version_file == "." || version_file.is_empty() {
                return Err(invalid(&version_key, "invalid version file path"));
            }
            projects.push(ProjectSpec {
                name: project["name"].as_str().unwrap_or_default().into(),
                root,
                version_file,
                version_key: project["versionKey"].as_str().map(str::to_owned),
                tag_pattern: project["tagPattern"].as_str().unwrap_or_default().into(),
                group: project["group"].as_str().map(str::to_owned),
                depends_on: project["dependsOn"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
            });
        }
        Ok(Some(Specification { strategy, projects }))
    }
}

fn clean(value: &Value) -> String {
    let raw = value.as_str().unwrap_or_default();
    let path = raw
        .split(['/', '\\'])
        .filter(|component| !component.is_empty() && *component != ".")
        .collect::<Vec<_>>()
        .join("/");
    if path.is_empty() && raw.starts_with('.') {
        ".".into()
    } else {
        path
    }
}

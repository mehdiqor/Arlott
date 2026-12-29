use crate::{ConfigError, EffectiveConfig, location, pointer};
use arlott_domain::workflow::{
    Graph, Guard, Matcher, MergePolicy, Mode, Profile, Role, Route, Settings, Step, Strategy,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

impl EffectiveConfig {
    pub fn workflow(&self) -> Result<Graph, ConfigError> {
        let config = self.value();
        let workflow = &config["workflow"];
        let error = |path: &str, issue, remedy| {
            ConfigError::invalid(
                location(&self.provenance, path, Path::new("arlott.yaml")),
                path,
                issue,
                remedy,
            )
        };
        let profile = match workflow["profile"].as_str() {
            Some("gitflow") => Profile::Gitflow,
            Some("github-flow") => Profile::GitHub,
            Some("gitlab-flow") => Profile::GitLab,
            Some("trunk") => Profile::Trunk,
            Some("custom") => Profile::Custom,
            _ => {
                return Err(error(
                    "/workflow/profile",
                    "unknown workflow profile",
                    "Select a supported profile.",
                ));
            }
        };
        let roles = workflow["roles"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, role)| {
                let matcher = match role["name"].as_str() {
                    Some(name) => Matcher::Exact(name.into()),
                    None => Matcher::Prefix(role["prefix"].as_str().unwrap_or_default().into()),
                };
                (
                    name.clone(),
                    Role {
                        matcher,
                        priority: role["priority"].as_i64().unwrap_or(0),
                    },
                )
            })
            .collect();
        let mut routes = Vec::new();
        for (index, raw) in workflow["transitions"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let path = format!("/workflow/transitions/{index}");
            let guards = strings(&raw["guards"])
                .enumerate()
                .map(|(index, name)| {
                    Guard::from_name(name).ok_or_else(|| {
                        error(
                            &format!("{path}/guards/{index}"),
                            "unknown workflow guard",
                            "Use a documented built-in guard.",
                        )
                    })
                })
                .collect::<Result<_, _>>()?;
            let steps = strings(&raw["steps"])
                .enumerate()
                .map(|(index, name)| {
                    Step::from_name(name).ok_or_else(|| {
                        error(
                            &format!("{path}/steps/{index}"),
                            "unknown workflow step",
                            "Use a documented built-in step.",
                        )
                    })
                })
                .collect::<Result<_, _>>()?;
            let follow_up = match raw["followUp"].as_str() {
                None => None,
                Some("integration") => Some(arlott_domain::workflow::FollowUp::Integration),
                Some("activeReleaseOrIntegration") => {
                    Some(arlott_domain::workflow::FollowUp::ActiveReleaseOrIntegration)
                }
                Some(_) => {
                    return Err(error(
                        &format!("{path}/followUp"),
                        "unknown follow-up selector",
                        "Use integration or activeReleaseOrIntegration.",
                    ));
                }
            };
            routes.push(Route {
                action: raw["action"].as_str().unwrap_or_default().into(),
                source: raw["source"].as_str().unwrap_or_default().into(),
                target: raw["destination"].as_str().unwrap_or_default().into(),
                guards,
                steps,
                merge: None,
                follow_up,
            });
        }
        let mut merge = BTreeMap::new();
        for (name, raw) in config["merge"].as_object().into_iter().flatten() {
            let key = pointer("/merge", name);
            let mode = raw["mode"]
                .as_str()
                .and_then(Mode::from_name)
                .ok_or_else(|| {
                    error(
                        &pointer(&key, "mode"),
                        "unknown merge mode",
                        "Use a supported merge mode.",
                    )
                })?;
            let strategy = raw["strategy"]
                .as_str()
                .and_then(Strategy::from_name)
                .ok_or_else(|| {
                    error(
                        &pointer(&key, "strategy"),
                        "unknown merge strategy",
                        "Use a supported merge strategy.",
                    )
                })?;
            merge.insert(
                name.clone(),
                MergePolicy {
                    mode,
                    strategy,
                    target: raw["target"].as_str().map(str::to_owned),
                    approval_threshold: raw["approvalThreshold"].as_u64().unwrap_or(0),
                    required_checks: strings(&raw["requiredChecks"]).map(str::to_owned).collect(),
                    cleanup: raw["cleanup"] == true,
                },
            );
        }
        Graph::compile(Settings {
            profile,
            production: workflow["production"].as_str().map(str::to_owned),
            development: workflow["development"].as_str().map(str::to_owned),
            roles,
            routes,
            merge,
            allow_direct_trunk: workflow["allowDirectTrunk"] == true,
            protected: strings(&workflow["protected"])
                .map(str::to_owned)
                .collect::<BTreeSet<_>>(),
        })
        .map_err(|_| {
            error(
                "/workflow",
                "invalid workflow graph",
                "Check role matchers, transition endpoints and configured merge targets.",
            )
        })
    }
}

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

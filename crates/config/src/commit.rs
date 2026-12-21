use crate::{ConfigError, EffectiveConfig, location};
use arlott_domain::commit::{Convention, Policy, Severity};
use serde_json::Value;
use std::path::Path;

impl EffectiveConfig {
    pub fn branch_severity(&self) -> Severity {
        severity(&self.value()["validation"]["branchName"])
    }

    pub fn commit_policy(&self) -> Result<Policy, ConfigError> {
        let value = self.value();
        let commit = &value["commits"];
        let issue_pattern = commit["issuePattern"]
            .as_str()
            .map(Policy::issue_pattern)
            .transpose()
            .map_err(|_| {
                ConfigError::invalid(
                    location(
                        &self.provenance,
                        "/commits/issuePattern",
                        Path::new("arlott.yaml"),
                    ),
                    "/commits/issuePattern",
                    "invalid issue expression",
                    "Use a bounded Rust regular expression.",
                )
            })?;
        let issue_severity = if commit["requireIssue"] == true {
            Severity::Error
        } else {
            severity(&value["validation"]["issueReference"])
        };
        Ok(Policy {
            convention: match commit["convention"].as_str() {
                Some("angular") => Convention::Angular,
                Some("gitmoji") => Convention::Gitmoji,
                Some("custom") => Convention::Custom,
                _ => Convention::Conventional,
            },
            allowed_types: strings(&commit["types"]),
            allowed_scopes: strings(&commit["scopes"]),
            require_scope: commit["requireScope"] == true,
            max_subject_length: commit["maxSubjectLength"]
                .as_u64()
                .and_then(|limit| usize::try_from(limit).ok())
                .unwrap_or(usize::MAX),
            require_body: commit["requireBody"] == true,
            require_both_breaking_forms: commit["breaking"] == "both",
            required_trailers: strings(&commit["requiredTrailers"]),
            infer_scope: commit["inferScope"] == true,
            message_severity: severity(&value["validation"]["commitMessage"]),
            issue_severity,
            issue_pattern,
        })
    }
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn severity(value: &Value) -> Severity {
    match value.as_str() {
        Some("off") => Severity::Off,
        Some("info") => Severity::Info,
        Some("warning") => Severity::Warning,
        _ => Severity::Error,
    }
}

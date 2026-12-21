use crate::{ConfigError, EffectiveConfig, Location, location};
use arlott_application::{
    git::ObjectId,
    history::{Context, Exception, waivable},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

impl EffectiveConfig {
    /// Read exceptions from a policy that the caller has selected as trusted.
    pub fn exceptions(&self) -> Result<Vec<Exception>, ConfigError> {
        parse(self.value(), &self.provenance, Path::new("arlott.yaml"))
    }
}

pub(crate) fn parse(
    value: &Value,
    sources: &BTreeMap<String, Location>,
    file: &Path,
) -> Result<Vec<Exception>, ConfigError> {
    let mut seen = BTreeSet::new();
    value["exceptions"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, entry)| {
            let error = |field: &str, issue, remedy| {
                let path = format!("/exceptions/{index}/{field}");
                ConfigError::invalid(location(sources, &path, file), &path, issue, remedy)
            };
            let (context, context_name) = if entry["context"] == "history" {
                (Context::History, "history")
            } else {
                (Context::Review, "review")
            };
            let rule = entry["ruleId"].as_str().unwrap_or_default();
            if !waivable(context, rule) {
                return Err(error(
                    "ruleId",
                    "rule cannot be waived in this context",
                    "Select one explicitly waivable message or source naming rule.",
                ));
            }
            let subject = entry["subject"].as_str().unwrap_or_default();
            let subject = match context {
                Context::History => ObjectId::from_hex(subject)
                    .ok_or_else(|| {
                        error(
                            "subject",
                            "history exception requires a complete object ID",
                            "Enter the exact commit ID.",
                        )
                    })?
                    .as_str()
                    .to_owned(),
                Context::Review => {
                    if subject.trim() != subject || subject.contains(['*', '\n', '\r', '\0']) {
                        return Err(error(
                            "subject",
                            "review exception requires an exact source branch",
                            "Enter one literal source branch name.",
                        ));
                    }
                    subject.to_owned()
                }
            };
            if !seen.insert((context_name, rule, subject.clone())) {
                return Err(error(
                    "subject",
                    "duplicate exception",
                    "Keep one expiry and reason per rule, context and subject.",
                ));
            }
            let reason = entry["reason"].as_str().unwrap_or_default();
            if reason.trim().is_empty() {
                return Err(error(
                    "reason",
                    "exception reason is empty",
                    "Record why this narrowly scoped exception is approved.",
                ));
            }
            let expires_at = entry["expiresAt"]
                .as_str()
                .and_then(|raw| raw.parse::<jiff::Timestamp>().ok())
                .ok_or_else(|| {
                    error(
                        "expiresAt",
                        "invalid exception expiry",
                        "Use an ISO 8601 timestamp with a UTC offset.",
                    )
                })?
                .as_second();
            Ok(Exception {
                rule: rule.to_owned(),
                context,
                subject,
                reason: reason.to_owned(),
                expires_at,
            })
        })
        .collect()
}

pub fn time_now() -> i64 {
    jiff::Timestamp::now().as_second()
}

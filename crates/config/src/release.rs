use crate::{ConfigError, EffectiveConfig, location};
use arlott_domain::release::{Bump, Date, Policy, Scheme};
use serde_json::Value;
use std::path::Path;

impl EffectiveConfig {
    pub fn release_policy(&self) -> Result<Policy, ConfigError> {
        let settings = &self.value()["release"];
        let mut policy = Policy {
            scheme: match settings["versioning"].as_str() {
                Some("calendar") => Scheme::Calendar,
                Some("manual") => Scheme::Manual,
                _ => Scheme::Semver,
            },
            ..Policy::default()
        };
        if let Some(prefix) = settings["tagPrefix"].as_str() {
            policy.tag_prefix = prefix.into();
        }
        if settings["preOneBreaking"] == "major" {
            policy.pre_one_breaking = Bump::Major;
        }
        if let Some(types) = settings.get("minorTypes") {
            policy.minor_types = strings(types);
        }
        if let Some(types) = settings.get("patchTypes") {
            policy.patch_types = strings(types);
        }
        if let Some(zone) = settings["calendarZone"].as_str() {
            if jiff::tz::TimeZone::get(zone).is_err() {
                let field = "/release/calendarZone";
                return Err(ConfigError::invalid(
                    location(&self.provenance, field, Path::new("arlott.yaml")),
                    field,
                    "unknown calendar timezone",
                    "Select an IANA timezone such as UTC or Asia/Tehran.",
                ));
            }
            policy.calendar_zone = zone.into();
        }
        Ok(policy)
    }
}

pub fn calendar_today(zone: &str) -> Option<Date> {
    jiff::tz::TimeZone::get(zone)
        .ok()
        .map(|zone| jiff::Timestamp::now().to_zoned_datetime(zone).date())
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

//! Bounded configuration readers and versioned, offline policy validation.

mod commit;
mod exceptions;
mod hooks;
mod parse;
mod projects;
mod release;
mod rules;
mod workflow;

pub use exceptions::time_now;
pub use release::calendar_today;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::OnceLock,
};

const INPUT_LIMIT: u64 = 256 * 1024;
const SCHEMA: &str = include_str!("../schema/v1.json");
static VALIDATOR: OnceLock<Result<jsonschema::Validator, ConfigError>> = OnceLock::new();

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Location {
    pub file: PathBuf,
    pub line: usize,
    pub column: usize,
}

impl Location {
    fn new(file: &Path, line: usize, column: usize) -> Self {
        Self {
            file: file.to_owned(),
            line,
            column,
        }
    }
}

impl std::fmt::Display for Location {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{}:{}:{}",
            self.file.display(),
            self.line,
            self.column
        )
    }
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{file}: {cause}")]
    File { file: PathBuf, cause: io::ErrorKind },
    #[error("configuration format must be .yaml or .json")]
    UnknownFormat,
    #[error("both arlott.yaml and arlott.json exist in {0}")]
    Ambiguous(PathBuf),
    #[error("no arlott.yaml or arlott.json exists in {0}")]
    Missing(PathBuf),
    #[error("{location}: {path} {issue}. {remedy}")]
    Invalid {
        location: Location,
        path: String,
        issue: &'static str,
        remedy: &'static str,
    },
    #[error("{location}: {path} would weaken trusted policy from {baseline}")]
    Protected {
        location: Location,
        baseline: Location,
        path: String,
    },
    #[error("embedded configuration schema could not be initialized")]
    Schema,
}

impl ConfigError {
    fn invalid(location: Location, path: &str, issue: &'static str, remedy: &'static str) -> Self {
        Self::Invalid {
            location,
            path: path.into(),
            issue,
            remedy,
        }
    }
}

pub struct Document {
    path: PathBuf,
    inner: parse::Document,
}

pub struct EffectiveConfig {
    value: Value,
    pub provenance: BTreeMap<String, Location>,
    pub digest: String,
}

impl EffectiveConfig {
    pub fn value(&self) -> &Value {
        &self.value
    }

    pub fn redacted(&self) -> Value {
        redact(&self.value, "")
    }
}

pub struct Migration {
    pub from: u64,
    pub to: u64,
    pub changes: Vec<FieldChange>,
}

pub struct FieldChange {
    pub field: &'static str,
    pub previous: Value,
    pub proposed: Value,
}

pub fn discover(root: &Path) -> Result<PathBuf, ConfigError> {
    let yaml = root.join("arlott.yaml");
    let json = root.join("arlott.json");
    match (exists(&yaml)?, exists(&json)?) {
        (true, true) => Err(ConfigError::Ambiguous(root.into())),
        (true, false) => Ok(yaml),
        (false, true) => Ok(json),
        (false, false) => Err(ConfigError::Missing(root.into())),
    }
}

fn exists(path: &Path) -> Result<bool, ConfigError> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(file_error(path, error)),
    }
}

pub fn read(path: &Path) -> Result<Document, ConfigError> {
    let json = match path.extension().and_then(|extension| extension.to_str()) {
        Some("json") => true,
        Some("yaml") => false,
        _ => return Err(ConfigError::UnknownFormat),
    };
    let metadata = std::fs::symlink_metadata(path).map_err(|error| file_error(path, error))?;
    if !metadata.is_file() {
        return Err(ConfigError::File {
            file: path.into(),
            cause: io::ErrorKind::InvalidInput,
        });
    }

    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(INPUT_LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|error| file_error(path, error))?;
    let location = Location::new(path, 1, 1);
    if bytes.len() > INPUT_LIMIT as usize {
        return Err(ConfigError::invalid(
            location,
            "",
            "document size limit exceeded",
            "Keep the configuration under 256 KiB.",
        ));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        ConfigError::invalid(
            location,
            "",
            "invalid UTF-8",
            "Save the configuration as UTF-8 text.",
        )
    })?;
    Ok(Document {
        path: path.into(),
        inner: parse::parse(path, text, json)?,
    })
}

fn file_error(path: &Path, error: io::Error) -> ConfigError {
    ConfigError::File {
        file: path.into(),
        cause: error.kind(),
    }
}

/// Apply documents in increasing precedence, with a separately protected trusted baseline.
pub fn resolve(
    document: &Document,
    global: Option<&Document>,
    overlays: &[Document],
    trusted: Option<&Document>,
) -> Result<EffectiveConfig, ConfigError> {
    let baseline = trusted
        .map(|trusted| resolve(trusted, None, &[], None))
        .transpose()?;
    let mut raw = baseline
        .as_ref()
        .map_or_else(|| json!({}), |baseline| baseline.value.clone());
    let mut provenance = baseline
        .as_ref()
        .map_or_else(BTreeMap::new, |baseline| baseline.provenance.clone());
    for layer in global
        .into_iter()
        .chain(std::iter::once(document))
        .chain(overlays)
    {
        merge(
            &mut raw,
            &layer.inner.value,
            "",
            &layer.inner.locations,
            &mut provenance,
        );
    }
    validate(&raw, &provenance, &document.path)?;

    let mut model = defaults(&raw);
    let builtin = Location::new(Path::new("<built-in>"), 1, 1);
    let mut sources = BTreeMap::new();
    collect_sources(&model, "", &builtin, &mut sources);
    let mut effective = sources;
    merge(&mut model, &raw, "", &provenance, &mut effective);
    rules::validate(&model, &effective, &document.path)?;
    exceptions::parse(&model, &effective, &document.path)?;
    if let Some(pattern) = model
        .pointer("/commits/issuePattern")
        .and_then(Value::as_str)
        && arlott_domain::commit::Policy::issue_pattern(pattern).is_err()
    {
        return Err(ConfigError::invalid(
            location(&effective, "/commits/issuePattern", &document.path),
            "/commits/issuePattern",
            "invalid issue expression",
            "Use a bounded Rust regular expression.",
        ));
    }
    if let Some(baseline) = &baseline {
        rules::protect(&model, &effective, baseline, &document.path)?;
    }
    let digest = Sha256::digest(model.to_string().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let config = EffectiveConfig {
        value: model,
        provenance: effective,
        digest,
    };
    config.workflow()?;
    config.release_policy()?;
    config.monorepo()?;
    Ok(config)
}

pub fn migration_preview(document: &Document) -> Result<Migration, ConfigError> {
    let version = document.inner.value.get("version").and_then(Value::as_u64);
    match version {
        Some(1) => {
            resolve(document, None, &[], None)?;
            Ok(Migration {
                from: 1,
                to: 1,
                changes: Vec::new(),
            })
        }
        Some(0) => {
            let mut value = document.inner.value.clone();
            value["version"] = Value::from(1);
            let mut changes = vec![FieldChange {
                field: "/version",
                previous: json!(0),
                proposed: json!(1),
            }];
            if let Some(workflow) = value.get_mut("workflow").and_then(Value::as_object_mut)
                && workflow.get("profile").and_then(Value::as_str) == Some("classic")
            {
                workflow.insert("profile".into(), json!("gitflow"));
                changes.push(FieldChange {
                    field: "/workflow/profile",
                    previous: json!("classic"),
                    proposed: json!("gitflow"),
                });
            }
            let converted = Document {
                path: document.path.clone(),
                inner: parse::Document {
                    value,
                    locations: document.inner.locations.clone(),
                },
            };
            resolve(&converted, None, &[], None)?;
            Ok(Migration {
                from: 0,
                to: 1,
                changes,
            })
        }
        _ => Err(ConfigError::invalid(
            location(&document.inner.locations, "/version", &document.path),
            "/version",
            "unsupported configuration version",
            "Use a version supported by this Arlott installation.",
        )),
    }
}

fn validate(
    value: &Value,
    sources: &BTreeMap<String, Location>,
    source: &Path,
) -> Result<(), ConfigError> {
    if value.get("version").and_then(Value::as_u64) != Some(1) {
        return Err(ConfigError::invalid(
            location(sources, "/version", source),
            "/version",
            "unsupported configuration version",
            "Set version to the integer 1 or preview a supported migration.",
        ));
    }
    let validator = VALIDATOR
        .get_or_init(|| {
            let schema: Value = serde_json::from_str(SCHEMA).map_err(|_| ConfigError::Schema)?;
            jsonschema::validator_for(&schema).map_err(|_| ConfigError::Schema)
        })
        .as_ref()
        .map_err(Clone::clone)?;
    if let Err(error) = validator.validate(value) {
        let path = error.instance_path().to_string();
        let unknown = match error.kind() {
            jsonschema::error::ValidationErrorKind::AdditionalProperties { unexpected } => {
                unexpected.first().map(String::as_str)
            }
            _ => None,
        };
        let (path, issue, remedy) = match unknown {
            Some(key) => (
                pointer(&path, key),
                "unknown field",
                "Remove the key or use a field defined in schema v1.",
            ),
            None => (
                path,
                "violates configuration schema v1",
                "Check the required fields, value types and allowed choices in schema v1.",
            ),
        };
        return Err(ConfigError::invalid(
            location(sources, &path, source),
            &path,
            issue,
            remedy,
        ));
    }
    Ok(())
}

fn defaults(value: &Value) -> Value {
    let workflow = match value.pointer("/workflow/profile").and_then(Value::as_str) {
        Some("gitflow") => json!({ "production": "main", "development": "develop" }),
        Some("custom") => json!({}),
        _ => json!({ "production": "main" }),
    };
    json!({
        "workflow": workflow,
        "validation": { "branchName": "error", "commitMessage": "error", "issueReference": "off" },
        "commits": { "convention": "conventional", "requireScope": false, "maxSubjectLength": 72 },
        "release": { "versioning": "semver", "tagPrefix": "v" },
        "execution": { "mode": "safe" },
    })
}

fn merge(
    target: &mut Value,
    value: &Value,
    path: &str,
    source: &BTreeMap<String, Location>,
    locations: &mut BTreeMap<String, Location>,
) {
    if let (Some(target), Some(value)) = (target.as_object_mut(), value.as_object()) {
        if let Some(location) = source.get(path) {
            locations.insert(path.into(), location.clone());
        }
        for (key, value) in value {
            merge(
                target.entry(key.clone()).or_insert(Value::Null),
                value,
                &pointer(path, key),
                source,
                locations,
            );
        }
        return;
    }
    *target = value.clone();
    let prefix = format!("{path}/");
    locations.remove(path);
    let stale: Vec<String> = locations
        .range(prefix.clone()..)
        .take_while(|(key, _)| key.starts_with(&prefix))
        .map(|(key, _)| key.clone())
        .collect();
    for key in stale {
        locations.remove(&key);
    }
    if let Some(origin) = source.get(path) {
        locations.insert(path.into(), origin.clone());
    }
    locations.extend(
        source
            .range(prefix.clone()..)
            .take_while(|(key, _)| key.starts_with(&prefix))
            .map(|(key, origin)| (key.clone(), origin.clone())),
    );
}

fn collect_sources(
    value: &Value,
    path: &str,
    source: &Location,
    locations: &mut BTreeMap<String, Location>,
) {
    locations.insert(path.into(), source.clone());
    if let Some(map) = value.as_object() {
        for (key, value) in map {
            collect_sources(value, &pointer(path, key), source, locations);
        }
    }
}

fn redact(value: &Value, path: &str) -> Value {
    match value {
        Value::Object(entries) => Value::Object(
            entries
                .iter()
                .map(|(key, value)| {
                    let identity = key.to_ascii_lowercase().replace(['-', '_'], "");
                    let member = pointer(path, key);
                    let hide = ["secret", "token", "password", "credential", "apikey"]
                        .iter()
                        .any(|word| identity.contains(word))
                        || path.starts_with("/plugins/")
                            && matches!(key.as_str(), "source" | "rules")
                        || path.starts_with("/hooks/") && key == "args";
                    (
                        key.clone(),
                        if hide {
                            json!("[redacted]")
                        } else {
                            redact(value, &member)
                        },
                    )
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .enumerate()
                .map(|(index, item)| redact(item, &pointer(path, &index.to_string())))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn pointer(parent: &str, key: &str) -> String {
    format!("{parent}/{}", key.replace('~', "~0").replace('/', "~1"))
}

fn location(sources: &BTreeMap<String, Location>, mut path: &str, file: &Path) -> Location {
    loop {
        if let Some(location) = sources.get(path) {
            return location.clone();
        }
        match path.rsplit_once('/') {
            Some((parent, _)) => path = parent,
            None => return Location::new(file, 1, 1),
        }
    }
}

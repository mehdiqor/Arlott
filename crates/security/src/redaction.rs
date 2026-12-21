use regex::Regex;
use secrecy::{ExposeSecret, SecretString};
use std::sync::LazyLock;

const HIDDEN: &str = "[redacted]";

#[derive(Default)]
pub struct Redactor {
    values: Vec<SecretString>,
}

impl Redactor {
    pub fn new(values: impl IntoIterator<Item = SecretString>) -> Self {
        let mut patterns = Vec::new();
        for secret in values {
            let raw = secret.expose_secret();
            if !raw.is_empty() {
                let encoded: String =
                    url::form_urlencoded::byte_serialize(raw.as_bytes()).collect();
                if encoded != raw {
                    patterns.push(SecretString::from(encoded));
                }
                patterns.push(secret);
            }
        }
        patterns.sort_by_key(|pattern| std::cmp::Reverse(pattern.expose_secret().len()));
        Self { values: patterns }
    }

    pub fn for_environment(names: &[String]) -> Result<Self, crate::SecurityError> {
        if names.iter().any(|name| !crate::env_name(name)) {
            return Err(crate::SecurityError::InvalidManifest);
        }
        Ok(Self::new(
            names
                .iter()
                .filter_map(|name| std::env::var(name).ok())
                .map(SecretString::from),
        ))
    }
    pub fn text(&self, input: &str) -> String {
        static STRUCTURED: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"(?i)([a-z][a-z0-9+.-]*://)[^/@\s]+@|((?:authorization\s*:\s*(?:bearer|basic)|api[-_]?key\s*[:=]|password\s*[:=]|[?&](?:access_token|token|api_key)=)\s*)[^&\s\x22]+"
        ).expect("valid redaction pattern")
        });

        let mut text = input.to_owned();
        for pattern in &self.values {
            text = text.replace(pattern.expose_secret(), HIDDEN);
        }
        STRUCTURED
            .replace_all(&text, |captures: &regex::Captures<'_>| {
                if let Some(prefix) = captures.get(1) {
                    format!("{}{HIDDEN}@", prefix.as_str())
                } else {
                    format!(
                        "{}{HIDDEN}",
                        captures.get(2).map_or("", |prefix| prefix.as_str())
                    )
                }
            })
            .into_owned()
    }

    pub fn arguments(&self, args: &[String]) -> Vec<String> {
        let mut redact_next = false;
        args.iter()
            .map(|arg| {
                if std::mem::take(&mut redact_next) {
                    return HIDDEN.into();
                }
                let (flag, value) = arg
                    .split_once('=')
                    .map_or((arg.as_str(), None), |(flag, val)| (flag, Some(val)));
                if matches!(
                    flag,
                    "--token"
                        | "--access-token"
                        | "--api-key"
                        | "--password"
                        | "--credential"
                        | "--secret"
                        | "--auth"
                ) {
                    if value.is_some() {
                        return format!("{flag}={HIDDEN}");
                    }
                    redact_next = true;
                }
                self.text(arg)
            })
            .collect()
    }
}

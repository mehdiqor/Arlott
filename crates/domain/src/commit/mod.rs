//! Pure commit message parsing, validation and template construction.

mod message;

pub use message::{Message, Trailer};
use regex::{Regex, RegexBuilder};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Convention {
    #[default]
    Conventional,
    Angular,
    Gitmoji,
    Custom,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Severity {
    Off,
    Info,
    Warning,
    #[default]
    Error,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Policy {
    pub convention: Convention,
    pub allowed_types: Vec<String>,
    pub allowed_scopes: Vec<String>,
    pub require_scope: bool,
    pub max_subject_length: usize,
    pub require_body: bool,
    pub require_both_breaking_forms: bool,
    pub required_trailers: Vec<String>,
    pub infer_scope: bool,
    pub message_severity: Severity,
    pub issue_severity: Severity,
    pub issue_pattern: Option<Regex>,
}

const DEFAULT_ISSUE: &str = r"(?:[A-Z][A-Z0-9]+-[1-9][0-9]*|(?:[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)?#[1-9][0-9]*|AB#[1-9][0-9]*)";
const ANGULAR_TYPES: &[&str] = &[
    "build", "ci", "docs", "feat", "fix", "perf", "refactor", "test",
];

impl Default for Policy {
    fn default() -> Self {
        Self {
            convention: Convention::Conventional,
            allowed_types: Vec::new(),
            allowed_scopes: Vec::new(),
            require_scope: false,
            max_subject_length: 72,
            require_body: false,
            require_both_breaking_forms: false,
            required_trailers: Vec::new(),
            infer_scope: false,
            message_severity: Severity::Error,
            issue_severity: Severity::Off,
            issue_pattern: None,
        }
    }
}

impl Policy {
    pub fn issue_pattern(pattern: &str) -> Result<Regex, regex::Error> {
        RegexBuilder::new(&format!(
            r"(?:^|[^\p{{L}}\p{{N}}_/#-])(?:{pattern})(?:$|[^\p{{L}}\p{{N}}_/#-])"
        ))
        .size_limit(256 * 1024)
        .dfa_size_limit(512 * 1024)
        .build()
    }

    pub fn validate<'a>(&self, input: &'a str) -> Report<'a> {
        let parsed = message::parse(input, self.convention);
        let mut findings = Vec::new();
        let mut record = |rule, remedy| {
            if self.message_severity != Severity::Off {
                findings.push(Finding {
                    rule,
                    severity: self.message_severity,
                    remedy,
                });
            }
        };
        let message = match parsed {
            Ok(message) => {
                self.validate_message(&message, &mut record);
                Some(message)
            }
            Err(issue) => {
                record(issue.rule, issue.remedy);
                None
            }
        };
        if self.issue_severity != Severity::Off {
            static DEFAULT_PATTERN: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
                Policy::issue_pattern(DEFAULT_ISSUE).expect("valid built-in issue pattern")
            });
            if !self
                .issue_pattern
                .as_ref()
                .unwrap_or(&DEFAULT_PATTERN)
                .is_match(input)
            {
                findings.push(Finding {
                    rule: "commit.issue",
                    severity: self.issue_severity,
                    remedy: "Include an issue reference that matches the configured policy.",
                });
            }
        }
        Report { message, findings }
    }

    fn validate_message(
        &self,
        message: &Message<'_>,
        record: &mut impl FnMut(&'static str, &'static str),
    ) {
        let kind = message.kind.to_ascii_lowercase();
        let allowed = if self.allowed_types.is_empty() {
            self.convention != Convention::Angular || ANGULAR_TYPES.contains(&kind.as_str())
        } else {
            self.allowed_types
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(&kind))
        };
        if !allowed {
            record(
                "commit.type",
                "Use a type or intention allowed by the current preset.",
            );
        }
        if self.require_scope && message.scopes.is_empty() {
            record(
                "commit.scope.required",
                "Add a scope in parentheses after the type.",
            );
        }
        if !self.allowed_scopes.is_empty()
            && message
                .scopes
                .iter()
                .any(|scope| !self.allowed_scopes.iter().any(|allowed| allowed == scope))
        {
            record("commit.scope.allowed", "Use the configured scopes.");
        }
        if message.subject.chars().count() > self.max_subject_length {
            record(
                "commit.subject.length",
                "Shorten the subject to the configured maximum.",
            );
        }
        if self.convention == Convention::Angular
            && (message.subject.starts_with(char::is_uppercase) || message.subject.ends_with('.'))
        {
            record(
                "commit.subject.style",
                "Start the Angular summary lowercase and omit the final period.",
            );
        }
        let angular = self.convention == Convention::Angular;
        let body_length: usize = message.body.iter().map(|line| line.chars().count()).sum();
        if (self.require_body && body_length == 0)
            || (angular && (kind != "docs" || body_length != 0) && body_length < 20)
        {
            record("commit.body", "Add a body explaining the change.");
        }
        if self.require_both_breaking_forms && message.breaking_header != message.breaking_footer()
        {
            record(
                "commit.breaking.forms",
                "Include both the header marker and a BREAKING CHANGE trailer.",
            );
        }
        if self.required_trailers.iter().any(|name| {
            !message
                .trailers
                .iter()
                .any(|trailer| name.eq_ignore_ascii_case(trailer.name))
        }) {
            record(
                "commit.trailers",
                "Add the configured trailers after a blank line.",
            );
        }
    }
}

#[derive(Debug)]
pub struct Finding {
    pub rule: &'static str,
    pub severity: Severity,
    pub remedy: &'static str,
}

#[derive(Debug)]
pub struct Report<'a> {
    pub message: Option<Message<'a>>,
    pub findings: Vec<Finding>,
}

#[derive(Default)]
pub struct Template {
    pub kind: String,
    pub scope: Option<String>,
    pub subject: String,
    pub body: Option<String>,
    pub issue: Option<String>,
    pub breaking: Option<String>,
}

impl Template {
    pub fn render(&self, convention: Convention, both_breaking_forms: bool) -> String {
        let scope = self
            .scope
            .as_ref()
            .filter(|scope| !scope.is_empty())
            .map_or_else(String::new, |scope| format!("({scope})"));
        let mut message = if convention == Convention::Gitmoji {
            if scope.is_empty() {
                format!("{} {}", self.kind, self.subject)
            } else {
                format!("{} {scope}: {}", self.kind, self.subject)
            }
        } else {
            let marker = if both_breaking_forms && self.breaking.is_some() {
                "!"
            } else {
                ""
            };
            format!("{}{scope}{marker}: {}", self.kind, self.subject)
        };
        if let Some(body) = &self.body {
            message.push_str("\n\n");
            message.push_str(body);
        }
        if self.breaking.is_some() || self.issue.is_some() {
            message.push_str("\n\n");
            if let Some(breaking) = &self.breaking {
                message.push_str("BREAKING CHANGE: ");
                message.push_str(breaking);
                if self.issue.is_some() {
                    message.push('\n');
                }
            }
            if let Some(issue) = &self.issue {
                message.push_str("Refs: ");
                message.push_str(issue);
            }
        }
        message
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_breaking_forms_independently_and_keeps_trailer_continuations() {
        let default = Policy::default();
        let header = default.validate("feat(api)!: replace the endpoint");
        let footer = default.validate("feat: تغییر رابط\r\n\r\nA body with multiple paragraphs.\r\n\r\nBREAKING-CHANGE: replace the endpoint\r\n    use the new path\r\nRefs #12");
        let header = header.message.expect("conventional header");
        let footer = footer.message.expect("conventional footer");
        assert!(header.breaking_header && !header.breaking_footer());
        assert!(footer.breaking_footer() && !footer.breaking_header);
        assert_eq!(
            footer.trailers[0].value_lines,
            ["replace the endpoint", "    use the new path"]
        );
        assert_eq!(footer.trailers[1].value_lines, ["#12"]);
        assert_eq!(footer.subject, "تغییر رابط");

        let strict = Policy {
            require_both_breaking_forms: true,
            ..default
        };
        assert_eq!(
            strict.validate("feat!: replace it").findings[0].rule,
            "commit.breaking.forms"
        );
        assert!(
            strict
                .validate("feat!: replace it\n\nBREAKING CHANGE: migration")
                .findings
                .is_empty()
        );
    }

    #[test]
    fn applies_presets_required_scopes_and_issue_patterns() {
        let angular = Policy {
            convention: Convention::Angular,
            ..Policy::default()
        };
        assert!(
            angular
                .validate("docs: document policy")
                .findings
                .is_empty()
        );
        assert_eq!(
            angular.validate("fix: repair parsing").findings[0].rule,
            "commit.body"
        );
        assert!(
            angular
                .validate("fix: repair parsing\n\nExplain the previous parsing failure.")
                .findings
                .is_empty()
        );

        let gitmoji = Policy {
            convention: Convention::Gitmoji,
            ..Policy::default()
        };
        for message in [
            "🐛 (api): Fix URL checks",
            ":bug: Fix URL checks",
            "♻️ (api): Simplify data mapping",
        ] {
            assert!(gitmoji.validate(message).findings.is_empty(), "{message}");
        }
        assert_eq!(
            gitmoji.validate("fix: plain header").findings[0].rule,
            "commit.header"
        );

        let custom = Policy {
            convention: Convention::Custom,
            allowed_types: vec!["work".into()],
            allowed_scopes: vec!["core".into(), "test".into()],
            require_scope: true,
            issue_severity: Severity::Error,
            issue_pattern: Some(Policy::issue_pattern("ARL-[1-9][0-9]*").expect("issue regex")),
            ..Policy::default()
        };
        assert!(
            custom
                .validate("work(core,test): cover ARL-42")
                .findings
                .is_empty()
        );
        let failures = custom.validate("fix: cover untrustedARL-42");
        assert_eq!(
            failures
                .findings
                .iter()
                .map(|finding| finding.rule)
                .collect::<Vec<_>>(),
            ["commit.type", "commit.scope.required", "commit.issue"]
        );
    }

    #[test]
    fn keeps_empty_messages_distinct() {
        for raw in ["", "\r\n", "\nfeat: later line"] {
            let report = Policy::default().validate(raw);
            assert!(report.message.is_none());
            assert_eq!(report.findings[0].rule, "commit.empty");
        }
    }
}

//! Read-only release planning over pinned Git evidence.

use crate::{git::ObjectId, history::CommitRecord};
use arlott_domain::{
    commit::{Policy as CommitPolicy, Severity},
    release::{Bump, Channel, Date, Error, Line, Policy, Proposal, Section, Version},
};
use std::cmp::Ordering;

#[derive(Eq, PartialEq)]
pub struct Tag {
    pub name: String,
    pub commit: ObjectId,
    pub annotation: Option<ObjectId>,
}

#[derive(Eq, PartialEq)]
pub struct TagSnapshot {
    pub head: ObjectId,
    pub reachable: Vec<Tag>,
}

pub struct Baseline<'a> {
    pub tag: &'a Tag,
    pub version: Version,
}

pub struct Baselines<'a> {
    pub current: Option<Baseline<'a>>,
    pub stable: Option<Baseline<'a>>,
}

impl Baselines<'_> {
    pub fn change_base(&self) -> Option<&ObjectId> {
        self.stable
            .as_ref()
            .or(self.current.as_ref())
            .map(|entry| &entry.tag.commit)
    }
}

pub struct Options<'a> {
    pub channel: Option<&'a Channel>,
    pub line: Option<Line>,
    pub initial: Option<&'a str>,
    pub explicit: Option<&'a str>,
    pub date: Option<Date>,
}

pub struct Change {
    pub commit: ObjectId,
    pub subject: String,
    pub section: Section,
    pub bump: Bump,
}

pub struct Plan<'a> {
    pub head: ObjectId,
    pub baselines: Baselines<'a>,
    pub version: Option<Version>,
    pub tag: Option<String>,
    pub bump: Bump,
    pub changes: Vec<Change>,
}

#[derive(Debug)]
pub enum Issue {
    Rule(Error),
    Message { commit: ObjectId },
}

impl From<Error> for Issue {
    fn from(error: Error) -> Self {
        Self::Rule(error)
    }
}

pub fn baselines<'a>(
    tags: &'a [Tag],
    policy: &Policy,
    options: &Options<'_>,
) -> Result<Baselines<'a>, Error> {
    let selected: Vec<_> = tags
        .iter()
        .filter_map(|tag| {
            let name = tag.name.strip_prefix(&policy.tag_prefix)?;
            let version = Version::parse(policy.scheme, name).ok()?;
            version
                .accepts(options.channel, options.line)
                .then_some(Baseline { tag, version })
        })
        .collect();
    let stable = highest(
        selected
            .iter()
            .filter(|candidate| candidate.version.stable()),
    )?;
    let current = highest(selected.iter())?;
    Ok(Baselines { current, stable })
}

fn highest<'a, 'b>(
    mut candidates: impl Iterator<Item = &'b Baseline<'a>> + Clone,
) -> Result<Option<Baseline<'a>>, Error>
where
    'a: 'b,
{
    let Some(highest) = candidates.clone().max_by(|left, right| {
        left.version
            .precedence(&right.version)
            .unwrap_or(Ordering::Equal)
    }) else {
        return Ok(None);
    };
    if candidates.any(|candidate| {
        candidate.tag.name != highest.tag.name
            && candidate.version.precedence(&highest.version) == Some(Ordering::Equal)
    }) {
        return Err(Error::AmbiguousTag);
    }
    Ok(Some(Baseline {
        tag: highest.tag,
        version: highest.version.clone(),
    }))
}

pub fn plan<'a>(
    head: ObjectId,
    baselines: Baselines<'a>,
    commits: &[CommitRecord],
    versions: &Policy,
    messages: &CommitPolicy,
    options: &Options<'_>,
) -> Result<Plan<'a>, Issue> {
    let major = baselines
        .stable
        .as_ref()
        .or(baselines.current.as_ref())
        .map(|baseline| baseline.version.major())
        .or_else(|| {
            options
                .initial
                .and_then(|initial| Version::parse(versions.scheme, initial).ok())
                .map(|version| version.major())
        })
        .unwrap_or(1);
    let changes: Vec<_> = commits
        .iter()
        .map(|commit| {
            let invalid = || Issue::Message {
                commit: commit.id.clone(),
            };
            let input = std::str::from_utf8(&commit.message).map_err(|_| invalid())?;
            let report = messages.validate(input);
            if report
                .findings
                .iter()
                .any(|finding| finding.severity == Severity::Error)
            {
                return Err(invalid());
            }
            let parsed = report.message.ok_or_else(invalid)?;
            let (bump, section) = versions.classify(&parsed, major);
            Ok(Change {
                commit: commit.id.clone(),
                subject: parsed.subject.into(),
                section,
                bump,
            })
        })
        .collect::<Result<_, _>>()?;
    let bump = changes
        .iter()
        .map(|change| change.bump)
        .max()
        .unwrap_or_default();
    let has_changes = baselines
        .current
        .as_ref()
        .is_none_or(|baseline| baseline.tag.commit != head);
    let version = versions.propose(Proposal {
        baseline: baselines.current.as_ref().map(|baseline| &baseline.version),
        stable: baselines.stable.as_ref().map(|baseline| &baseline.version),
        initial: options.initial,
        explicit: options.explicit,
        channel: options.channel,
        line: options.line,
        date: options.date,
        bump,
        has_changes,
    })?;
    let tag = version
        .as_ref()
        .map(|version| format!("{}{version}", versions.tag_prefix));
    Ok(Plan {
        head,
        baselines,
        version,
        tag,
        bump,
        changes,
    })
}

//! Version ordering and release classification independent of Git and the clock.

use crate::commit::Message;
pub use jiff::civil::Date;
use semver::{Prerelease, Version as Semver};
use std::{cmp::Ordering, fmt};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scheme {
    Semver,
    Calendar,
    Manual,
}

#[derive(Clone, Debug)]
pub struct Policy {
    pub scheme: Scheme,
    pub tag_prefix: String,
    pub pre_one_breaking: Bump,
    pub minor_types: Vec<String>,
    pub patch_types: Vec<String>,
    pub calendar_zone: String,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            scheme: Scheme::Semver,
            tag_prefix: "v".into(),
            pre_one_breaking: Bump::Minor,
            minor_types: vec!["feat".into(), ":sparkles:".into(), "✨".into()],
            patch_types: vec![
                "fix".into(),
                "perf".into(),
                "revert".into(),
                ":bug:".into(),
                "🐛".into(),
            ],
            calendar_zone: "UTC".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub enum Bump {
    #[default]
    None,
    Patch,
    Minor,
    Major,
}

impl Bump {
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Patch => "patch",
            Self::Minor => "minor",
            Self::Major => "major",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Section {
    Breaking,
    Features,
    Fixes,
    Other,
}

impl Section {
    pub fn name(self) -> &'static str {
        match self {
            Self::Breaking => "Breaking changes",
            Self::Features => "Features",
            Self::Fixes => "Fixes",
            Self::Other => "Other changes",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Version {
    Semantic(Semver),
    Calendar { date: Date, counter: u64 },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Channel(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Line {
    major: u64,
    minor: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidVersion,
    InvalidLine,
    InvalidChannel,
    MissingInitialVersion,
    MissingManualVersion,
    NonIncreasingVersion,
    AmbiguousTag,
    VersionOverflow,
    MissingCalendarDate,
    InvalidMessage,
    ExistingTag,
}

impl Channel {
    pub fn create(value: &str) -> Result<Self, Error> {
        if !value.starts_with(|ch: char| ch.is_ascii_lowercase())
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
            || value == "stable"
        {
            return Err(Error::InvalidChannel);
        }
        Ok(Self(value.into()))
    }

    pub fn name(&self) -> &str {
        &self.0
    }

    fn sequence(&self, version: &Semver) -> Option<u64> {
        let (label, number) = version.pre.as_str().split_once('.')?;
        let counter = number.parse::<u64>().ok()?;
        (label == self.0 && counter > 0 && counter.to_string() == number).then_some(counter)
    }
}

impl Line {
    pub fn create(value: &str) -> Result<Self, Error> {
        let (major, minor) = match value.split_once('.') {
            Some((major, minor)) => (major, Some(minor)),
            None => (value, None),
        };
        let parse = |raw: &str| {
            raw.parse::<u64>()
                .ok()
                .filter(|number| number.to_string() == raw)
                .ok_or(Error::InvalidLine)
        };
        Ok(Self {
            major: parse(major)?,
            minor: minor.map(parse).transpose()?,
        })
    }

    pub fn contains(self, version: &Version) -> bool {
        matches!(version, Version::Semantic(version) if version.major == self.major && self.minor.is_none_or(|minor| version.minor == minor))
    }
}

impl Version {
    pub fn parse(scheme: Scheme, value: &str) -> Result<Self, Error> {
        match scheme {
            Scheme::Semver | Scheme::Manual => value
                .parse()
                .map(Self::Semantic)
                .map_err(|_| Error::InvalidVersion),
            Scheme::Calendar => {
                let (date, count) = value.rsplit_once('.').ok_or(Error::InvalidVersion)?;
                let parsed: Date = date
                    .replace('.', "-")
                    .parse()
                    .map_err(|_| Error::InvalidVersion)?;
                let counter = count.parse::<u64>().map_err(|_| Error::InvalidVersion)?;
                if counter == 0
                    || counter.to_string() != count
                    || parsed.to_string().replace('-', ".") != date
                {
                    return Err(Error::InvalidVersion);
                }
                Ok(Self::Calendar {
                    date: parsed,
                    counter,
                })
            }
        }
    }

    pub fn precedence(&self, other: &Self) -> Option<Ordering> {
        match (self, other) {
            (Self::Semantic(left), Self::Semantic(right)) => Some(left.cmp_precedence(right)),
            (
                Self::Calendar {
                    date: left,
                    counter: a,
                },
                Self::Calendar {
                    date: right,
                    counter: b,
                },
            ) => Some((left, a).cmp(&(right, b))),
            _ => None,
        }
    }

    pub fn major(&self) -> u64 {
        match self {
            Self::Semantic(version) => version.major,
            Self::Calendar { .. } => 1,
        }
    }

    pub fn stable(&self) -> bool {
        match self {
            Self::Semantic(version) => version.pre.is_empty(),
            Self::Calendar { .. } => true,
        }
    }

    pub fn in_channel(&self, channel: &Channel) -> bool {
        match self {
            Self::Semantic(version) => channel.sequence(version).is_some(),
            Self::Calendar { .. } => false,
        }
    }

    pub fn accepts(&self, channel: Option<&Channel>, line: Option<Line>) -> bool {
        (self.stable() || channel.is_some_and(|channel| self.in_channel(channel)))
            && line.is_none_or(|line| line.contains(self))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Semantic(version) => fmt::Display::fmt(version, f),
            Self::Calendar { date, counter } => {
                write!(f, "{}.{counter}", date.to_string().replace('-', "."))
            }
        }
    }
}

impl Policy {
    pub fn classify(&self, message: &Message<'_>, major: u64) -> (Bump, Section) {
        if message.breaking() {
            return (
                if major == 0 {
                    self.pre_one_breaking
                } else {
                    Bump::Major
                },
                Section::Breaking,
            );
        }
        if self
            .minor_types
            .iter()
            .any(|kind| kind.eq_ignore_ascii_case(message.kind))
        {
            return (Bump::Minor, Section::Features);
        }
        if self
            .patch_types
            .iter()
            .any(|kind| kind.eq_ignore_ascii_case(message.kind))
        {
            return (Bump::Patch, Section::Fixes);
        }
        (Bump::None, Section::Other)
    }
}

pub struct Proposal<'a> {
    pub baseline: Option<&'a Version>,
    pub stable: Option<&'a Version>,
    pub initial: Option<&'a str>,
    pub explicit: Option<&'a str>,
    pub channel: Option<&'a Channel>,
    pub line: Option<Line>,
    pub date: Option<Date>,
    pub bump: Bump,
    pub has_changes: bool,
}

impl Policy {
    pub fn propose(&self, input: Proposal<'_>) -> Result<Option<Version>, Error> {
        if self.scheme == Scheme::Calendar && (input.channel.is_some() || input.line.is_some()) {
            return Err(Error::InvalidChannel);
        }
        let proposed = if let Some(value) = input.explicit {
            Version::parse(self.scheme, value)?
        } else if self.scheme == Scheme::Manual {
            return Err(Error::MissingManualVersion);
        } else if input.baseline.is_none() {
            let initial = input.initial.ok_or(Error::MissingInitialVersion)?;
            let version = Version::parse(self.scheme, initial)?;
            if let (Version::Semantic(version), Some(channel)) = (&version, input.channel)
                && version.pre.is_empty()
            {
                Version::Semantic(with_channel(version.clone(), channel, 1)?)
            } else {
                version
            }
        } else if !input.has_changes {
            return Ok(None);
        } else {
            match input.baseline {
                Some(Version::Semantic(current)) => {
                    if let Some(channel) = input.channel {
                        Version::Semantic(channel_version(
                            current,
                            input.stable,
                            channel,
                            input.bump,
                        )?)
                    } else if input.bump == Bump::None {
                        return Ok(None);
                    } else {
                        Version::Semantic(bump(current, input.bump)?)
                    }
                }
                Some(Version::Calendar {
                    date: previous,
                    counter,
                }) => {
                    let date = input.date.ok_or(Error::MissingCalendarDate)?;
                    if date < *previous {
                        return Err(Error::NonIncreasingVersion);
                    }
                    let counter = if date == *previous {
                        counter.checked_add(1).ok_or(Error::VersionOverflow)?
                    } else {
                        1
                    };
                    Version::Calendar { date, counter }
                }
                None => return Err(Error::MissingInitialVersion),
            }
        };
        if input.line.is_some_and(|line| !line.contains(&proposed)) {
            return Err(Error::InvalidLine);
        }
        if input
            .channel
            .map_or(!proposed.stable(), |channel| !proposed.in_channel(channel))
        {
            return Err(Error::InvalidChannel);
        }
        if input
            .baseline
            .is_some_and(|baseline| proposed.precedence(baseline) != Some(Ordering::Greater))
        {
            return Err(Error::NonIncreasingVersion);
        }
        Ok(Some(proposed))
    }
}

pub(crate) fn bump(current: &Semver, bump: Bump) -> Result<Semver, Error> {
    match bump {
        Bump::None => Ok(Semver::new(current.major, current.minor, current.patch)),
        Bump::Patch => Ok(Semver::new(
            current.major,
            current.minor,
            current.patch.checked_add(1).ok_or(Error::VersionOverflow)?,
        )),
        Bump::Minor => Ok(Semver::new(
            current.major,
            current.minor.checked_add(1).ok_or(Error::VersionOverflow)?,
            0,
        )),
        Bump::Major => Ok(Semver::new(
            current.major.checked_add(1).ok_or(Error::VersionOverflow)?,
            0,
            0,
        )),
    }
}

fn channel_version(
    current: &Semver,
    stable: Option<&Version>,
    channel: &Channel,
    requested: Bump,
) -> Result<Semver, Error> {
    if current.pre.is_empty() {
        return with_channel(bump(current, requested.max(Bump::Patch))?, channel, 1);
    }
    let core = bump(current, Bump::None)?;
    if let Some(Version::Semantic(stable)) = stable {
        let next = bump(stable, requested.max(Bump::Patch))?;
        if next.cmp_precedence(&core) == Ordering::Greater {
            return with_channel(next, channel, 1);
        }
    }
    let sequence = channel
        .sequence(current)
        .and_then(|number| number.checked_add(1))
        .ok_or(Error::VersionOverflow)?;
    with_channel(core, channel, sequence)
}

fn with_channel(mut version: Semver, channel: &Channel, number: u64) -> Result<Semver, Error> {
    version.pre = Prerelease::new(&format!("{}.{}", channel.name(), number))
        .map_err(|_| Error::InvalidChannel)?;
    Ok(version)
}

//! Typed workflow routes and guards. This module does not execute effects.

mod presets;

use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Profile {
    Gitflow,
    GitHub,
    GitLab,
    Trunk,
    Custom,
}

impl Profile {
    pub fn name(self) -> &'static str {
        match self {
            Self::Gitflow => "gitflow",
            Self::GitHub => "github-flow",
            Self::GitLab => "gitlab-flow",
            Self::Trunk => "trunk",
            Self::Custom => "custom",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Matcher {
    Exact(String),
    Prefix(String),
}

impl Matcher {
    pub fn accepts(&self, branch: &str) -> bool {
        match self {
            Self::Exact(name) => name == branch,
            Self::Prefix(prefix) => branch.starts_with(prefix),
        }
    }

    fn overlaps(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Exact(name), other) | (other, Self::Exact(name)) => other.accepts(name),
            (Self::Prefix(left), Self::Prefix(right)) => {
                left.starts_with(right) || right.starts_with(left)
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Role {
    pub matcher: Matcher,
    pub priority: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Guard {
    FreshRefs,
    CleanIndex,
    StagedChanges,
    CompleteHistory,
    ValidHistory,
    TrustedPolicy,
    ApprovedReview,
    VerifiedLanding,
}

impl Guard {
    pub fn name(self) -> &'static str {
        match self {
            Self::FreshRefs => "fresh-refs",
            Self::CleanIndex => "clean-index",
            Self::StagedChanges => "staged-changes",
            Self::CompleteHistory => "complete-history",
            Self::ValidHistory => "valid-history",
            Self::TrustedPolicy => "trusted-policy",
            Self::ApprovedReview => "approved-review",
            Self::VerifiedLanding => "verified-landing",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::FreshRefs,
            Self::CleanIndex,
            Self::StagedChanges,
            Self::CompleteHistory,
            Self::ValidHistory,
            Self::TrustedPolicy,
            Self::ApprovedReview,
            Self::VerifiedLanding,
        ]
        .into_iter()
        .find(|guard| guard.name() == name)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    CreateBranch,
    CheckoutBranch,
    Push,
    OpenReview,
    VerifyReview,
    Merge,
    VerifyLanding,
    Tag,
    BackMerge,
    CherryPick,
    Commit,
}

impl Step {
    pub fn name(self) -> &'static str {
        match self {
            Self::CreateBranch => "create-branch",
            Self::CheckoutBranch => "checkout-branch",
            Self::Push => "push",
            Self::OpenReview => "open-review",
            Self::VerifyReview => "verify-review",
            Self::Merge => "merge",
            Self::VerifyLanding => "verify-landing",
            Self::Tag => "tag",
            Self::BackMerge => "back-merge",
            Self::CherryPick => "cherry-pick",
            Self::Commit => "commit",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::CreateBranch,
            Self::CheckoutBranch,
            Self::Push,
            Self::OpenReview,
            Self::VerifyReview,
            Self::Merge,
            Self::VerifyLanding,
            Self::Tag,
            Self::BackMerge,
            Self::CherryPick,
            Self::Commit,
        ]
        .into_iter()
        .find(|step| step.name() == name)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Local,
    PullRequest,
    AutoMerge,
    Manual,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::PullRequest => "pull-request",
            Self::AutoMerge => "auto-merge",
            Self::Manual => "manual",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::Local,
            Self::PullRequest,
            Self::AutoMerge,
            Self::Manual,
        ]
        .into_iter()
        .find(|mode| mode.name() == name)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Strategy {
    FastForward,
    MergeCommit,
    NoFastForward,
    Squash,
    Rebase,
}

impl Strategy {
    pub fn name(self) -> &'static str {
        match self {
            Self::FastForward => "fast-forward-only",
            Self::MergeCommit => "merge-commit",
            Self::NoFastForward => "no-fast-forward",
            Self::Squash => "squash",
            Self::Rebase => "rebase",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::FastForward,
            Self::MergeCommit,
            Self::NoFastForward,
            Self::Squash,
            Self::Rebase,
        ]
        .into_iter()
        .find(|strategy| strategy.name() == name)
    }
}

#[derive(Clone, Debug)]
pub struct MergePolicy {
    pub target: Option<String>,
    pub mode: Mode,
    pub strategy: Strategy,
    pub approval_threshold: u64,
    pub required_checks: Vec<String>,
    pub cleanup: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FollowUp {
    Integration,
    ActiveReleaseOrIntegration,
}

#[derive(Clone, Debug)]
pub struct Route {
    pub action: String,
    pub source: String,
    pub target: String,
    pub guards: Vec<Guard>,
    pub steps: Vec<Step>,
    pub merge: Option<MergePolicy>,
    pub follow_up: Option<FollowUp>,
}

pub struct Settings {
    pub profile: Profile,
    pub production: Option<String>,
    pub development: Option<String>,
    pub roles: BTreeMap<String, Role>,
    pub routes: Vec<Route>,
    pub merge: BTreeMap<String, MergePolicy>,
    pub allow_direct_trunk: bool,
    pub protected: BTreeSet<String>,
}

pub struct Graph {
    profile: Profile,
    roles: BTreeMap<String, Role>,
    routes: BTreeMap<String, Route>,
    protected: BTreeSet<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidRole,
    OverlappingRoles,
    InvalidRoute,
    DuplicateAction,
    UnknownAction,
    WrongSourceRole,
    WrongTargetRole,
    AmbiguousTarget,
    MissingTarget,
    SameBranch,
    TargetExists,
    FollowUpAmbiguous,
    GuardBlocked,
    MissingRemote,
    ProtectedTarget,
}

impl Graph {
    pub fn compile(settings: Settings) -> Result<Self, Error> {
        let profile = settings.profile;
        let mut roles = presets::roles(&settings);
        roles.extend(settings.roles);
        for (index, (_, role)) in roles.iter().enumerate() {
            let valid = match &role.matcher {
                Matcher::Exact(name) => valid_ref(name),
                Matcher::Prefix(prefix) => {
                    !prefix.is_empty() && valid_ref(&format!("{prefix}example"))
                }
            };
            if !valid {
                return Err(Error::InvalidRole);
            }
            if roles.values().skip(index + 1).any(|other| {
                role.priority == other.priority && role.matcher.overlaps(&other.matcher)
            }) {
                return Err(Error::OverlappingRoles);
            }
        }

        let protected = settings.protected;
        if protected.iter().any(|branch| !valid_ref(branch)) {
            return Err(Error::InvalidRoute);
        }
        let routes = if profile == Profile::Custom {
            settings.routes
        } else if settings.routes.is_empty() {
            presets::routes(profile, settings.allow_direct_trunk, &roles)
        } else {
            return Err(Error::InvalidRoute);
        };
        let mut by_action = BTreeMap::new();
        for mut route in routes {
            if route.action.trim().is_empty()
                || !roles.contains_key(&route.source)
                || !roles.contains_key(&route.target)
                || route.steps.is_empty()
            {
                return Err(Error::InvalidRoute);
            }
            let family = route.action.split('.').next().unwrap_or_default();
            let configured = settings
                .merge
                .get(&route.action)
                .or_else(|| settings.merge.get(family));
            if (route.merge.is_some() || route.steps.contains(&Step::Merge))
                && let Some(policy) = configured
            {
                route.merge = Some(policy.clone());
            }
            if route.steps.contains(&Step::Merge) && route.merge.is_none() {
                return Err(Error::InvalidRoute);
            }
            if let Some(policy) = &route.merge
                && let Some(target) = &policy.target
                && !roles[&route.target].matcher.accepts(target)
            {
                return Err(Error::WrongTargetRole);
            }
            require(&mut route.guards, Guard::FreshRefs);
            require(&mut route.guards, Guard::TrustedPolicy);
            if route.steps.contains(&Step::Merge) {
                require(&mut route.guards, Guard::CompleteHistory);
                require(&mut route.guards, Guard::ValidHistory);
            }
            if let Some(merge) = &route.merge
                && (matches!(merge.mode, Mode::PullRequest | Mode::AutoMerge)
                    || merge.approval_threshold > 0
                    || !merge.required_checks.is_empty())
            {
                require(&mut route.guards, Guard::ApprovedReview);
            }
            if route.steps.contains(&Step::Tag) {
                require(&mut route.guards, Guard::VerifiedLanding);
            }
            if by_action.insert(route.action.clone(), route).is_some() {
                return Err(Error::DuplicateAction);
            }
        }
        Ok(Self {
            profile,
            roles,
            routes: by_action,
            protected,
        })
    }

    pub fn profile(&self) -> Profile {
        self.profile
    }

    pub fn protected(&self) -> impl Iterator<Item = &str> {
        self.protected.iter().map(String::as_str)
    }

    pub fn is_protected(&self, branch: &str) -> bool {
        self.protected.contains(branch)
    }

    pub fn branch_for_role<'a>(
        &self,
        role: &str,
        existing: impl Iterator<Item = &'a str>,
    ) -> Result<&'a str, Error> {
        let definition = self.roles.get(role).ok_or(Error::InvalidRole)?;
        let branch = single(existing.filter(|name| self.role_for(name) == Some(role)))?;
        if definition.matcher.accepts(branch) {
            Ok(branch)
        } else {
            Err(Error::WrongTargetRole)
        }
    }

    pub fn routes(&self) -> impl Iterator<Item = &Route> {
        self.routes.values()
    }

    pub fn route(&self, action: &str) -> Result<&Route, Error> {
        self.routes.get(action).ok_or(Error::UnknownAction)
    }

    pub fn role_for(&self, branch: &str) -> Option<&str> {
        self.roles
            .iter()
            .filter(|(_, role)| role.matcher.accepts(branch))
            .max_by_key(|(_, role)| role.priority)
            .map(|(name, _)| name.as_str())
    }

    pub fn select_target<'a>(
        &'a self,
        route: &'a Route,
        requested: Option<&'a str>,
        existing: impl Iterator<Item = &'a str>,
    ) -> Result<&'a str, Error> {
        let configured = route
            .merge
            .as_ref()
            .and_then(|merge| merge.target.as_deref());
        if let (Some(configured), Some(requested)) = (configured, requested)
            && requested != configured
        {
            return Err(Error::WrongTargetRole);
        }
        if let Some(explicit) = configured.or(requested) {
            return if valid_ref(explicit) && self.role_for(explicit) == Some(&route.target) {
                Ok(explicit)
            } else {
                Err(Error::WrongTargetRole)
            };
        }

        match &self
            .roles
            .get(&route.target)
            .ok_or(Error::InvalidRoute)?
            .matcher
        {
            Matcher::Exact(name) => {
                if self.role_for(name) == Some(&route.target) {
                    Ok(name)
                } else {
                    Err(Error::WrongTargetRole)
                }
            }
            Matcher::Prefix(_) if route.steps.contains(&Step::CreateBranch) => {
                Err(Error::MissingTarget)
            }
            Matcher::Prefix(_) => {
                single(existing.filter(|name| self.role_for(name) == Some(&route.target)))
            }
        }
    }

    pub fn integration<'a>(
        &'a self,
        existing: impl Iterator<Item = &'a str>,
    ) -> Result<&'a str, Error> {
        single(existing.filter(|name| self.role_for(name) == Some("development")))
    }
}

fn single<'a>(mut matches: impl Iterator<Item = &'a str>) -> Result<&'a str, Error> {
    let first = matches.next().ok_or(Error::MissingTarget)?;
    if matches.next().is_some() {
        return Err(Error::AmbiguousTarget);
    }
    Ok(first)
}

fn require(guards: &mut Vec<Guard>, guard: Guard) {
    if !guards.contains(&guard) {
        guards.push(guard);
    }
}

fn valid_ref(branch: &str) -> bool {
    crate::branch::check(branch) != Err(crate::branch::BranchViolation::RefSyntax)
}

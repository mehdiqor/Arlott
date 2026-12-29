//! Read-only planning of a guarded workflow route against observed Git facts.

use crate::git::{Head, ObjectId, RepositorySnapshot};
use arlott_domain::workflow::{
    Error, FollowUp, Graph, Guard, MergePolicy, Mode, Profile, Route, Step, Strategy,
};
use std::{collections::BTreeMap, path::PathBuf};

pub struct ExpectedRef {
    pub branch: String,
    pub current: Option<ObjectId>,
}

pub struct PlannedStep {
    pub id: String,
    pub effect: Effect,
    pub depends_on: Option<String>,
    pub guards: Vec<Guard>,
    pub branch: String,
    pub strategy: Option<Strategy>,
}

impl PlannedStep {
    pub fn impact(
        &self,
    ) -> (
        &'static [&'static str],
        Option<&'static str>,
        Option<&'static str>,
    ) {
        let (writes, risk, compensation): (&[&str], Option<&str>, Option<&str>) = match self.effect
        {
            Effect::Builtin(Step::CreateBranch) => (
                &["local-ref"],
                Some("branch creation"),
                Some("remove the created ref if its tip and ownership still match"),
            ),
            Effect::Builtin(Step::CheckoutBranch) => (
                &["head", "index", "worktree"],
                Some("checkout changes"),
                Some("return to the previous checkout if it can be done without losing work"),
            ),
            Effect::Builtin(Step::Commit | Step::CherryPick) => {
                (&["local-ref", "index"], Some("local history changes"), None)
            }
            Effect::Builtin(Step::Push) => (&["remote-ref"], Some("remote ref changes"), None),
            Effect::Builtin(Step::OpenReview) => (&["review"], Some("review creation"), None),
            Effect::Builtin(Step::Merge | Step::BackMerge) | Effect::Sync => {
                (&["target-ref"], Some("history changes and conflicts"), None)
            }
            Effect::Builtin(Step::Tag) => (&["tag"], Some("release tag creation"), None),
            _ => (&[], None, None),
        };
        (writes, risk, compensation)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Effect {
    Builtin(Step),
    AwaitManualMerge,
    Sync,
}

impl Effect {
    pub fn name(self) -> &'static str {
        match self {
            Self::Builtin(step) => step.name(),
            Self::AwaitManualMerge => "await-manual-merge",
            Self::Sync => "sync",
        }
    }
}

pub struct Plan {
    pub profile: Profile,
    pub action: String,
    pub source: String,
    pub target: String,
    pub repository: PathBuf,
    pub worktree: PathBuf,
    pub remote: Option<String>,
    pub policy_digest: String,
    pub expected_refs: Vec<ExpectedRef>,
    pub guards: Vec<Guard>,
    pub steps: Vec<PlannedStep>,
    pub merge: Option<MergePolicy>,
    pub protected_targets: Vec<String>,
}

pub struct Facts<'a> {
    pub snapshot: &'a RepositorySnapshot,
    pub branches: &'a BTreeMap<String, ObjectId>,
    pub staged_changes: bool,
    pub remote: Option<&'a str>,
    pub policy_digest: &'a str,
}

pub fn plan(
    graph: &Graph,
    action: &str,
    requested_target: Option<&str>,
    facts: Facts<'_>,
) -> Result<Plan, Error> {
    let route = graph.route(action)?;
    let snapshot = facts.snapshot;
    let Some(worktree) = &snapshot.location.worktree else {
        return Err(Error::GuardBlocked);
    };
    let Head::Branch { name, commit } = &snapshot.head else {
        return Err(Error::WrongSourceRole);
    };
    if graph.role_for(name) != Some(&route.source) {
        return Err(Error::WrongSourceRole);
    }
    if facts.branches.get(name) != Some(commit)
        || snapshot.index.iter().any(|entry| entry.stage != 0)
        || snapshot.shallow && route.guards.contains(&Guard::CompleteHistory)
        || facts.staged_changes && route.guards.contains(&Guard::CleanIndex)
        || !facts.staged_changes && route.guards.contains(&Guard::StagedChanges)
    {
        return Err(Error::GuardBlocked);
    }

    let target = graph.select_target(
        route,
        requested_target,
        facts.branches.keys().map(String::as_str),
    )?;
    let creates_branch = route.steps.contains(&Step::CreateBranch);
    if name == target
        && route
            .steps
            .iter()
            .any(|step| matches!(step, Step::Merge | Step::CherryPick | Step::CreateBranch))
    {
        return Err(Error::SameBranch);
    }
    let target_commit = facts.branches.get(target);
    match (creates_branch, target_commit) {
        (true, Some(_)) => return Err(Error::TargetExists),
        (false, None) => return Err(Error::MissingTarget),
        _ => {}
    }

    let follow_up = follow_up(graph, route, facts.branches)?;
    let mut expected = BTreeMap::from([
        (name.clone(), Some(commit.clone())),
        (target.to_owned(), target_commit.cloned()),
    ]);
    if let Some(branch) = follow_up {
        expected.insert(branch.to_owned(), facts.branches.get(branch).cloned());
    }
    let expected_refs = expected
        .into_iter()
        .map(|(branch, current)| ExpectedRef { branch, current })
        .collect();
    let mut planned = steps(route, name, target, follow_up);
    for step in &mut planned {
        step.strategy = match step.effect {
            Effect::Builtin(Step::Merge | Step::BackMerge) => {
                route.merge.as_ref().map(|merge| merge.strategy)
            }
            _ => None,
        };
    }
    if planned.iter().any(|step| {
        matches!(step.effect, Effect::Builtin(Step::BackMerge))
            && step.strategy == Some(Strategy::Rebase)
    }) {
        return Err(Error::InvalidRoute);
    }
    let protected_targets: Vec<String> = graph.protected().map(str::to_owned).collect();
    let local_mode = route
        .merge
        .as_ref()
        .is_none_or(|merge| merge.mode == Mode::Local);
    if planned.iter().any(|step| {
        graph.is_protected(&step.branch)
            && match step.effect {
                Effect::Builtin(
                    Step::Commit | Step::CherryPick | Step::BackMerge | Step::CreateBranch,
                ) => true,
                Effect::Builtin(Step::Merge) => local_mode,
                _ => false,
            }
    }) {
        return Err(Error::ProtectedTarget);
    }
    let steps = planned;
    let needs_remote = steps.iter().any(|step| {
        matches!(
            step.effect,
            Effect::Builtin(Step::Push | Step::OpenReview | Step::VerifyReview)
        )
    }) || route.guards.contains(&Guard::ApprovedReview);
    let remote = match facts.remote {
        Some(remote) if snapshot.remotes.iter().any(|name| name == remote) => {
            Some(remote.to_owned())
        }
        Some(_) => return Err(Error::MissingRemote),
        None if needs_remote => {
            let [remote] = snapshot.remotes.as_slice() else {
                return Err(Error::MissingRemote);
            };
            Some(remote.clone())
        }
        None => None,
    };
    Ok(Plan {
        profile: graph.profile(),
        action: route.action.clone(),
        source: name.clone(),
        target: target.into(),
        repository: snapshot.location.common_dir.clone(),
        worktree: worktree.clone(),
        remote,
        policy_digest: facts.policy_digest.into(),
        expected_refs,
        guards: route.guards.clone(),
        steps,
        merge: route.merge.clone(),
        protected_targets,
    })
}

/// Build a local sync transition from the repository's integration or production branch.
pub fn plan_sync(
    graph: &Graph,
    requested_source: Option<&str>,
    strategy: Strategy,
    policy_digest: &str,
    snapshot: &RepositorySnapshot,
    branches: &BTreeMap<String, ObjectId>,
    dirty: bool,
) -> Result<Plan, Error> {
    let Some(worktree) = &snapshot.location.worktree else {
        return Err(Error::GuardBlocked);
    };
    let Head::Branch {
        name: target,
        commit,
    } = &snapshot.head
    else {
        return Err(Error::WrongSourceRole);
    };
    if graph.is_protected(target) {
        return Err(Error::ProtectedTarget);
    }
    if branches.get(target) != Some(commit)
        || dirty
        || snapshot.index.iter().any(|entry| entry.stage != 0)
    {
        return Err(Error::GuardBlocked);
    }
    let source = match requested_source {
        Some(source) => {
            if crate::workflow::valid_branch(source)
                && source != target
                && branches.contains_key(source)
            {
                source.to_owned()
            } else {
                return Err(Error::WrongTargetRole);
            }
        }
        None => {
            let keys: Vec<&str> = branches.keys().map(String::as_str).collect();
            match graph.integration(keys.iter().copied()) {
                Ok(branch) => branch.to_owned(),
                Err(Error::MissingTarget) => graph
                    .branch_for_role("production", keys.iter().copied())
                    .map(str::to_owned)
                    .map_err(|_| Error::MissingTarget)?,
                Err(error) => return Err(error),
            }
        }
    };
    if source == *target {
        return Err(Error::SameBranch);
    }
    let source_commit = branches.get(&source).ok_or(Error::MissingTarget)?.clone();
    let protected_targets: Vec<String> = graph.protected().map(str::to_owned).collect();
    let merge = MergePolicy {
        target: None,
        mode: Mode::Local,
        strategy,
        approval_threshold: 0,
        required_checks: Vec::new(),
        cleanup: false,
    };
    let step = PlannedStep {
        id: "1-sync".to_owned(),
        effect: Effect::Sync,
        depends_on: None,
        guards: vec![Guard::FreshRefs, Guard::TrustedPolicy],
        branch: target.clone(),
        strategy: Some(strategy),
    };
    Ok(Plan {
        profile: graph.profile(),
        action: "sync".to_owned(),
        source: source.clone(),
        target: target.clone(),
        repository: snapshot.location.common_dir.clone(),
        worktree: worktree.clone(),
        remote: None,
        policy_digest: policy_digest.to_owned(),
        expected_refs: vec![
            ExpectedRef {
                branch: target.clone(),
                current: Some(commit.clone()),
            },
            ExpectedRef {
                branch: source,
                current: Some(source_commit),
            },
        ],
        guards: vec![Guard::FreshRefs, Guard::TrustedPolicy],
        steps: vec![step],
        merge: Some(merge),
        protected_targets,
    })
}

/// Build a local commit plan for staged changes on the current branch.
pub fn plan_commit(
    graph: &Graph,
    policy_digest: &str,
    snapshot: &RepositorySnapshot,
    branches: &BTreeMap<String, ObjectId>,
    staged: bool,
) -> Result<Plan, Error> {
    let Some(worktree) = &snapshot.location.worktree else {
        return Err(Error::GuardBlocked);
    };
    let Head::Branch { name, commit } = &snapshot.head else {
        return Err(Error::WrongSourceRole);
    };
    if graph.is_protected(name) {
        return Err(Error::ProtectedTarget);
    }
    if branches.get(name) != Some(commit)
        || snapshot.index.iter().any(|entry| entry.stage != 0)
        || !staged
    {
        return Err(Error::GuardBlocked);
    }
    let step = PlannedStep {
        id: "1-commit".to_owned(),
        effect: Effect::Builtin(Step::Commit),
        depends_on: None,
        guards: vec![Guard::FreshRefs, Guard::TrustedPolicy, Guard::StagedChanges],
        branch: name.clone(),
        strategy: None,
    };
    Ok(Plan {
        profile: graph.profile(),
        action: "commit".to_owned(),
        source: name.clone(),
        target: name.clone(),
        repository: snapshot.location.common_dir.clone(),
        worktree: worktree.clone(),
        remote: None,
        policy_digest: policy_digest.to_owned(),
        expected_refs: vec![ExpectedRef {
            branch: name.clone(),
            current: Some(commit.clone()),
        }],
        guards: vec![Guard::FreshRefs, Guard::TrustedPolicy, Guard::StagedChanges],
        steps: vec![step],
        merge: None,
        protected_targets: graph.protected().map(str::to_owned).collect(),
    })
}

/// Replace the planned merge strategy for a local merge transition.
pub fn with_strategy(mut plan: Plan, strategy: Strategy) -> Result<Plan, Error> {
    let Some(merge) = plan.merge.as_mut() else {
        return Err(Error::InvalidRoute);
    };
    if merge.mode != Mode::Local
        || !plan
            .steps
            .iter()
            .any(|step| matches!(step.effect, Effect::Builtin(Step::Merge | Step::BackMerge)))
        || (strategy == Strategy::Rebase
            && plan
                .steps
                .iter()
                .any(|step| matches!(step.effect, Effect::Builtin(Step::BackMerge))))
    {
        return Err(Error::InvalidRoute);
    }
    merge.strategy = strategy;
    for step in &mut plan.steps {
        if matches!(step.effect, Effect::Builtin(Step::Merge | Step::BackMerge)) {
            step.strategy = Some(strategy);
        }
    }
    Ok(plan)
}

fn valid_branch(branch: &str) -> bool {
    arlott_domain::branch::check(branch) != Err(arlott_domain::branch::BranchViolation::RefSyntax)
}

fn follow_up<'a>(
    graph: &'a Graph,
    route: &Route,
    branches: &'a BTreeMap<String, ObjectId>,
) -> Result<Option<&'a str>, Error> {
    let Some(follow_up) = route.follow_up else {
        return Ok(None);
    };
    if follow_up == FollowUp::ActiveReleaseOrIntegration {
        let mut releases = branches
            .keys()
            .map(String::as_str)
            .filter(|branch| graph.role_for(branch) == Some("release"));
        if let Some(release) = releases.next() {
            if releases.next().is_some() {
                return Err(Error::FollowUpAmbiguous);
            }
            return Ok(Some(release));
        }
    }
    graph
        .integration(branches.keys().map(String::as_str))
        .map(Some)
}

fn steps(route: &Route, source: &str, target: &str, follow_up: Option<&str>) -> Vec<PlannedStep> {
    let mut ordered: Vec<PlannedStep> = Vec::new();
    let mut append = |effect: Effect, branch: &str| {
        let id = format!("{}-{}", ordered.len() + 1, effect.name());
        let depends_on = ordered.last().map(|previous| previous.id.clone());
        let mut guards = Vec::new();
        if matches!(
            effect,
            Effect::Builtin(Step::Merge | Step::Tag | Step::BackMerge)
        ) && route.guards.contains(&Guard::ApprovedReview)
        {
            guards.push(Guard::ApprovedReview);
        }
        if matches!(effect, Effect::Builtin(Step::Tag | Step::BackMerge)) {
            guards.push(Guard::VerifiedLanding);
        }
        ordered.push(PlannedStep {
            id,
            effect,
            depends_on,
            guards,
            branch: branch.into(),
            strategy: None,
        });
    };
    for step in &route.steps {
        match (step, route.merge.as_ref().map(|merge| merge.mode)) {
            (Step::Merge, Some(Mode::PullRequest | Mode::AutoMerge)) => {
                for effect in [
                    Step::Push,
                    Step::OpenReview,
                    Step::VerifyReview,
                    Step::Merge,
                ] {
                    append(
                        Effect::Builtin(effect),
                        if effect == Step::Push { source } else { target },
                    );
                }
            }
            (Step::Merge, Some(Mode::Manual)) => append(Effect::AwaitManualMerge, target),
            (Step::BackMerge, _) => append(Effect::Builtin(*step), follow_up.unwrap_or(target)),
            (Step::Push, _) => append(Effect::Builtin(*step), source),
            _ => append(Effect::Builtin(*step), target),
        }
    }
    ordered
}

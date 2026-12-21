//! Read-only planning of a guarded workflow route against observed Git facts.

use crate::git::{Head, ObjectId, RepositorySnapshot};
use arlott_domain::workflow::{
    Error, FollowUp, Graph, Guard, MergePolicy, Mode, Profile, Route, Step,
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
            Effect::Builtin(Step::Merge | Step::BackMerge) => {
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
}

impl Effect {
    pub fn name(self) -> &'static str {
        match self {
            Self::Builtin(step) => step.name(),
            Self::AwaitManualMerge => "await-manual-merge",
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
    let steps = steps(route, name, target, follow_up);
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
    })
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

use super::{
    FollowUp, Guard, Matcher, MergePolicy, Mode, Profile, Role, Route, Settings, Step, Strategy,
};
use std::collections::BTreeMap;

pub(super) fn roles(settings: &Settings) -> BTreeMap<String, Role> {
    let mut roles = BTreeMap::new();
    for (role, branch) in [
        ("production", settings.production.as_ref()),
        ("development", settings.development.as_ref()),
    ] {
        if let Some(branch) = branch {
            roles.insert(
                role.into(),
                Role {
                    matcher: Matcher::Exact(branch.clone()),
                    priority: 0,
                },
            );
        }
    }
    if settings.profile != Profile::Custom {
        for role in ["feature", "hotfix", "release"] {
            roles.insert(
                role.into(),
                Role {
                    matcher: Matcher::Prefix(format!("{role}/")),
                    priority: 0,
                },
            );
        }
    }
    roles
}

pub(super) fn routes(
    profile: Profile,
    direct_trunk: bool,
    roles: &BTreeMap<String, Role>,
) -> Vec<Route> {
    let feature_base = if profile == Profile::Gitflow {
        "development"
    } else {
        "production"
    };
    let feature_mode = match profile {
        Profile::GitHub | Profile::GitLab => Mode::PullRequest,
        _ => Mode::Local,
    };
    let mut routes = vec![
        start("feature.start", feature_base, "feature"),
        finish(
            "feature.finish",
            "feature",
            feature_base,
            feature_mode,
            None,
        ),
        start("hotfix.start", "production", "hotfix"),
        finish(
            "hotfix.finish",
            "hotfix",
            "production",
            if profile == Profile::Trunk {
                Mode::Local
            } else {
                Mode::PullRequest
            },
            (profile == Profile::Gitflow).then_some(FollowUp::ActiveReleaseOrIntegration),
        ),
    ];
    match profile {
        Profile::Gitflow => routes.extend([
            start("release.start", "development", "release"),
            finish(
                "release.finish",
                "release",
                "production",
                Mode::PullRequest,
                Some(FollowUp::Integration),
            ),
        ]),
        Profile::GitHub => routes.push(tag("release.finish", "production")),
        Profile::GitLab => {
            routes.push(tag("release.finish", "production"));
            if roles.contains_key("environment") {
                routes.push(finish(
                    "promote",
                    "production",
                    "environment",
                    Mode::PullRequest,
                    None,
                ));
            }
            if roles.contains_key("maintenance") {
                routes.push(backport());
            }
        }
        Profile::Trunk => {
            routes.extend([
                start("release.start", "production", "release"),
                tag("release.finish", "production"),
            ]);
            if roles.contains_key("maintenance") {
                routes.extend([
                    start("maintenance.release", "maintenance", "release"),
                    backport(),
                ]);
            }
            if direct_trunk {
                routes.push(action(
                    "trunk.commit",
                    "production",
                    "production",
                    &[Guard::StagedChanges],
                    &[Step::Commit],
                ));
            }
        }
        Profile::Custom => return Vec::new(),
    }
    routes
}

fn action(action: &str, source: &str, target: &str, guards: &[Guard], steps: &[Step]) -> Route {
    Route {
        action: action.into(),
        source: source.into(),
        target: target.into(),
        guards: guards.into(),
        steps: steps.into(),
        merge: None,
        follow_up: None,
    }
}

fn start(name: &str, source: &str, target: &str) -> Route {
    action(
        name,
        source,
        target,
        &[Guard::CleanIndex],
        &[Step::CreateBranch, Step::CheckoutBranch],
    )
}

fn finish(
    name: &str,
    source: &str,
    target: &str,
    mode: Mode,
    follow_up: Option<FollowUp>,
) -> Route {
    let mut route = action(
        name,
        source,
        target,
        &[Guard::CleanIndex],
        &[Step::Merge, Step::VerifyLanding],
    );
    route.merge = Some(MergePolicy {
        target: None,
        mode,
        strategy: if mode == Mode::Local {
            Strategy::NoFastForward
        } else {
            Strategy::MergeCommit
        },
        approval_threshold: 0,
        required_checks: Vec::new(),
        cleanup: false,
    });
    if matches!(source, "hotfix" | "release") {
        route.steps.push(Step::Tag);
    }
    if follow_up.is_some() {
        route.steps.push(Step::BackMerge);
    }
    route.follow_up = follow_up;
    route
}

fn tag(name: &str, source: &str) -> Route {
    action(
        name,
        source,
        source,
        &[Guard::CompleteHistory, Guard::ApprovedReview],
        &[Step::VerifyLanding, Step::Tag],
    )
}

fn backport() -> Route {
    action(
        "backport",
        "production",
        "maintenance",
        &[
            Guard::CleanIndex,
            Guard::CompleteHistory,
            Guard::ValidHistory,
        ],
        &[Step::CherryPick],
    )
}

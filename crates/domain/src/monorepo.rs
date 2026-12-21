//! Deterministic dependency ordering and version propagation.

use crate::release::{Bump, bump};
pub use semver::{Version, VersionReq};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Strategy {
    Fixed,
    Grouped,
    Independent,
}

impl Strategy {
    pub fn name(self) -> &'static str {
        match self {
            Self::Fixed => "fixed",
            Self::Grouped => "grouped",
            Self::Independent => "independent",
        }
    }
}

pub struct Project {
    pub name: String,
    pub version: Version,
    pub group: Option<String>,
    pub changes: Bump,
}

pub struct Edge {
    pub consumer: String,
    pub dependency: String,
    pub requirement: Option<VersionReq>,
    pub previous: Option<String>,
    pub manifest: String,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Reason {
    CommitChanges,
    SharedVersionGroup(String),
    DependencyRange(String),
}

pub struct Upgrade {
    pub name: String,
    pub current: Version,
    pub proposed: Version,
    pub bump: Bump,
    pub reasons: BTreeSet<Reason>,
}

pub struct RangeUpdate {
    pub consumer: String,
    pub dependency: String,
    pub manifest: String,
    pub previous: String,
    pub required: Version,
}

pub struct Plan {
    pub projects: Vec<Upgrade>,
    pub range_updates: Vec<RangeUpdate>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Error {
    DuplicateProject(String),
    UnknownProject(String),
    InvalidRange {
        consumer: String,
        dependency: String,
    },
    Cycle(Vec<String>),
    Overflow(String),
}

pub fn plan(projects: &[Project], edges: &[Edge], strategy: Strategy) -> Result<Plan, Error> {
    let mut by_name = BTreeMap::new();
    for (index, project) in projects.iter().enumerate() {
        if by_name.insert(project.name.as_str(), index).is_some() {
            return Err(Error::DuplicateProject(project.name.clone()));
        }
    }

    let mut references = Vec::with_capacity(edges.len());
    let mut required = vec![BTreeSet::new(); projects.len()];
    for edge in edges {
        let consumer = *by_name
            .get(edge.consumer.as_str())
            .ok_or_else(|| Error::UnknownProject(edge.consumer.clone()))?;
        let dependency = *by_name
            .get(edge.dependency.as_str())
            .ok_or_else(|| Error::UnknownProject(edge.dependency.clone()))?;
        if edge
            .requirement
            .as_ref()
            .is_some_and(|requirement| !requirement.matches(&projects[dependency].version))
        {
            return Err(Error::InvalidRange {
                consumer: edge.consumer.clone(),
                dependency: edge.dependency.clone(),
            });
        }
        required[consumer].insert(dependency);
        references.push((consumer, dependency, edge));
    }
    let ordered = order(projects, required)?;
    let groups = groups(projects, strategy);
    let mut levels: Vec<_> = projects.iter().map(|project| project.changes).collect();
    let mut reasons: Vec<BTreeSet<Reason>> = levels
        .iter()
        .map(|level| {
            if *level == Bump::None {
                BTreeSet::new()
            } else {
                BTreeSet::from([Reason::CommitChanges])
            }
        })
        .collect();

    let proposed = loop {
        let mut changed = false;
        for (name, members) in &groups {
            let shared = members
                .iter()
                .map(|&index| levels[index])
                .max()
                .unwrap_or_default();
            for &index in members {
                if levels[index] < shared {
                    levels[index] = shared;
                    reasons[index].insert(Reason::SharedVersionGroup(name.clone()));
                    changed = true;
                }
            }
        }
        let proposed: Vec<_> = projects
            .iter()
            .zip(&levels)
            .map(|(project, &level)| {
                if level == Bump::None {
                    Ok(project.version.clone())
                } else {
                    bump(&project.version, level).map_err(|_| Error::Overflow(project.name.clone()))
                }
            })
            .collect::<Result<_, _>>()?;
        for &(consumer, dependency, edge) in &references {
            if edge
                .requirement
                .as_ref()
                .is_some_and(|requirement| !requirement.matches(&proposed[dependency]))
            {
                reasons[consumer]
                    .insert(Reason::DependencyRange(projects[dependency].name.clone()));
                if levels[consumer] == Bump::None {
                    levels[consumer] = Bump::Patch;
                    changed = true;
                }
            }
        }
        if !changed {
            break proposed;
        }
    };

    let changed = ordered
        .into_iter()
        .filter(|&index| levels[index] > Bump::None)
        .map(|index| Upgrade {
            name: projects[index].name.clone(),
            current: projects[index].version.clone(),
            proposed: proposed[index].clone(),
            bump: levels[index],
            reasons: std::mem::take(&mut reasons[index]),
        })
        .collect();

    let mut range_updates: Vec<_> = references
        .into_iter()
        .filter_map(|(_, dependency, edge)| {
            let (Some(requirement), Some(previous)) = (&edge.requirement, &edge.previous) else {
                return None;
            };
            (!requirement.matches(&proposed[dependency])).then(|| RangeUpdate {
                consumer: edge.consumer.clone(),
                dependency: edge.dependency.clone(),
                manifest: edge.manifest.clone(),
                previous: previous.clone(),
                required: proposed[dependency].clone(),
            })
        })
        .collect();
    range_updates.sort_by(|left, right| {
        (
            &left.consumer,
            &left.dependency,
            &left.manifest,
            &left.previous,
        )
            .cmp(&(
                &right.consumer,
                &right.dependency,
                &right.manifest,
                &right.previous,
            ))
    });
    Ok(Plan {
        projects: changed,
        range_updates,
    })
}

fn groups(projects: &[Project], strategy: Strategy) -> BTreeMap<String, Vec<usize>> {
    let mut groups = BTreeMap::<String, Vec<usize>>::new();
    for (index, project) in projects.iter().enumerate() {
        let group = match strategy {
            Strategy::Fixed => Some("fixed"),
            Strategy::Grouped => project.group.as_deref(),
            Strategy::Independent => None,
        };
        if let Some(group) = group {
            groups.entry(group.into()).or_default().push(index);
        }
    }
    groups
}

fn order(projects: &[Project], mut required: Vec<BTreeSet<usize>>) -> Result<Vec<usize>, Error> {
    let mut ready = BTreeSet::new();
    let mut dependents = vec![Vec::new(); projects.len()];
    for (index, prerequisites) in required.iter().enumerate() {
        if prerequisites.is_empty() {
            ready.insert((&projects[index].name, index));
        }
        for &dependency in prerequisites {
            dependents[dependency].push(index);
        }
    }
    let mut ordered = Vec::with_capacity(projects.len());
    while let Some((_, released)) = ready.pop_first() {
        ordered.push(released);
        for &consumer in &dependents[released] {
            required[consumer].remove(&released);
            if required[consumer].is_empty() {
                ready.insert((&projects[consumer].name, consumer));
            }
        }
    }
    if ordered.len() == projects.len() {
        return Ok(ordered);
    }
    let mut trail = Vec::new();
    let mut seen = BTreeMap::new();
    let mut cursor = required.iter().position(|edges| !edges.is_empty());
    while let Some(index) = cursor {
        if let Some(&start) = seen.get(&index) {
            trail.push(projects[index].name.clone());
            return Err(Error::Cycle(trail.split_off(start)));
        }
        seen.insert(index, trail.len());
        trail.push(projects[index].name.clone());
        cursor = required[index].first().copied();
    }
    Err(Error::Cycle(trail))
}

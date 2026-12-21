//! Project definitions and read-only ownership of paths at a pinned release head.

use arlott_domain::monorepo::{Strategy, Version};

pub struct Specification {
    pub strategy: Strategy,
    pub projects: Vec<ProjectSpec>,
}

pub struct ProjectSpec {
    pub name: String,
    pub root: String,
    pub version_file: String,
    pub version_key: Option<String>,
    pub tag_pattern: String,
    pub group: Option<String>,
    pub depends_on: Vec<String>,
}

impl ProjectSpec {
    pub fn manifest_path(&self) -> String {
        if self.root == "." {
            self.version_file.clone()
        } else {
            format!("{}/{}", self.root, self.version_file)
        }
    }

    pub fn tag_version(&self, tag: &str) -> Option<Version> {
        let (prefix, suffix) = self.tag_pattern.split_once("{version}")?;
        tag.strip_prefix(prefix)?.strip_suffix(suffix)?.parse().ok()
    }

    pub fn tag(&self, version: &Version) -> String {
        self.tag_pattern.replace("{version}", &version.to_string())
    }
}

impl Specification {
    pub fn owner(&self, path: &[u8]) -> Option<&ProjectSpec> {
        self.projects
            .iter()
            .filter(|project| {
                project.root == "."
                    || path
                        .strip_prefix(project.root.as_bytes())
                        .is_some_and(|relative| relative.starts_with(b"/"))
            })
            .max_by_key(|project| {
                if project.root == "." {
                    0
                } else {
                    project.root.len()
                }
            })
    }
}

pub struct Manifest {
    pub package: Option<String>,
    pub version: Version,
    pub dependencies: Vec<Dependency>,
}

pub struct Dependency {
    pub package: String,
    pub constraint: Option<String>,
    pub location: String,
}

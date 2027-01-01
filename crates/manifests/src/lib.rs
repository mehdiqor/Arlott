//! Literal project manifest discovery from pinned bytes.

pub mod diff;
pub mod edit;

mod unique_json;

use arlott_application::monorepo::{Dependency, Manifest, ProjectSpec};
use semver::{Version, VersionReq};
use std::path::Path;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    Node,
    Cargo,
    Python,
    Dotnet,
    Json,
    Toml,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Self::Node => "node",
            Self::Cargo => "cargo",
            Self::Python => "python",
            Self::Dotnet => "dotnet",
            Self::Json => "json",
            Self::Toml => "toml",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unsupported project manifest format")]
    Format,
    #[error("manifest is invalid, ambiguous or exceeds the input limit")]
    Invalid,
    #[error("manifest has no literal semantic version")]
    Version,
    #[error("internal dependency range cannot be interpreted safely")]
    Constraint,
    #[error("manifest edit cannot be located, is ambiguous or fails validation")]
    Edit,
}

pub(crate) fn format_of(spec: &ProjectSpec) -> Result<Format, Error> {
    let path = Path::new(&spec.version_file);
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(Error::Format)?;
    match name {
        "package.json" => Ok(Format::Node),
        "Cargo.toml" => Ok(Format::Cargo),
        "pyproject.toml" => Ok(Format::Python),
        _ => match path.extension().and_then(|extension| extension.to_str()) {
            Some("csproj" | "fsproj" | "vbproj") => Ok(Format::Dotnet),
            Some("json") => Ok(Format::Json),
            Some("toml") => Ok(Format::Toml),
            _ => Err(Error::Format),
        },
    }
}

pub fn read(spec: &ProjectSpec, bytes: &[u8]) -> Result<(Format, Manifest), Error> {
    if bytes.len() > 1024 * 1024 {
        return Err(Error::Invalid);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
    let path = Path::new(&spec.version_file);
    let format = format_of(spec)?;
    let manifest = match format {
        Format::Node | Format::Json => node(text, spec.version_key.as_deref())?,
        Format::Cargo | Format::Toml => cargo(text, spec.version_key.as_deref())?,
        Format::Python => python(text, spec.version_key.as_deref())?,
        Format::Dotnet => dotnet(
            text,
            path.file_stem().and_then(|stem| stem.to_str()),
            spec.version_key.as_deref(),
        )?,
    };
    Ok((format, manifest))
}

/// Existing lockfiles that can be affected by edits to this manifest, nearest first.
pub fn lockfile_paths(format: Format, manifest_path: &str) -> Vec<String> {
    let names: &[&str] = match format {
        Format::Node => &[
            "package-lock.json",
            "npm-shrinkwrap.json",
            "pnpm-lock.yaml",
            "yarn.lock",
        ],
        Format::Cargo => &["Cargo.lock"],
        Format::Python => &["poetry.lock", "uv.lock", "pdm.lock"],
        Format::Dotnet => &["packages.lock.json"],
        Format::Json | Format::Toml => &[],
    };
    if names.is_empty() {
        return Vec::new();
    }
    let mut directories = Vec::new();
    let mut current = Path::new(manifest_path).parent();
    while let Some(directory) = current {
        directories.push(directory.to_string_lossy().replace('\\', "/"));
        current = directory.parent();
    }
    if format == Format::Dotnet {
        directories.truncate(1);
    }
    let mut paths = Vec::new();
    for directory in directories {
        for name in names {
            let path = if directory.is_empty() {
                (*name).to_owned()
            } else {
                format!("{directory}/{name}")
            };
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

fn node(text: &str, selector: Option<&str>) -> Result<Manifest, Error> {
    let document = unique_json::parse(text)?;
    let version = literal(
        document
            .pointer(selector.unwrap_or("/version"))
            .and_then(serde_json::Value::as_str),
    )?;
    let mut dependencies = Vec::new();
    for section in [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ] {
        for (package, value) in document[section].as_object().into_iter().flatten() {
            let raw = value.as_str().ok_or(Error::Invalid)?;
            let package_constraint = raw
                .strip_prefix("npm:")
                .and_then(|alias| alias.rsplit_once('@'));
            let (dependency_name, _) = package_constraint.unwrap_or((package, raw));
            dependencies.push(Dependency {
                package: dependency_name.into(),
                constraint: Some(raw.into()),
                location: format!("{section}.{package}"),
            });
        }
    }
    Ok(Manifest {
        version,
        package: document["name"].as_str().map(str::to_owned),
        dependencies,
    })
}

fn cargo(text: &str, selector: Option<&str>) -> Result<Manifest, Error> {
    let document: toml::Value = toml::from_str(text).map_err(|_| Error::Invalid)?;
    let version = literal(
        dotted(&document, selector.unwrap_or("package.version")).and_then(toml::Value::as_str),
    )?;
    let package = dotted(&document, "package.name")
        .and_then(toml::Value::as_str)
        .map(str::to_owned);
    let mut dependencies = Vec::new();
    cargo_dependencies(&document, "", &mut dependencies);
    if let Some(targets) = document.get("target").and_then(toml::Value::as_table) {
        for (target, settings) in targets {
            cargo_dependencies(settings, &format!("target.{target}."), &mut dependencies);
        }
    }
    Ok(Manifest {
        version,
        package,
        dependencies,
    })
}

fn cargo_dependencies(document: &toml::Value, prefix: &str, dependencies: &mut Vec<Dependency>) {
    for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
        for (name, value) in document
            .get(section)
            .and_then(toml::Value::as_table)
            .into_iter()
            .flatten()
        {
            let package = value
                .get("package")
                .and_then(toml::Value::as_str)
                .unwrap_or(name);
            let constraint = if value.get("workspace").and_then(toml::Value::as_bool) == Some(true)
            {
                Some("workspace-inherited")
            } else {
                value
                    .as_str()
                    .or_else(|| value.get("version").and_then(toml::Value::as_str))
            };
            dependencies.push(Dependency {
                package: package.into(),
                constraint: constraint.map(str::to_owned),
                location: format!("{prefix}{section}.{name}"),
            });
        }
    }
}

fn python(text: &str, selector: Option<&str>) -> Result<Manifest, Error> {
    let document: toml::Value = toml::from_str(text).map_err(|_| Error::Invalid)?;
    let version = literal(
        dotted(&document, selector.unwrap_or("project.version")).and_then(toml::Value::as_str),
    )?;
    let package = dotted(&document, "project.name")
        .and_then(toml::Value::as_str)
        .map(str::to_owned);
    let mut dependencies = Vec::new();
    python_dependencies(
        dotted(&document, "project.dependencies"),
        "project.dependencies",
        &mut dependencies,
    )?;
    if let Some(optional) =
        dotted(&document, "project.optional-dependencies").and_then(toml::Value::as_table)
    {
        for (group, dependency) in optional {
            python_dependencies(
                Some(dependency),
                &format!("project.optional-dependencies.{group}"),
                &mut dependencies,
            )?;
        }
    }
    Ok(Manifest {
        version,
        package,
        dependencies,
    })
}

fn python_dependencies(
    document: Option<&toml::Value>,
    prefix: &str,
    dependencies: &mut Vec<Dependency>,
) -> Result<(), Error> {
    for (index, dependency) in document
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let raw = dependency.as_str().ok_or(Error::Invalid)?.trim();
        let boundary = raw
            .find(|ch: char| !ch.is_ascii_alphanumeric() && !matches!(ch, '-' | '_' | '.'))
            .unwrap_or(raw.len());
        let (package, mut requirement) = raw.split_at(boundary);
        if package.is_empty() {
            return Err(Error::Invalid);
        }
        if let Some(extras) = requirement.trim_start().strip_prefix('[') {
            requirement = extras.split_once(']').ok_or(Error::Invalid)?.1;
        }
        let requirement = requirement.trim();
        dependencies.push(Dependency {
            package: package.into(),
            constraint: (!requirement.is_empty()).then(|| requirement.into()),
            location: format!("{prefix}.{index}"),
        });
    }
    Ok(())
}

fn dotnet(text: &str, file_stem: Option<&str>, selector: Option<&str>) -> Result<Manifest, Error> {
    let parsed = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            nodes_limit: 16_384,
            ..roxmltree::ParsingOptions::default()
        },
    )
    .map_err(|_| Error::Invalid)?;
    let project = parsed.root_element();
    if project.tag_name().name() != "Project" {
        return Err(Error::Format);
    }
    let properties = || {
        project
            .children()
            .filter(|node| node.has_tag_name("PropertyGroup"))
            .flat_map(|group| group.children())
    };
    let mut versions = properties().filter(|node| node.has_tag_name(selector.unwrap_or("Version")));
    let version_node = versions.next().ok_or(Error::Version)?;
    if versions.next().is_some()
        || version_node
            .ancestors()
            .any(|node| node.attribute("Condition").is_some())
    {
        return Err(Error::Version);
    }
    let version = literal(version_node.text().map(str::trim))?;
    let package = properties()
        .find(|node| node.has_tag_name("PackageId"))
        .and_then(|node| node.text())
        .or(file_stem)
        .map(str::to_owned);
    let mut dependencies = Vec::new();
    for (index, node) in project
        .descendants()
        .filter(|node| node.has_tag_name("PackageReference"))
        .enumerate()
    {
        let Some(package) = node
            .attribute("Include")
            .or_else(|| node.attribute("Update"))
        else {
            continue;
        };
        let attribute = node.attribute("Version");
        let mut children = node
            .children()
            .filter(|child| child.has_tag_name("Version"));
        let child = children
            .next()
            .and_then(|child| child.text())
            .map(str::trim);
        if attribute.is_some() && child.is_some() || children.next().is_some() {
            return Err(Error::Invalid);
        }
        dependencies.push(Dependency {
            package: package.into(),
            constraint: Some(attribute.or(child).unwrap_or("centrally-managed").into()),
            location: format!("PackageReference[{index}]"),
        });
    }
    Ok(Manifest {
        version,
        package,
        dependencies,
    })
}

fn dotted<'a>(document: &'a toml::Value, key: &str) -> Option<&'a toml::Value> {
    key.split('.')
        .try_fold(document, |value, part| value.get(part))
}

fn literal(value: Option<&str>) -> Result<Version, Error> {
    value
        .ok_or(Error::Version)?
        .parse()
        .map_err(|_| Error::Version)
}

pub fn requirement(format: Format, raw: &str) -> Result<VersionReq, Error> {
    let value = raw.trim();
    let interpreted = match format {
        Format::Node | Format::Json => node_range(value)?,
        Format::Python => python_range(value)?,
        Format::Dotnet => nuget_range(value)?,
        Format::Cargo | Format::Toml => value.into(),
    };
    interpreted.parse().map_err(|_| Error::Constraint)
}

fn node_range(value: &str) -> Result<String, Error> {
    let value = value
        .strip_prefix("npm:")
        .and_then(|alias| alias.rsplit_once('@'))
        .map_or(value, |(_, range)| range);
    if matches!(value, "workspace:*" | "workspace:^" | "workspace:~") {
        return Ok("*".into());
    }
    let value = value.strip_prefix("workspace:").unwrap_or(value);
    if value.contains("||") || value == "^" || value == "~" || value.contains(" - ") {
        return Err(Error::Constraint);
    }
    if value.parse::<Version>().is_ok() {
        return Ok(format!("={value}"));
    }
    if let Some((major, minor)) = value.split_once('.')
        && major.parse::<u64>().is_ok()
        && minor.parse::<u64>().is_ok()
    {
        return Ok(format!("~{value}"));
    }
    if value.parse::<u64>().is_ok() {
        return Ok(format!("{value}.*"));
    }
    let comparisons: Vec<_> = value.split_ascii_whitespace().collect();
    if comparisons.len() > 1
        && comparisons
            .iter()
            .all(|part| part.starts_with(['<', '>', '=']))
    {
        return Ok(comparisons.join(","));
    }
    Ok(value
        .split('.')
        .map(|component| {
            if matches!(component, "x" | "X") {
                "*"
            } else {
                component
            }
        })
        .collect::<Vec<_>>()
        .join("."))
}

fn python_range(value: &str) -> Result<String, Error> {
    value
        .split(',')
        .map(|clause| {
            let clause = clause.trim();
            if let Some(version) = clause.strip_prefix("==") {
                if version.starts_with('=') {
                    return Err(Error::Constraint);
                }
                return Ok(format!("={}", version.trim()));
            }
            if let Some(version) = clause.strip_prefix("~=") {
                let segments = version.trim().split('.').count();
                if segments == 2 {
                    let major = version
                        .trim()
                        .split('.')
                        .next()
                        .ok_or(Error::Constraint)?
                        .parse::<u64>()
                        .map_err(|_| Error::Constraint)?;
                    return Ok(format!(
                        ">={},<{}",
                        version.trim(),
                        major.checked_add(1).ok_or(Error::Constraint)?
                    ));
                }
                if segments == 3 {
                    return Ok(format!("~{}", version.trim()));
                }
                return Err(Error::Constraint);
            }
            if clause.starts_with(['<', '>']) {
                return Ok(clause.into());
            }
            Err(Error::Constraint)
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|clauses| clauses.join(","))
}

fn nuget_range(value: &str) -> Result<String, Error> {
    if !value.starts_with(['[', '(']) {
        return Ok(format!(">={value}"));
    }
    if !value.ends_with([']', ')']) {
        return Err(Error::Constraint);
    }
    let inside = &value[1..value.len() - 1];
    match inside.split_once(',') {
        None if value.starts_with('[') && value.ends_with(']') => Ok(format!("={}", inside.trim())),
        None => Err(Error::Constraint),
        Some((low, high)) => {
            let low = low.trim();
            let high = high.trim();
            let mut bounds = Vec::new();
            if !low.is_empty() {
                bounds.push(format!(
                    "{}{low}",
                    if value.starts_with('[') { ">=" } else { ">" }
                ));
            }
            if !high.is_empty() {
                bounds.push(format!(
                    "{}{high}",
                    if value.ends_with(']') { "<=" } else { "<" }
                ));
            }
            Ok(bounds.join(","))
        }
    }
}

pub fn suggest(format: Format, previous: &str, version: &Version) -> Option<String> {
    let (alias, previous) = if let Some((alias, range)) = previous
        .strip_prefix("npm:")
        .and_then(|alias| alias.rsplit_once('@'))
    {
        (format!("npm:{alias}@"), range)
    } else {
        (String::new(), previous)
    };
    let (workspace, previous) = previous
        .strip_prefix("workspace:")
        .map_or(("", previous), |previous| ("workspace:", previous));
    if let Some(operator) = previous
        .chars()
        .next()
        .filter(|operator| matches!(operator, '^' | '~'))
        && previous[operator.len_utf8()..]
            .parse::<VersionReq>()
            .is_ok()
        && matches!(
            format,
            Format::Node | Format::Cargo | Format::Json | Format::Toml
        )
    {
        return Some(format!("{alias}{workspace}{operator}{version}"));
    }
    if previous.parse::<Version>().is_ok()
        && matches!(
            format,
            Format::Node | Format::Cargo | Format::Json | Format::Toml
        )
    {
        return Some(format!("{alias}{workspace}{version}"));
    }
    if matches!(format, Format::Dotnet)
        && previous.starts_with('[')
        && previous.ends_with(']')
        && !previous.contains(',')
    {
        return Some(format!("[{version}]"));
    }
    if matches!(format, Format::Python)
        && previous
            .strip_prefix("==")
            .is_some_and(|raw| raw.trim().parse::<Version>().is_ok())
    {
        return Some(format!("=={version}"));
    }
    None
}

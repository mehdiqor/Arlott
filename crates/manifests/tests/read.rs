use arlott_application::monorepo::ProjectSpec;
use arlott_manifests::{Error, Format, read, requirement};
use semver::Version;

fn project(file: &str) -> ProjectSpec {
    ProjectSpec {
        name: "fixture".into(),
        root: ".".into(),
        version_file: file.into(),
        version_key: None,
        tag_pattern: "fixture/v{version}".into(),
        group: None,
        depends_on: Vec::new(),
    }
}

#[test]
fn discovers_literal_versions_and_internal_constraints_across_manifest_families() {
    let fixtures = [
        (
            "package.json",
            Format::Node,
            r#"{"name":"fixture","version":"1.2.0","dependencies":{"shared":"^1.2.0"}}"#,
        ),
        (
            "Cargo.toml",
            Format::Cargo,
            "[package]\nname = 'fixture'\nversion = '1.2.0'\n[dependencies]\nshared = '1.2.0'\n",
        ),
        (
            "pyproject.toml",
            Format::Python,
            "[project]\nname = 'fixture'\nversion = '1.2.0'\ndependencies = ['shared~=1.2']\n",
        ),
        (
            "fixture.csproj",
            Format::Dotnet,
            r#"<Project><PropertyGroup><Version>1.2.0</Version></PropertyGroup><ItemGroup><PackageReference Include="shared" Version="[1.2.0,2.0.0)" /></ItemGroup></Project>"#,
        ),
    ];
    for (file, expected, input) in fixtures {
        let (format, manifest) = read(&project(file), input.as_bytes()).expect("literal manifest");
        assert_eq!(format, expected);
        assert_eq!(manifest.version, Version::new(1, 2, 0));
        assert_eq!(manifest.package.as_deref(), Some("fixture"));
        let dependency = &manifest.dependencies[0];
        assert_eq!(dependency.package, "shared");
        let range = requirement(format, dependency.constraint.as_deref().expect("range"))
            .expect("supported constraint");
        assert!(range.matches(&Version::new(1, 6, 0)));
        assert!(!range.matches(&Version::new(2, 0, 0)));
    }
}

#[test]
fn rejects_duplicate_keys_inherited_versions_and_dtd() {
    let duplicate = read(
        &project("package.json"),
        br#"{"version":"1.2.0","version":"2.0.0"}"#,
    );
    assert!(matches!(duplicate, Err(Error::Invalid)));
    let inherited = read(
        &project("Cargo.toml"),
        b"[package]\nname = 'fixture'\nversion.workspace = true\n",
    );
    assert!(matches!(inherited, Err(Error::Version)));
    let xml = br#"<!DOCTYPE Project [<!ENTITY v SYSTEM "file:///fixture">]><Project><PropertyGroup><Version>&v;</Version></PropertyGroup></Project>"#;
    assert!(matches!(
        read(&project("fixture.csproj"), xml),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        requirement(Format::Node, "^1 || ^2"),
        Err(Error::Constraint)
    ));
}

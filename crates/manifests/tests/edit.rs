use arlott_application::monorepo::ProjectSpec;
use arlott_manifests::{
    Error, Format,
    diff::unified,
    edit::{Change, apply},
    lockfile_paths,
};

fn project(file: &str) -> ProjectSpec {
    project_with(file, None)
}

fn project_with(file: &str, key: Option<&str>) -> ProjectSpec {
    ProjectSpec {
        name: "fixture".into(),
        root: ".".into(),
        version_file: file.into(),
        version_key: key.map(str::to_owned),
        tag_pattern: "fixture/v{version}".into(),
        group: None,
        depends_on: Vec::new(),
    }
}

fn change(location: &str, previous: &str, replacement: &str) -> Change {
    Change {
        location: location.into(),
        previous: previous.into(),
        replacement: replacement.into(),
    }
}

#[test]
fn node_edits_only_string_values_and_preserves_layout() {
    let input = concat!(
        "{\r\n",
        "    \"name\": \"fixture\",\r\n",
        "    \"version\": \"1.2.0\",\r\n",
        "    \"dependencies\": {\r\n",
        "        \"shared\": \"^1.2.0\",\r\n",
        "        \"cited\": \"npm:shared@~1.2.0\"\r\n",
        "    },\r\n",
        "    \"devDependencies\": { \"dev\": \"1.2.0\" }\r\n",
        "}\r\n",
    );
    let patch = apply(
        &project("package.json"),
        input.as_bytes(),
        &[
            change("version", "1.2.0", "2.0.0"),
            change("dependencies.shared", "^1.2.0", "^2.0.0"),
            change(
                "dependencies.cited",
                "npm:shared@~1.2.0",
                "npm:shared@~2.0.0",
            ),
            change("devDependencies.dev", "1.2.0", "2.0.0"),
        ],
    )
    .expect("node patch");
    let expected = concat!(
        "{\r\n",
        "    \"name\": \"fixture\",\r\n",
        "    \"version\": \"2.0.0\",\r\n",
        "    \"dependencies\": {\r\n",
        "        \"shared\": \"^2.0.0\",\r\n",
        "        \"cited\": \"npm:shared@~2.0.0\"\r\n",
        "    },\r\n",
        "    \"devDependencies\": { \"dev\": \"2.0.0\" }\r\n",
        "}\r\n",
    );
    assert_eq!(String::from_utf8(patch.bytes).expect("utf8"), expected);
    assert_eq!(patch.changes.len(), 4);
    let diff = unified("package.json", input, expected);
    assert!(diff.starts_with("--- a/package.json\n+++ b/package.json\n@@ -1,9 +1,9 @@\n"));
    assert!(diff.contains("-    \"version\": \"1.2.0\",\n"));
    assert!(diff.contains("+    \"version\": \"2.0.0\",\n"));
    assert!(diff.contains("     \"name\": \"fixture\",\n"));
    assert!(!diff.contains('\r'));
}

#[test]
fn node_rejects_duplicate_keys_scalar_values_and_mismatches() {
    let duplicate = br#"{"version":"1.2.0","version":"1.2.0"}"#;
    assert!(matches!(
        apply(
            &project("package.json"),
            duplicate,
            &[change("version", "1.2.0", "2.0.0")]
        ),
        Err(Error::Invalid)
    ));
    let scalar = br#"{"version":1.2,"dependencies":{"shared":2}}"#;
    assert!(matches!(
        apply(
            &project("package.json"),
            scalar,
            &[change("dependencies.shared", "2", "^2.0.0")]
        ),
        Err(Error::Edit)
    ));
    let input = br#"{"version":"1.2.0","dependencies":{"shared":"^1.2.0"}}"#;
    assert!(matches!(
        apply(
            &project("package.json"),
            input,
            &[change("dependencies.shared", "^1.1.0", "^2.0.0")]
        ),
        Err(Error::Edit)
    ));
}

#[test]
fn cargo_edits_plain_table_inline_and_target_dependencies() {
    let input = concat!(
        "# keep layout\r\n",
        "[package]\r\n",
        "name = \"fixture\"\r\n",
        "version = '1.2.0'\r\n",
        "\r\n",
        "[dependencies]\r\n",
        "shared = \"^1.2.0\" # trailing\r\n",
        "inline = { version = \"~1.2.0\", features = [\"derive\"] }\r\n",
        "renamed = { package = \"shared\", version = \"1.2.0\" }\r\n",
        "\r\n",
        "[dev-dependencies]\r\n",
        "dev = '1.2.0'\r\n",
        "\r\n",
        "[target.'cfg(unix)'.dependencies]\r\n",
        "unix = \"1.2.0\"\r\n",
    );
    let patch = apply(
        &project("Cargo.toml"),
        input.as_bytes(),
        &[
            change("version", "1.2.0", "2.0.0"),
            change("dependencies.shared", "^1.2.0", "^2.0.0"),
            change("dependencies.inline", "~1.2.0", "~2.0.0"),
            change("dependencies.renamed", "1.2.0", "2.0.0"),
            change("dev-dependencies.dev", "1.2.0", "2.0.0"),
            change("target.cfg(unix).dependencies.unix", "1.2.0", "2.0.0"),
        ],
    )
    .expect("cargo patch");
    let expected = input
        .replace("version = '1.2.0'", "version = '2.0.0'")
        .replace("shared = \"^1.2.0\"", "shared = \"^2.0.0\"")
        .replace("version = \"~1.2.0\"", "version = \"~2.0.0\"")
        .replace("version = \"1.2.0\" }", "version = \"2.0.0\" }")
        .replace("dev = '1.2.0'", "dev = '2.0.0'")
        .replace("unix = \"1.2.0\"", "unix = \"2.0.0\"");
    assert_eq!(String::from_utf8(patch.bytes).expect("utf8"), expected);
}

#[test]
fn cargo_skips_inherited_versions_and_rejects_unrepresentable_targets() {
    let inherited = b"[package]\nname = \"fixture\"\nversion.workspace = true\n";
    assert!(matches!(
        apply(
            &project("Cargo.toml"),
            inherited,
            &[change("version", "1.2.0", "2.0.0")]
        ),
        Err(Error::Edit)
    ));
    let workspace_dep = concat!(
        "[package]\nname = \"fixture\"\nversion = \"1.2.0\"\n",
        "[dependencies]\nshared = { workspace = true }\n",
    );
    assert!(matches!(
        apply(
            &project("Cargo.toml"),
            workspace_dep.as_bytes(),
            &[change(
                "dependencies.shared",
                "workspace-inherited",
                "2.0.0"
            )]
        ),
        Err(Error::Edit)
    ));
    let multiline = "[package]\nname = \"fixture\"\nversion = \"\"\"\n1.2.0\"\"\"\n";
    assert!(matches!(
        apply(
            &project("Cargo.toml"),
            multiline.as_bytes(),
            &[change("version", "1.2.0", "2.0.0")]
        ),
        Err(Error::Edit)
    ));
    // An unrelated unsupported entry does not block a version-only edit.
    let mixed = concat!(
        "[package]\nname = \"fixture\"\nversion = \"1.2.0\"\n",
        "[dependencies]\nshared = { workspace = true }\n",
    );
    let version_only = apply(
        &project("Cargo.toml"),
        mixed.as_bytes(),
        &[change("version", "1.2.0", "2.0.0")],
    )
    .expect("version-only edit");
    assert_eq!(
        String::from_utf8(version_only.bytes).expect("utf8"),
        mixed.replace("version = \"1.2.0\"", "version = \"2.0.0\"")
    );
}

#[test]
fn python_replaces_only_the_requirement_inside_the_string() {
    let input = concat!(
        "[project]\n",
        "name = \"fixture\"\n",
        "version = \"1.2.0\" # release\n",
        "dependencies = [\n",
        "  \"shared[fast,extra] ==1.2.0\",\n",
        "  \"other>=3\",\n",
        "]\n",
        "[project.optional-dependencies]\n",
        "test = ['dev ==1.2.0', \"observer ; python_version >= '3.9'\"]\n",
    );
    let patch = apply(
        &project("pyproject.toml"),
        input.as_bytes(),
        &[
            change("version", "1.2.0", "2.0.0"),
            change("project.dependencies.0", "==1.2.0", "==2.0.0"),
            change("project.optional-dependencies.test.0", "==1.2.0", "==2.0.0"),
        ],
    )
    .expect("python patch");
    let expected = input
        .replace("version = \"1.2.0\"", "version = \"2.0.0\"")
        .replace("==1.2.0\",", "==2.0.0\",")
        .replace("dev ==1.2.0", "dev ==2.0.0");
    assert_eq!(String::from_utf8(patch.bytes).expect("utf8"), expected);
    // A version-only edit remains possible beside an unsupported marker requirement.
    let version_only = apply(
        &project("pyproject.toml"),
        input.as_bytes(),
        &[change("version", "1.2.0", "2.0.0")],
    )
    .expect("version-only patch");
    assert!(
        String::from_utf8(version_only.bytes)
            .expect("utf8")
            .contains("version = \"2.0.0\" # release")
    );
    // Marker requirements are not rewritten because the marker would be lost.
    assert!(matches!(
        apply(
            &project("pyproject.toml"),
            input.as_bytes(),
            &[change(
                "project.optional-dependencies.test.1",
                "observer ; python_version >= '3.9'",
                "==2.0.0"
            )]
        ),
        Err(Error::Edit)
    ));
}

#[test]
fn dotnet_edits_attribute_and_element_versions_preserving_bytes() {
    let input = concat!(
        "<Project Sdk=\"Microsoft.NET.Sdk\">\r\n",
        "  <PropertyGroup>\r\n",
        "    <Version> 1.2.0 </Version>\r\n",
        "  </PropertyGroup>\r\n",
        "  <ItemGroup>\r\n",
        "    <PackageReference Include=\"shared\" Version=\"[1.2.0,2.0.0)\" />\r\n",
        "    <PackageReference Include=\"element\">\r\n",
        "      <Version>1.2.0</Version>\r\n",
        "    </PackageReference>\r\n",
        "  </ItemGroup>\r\n",
        "</Project>\r\n",
    );
    let patch = apply(
        &project("fixture.csproj"),
        input.as_bytes(),
        &[
            change("version", "1.2.0", "2.0.0"),
            change("PackageReference[0]", "[1.2.0,2.0.0)", "[2.0.0,3.0.0)"),
            change("PackageReference[1]", "1.2.0", "2.0.0"),
        ],
    )
    .expect("dotnet patch");
    let expected = input
        .replace("<Version> 1.2.0 </Version>", "<Version> 2.0.0 </Version>")
        .replace("Version=\"[1.2.0,2.0.0)\"", "Version=\"[2.0.0,3.0.0)\"")
        .replace("<Version>1.2.0</Version>", "<Version>2.0.0</Version>");
    assert_eq!(String::from_utf8(patch.bytes).expect("utf8"), expected);
}

#[test]
fn dotnet_rejects_conditions_duplicate_versions_and_invalid_previous() {
    let conditional = concat!(
        "<Project><PropertyGroup Condition=\"'$(Configuration)'=='Release'\">",
        "<Version>1.2.0</Version></PropertyGroup></Project>",
    );
    assert!(matches!(
        apply(
            &project("fixture.csproj"),
            conditional.as_bytes(),
            &[change("version", "1.2.0", "2.0.0")]
        ),
        Err(Error::Edit)
    ));
    let duplicate = concat!(
        "<Project><PropertyGroup><Version>1.2.0</Version>",
        "<Version>1.2.0</Version></PropertyGroup></Project>",
    );
    assert!(matches!(
        apply(
            &project("fixture.csproj"),
            duplicate.as_bytes(),
            &[change("version", "1.2.0", "2.0.0")]
        ),
        Err(Error::Edit)
    ));
    let missing = b"<Project><PropertyGroup><Version>1.2.0</Version></PropertyGroup><ItemGroup><PackageReference Include=\"shared\" /></ItemGroup></Project>";
    assert!(matches!(
        apply(
            &project("fixture.csproj"),
            missing.as_slice(),
            &[change("PackageReference[0]", "1.2.0", "2.0.0")]
        ),
        Err(Error::Edit)
    ));
    let entity = b"<Project><PropertyGroup><Version>1.2.0</Version></PropertyGroup><ItemGroup><PackageReference Include=\"shared\" Version=\"[1.2.0,2.0.0)&amp;\" /></ItemGroup></Project>";
    assert!(matches!(
        apply(
            &project("fixture.csproj"),
            entity.as_slice(),
            &[change(
                "PackageReference[0]",
                "[1.2.0,2.0.0)&",
                "[2.0.0,3.0.0)"
            )]
        ),
        Err(Error::Edit)
    ));
}

#[test]
fn generic_json_and_toml_use_their_configured_version_keys() {
    let json =
        br#"{"meta":{"release":"1.2.0"},"version":"9.9.9","dependencies":{"shared":"1.2.0"}}"#;
    let patch = apply(
        &project_with("release.json", Some("/meta/release")),
        json,
        &[
            change("version", "1.2.0", "2.0.0"),
            change("dependencies.shared", "1.2.0", "2.0.0"),
        ],
    )
    .expect("json patch");
    assert_eq!(
        String::from_utf8(patch.bytes).expect("utf8"),
        r#"{"meta":{"release":"2.0.0"},"version":"9.9.9","dependencies":{"shared":"2.0.0"}}"#
    );
    let locked = b"[package]\nname = \"fixture\"\nversion = \"1.2.0\"\n";
    let patch = apply(
        &project_with("manifest.toml", Some("package.version")),
        locked,
        &[change("version", "1.2.0", "2.0.0")],
    )
    .expect("toml patch");
    assert_eq!(
        String::from_utf8(patch.bytes).expect("utf8"),
        "[package]\nname = \"fixture\"\nversion = \"2.0.0\"\n"
    );
    assert!(matches!(
        apply(
            &project_with("release.json", Some("meta/release")),
            json,
            &[change("version", "1.2.0", "2.0.0")]
        ),
        Err(Error::Edit)
    ));
}

#[test]
fn rejects_duplicate_changes_overlaps_invalid_inputs_and_empty_edits() {
    let input = br#"{"version":"1.2.0"}"#;
    assert!(matches!(
        apply(&project("package.json"), input, &[]),
        Err(Error::Edit)
    ));
    assert!(matches!(
        apply(
            &project("package.json"),
            input,
            &[
                change("version", "1.2.0", "2.0.0"),
                change("version", "1.2.0", "3.0.0")
            ]
        ),
        Err(Error::Edit)
    ));
    assert!(matches!(
        apply(
            &project("package.json"),
            input,
            &[change("version", "1.2.0", "2.0.0\n")]
        ),
        Err(Error::Edit)
    ));
    assert!(matches!(
        apply(
            &project("package.json"),
            b"{\"version\":\"1.2.0\"}",
            &[change("missing", "1.2.0", "2.0.0")]
        ),
        Err(Error::Edit)
    ));
    assert!(matches!(
        apply(
            &project("package.json"),
            &[0xff, 0xfe],
            &[change("version", "1", "2")]
        ),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        apply(
            &project("fixture.lock"),
            input,
            &[change("version", "1.2.0", "2.0.0")]
        ),
        Err(Error::Format)
    ));
}

#[test]
fn lockfile_paths_search_nearest_ancestors_per_ecosystem() {
    assert_eq!(
        lockfile_paths(Format::Node, "packages/web/package.json"),
        vec![
            "packages/web/package-lock.json",
            "packages/web/npm-shrinkwrap.json",
            "packages/web/pnpm-lock.yaml",
            "packages/web/yarn.lock",
            "packages/package-lock.json",
            "packages/npm-shrinkwrap.json",
            "packages/pnpm-lock.yaml",
            "packages/yarn.lock",
            "package-lock.json",
            "npm-shrinkwrap.json",
            "pnpm-lock.yaml",
            "yarn.lock",
        ]
    );
    assert_eq!(
        lockfile_paths(Format::Cargo, "Cargo.toml"),
        vec!["Cargo.lock"]
    );
    assert_eq!(
        lockfile_paths(Format::Python, "services/api/pyproject.toml"),
        vec![
            "services/api/poetry.lock",
            "services/api/uv.lock",
            "services/api/pdm.lock",
            "services/poetry.lock",
            "services/uv.lock",
            "services/pdm.lock",
            "poetry.lock",
            "uv.lock",
            "pdm.lock",
        ]
    );
    assert_eq!(
        lockfile_paths(Format::Dotnet, "apps/App.csproj"),
        vec!["apps/packages.lock.json"]
    );
    assert_eq!(
        lockfile_paths(Format::Dotnet, "App.csproj"),
        vec!["packages.lock.json"]
    );
    assert!(lockfile_paths(Format::Json, "package.json").is_empty());
    assert!(lockfile_paths(Format::Toml, "Cargo.toml").is_empty());
}

#[test]
fn unified_diff_emits_hunks_with_three_context_lines() {
    let before = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n";
    let after = "a\nb\nc\nd\nE\nf\ng\nh\ni\nj\n";
    assert_eq!(
        unified("file.txt", before, after),
        concat!(
            "--- a/file.txt\n",
            "+++ b/file.txt\n",
            "@@ -2,7 +2,7 @@\n",
            " b\n",
            " c\n",
            " d\n",
            "-e\n",
            "+E\n",
            " f\n",
            " g\n",
            " h\n",
        )
    );
    assert_eq!(unified("file.txt", before, before), "");
}

#[test]
fn unified_diff_separates_distant_hunks_and_reports_missing_newline() {
    let before = (1..=20).map(|line| format!("{line}\n")).collect::<String>();
    let mut lines: Vec<String> = (1..=20).map(|line| line.to_string()).collect();
    lines[1] = "TWO".into();
    lines[18] = "NINETEEN".into();
    let mut after = lines.join("\n");
    after.push('\n');
    let diff = unified("file.txt", &before, &after);
    assert_eq!(diff.matches("@@ ").count(), 2);
    assert!(diff.contains("-2\n+TWO\n"));
    assert!(diff.contains("-19\n+NINETEEN\n"));
    assert!(diff.contains(" 16\n 17\n 18\n-19\n+NINETEEN\n 20\n"));
    assert!(diff.contains(" 3\n 4\n 5\n"));

    let old = "1\n2\n3\n4\nold\n";
    let new = "1\n2\n3\n4\nnew";
    let diff = unified("file.txt", old, new);
    assert!(diff.contains("-old\n+new\n"));
}

use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output, Stdio},
};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    base: PathBuf,
    repository: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temporary root");
        let base = dunce::canonicalize(temp.path()).expect("canonical temporary root");
        let repository = base.join("repository");
        fs::create_dir(&repository).expect("repository directory");
        let fixture = Self {
            _temp: temp,
            base,
            repository,
        };
        fixture.git(&["init", "--initial-branch=main", "--template="]);
        fixture.git(&["config", "core.autocrlf", "false"]);
        fixture.git(&["config", "user.name", "Arlott Fixture"]);
        fixture.git(&["config", "user.email", "fixture@example.invalid"]);
        fixture.git(&["config", "commit.gpgSign", "false"]);
        fixture
    }

    fn git_output(&self, args: &[&str]) -> Output {
        Command::new("git")
            .current_dir(&self.repository)
            .env("HOME", &self.base)
            .env("USERPROFILE", &self.base)
            .env("XDG_CONFIG_HOME", &self.base)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.base.join(".gitconfig"))
            .args([
                "-c",
                "user.name=Arlott Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args)
            .output()
            .expect("run Git")
    }

    fn git(&self, args: &[&str]) -> String {
        let output = self.git_output(args);
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .expect("UTF-8 Git output")
            .trim_end()
            .to_owned()
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.repository.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("fixture directory");
        }
        fs::write(path, content).expect("fixture file");
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.repository.join(path)).expect("fixture file")
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "--", "."]);
        self.git(&["commit", "-m", message]);
    }

    fn arlott(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_arlott"))
            .current_dir(&self.repository)
            .env("ARLOTT_STATE_DIR", self.base.join("state"))
            .env("HOME", &self.base)
            .env("USERPROFILE", &self.base)
            .env("XDG_CONFIG_HOME", &self.base)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.base.join(".gitconfig"))
            .stdin(Stdio::null())
            .args(args)
            .output()
            .expect("run Arlott")
    }

    fn json(&self, args: &[&str], exit: i32) -> Value {
        let output = self.arlott(args);
        assert_eq!(
            output.status.code(),
            Some(exit),
            "stdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let data: Value = serde_json::from_slice(&output.stdout).expect("one JSON result");
        assert_eq!(data["schemaVersion"], 1);
        assert_eq!(data["exitCode"], exit);
        data
    }
}

const POLICY: &str = r#"version: 1
workflow: {profile: gitflow}
monorepo:
  strategy: independent
  projects:
    - {name: node-shared, path: node/shared, versionFile: package.json, tagPattern: 'node-shared/v{version}'}
    - {name: node-app, path: node/app, versionFile: package.json, tagPattern: 'node-app/v{version}'}
    - {name: cargo-shared, path: cargo/shared, versionFile: Cargo.toml, tagPattern: 'cargo-shared/v{version}'}
    - {name: cargo-app, path: cargo/app, versionFile: Cargo.toml, tagPattern: 'cargo-app/v{version}'}
    - {name: python-shared, path: python/shared, versionFile: pyproject.toml, tagPattern: 'python-shared/v{version}'}
    - {name: python-app, path: python/app, versionFile: pyproject.toml, tagPattern: 'python-app/v{version}'}
    - {name: dotnet-shared, path: dotnet/shared, versionFile: Shared.csproj, tagPattern: 'dotnet-shared/v{version}'}
    - {name: dotnet-app, path: dotnet/app, versionFile: App.csproj, tagPattern: 'dotnet-app/v{version}'}
    - {name: json-shared, path: json/shared, versionFile: meta.json, versionKey: /meta/version, tagPattern: 'json-shared/v{version}'}
    - {name: json-app, path: json/app, versionFile: meta.json, versionKey: /meta/version, tagPattern: 'json-app/v{version}'}
    - {name: toml-shared, path: toml/shared, versionFile: version.toml, versionKey: package.version, tagPattern: 'toml-shared/v{version}'}
    - {name: toml-app, path: toml/app, versionFile: version.toml, versionKey: package.version, tagPattern: 'toml-app/v{version}'}
"#;

const NODE_SHARED: &str = "{\"name\":\"node-shared\",\"version\":\"1.0.0\"}\n";
const NODE_APP: &str = concat!(
    "{\n",
    "  \"name\": \"node-app\",\n",
    "  \"version\": \"1.0.0\",\n",
    "  \"dependencies\": {\n",
    "    \"node-shared\": \"^1.0.0\"\n",
    "  }\n",
    "}\n",
);
const CARGO_SHARED: &str = "[package]\nname = \"cargo-shared\"\nversion = \"1.0.0\"\n";
const CARGO_APP: &str = concat!(
    "[package]\n",
    "name = \"cargo-app\"\n",
    "version = \"1.0.0\"\n",
    "\n",
    "[dependencies]\n",
    "cargo-shared = \"^1.0.0\"\n",
);
const PYTHON_SHARED: &str = "[project]\nname = \"python-shared\"\nversion = \"1.0.0\"\n";
const PYTHON_APP: &str = concat!(
    "[project]\n",
    "name = \"python-app\"\n",
    "version = \"1.0.0\"\n",
    "dependencies = [\n",
    "  \"python-shared ==1.0.0\",\n",
    "]\n",
);
const DOTNET_SHARED: &str = concat!(
    "<Project Sdk=\"Microsoft.NET.Sdk\">\n",
    "  <PropertyGroup>\n",
    "    <PackageId>dotnet-shared</PackageId>\n",
    "    <Version>1.0.0</Version>\n",
    "  </PropertyGroup>\n",
    "</Project>\n",
);
const DOTNET_APP: &str = concat!(
    "<Project Sdk=\"Microsoft.NET.Sdk\">\n",
    "  <PropertyGroup>\n",
    "    <PackageId>dotnet-app</PackageId>\n",
    "    <Version>1.0.0</Version>\n",
    "  </PropertyGroup>\n",
    "  <ItemGroup>\n",
    "    <PackageReference Include=\"dotnet-shared\" Version=\"[1.0.0]\" />\n",
    "  </ItemGroup>\n",
    "</Project>\n",
);
const JSON_SHARED: &str = "{\"name\":\"json-shared\",\"meta\":{\"version\":\"1.0.0\"}}\n";
const JSON_APP: &str = concat!(
    "{\r\n",
    "  \"name\": \"json-app\",\r\n",
    "  \"meta\": { \"version\": \"1.0.0\" },\r\n",
    "  \"dependencies\": { \"json-shared\": \"^1.0.0\" }\r\n",
    "}\r\n",
);
const TOML_SHARED: &str = "[package]\nname = \"toml-shared\"\nversion = \"1.0.0\"\n";
const TOML_APP: &str = concat!(
    "[package]\n",
    "name = \"toml-app\"\n",
    "version = \"1.0.0\"\n",
    "\n",
    "[dependencies]\n",
    "toml-shared = \"^1.0.0\"\n",
);

fn fixture() -> Fixture {
    let fixture = Fixture::new();
    fixture.write("policy.yaml", POLICY);
    for (path, content) in [
        ("node/shared/package.json", NODE_SHARED),
        ("node/app/package.json", NODE_APP),
        ("cargo/shared/Cargo.toml", CARGO_SHARED),
        ("cargo/app/Cargo.toml", CARGO_APP),
        ("python/shared/pyproject.toml", PYTHON_SHARED),
        ("python/app/pyproject.toml", PYTHON_APP),
        ("dotnet/shared/Shared.csproj", DOTNET_SHARED),
        ("dotnet/app/App.csproj", DOTNET_APP),
        ("json/shared/meta.json", JSON_SHARED),
        ("json/app/meta.json", JSON_APP),
        ("toml/shared/version.toml", TOML_SHARED),
        ("toml/app/version.toml", TOML_APP),
    ] {
        fixture.write(path, content);
    }
    fixture.commit("chore: establish project baselines");
    for project in [
        "node-shared",
        "node-app",
        "cargo-shared",
        "cargo-app",
        "python-shared",
        "python-app",
        "dotnet-shared",
        "dotnet-app",
        "json-shared",
        "json-app",
        "toml-shared",
        "toml-app",
    ] {
        fixture.git(&[
            "tag",
            "-a",
            &format!("{project}/v1.0.0"),
            "-m",
            "fixture baseline",
        ]);
    }
    for project in [
        "node/shared",
        "cargo/shared",
        "python/shared",
        "dotnet/shared",
        "json/shared",
        "toml/shared",
    ] {
        fixture.write(&format!("{project}/change.txt"), "breaking change\n");
    }
    fixture.commit("feat(shared)!: change the public API");
    fixture
}

fn edit<'a>(data: &'a Value, path: &str) -> &'a Value {
    data["data"]["edits"]
        .as_array()
        .expect("edits")
        .iter()
        .find(|entry| entry["path"] == path)
        .unwrap_or_else(|| panic!("missing edit for {path}"))
}

#[test]
fn previews_and_applies_supported_adapters_with_minimal_diffs() {
    let fixture = fixture();
    let preview = fixture.json(&["release", "edit", "--config", "policy.yaml", "--json"], 0);
    let data = &preview["data"];
    assert_eq!(data["preview"], true);
    assert_eq!(data["releaseRequired"], true);
    assert_eq!(data["canApply"], true);
    assert_eq!(data["lockfiles"], serde_json::json!([]));
    assert_eq!(data["blockers"], serde_json::json!([]));
    let digest = data["bindingDigest"]
        .as_str()
        .expect("approval digest")
        .to_owned();
    let operation = data["operationId"]
        .as_str()
        .expect("operation id")
        .to_owned();
    assert_eq!(
        digest.rsplit_once('.').map(|(_, id)| id),
        Some(operation.as_str())
    );
    assert!(
        data["changelog"]
            .as_str()
            .expect("changelog")
            .contains("change the public API")
    );

    let edits = data["edits"].as_array().expect("edits");
    assert_eq!(edits.len(), 12, "all adapters plan edits");
    let paths: Vec<_> = edits
        .iter()
        .map(|entry| entry["path"].as_str().unwrap())
        .collect();
    let mut sorted = paths.clone();
    sorted.sort();
    assert_eq!(paths, sorted);

    assert_eq!(edit(&preview, "node/shared/package.json")["format"], "node");
    assert_eq!(edit(&preview, "cargo/app/Cargo.toml")["format"], "cargo");
    assert_eq!(
        edit(&preview, "python/app/pyproject.toml")["format"],
        "python"
    );
    assert_eq!(edit(&preview, "dotnet/app/App.csproj")["format"], "dotnet");
    assert_eq!(edit(&preview, "json/app/meta.json")["format"], "json");
    assert_eq!(edit(&preview, "toml/app/version.toml")["format"], "toml");

    for (path, expected) in [
        (
            "node/shared/package.json",
            concat!(
                "--- a/node/shared/package.json\n",
                "+++ b/node/shared/package.json\n",
                "@@ -1,1 +1,1 @@\n",
                "-{\"name\":\"node-shared\",\"version\":\"1.0.0\"}\n",
                "+{\"name\":\"node-shared\",\"version\":\"2.0.0\"}\n",
            ),
        ),
        (
            "cargo/shared/Cargo.toml",
            concat!(
                "--- a/cargo/shared/Cargo.toml\n",
                "+++ b/cargo/shared/Cargo.toml\n",
                "@@ -1,3 +1,3 @@\n",
                " [package]\n",
                " name = \"cargo-shared\"\n",
                "-version = \"1.0.0\"\n",
                "+version = \"2.0.0\"\n",
            ),
        ),
        (
            "python/shared/pyproject.toml",
            concat!(
                "--- a/python/shared/pyproject.toml\n",
                "+++ b/python/shared/pyproject.toml\n",
                "@@ -1,3 +1,3 @@\n",
                " [project]\n",
                " name = \"python-shared\"\n",
                "-version = \"1.0.0\"\n",
                "+version = \"2.0.0\"\n",
            ),
        ),
        (
            "python/app/pyproject.toml",
            concat!(
                "--- a/python/app/pyproject.toml\n",
                "+++ b/python/app/pyproject.toml\n",
                "@@ -1,6 +1,6 @@\n",
                " [project]\n",
                " name = \"python-app\"\n",
                "-version = \"1.0.0\"\n",
                "+version = \"1.0.1\"\n",
                " dependencies = [\n",
                "-  \"python-shared ==1.0.0\",\n",
                "+  \"python-shared ==2.0.0\",\n",
                " ]\n",
            ),
        ),
        (
            "dotnet/shared/Shared.csproj",
            concat!(
                "--- a/dotnet/shared/Shared.csproj\n",
                "+++ b/dotnet/shared/Shared.csproj\n",
                "@@ -1,6 +1,6 @@\n",
                " <Project Sdk=\"Microsoft.NET.Sdk\">\n",
                "   <PropertyGroup>\n",
                "     <PackageId>dotnet-shared</PackageId>\n",
                "-    <Version>1.0.0</Version>\n",
                "+    <Version>2.0.0</Version>\n",
                "   </PropertyGroup>\n",
                " </Project>\n",
            ),
        ),
        (
            "dotnet/app/App.csproj",
            concat!(
                "--- a/dotnet/app/App.csproj\n",
                "+++ b/dotnet/app/App.csproj\n",
                "@@ -1,9 +1,9 @@\n",
                " <Project Sdk=\"Microsoft.NET.Sdk\">\n",
                "   <PropertyGroup>\n",
                "     <PackageId>dotnet-app</PackageId>\n",
                "-    <Version>1.0.0</Version>\n",
                "+    <Version>1.0.1</Version>\n",
                "   </PropertyGroup>\n",
                "   <ItemGroup>\n",
                "-    <PackageReference Include=\"dotnet-shared\" Version=\"[1.0.0]\" />\n",
                "+    <PackageReference Include=\"dotnet-shared\" Version=\"[2.0.0]\" />\n",
                "   </ItemGroup>\n",
                " </Project>\n",
            ),
        ),
        (
            "json/shared/meta.json",
            concat!(
                "--- a/json/shared/meta.json\n",
                "+++ b/json/shared/meta.json\n",
                "@@ -1,1 +1,1 @@\n",
                "-{\"name\":\"json-shared\",\"meta\":{\"version\":\"1.0.0\"}}\n",
                "+{\"name\":\"json-shared\",\"meta\":{\"version\":\"2.0.0\"}}\n",
            ),
        ),
        (
            "json/app/meta.json",
            concat!(
                "--- a/json/app/meta.json\n",
                "+++ b/json/app/meta.json\n",
                "@@ -1,5 +1,5 @@\n",
                " {\n",
                "   \"name\": \"json-app\",\n",
                "-  \"meta\": { \"version\": \"1.0.0\" },\n",
                "-  \"dependencies\": { \"json-shared\": \"^1.0.0\" }\n",
                "+  \"meta\": { \"version\": \"1.0.1\" },\n",
                "+  \"dependencies\": { \"json-shared\": \"^2.0.0\" }\n",
                " }\n",
            ),
        ),
        (
            "toml/app/version.toml",
            concat!(
                "--- a/toml/app/version.toml\n",
                "+++ b/toml/app/version.toml\n",
                "@@ -1,6 +1,6 @@\n",
                " [package]\n",
                " name = \"toml-app\"\n",
                "-version = \"1.0.0\"\n",
                "+version = \"1.0.1\"\n",
                " \n",
                " [dependencies]\n",
                "-toml-shared = \"^1.0.0\"\n",
                "+toml-shared = \"^2.0.0\"\n",
            ),
        ),
    ] {
        assert_eq!(
            edit(&preview, path)["diff"].as_str().expect("diff"),
            expected,
            "golden diff for {path}"
        );
    }
    for path in [
        "node/app/package.json",
        "cargo/shared/Cargo.toml",
        "cargo/app/Cargo.toml",
        "toml/shared/version.toml",
    ] {
        assert!(!edit(&preview, path)["diff"].as_str().unwrap().is_empty());
    }
    for path in [
        "node/shared/package.json",
        "cargo/shared/Cargo.toml",
        "python/shared/pyproject.toml",
        "dotnet/shared/Shared.csproj",
        "json/shared/meta.json",
        "toml/shared/version.toml",
    ] {
        assert_eq!(fixture.read(path), original(path), "preview leaves {path}");
    }

    let applied = fixture.json(
        &[
            "release",
            "edit",
            "--config",
            "policy.yaml",
            "--approve",
            &digest,
            "--json",
        ],
        0,
    );
    assert_eq!(applied["data"]["preview"], false);
    assert_eq!(applied["data"]["operationId"], operation);
    assert_eq!(applied["data"]["bindingDigest"], digest);
    assert_eq!(applied["data"]["applied"].as_array().unwrap().len(), 12);

    assert_eq!(
        fixture.read("node/shared/package.json"),
        "{\"name\":\"node-shared\",\"version\":\"2.0.0\"}\n"
    );
    assert_eq!(
        fixture.read("node/app/package.json"),
        NODE_APP
            .replace("\"version\": \"1.0.0\"", "\"version\": \"1.0.1\"")
            .replace("\"node-shared\": \"^1.0.0\"", "\"node-shared\": \"^2.0.0\"")
    );
    assert_eq!(
        fixture.read("cargo/app/Cargo.toml"),
        CARGO_APP
            .replace("version = \"1.0.0\"", "version = \"1.0.1\"")
            .replace("cargo-shared = \"^1.0.0\"", "cargo-shared = \"^2.0.0\"")
    );
    assert_eq!(
        fixture.read("python/app/pyproject.toml"),
        PYTHON_APP
            .replace("version = \"1.0.0\"", "version = \"1.0.1\"")
            .replace("==1.0.0", "==2.0.0")
    );
    assert_eq!(
        fixture.read("dotnet/app/App.csproj"),
        DOTNET_APP
            .replace("<Version>1.0.0</Version>", "<Version>1.0.1</Version>")
            .replace("Version=\"[1.0.0]\"", "Version=\"[2.0.0]\"")
    );
    let json_app = fixture.read("json/app/meta.json");
    assert!(json_app.contains("\"meta\": { \"version\": \"1.0.1\" },\r\n"));
    assert!(json_app.contains("\"dependencies\": { \"json-shared\": \"^2.0.0\" }\r\n"));
    assert!(json_app.ends_with("}\r\n"));
    assert_eq!(
        fixture.read("toml/app/version.toml"),
        TOML_APP
            .replace("version = \"1.0.0\"", "version = \"1.0.1\"")
            .replace("toml-shared = \"^1.0.0\"", "toml-shared = \"^2.0.0\"")
    );

    // Replaying the same approval verifies the completed operation and skips writes.
    let replay = fixture.json(
        &[
            "release",
            "edit",
            "--config",
            "policy.yaml",
            "--approve",
            &digest,
            "--json",
        ],
        0,
    );
    assert_eq!(replay["data"]["applied"].as_array().unwrap().len(), 12);
}

fn original(path: &str) -> &'static str {
    match path {
        "node/shared/package.json" => NODE_SHARED,
        "node/app/package.json" => NODE_APP,
        "cargo/shared/Cargo.toml" => CARGO_SHARED,
        "cargo/app/Cargo.toml" => CARGO_APP,
        "python/shared/pyproject.toml" => PYTHON_SHARED,
        "python/app/pyproject.toml" => PYTHON_APP,
        "dotnet/shared/Shared.csproj" => DOTNET_SHARED,
        "dotnet/app/App.csproj" => DOTNET_APP,
        "json/shared/meta.json" => JSON_SHARED,
        "json/app/meta.json" => JSON_APP,
        "toml/shared/version.toml" => TOML_SHARED,
        "toml/app/version.toml" => TOML_APP,
        _ => "",
    }
}

const NODE_POLICY: &str = r#"version: 1
workflow: {profile: gitflow}
monorepo:
  strategy: independent
  projects:
    - {name: node-shared, path: node/shared, versionFile: package.json, tagPattern: 'node-shared/v{version}'}
    - {name: node-app, path: node/app, versionFile: package.json, tagPattern: 'node-app/v{version}'}
"#;

fn node_fixture(app_lock: bool, shared_lock: bool) -> Fixture {
    let fixture = Fixture::new();
    fixture.write("policy.yaml", NODE_POLICY);
    fixture.write("node/shared/package.json", NODE_SHARED);
    fixture.write("node/app/package.json", NODE_APP);
    if app_lock {
        fixture.write("node/app/package-lock.json", "{\"lockfileVersion\":3}\n");
    }
    if shared_lock {
        fixture.write("node/shared/package-lock.json", "{\"lockfileVersion\":3}\n");
    }
    fixture.commit("chore: establish project baselines");
    fixture.git(&["tag", "-a", "node-shared/v1.0.0", "-m", "fixture baseline"]);
    fixture.git(&["tag", "-a", "node-app/v1.0.0", "-m", "fixture baseline"]);
    fixture.write("node/shared/change.txt", "breaking change\n");
    fixture.commit("feat(shared)!: change the public API");
    fixture
}

fn node_preview(fixture: &Fixture) -> Value {
    fixture.json(&["release", "edit", "--config", "policy.yaml", "--json"], 0)
}

#[test]
fn blocks_dependency_edits_when_an_affected_lockfile_exists() {
    let fixture = node_fixture(true, false);
    let preview = node_preview(&fixture);
    let lockfile = &preview["data"]["lockfiles"][0];
    assert_eq!(lockfile["path"], "node/app/package-lock.json");
    assert_eq!(lockfile["required"], true);
    assert_eq!(lockfile["status"], "blocked");
    assert_eq!(lockfile["reason"], "content-trust-unavailable");
    assert_eq!(
        lockfile["manifests"],
        serde_json::json!(["node/app/package.json"])
    );
    assert_eq!(preview["data"]["canApply"], false);
    assert_eq!(preview["data"]["blockers"][0]["kind"], "lockfile");
    assert_eq!(
        preview["data"]["blockers"][0]["path"],
        "node/app/package-lock.json"
    );
    let digest = preview["data"]["bindingDigest"].as_str().expect("digest");
    let blocked = fixture.json(
        &[
            "release",
            "edit",
            "--config",
            "policy.yaml",
            "--approve",
            digest,
            "--json",
        ],
        4,
    );
    assert_eq!(
        blocked["diagnostics"][0]["key"],
        "release.lockfile_required"
    );
    assert_eq!(
        blocked["diagnostics"][0]["details"]["lockfiles"],
        serde_json::json!(["node/app/package-lock.json"])
    );
    assert_eq!(fixture.read("node/shared/package.json"), NODE_SHARED);
    assert_eq!(fixture.read("node/app/package.json"), NODE_APP);
    assert_eq!(
        fixture.read("node/app/package-lock.json"),
        "{\"lockfileVersion\":3}\n"
    );
}

#[test]
fn reports_unaffected_lockfiles_and_blocks_new_ones_before_apply() {
    let shared_lock = node_fixture(false, true);
    let preview = node_preview(&shared_lock);
    let lockfile = &preview["data"]["lockfiles"][0];
    assert_eq!(lockfile["path"], "node/shared/package-lock.json");
    assert_eq!(lockfile["required"], false);
    assert_eq!(lockfile["status"], "unchanged");
    assert_eq!(lockfile["reason"], Value::Null);
    assert_eq!(preview["data"]["canApply"], true);
    let digest = preview["data"]["bindingDigest"].as_str().expect("digest");
    shared_lock.json(
        &[
            "release",
            "edit",
            "--config",
            "policy.yaml",
            "--approve",
            digest,
            "--json",
        ],
        0,
    );
    assert_eq!(
        shared_lock.read("node/shared/package.json"),
        "{\"name\":\"node-shared\",\"version\":\"2.0.0\"}\n"
    );
    assert_eq!(
        shared_lock.read("node/shared/package-lock.json"),
        "{\"lockfileVersion\":3}\n"
    );

    // A lockfile created after the preview still blocks the apply.
    let created_later = node_fixture(false, false);
    let preview = node_preview(&created_later);
    assert_eq!(preview["data"]["canApply"], true);
    let digest = preview["data"]["bindingDigest"]
        .as_str()
        .expect("digest")
        .to_owned();
    created_later.write("node/app/package-lock.json", "{\"lockfileVersion\":3}\n");
    let blocked = created_later.json(
        &[
            "release",
            "edit",
            "--config",
            "policy.yaml",
            "--approve",
            &digest,
            "--json",
        ],
        4,
    );
    assert_eq!(
        blocked["diagnostics"][0]["key"],
        "release.lockfile_required"
    );
    assert_eq!(created_later.read("node/app/package.json"), NODE_APP);
    assert_eq!(created_later.read("node/shared/package.json"), NODE_SHARED);
    // Removing it lets the same approval apply.
    fs::remove_file(created_later.repository.join("node/app/package-lock.json"))
        .expect("remove lockfile");
    created_later.json(
        &[
            "release",
            "edit",
            "--config",
            "policy.yaml",
            "--approve",
            &digest,
            "--json",
        ],
        0,
    );
    assert_eq!(
        created_later.read("node/shared/package.json"),
        "{\"name\":\"node-shared\",\"version\":\"2.0.0\"}\n"
    );
}

#[test]
fn protects_dirty_manifests_and_rejects_changed_or_malformed_approvals() {
    let fixture = node_fixture(false, false);
    let preview = node_preview(&fixture);
    let digest = preview["data"]["bindingDigest"]
        .as_str()
        .expect("digest")
        .to_owned();
    let user_edit = "{\"name\":\"node-shared\",\"version\":\"9.9.9\"}\n";
    fixture.write("node/shared/package.json", user_edit);
    let stale = fixture.json(
        &[
            "release",
            "edit",
            "--config",
            "policy.yaml",
            "--approve",
            &digest,
            "--json",
        ],
        4,
    );
    assert_eq!(stale["diagnostics"][0]["key"], "monorepo.edit_conflict");
    assert_eq!(
        stale["diagnostics"][0]["details"]["path"],
        "node/shared/package.json"
    );
    assert_eq!(fixture.read("node/shared/package.json"), user_edit);
    assert_eq!(fixture.read("node/app/package.json"), NODE_APP);
    assert_eq!(preview["data"]["edits"][0]["path"], "node/app/package.json");

    // Preview also refuses a dirty pinned manifest without changing it.
    let dirty = node_fixture(false, false);
    dirty.write("node/shared/package.json", user_edit);
    let refused = dirty.json(&["release", "edit", "--config", "policy.yaml", "--json"], 4);
    assert_eq!(refused["diagnostics"][0]["key"], "monorepo.edit_conflict");
    assert_eq!(dirty.read("node/shared/package.json"), user_edit);

    // A changed digest or malformed approval cannot reuse a plan.
    let mismatch = node_fixture(false, false);
    let preview = node_preview(&mismatch);
    let digest = preview["data"]["bindingDigest"].as_str().expect("digest");
    let mut changed = digest.to_owned();
    changed.push('0');
    for approval in [changed.as_str(), "not-a-digest"] {
        let rejected = mismatch.json(
            &[
                "release",
                "edit",
                "--config",
                "policy.yaml",
                "--approve",
                approval,
                "--json",
            ],
            6,
        );
        assert_eq!(
            rejected["diagnostics"][0]["key"],
            "release.approval_changed"
        );
    }
    assert_eq!(mismatch.read("node/shared/package.json"), NODE_SHARED);
    assert_eq!(mismatch.read("node/app/package.json"), NODE_APP);
}

#[test]
fn rejects_unsupported_dependency_constraint_edits() {
    let fixture = Fixture::new();
    fixture.write("policy.yaml", NODE_POLICY);
    fixture.write("node/shared/package.json", NODE_SHARED);
    fixture.write(
        "node/app/package.json",
        "{\n  \"name\": \"node-app\",\n  \"version\": \"1.0.0\",\n  \"dependencies\": {\n    \"node-shared\": \"=1.0.0\"\n  }\n}\n",
    );
    fixture.commit("chore: establish project baselines");
    fixture.git(&["tag", "-a", "node-shared/v1.0.0", "-m", "baseline"]);
    fixture.git(&["tag", "-a", "node-app/v1.0.0", "-m", "baseline"]);
    fixture.write("node/shared/change.txt", "breaking\n");
    fixture.commit("feat(shared)!: change the public API");
    let rejected = fixture.json(&["release", "edit", "--config", "policy.yaml", "--json"], 4);
    assert_eq!(
        rejected["diagnostics"][0]["key"],
        "monorepo.edit_unsupported"
    );
    assert_eq!(
        rejected["diagnostics"][0]["details"]["manifest"],
        "node/app/package.json#dependencies.node-shared"
    );
    assert_eq!(fixture.read("node/shared/package.json"), NODE_SHARED);
}

#[test]
fn text_preview_shows_diffs_lockfiles_and_approval() {
    let fixture = node_fixture(false, false);
    let output = fixture.arlott(&["release", "edit", "--config", "policy.yaml"]);
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout).expect("UTF-8 text");
    assert!(text.contains("Release edit preview at"));
    assert!(text.contains("node/app/package.json (node)"));
    assert!(text.contains("-  \"version\": \"1.0.0\""));
    assert!(text.contains("+  \"version\": \"1.0.1\""));
    let digest = text
        .lines()
        .find_map(|line| line.strip_prefix("Apply this exact preview with --approve "))
        .expect("text preview approval");
    assert!(digest.contains('.'));
    assert!(text.contains(&format!("Approval {digest}")));
    let applied = fixture.arlott(&[
        "release",
        "edit",
        "--config",
        "policy.yaml",
        "--approve",
        digest,
    ]);
    assert_eq!(applied.status.code(), Some(0));
    let text = String::from_utf8(applied.stdout).expect("UTF-8 text");
    assert!(text.contains("Applied release edit"));
    assert!(text.contains("Applied 2 manifest(s)"));
}

#[test]
fn execution_journal_rolls_back_tool_writes_after_a_later_conflict() {
    use arlott_application::{
        execution::{
            Approval, ExecutionPlan, ExecutionStep, PlanConsent, RunOptions, StepStatus, execute,
        },
        monorepo::{FileChange, edit_plan},
    };
    use arlott_domain::execution::ExecutionMode;
    use arlott_domain::operation::OperationState;
    use arlott_git::{
        CancellationToken,
        manifest_effect::{ManifestEffects, ManifestWrite, digest},
    };
    use arlott_storage::Storage;
    use std::fs;

    let temp = tempfile::tempdir().expect("temporary directory");
    let root = dunce::canonicalize(temp.path()).expect("canonical root");
    let first = root.join("a/package.json");
    fs::create_dir_all(first.parent().expect("parent")).expect("directory");
    fs::write(&first, "before-a").expect("first manifest");
    let before_a = b"before-a".to_vec();
    let after_a = b"after-a".to_vec();
    let before_b = b"before-b".to_vec();
    let after_b = b"after-b".to_vec();
    let repository = root.to_string_lossy().into_owned();
    let plan: ExecutionPlan = edit_plan(
        &repository,
        "policy",
        "head",
        &repository,
        &[
            FileChange {
                path: "a/package.json".into(),
                before_hash: digest(&before_a),
                after_hash: digest(&after_a),
            },
            FileChange {
                path: "b/package.json".into(),
                before_hash: digest(&before_b),
                after_hash: digest(&after_b),
            },
        ],
        Some("attempt"),
    )
    .expect("edit plan");
    assert_eq!(plan.steps.len(), 2);
    let write_for = |step: &ExecutionStep, path: &str, before: &[u8], after: &[u8]| ManifestWrite {
        step_id: step.id.clone(),
        path: root.join(path),
        display: path.into(),
        expected_hash: digest(before),
        intended_hash: digest(after),
        expected_before: before.to_vec(),
        intended_after: after.to_vec(),
    };
    let writes = vec![
        write_for(&plan.steps[0], "a/package.json", &before_a, &after_a),
        write_for(&plan.steps[1], "b/package.json", &before_b, &after_b),
    ];
    let mut store = Storage::open_in_memory().expect("journal");
    let cancel = CancellationToken::new();
    let (mut effects, handles) = ManifestEffects::new(writes, cancel.clone());
    let approval = Approval::Plan(PlanConsent {
        binding_digest: plan.binding_digest.clone(),
    });
    let options = RunOptions {
        mode: ExecutionMode::Safe,
        owner: plan.repository_id.clone(),
        now: 10,
        lease_expires_at: 120,
        approval: Some(approval),
    };
    let error = execute(&mut store, &mut effects, &plan, &options, &())
        .expect_err("second manifest is absent");
    assert!(
        matches!(
            error,
            arlott_application::execution::ExecutionError::Conflict { .. }
        ),
        "unexpected error: {error}"
    );
    let rollback = handles.rollback();
    assert_eq!(rollback.restored, vec!["a/package.json"]);
    assert!(rollback.preserved.is_empty());
    assert_eq!(fs::read(&first).expect("restored"), before_a);
    assert_eq!(
        store
            .operation(&plan.operation_id)
            .expect("operation")
            .map(|operation| operation.state),
        Some(OperationState::ConflictDetected)
    );
    let steps = store.steps(&plan.operation_id).expect("steps");
    assert_eq!(
        steps
            .iter()
            .find(|step| step.step_id == plan.steps[0].id)
            .map(|step| step.status),
        Some(StepStatus::Applied)
    );
    assert_eq!(
        steps
            .iter()
            .find(|step| step.step_id == plan.steps[1].id)
            .map(|step| step.status),
        Some(StepStatus::Conflict)
    );
}

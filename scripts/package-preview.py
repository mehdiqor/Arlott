import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
import zipfile


TARGETS = {
    "x86_64-pc-windows-msvc": ("zip", "arlott.exe"),
    "aarch64-pc-windows-msvc": ("zip", "arlott.exe"),
    "x86_64-apple-darwin": ("tar.gz", "arlott"),
    "aarch64-apple-darwin": ("tar.gz", "arlott"),
    "x86_64-unknown-linux-gnu": ("tar.gz", "arlott"),
    "aarch64-unknown-linux-gnu": ("tar.gz", "arlott"),
}
LICENSES = ("LICENSE-MIT", "LICENSE-APACHE")


def checked_version(tag):
    if re.fullmatch(r"v0\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", tag) is None:
        raise ValueError(f"Expected a v0.MINOR.PATCH preview tag, received {tag}")
    version = tag[1:]
    with Path("Cargo.toml").open("rb") as manifest:
        declared = tomllib.load(manifest)["workspace"]["package"]["version"]
    if version != declared:
        raise ValueError(f"Tag {tag} does not match the workspace version {declared}")
    return version


def smoke_test(binary, version, root):
    install_dir = root / "user bin"
    install_dir.mkdir()
    installed = install_dir / binary.name
    shutil.copy2(binary, installed)
    if Path(shutil.which(binary.name, path=str(install_dir)) or "") != installed:
        raise RuntimeError("The preview executable did not resolve in the installation directory")
    reported = subprocess.check_output([installed, "--version"], text=True).strip()
    if reported != f"arlott {version}":
        raise RuntimeError(f"Unexpected executable version: {reported}")
    subprocess.run([installed, "--help"], check=True, stdout=subprocess.DEVNULL)
    repository = root / "repository with space and café"
    repository.mkdir()
    subprocess.run(["git", "init", "--initial-branch=main", "--template="], cwd=repository, check=True)
    for command in (("validate", "branch"), ("hooks", "status")):
        output = subprocess.check_output([installed, *command, "--json"], cwd=repository)
        result = json.loads(output)
        if result["exitCode"] != 0 or result["command"] != " ".join(command):
            raise RuntimeError(f"The installed CLI returned an invalid response for {command}")
    installed.unlink()
    if shutil.which(binary.name, path=str(install_dir)) is not None:
        raise RuntimeError("The preview executable is still resolvable after uninstall")


def package(version, target, output):
    extension, executable = TARGETS[target]
    target_dir = Path(os.environ.get("CARGO_TARGET_DIR", "target")).resolve()
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "--package", "arlott",
         "--target", target, "--target-dir", target_dir],
        check=True,
    )
    output.mkdir(parents=True, exist_ok=True)
    archive_path = output / f"arlott-{version}-{target}.{extension}"
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary)
        payload = root / "payload"
        payload.mkdir()
        shutil.copy2(target_dir / target / "release" / executable, payload)
        for license_file in LICENSES:
            shutil.copyfile(license_file, payload / license_file)
        files = (executable, *LICENSES)

        extracted = root / "extracted"
        if extension == "zip":
            with zipfile.ZipFile(archive_path, "w", zipfile.ZIP_DEFLATED) as archive:
                for name in files:
                    archive.write(payload / name, name)
            with zipfile.ZipFile(archive_path) as archive:
                archive.extractall(extracted)
        else:
            with tarfile.open(archive_path, "w:gz") as archive:
                for name in files:
                    archive.add(payload / name, arcname=name)
            with tarfile.open(archive_path) as archive:
                archive.extractall(extracted, filter="data")

        for name in LICENSES:
            if (extracted / name).read_bytes() != Path(name).read_bytes():
                raise RuntimeError(f"Archive license differs from the checked-out {name}")
        smoke_test(extracted / executable, version, root)
    print(archive_path)


def main():
    parser = argparse.ArgumentParser(description="Build and smoke-test an Arlott CLI preview archive.")
    parser.add_argument("tag")
    parser.add_argument("target", choices=TARGETS)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    package(checked_version(args.tag), args.target, args.output)


if __name__ == "__main__":
    main()
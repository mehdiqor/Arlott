import { spawnSync } from 'node:child_process';
import { join } from 'node:path';

const allowedDependencies = new Map([
  ['crates/domain/Cargo.toml', []],
  ['crates/application/Cargo.toml', ['crates/domain/Cargo.toml']],
  ['crates/graph/Cargo.toml', ['crates/application/Cargo.toml']],
  ['crates/git/Cargo.toml', ['crates/application/Cargo.toml']],
  ['apps/cli/Cargo.toml', ['crates/application/Cargo.toml', 'crates/config/Cargo.toml', 'crates/domain/Cargo.toml', 'crates/git/Cargo.toml', 'crates/manifests/Cargo.toml', 'crates/security/Cargo.toml']],
  ['crates/manifests/Cargo.toml', ['crates/application/Cargo.toml', 'crates/domain/Cargo.toml']],
  ['crates/security/Cargo.toml', ['crates/application/Cargo.toml']],
  ['crates/config/Cargo.toml', ['crates/application/Cargo.toml', 'crates/domain/Cargo.toml']],
]);

const allowedRegistryDependencies = new Map([
  ['arlott-domain', new Set(['jiff', 'regex', 'semver'])],
  ['arlott-application', new Set(['secrecy'])],
  ['arlott-manifests', new Set(['roxmltree', 'serde', 'serde_json', 'semver', 'thiserror', 'toml'])],
  ['arlott-security', new Set(['keyring', 'regex', 'rustix', 'secrecy', 'serde', 'serde_json', 'sha2', 'tempfile', 'thiserror', 'url'])],
  ['arlott', new Set(['clap', 'serde_json', 'tempfile', 'tokio'])],
  ['arlott-config', new Set(['jiff', 'jsonschema', 'serde', 'serde_json', 'sha2', 'thiserror', 'yaml-rust2'])],
  ['arlott-graph', new Set(['tempfile', 'tokio'])],
  ['arlott-git', new Set(['command-group', 'gix', 'tempfile', 'thiserror', 'tokio', 'tokio-util'])],
]);

const cargo = spawnSync(
  'cargo',
  ['metadata', '--format-version', '1', '--locked', '--all-features'],
  { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'], maxBuffer: 16 * 1024 * 1024 },
);
if (cargo.error) {
  throw cargo.error;
}
if (cargo.status !== 0) {
  process.exit(cargo.status ?? 1);
}

const metadata = JSON.parse(cargo.stdout);
const packages = new Map(metadata.packages.map((pkg) => [pkg.id, pkg]));
const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
const policy = new Map(
  [...allowedDependencies].map(([manifest, dependencies]) => [
    join(metadata.workspace_root, manifest),
    new Set(dependencies.map((path) => join(metadata.workspace_root, path))),
  ]),
);

for (const memberId of metadata.workspace_members) {
  const member = packages.get(memberId);
  const allowed = policy.get(join(member.manifest_path));
  if (!allowed) {
    console.error(`Missing architecture rules for ${member.name}`);
    process.exitCode = 1;
    continue;
  }

  for (const edge of nodes.get(memberId).deps) {
    const dependency = packages.get(edge.pkg);
    const graphTestAdapter = member.name === 'arlott-graph' &&
      join(dependency.manifest_path) === join(metadata.workspace_root, 'crates/git/Cargo.toml') &&
      edge.dep_kinds.every(({ kind }) => kind === 'dev');
    const approvedRegistryPackage =
      dependency.source === 'registry+https://github.com/rust-lang/crates.io-index' &&
      allowedRegistryDependencies.get(member.name)?.has(dependency.name);
    if (!allowed.has(join(dependency.manifest_path)) && !approvedRegistryPackage && !graphTestAdapter) {
      console.error(`Forbidden dependency: ${member.name} -> ${dependency.name}`);
      process.exitCode = 1;
    }
  }
}

const cli = [...packages.values()].find((pkg) => pkg.name === 'arlott' &&
  join(pkg.manifest_path) === join(metadata.workspace_root, 'apps/cli/Cargo.toml'));
if (cli) {
  const pending = [cli.id];
  const seen = new Set();
  while (pending.length > 0) {
    const id = pending.pop();
    if (seen.has(id)) continue;
    seen.add(id);
    const dependency = packages.get(id);
    if (/^(tauri|wry|webkit2gtk|webview2-com)(-|$)/.test(dependency.name)) {
      console.error(`CLI dependency graph pulls in a desktop runtime: ${dependency.name}`);
      process.exitCode = 1;
    }
    pending.push(...(nodes.get(id)?.dependencies ?? []));
  }
}
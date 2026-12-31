import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';

const repository = 'https://github.com/mehdiqor/Arlott';
const licenseExpression = 'MIT OR Apache-2.0';

const cargo = spawnSync(
  'cargo',
  ['metadata', '--format-version', '1', '--locked', '--no-deps', '--offline'],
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
const root = metadata.workspace_root;
const licenseNames = ['LICENSE-MIT', 'LICENSE-APACHE'];
const licenses = new Map(licenseNames.map((name) => [name, readFileSync(resolve(root, name))]));
const readme = readFileSync(resolve(root, 'README.md'));
let failed = false;

function reject(pkg, message) {
  console.error(`${pkg.name}: ${message}`);
  failed = true;
}

for (const memberId of metadata.workspace_members) {
  const pkg = packages.get(memberId);
  const directory = dirname(pkg.manifest_path);
  if (pkg.license !== licenseExpression) {
    reject(pkg, `license must be ${licenseExpression}`);
  }
  if (!pkg.description?.trim()) {
    reject(pkg, 'description is missing');
  }
  if (pkg.repository !== repository) {
    reject(pkg, `repository must be ${repository}`);
  }
  if (pkg.license_file) {
    reject(pkg, 'license-file must not override the SPDX license expression');
  }

  const packageReadme = pkg.readme && resolve(directory, pkg.readme);
  if (!packageReadme || !existsSync(packageReadme)) {
    reject(pkg, 'readme is missing');
  } else if (!readme.equals(readFileSync(packageReadme))) {
    reject(pkg, 'readme differs from the repository README');
  }

  for (const name of licenseNames) {
    const path = resolve(directory, name);
    if (!existsSync(path)) {
      reject(pkg, `${name} is missing`);
    } else if (!licenses.get(name).equals(readFileSync(path))) {
      reject(pkg, `${name} differs from the repository copy`);
    }
  }
}

if (failed) {
  process.exit(1);
}
console.log(`Verified license texts and publish metadata for ${metadata.workspace_members.length} packages.`);

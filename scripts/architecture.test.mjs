import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { copyFileSync, mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const check = fileURLToPath(new URL('./check-architecture.mjs', import.meta.url));
const toolchain = fileURLToPath(new URL('../rust-toolchain.toml', import.meta.url));

test('rejects an optional platform-specific adapter dependency from Domain', (t) => {
  const workspace = mkdtempSync(join(tmpdir(), 'arlott-architecture-'));
  t.after(() => rmSync(workspace, { recursive: true, force: true }));
  copyFileSync(toolchain, join(workspace, 'rust-toolchain.toml'));

  for (const [path, name] of [
    ['crates/domain', 'arlott-domain'],
    ['fixtures/adapter', 'synthetic-adapter'],
  ]) {
    mkdirSync(join(workspace, path, 'src'), { recursive: true });
    writeFileSync(join(workspace, path, 'src/lib.rs'), '');
    writeFileSync(join(workspace, path, 'Cargo.toml'), `[package]
name = "${name}"
version = "0.1.0"
edition = "2024"`);
  }

  writeFileSync(join(workspace, 'Cargo.toml'), `[workspace]
members = ["crates/domain"]
exclude = ["fixtures/adapter"]
resolver = "3"`);
  const domainManifest = join(workspace, 'crates/domain/Cargo.toml');
  const dependency = `

[target.'cfg(windows)'.dependencies]
adapter = { package = "synthetic-adapter", path = "../../fixtures/adapter", optional = true }`;
  writeFileSync(domainManifest, dependency, { flag: 'a' });

  const lock = spawnSync('cargo', ['generate-lockfile', '--offline'], {
    cwd: workspace,
    encoding: 'utf8',
  });
  assert.ifError(lock.error);
  assert.equal(lock.status, 0, lock.stderr);

  const result = spawnSync(process.execPath, [check], { cwd: workspace, encoding: 'utf8' });
  assert.ifError(result.error);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /Forbidden dependency: arlott-domain -> synthetic-adapter/);
});
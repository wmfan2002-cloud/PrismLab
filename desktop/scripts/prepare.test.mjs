import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { cargoBuildEnv, parseOptions, validateVersions } from './prepare.mjs';

test('normal and release builds preserve explicit preparation', () => {
  assert.equal(parseOptions([]).release, false);
  assert.equal(parseOptions(['--release']).release, true);
  assert.ok(parseOptions(['--service-dir', '../target/debug', '--web-dir', '../web/dist'])['--web-dir']);
});
test('reject partial, duplicate, missing and unknown options', () => {
  for (const args of [['--service-dir', '.'], ['--web-dir'], ['--release', '--release'], ['--unknown'], ['--service-dir', '--web-dir', '.']]) assert.throws(() => parseOptions(args));
});
test('release manifests stay coherent and missing or mixed versions fail before preparation', () => {
  const read = path => readFileSync(new URL(path, import.meta.url), 'utf8');
  const lock = JSON.parse(read('../package-lock.json'));
  const versions = [JSON.parse(read('../package.json')).version, lock.version, lock.packages[''].version, JSON.parse(read('../src-tauri/tauri.conf.json')).version,
    ...['../src-tauri/Cargo.toml', '../../Cargo.toml'].map(path => read(path).match(/^version\s*=\s*"([^"]+)"/m)?.[1])];
  assert.equal(validateVersions(versions), versions[0]);
  for (const values of [[], [undefined], ['bad'], ['0.1.1', undefined], ['0.1.1', '0.1.0']]) assert.throws(() => validateVersions(values));
});

test('core crates do not acquire the desktop framework', () => {
  const workspace = readFileSync(new URL('../../Cargo.toml', import.meta.url), 'utf8');
  assert.doesNotMatch(workspace, /tauri|desktop/);
  for (const name of ['domain', 'runtime', 'application', 'host', 'web', 'collaboration']) {
    assert.doesNotMatch(readFileSync(new URL(`../../crates/prismlab-${name}/Cargo.toml`, import.meta.url), 'utf8'), /tauri/);
  }
});

test('desktop hosts the prepared Web workbench on the local Tauri origin with locked-down capabilities', () => {
  const conf = JSON.parse(readFileSync(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8'));
  assert.equal(conf.build.frontendDist, '../src-tauri/resources/web');
  assert.equal(conf.bundle.windows.webviewInstallMode.type, 'downloadBootstrapper');
  assert.match(cargoBuildEnv('win32', true, {}).RUSTFLAGS ?? '', /\+crt-static/);
  assert.equal(cargoBuildEnv('win32', false, {}).RUSTFLAGS, undefined);
  assert.equal(cargoBuildEnv('linux', true, {}).RUSTFLAGS, undefined);
  assert.match(conf.app.security.csp, /script-src 'self'(;|$)/);
  assert.match(conf.app.security.csp, /style-src 'self'(;|$)/);
  assert.match(conf.app.security.csp, /connect-src [^;]*http:\/\/127\.0\.0\.1:\*/);
  assert.match(conf.app.security.csp, /frame-src [^;]*http:\/\/127\.0\.0\.1:\*/);
  assert.doesNotMatch(conf.app.security.csp, /unsafe-inline|unsafe-eval/);

  const capability = JSON.parse(readFileSync(new URL('../src-tauri/capabilities/main.json', import.meta.url), 'utf8'));
  assert.equal(capability.local, true);
  assert.equal('remote' in capability, false);
  assert.deepEqual(capability.windows, ['main']);
  assert.deepEqual(capability.platforms, ['windows', 'macOS', 'linux']);
  for (const permission of [
    'core:event:default',
    'core:window:allow-minimize',
    'core:window:allow-toggle-maximize',
    'core:window:allow-close',
    'core:window:allow-start-dragging',
    'core:window:allow-start-resize-dragging',
    'core:window:allow-is-maximized',
  ]) {
    assert.ok(capability.permissions.includes(permission), `missing ${permission}`);
  }
});

import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  assertNoSymlinks,
  cargoBuildArgs,
  cargoBuildEnv,
  parseOptions,
  resolveBuildJobs,
  validateVersions,
} from './prepare.mjs';

test('normal and release builds preserve explicit preparation', () => {
  assert.equal(parseOptions([]).release, false);
  assert.equal(parseOptions(['--release']).release, true);
  assert.equal(parseOptions(['--target', 'x86_64-unknown-linux-gnu']).target, 'x86_64-unknown-linux-gnu');
  assert.deepEqual(
    parseOptions(['--release', '--target', 'aarch64-unknown-linux-gnu']),
    { release: true, target: 'aarch64-unknown-linux-gnu' },
  );
  assert.ok(parseOptions(['--service-dir', '../target/debug', '--web-dir', '../web/dist'])['--web-dir']);
});

test('reject partial, duplicate, missing and unknown options', () => {
  for (const args of [
    ['--service-dir', '.'],
    ['--web-dir'],
    ['--release', '--release'],
    ['--unknown'],
    ['--service-dir', '--web-dir', '.'],
    ['--target'],
    ['--target', '--release'],
    ['--target', 'x86_64-unknown-linux-gnu', '--target', 'x86_64-pc-windows-msvc'],
    ['--target', '../escape'],
    ['--target', 'invalidtriple'],
    ['--target', 'x86_64/linux'],
  ]) {
    assert.throws(() => parseOptions(args), `expected rejection for ${JSON.stringify(args)}`);
  }
});

test('resolveBuildJobs honors PRISMLAB_BUILD_JOBS in 1..=32 and rejects invalid values', () => {
  assert.equal(resolveBuildJobs({}), '1');
  assert.equal(resolveBuildJobs({ PRISMLAB_BUILD_JOBS: '' }), '1');
  assert.equal(resolveBuildJobs({ PRISMLAB_BUILD_JOBS: undefined }), '1');
  assert.equal(resolveBuildJobs({ PRISMLAB_BUILD_JOBS: '1' }), '1');
  assert.equal(resolveBuildJobs({ PRISMLAB_BUILD_JOBS: '4' }), '4');
  assert.equal(resolveBuildJobs({ PRISMLAB_BUILD_JOBS: ' 16 ' }), '16');
  assert.equal(resolveBuildJobs({ PRISMLAB_BUILD_JOBS: '32' }), '32');
  for (const bad of ['0', '-1', '33', '100', '1.5', 'abc', '   ', '04', '4jobs']) {
    assert.throws(() => resolveBuildJobs({ PRISMLAB_BUILD_JOBS: bad }), `expected rejection for ${bad}`);
  }

  assert.deepEqual(
    cargoBuildArgs({
      release: true,
      target: 'x86_64-unknown-linux-gnu',
      buildRoot: '/tmp/build',
      env: { PRISMLAB_BUILD_JOBS: '4' },
    }),
    [
      'build',
      '-p',
      'prismlab-web',
      '--bins',
      '--jobs',
      '4',
      '--locked',
      '--offline',
      '--target-dir',
      '/tmp/build',
      '--target',
      'x86_64-unknown-linux-gnu',
      '--release',
    ],
  );
  assert.deepEqual(
    cargoBuildArgs({ release: false, buildRoot: '/tmp/build', env: {} }),
    [
      'build',
      '-p',
      'prismlab-web',
      '--bins',
      '--jobs',
      '1',
      '--locked',
      '--offline',
      '--target-dir',
      '/tmp/build',
    ],
  );
});

test('assertNoSymlinks accepts regular asset trees and rejects symbolic links', () => {
  const dir = mkdtempSync(join(tmpdir(), 'prismlab-prepare-symlinks-'));
  try {
    const webDir = join(dir, 'web');
    const nestedDir = join(webDir, 'assets');
    mkdirSync(nestedDir, { recursive: true });
    writeFileSync(join(webDir, 'index.html'), '<html></html>');
    writeFileSync(join(nestedDir, 'app.js'), 'console.log(1);');
    assert.doesNotThrow(() => assertNoSymlinks(webDir));

    const externalDir = join(dir, 'outside');
    mkdirSync(externalDir, { recursive: true });
    const linkPath = join(nestedDir, 'linked-dir');
    symlinkSync(externalDir, linkPath, process.platform === 'win32' ? 'junction' : 'dir');
    assert.throws(() => assertNoSymlinks(webDir), /symbolic link/i);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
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

test('Linux Tauri overlay declares deb/appimage targets and tracked hicolor icons', () => {
  const linuxConf = JSON.parse(
    readFileSync(new URL('../src-tauri/tauri.linux.conf.json', import.meta.url), 'utf8'),
  );
  assert.deepEqual(linuxConf.bundle.targets, ['deb', 'appimage']);
  assert.equal(linuxConf.bundle.linux.deb.section, 'devel');
  assert.equal(linuxConf.bundle.linux.deb.priority, 'optional');
  assert.ok(Array.isArray(linuxConf.bundle.linux.deb.recommends));
  assert.equal(linuxConf.bundle.linux.appimage.bundleMediaFramework, false);

  const gitignoreLines = readFileSync(new URL('../.gitignore', import.meta.url), 'utf8')
    .split(/\r?\n/)
    .map(line => line.trim())
    .filter(line => line && !line.startsWith('#'));
  const tauriDir = fileURLToPath(new URL('../src-tauri/', import.meta.url));
  assert.ok(Array.isArray(linuxConf.bundle.icon) && linuxConf.bundle.icon.length >= 5);

  for (const iconRel of linuxConf.bundle.icon) {
    const iconPath = join(tauriDir, iconRel);
    assert.ok(existsSync(iconPath), `missing icon file: ${iconRel}`);
    const stat = lstatSync(iconPath);
    assert.ok(stat.isFile() && !stat.isSymbolicLink(), `icon must be a regular file: ${iconRel}`);
    const expectedNegation = `!/src-tauri/${iconRel}`;
    assert.ok(
      gitignoreLines.includes(expectedNegation),
      `desktop/.gitignore must unignore ${expectedNegation}`,
    );
  }
});

test('macOS Tauri overlay declares dmg target, bundle metadata, and tracked icns icon', () => {
  const macosConf = JSON.parse(
    readFileSync(new URL('../src-tauri/tauri.macos.conf.json', import.meta.url), 'utf8'),
  );
  assert.equal(macosConf.mainBinaryName, 'PrismLab');
  assert.deepEqual(macosConf.bundle.targets, ['dmg']);
  assert.equal(macosConf.bundle.category, 'DeveloperTool');
  assert.equal(macosConf.bundle.shortDescription, 'Local-first multi-agent collaboration workbench');
  assert.equal(
    macosConf.bundle.longDescription,
    'PrismLab orchestrates locally installed coding agents in a shared local workspace.',
  );
  assert.equal(macosConf.bundle.macOS.minimumSystemVersion, '10.15');
  assert.deepEqual(macosConf.bundle.icon, ['icons/icon.icns']);

  const gitignoreLines = readFileSync(new URL('../.gitignore', import.meta.url), 'utf8')
    .split(/\r?\n/)
    .map(line => line.trim())
    .filter(line => line && !line.startsWith('#'));
  const tauriDir = fileURLToPath(new URL('../src-tauri/', import.meta.url));

  for (const iconRel of macosConf.bundle.icon) {
    const iconPath = join(tauriDir, iconRel);
    assert.ok(existsSync(iconPath), `missing icon file: ${iconRel}`);
    const stat = lstatSync(iconPath);
    assert.ok(stat.isFile() && !stat.isSymbolicLink(), `icon must be a regular file: ${iconRel}`);
    const expectedNegation = `!/src-tauri/${iconRel}`;
    assert.ok(
      gitignoreLines.includes(expectedNegation),
      `desktop/.gitignore must unignore ${expectedNegation}`,
    );
  }
});

import test from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readlinkSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import {
  packageLinuxCli,
  parseOptions,
  readWorkspaceVersion,
  renderInstallScript,
  renderReadme,
  resolveArch,
  resolveDefaultWebDir,
} from './package-linux-cli.mjs';

test('resolveArch maps explicit and host architectures and rejects invalid values', () => {
  assert.equal(resolveArch(undefined, 'x64'), 'x86_64');
  assert.equal(resolveArch(undefined, 'arm64'), 'aarch64');
  assert.equal(resolveArch(undefined, 'ia32'), 'x86_64');
  assert.equal(resolveArch('x86_64', 'arm64'), 'x86_64');
  assert.equal(resolveArch('aarch64', 'x64'), 'aarch64');
  assert.equal(resolveArch('x64', 'arm64'), 'x86_64');
  assert.equal(resolveArch('arm64', 'x64'), 'aarch64');
  assert.throws(() => resolveArch('riscv64'), /Unsupported Linux architecture/);
  assert.throws(() => resolveArch('i386'), /Unsupported Linux architecture/);
});

test('readWorkspaceVersion reads root Cargo.toml and rejects invalid manifests', () => {
  const repoRoot = resolve(import.meta.dirname, '..');
  const rootCargoVersion = readWorkspaceVersion(join(repoRoot, 'Cargo.toml'));
  assert.match(rootCargoVersion, /^\d+\.\d+\.\d+/);

  const dir = mkdtempSync(join(tmpdir(), 'prismlab-cargo-ver-'));
  try {
    writeFileSync(
      join(dir, 'Cargo.toml'),
      '[workspace]\nmembers = []\n\n[workspace.package]\nversion = "1.2.3-rc.1"\n',
      'utf8',
    );
    assert.equal(readWorkspaceVersion(dir), '1.2.3-rc.1');

    writeFileSync(join(dir, 'Cargo.toml'), '[workspace.package]\nversion = "not-semver"\n', 'utf8');
    assert.throws(() => readWorkspaceVersion(dir), /valid workspace version/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('parseOptions parses defaults, overrides, inline flags, help, and rejects malformed flags', () => {
  const repoRoot = resolve('/tmp/repo');
  const cwd = resolve('/tmp/cwd');

  const defaults = parseOptions([], { repoRoot, cwd, platformArch: 'x64' });
  assert.deepEqual(defaults, {
    help: false,
    serviceDir: resolve(repoRoot, 'target', 'release'),
    webDir: undefined,
    outputDir: resolve(repoRoot, 'target', 'linux-release'),
    arch: 'x86_64',
    version: undefined,
  });

  const custom = parseOptions(
    [
      '--service-dir',
      'srv',
      '--web-dir=dist',
      '--output-dir',
      'out',
      '--arch',
      'aarch64',
      '--version=0.9.1',
    ],
    { repoRoot, cwd, platformArch: 'x64' },
  );
  assert.deepEqual(custom, {
    help: false,
    serviceDir: resolve(cwd, 'srv'),
    webDir: resolve(cwd, 'dist'),
    outputDir: resolve(cwd, 'out'),
    arch: 'aarch64',
    version: '0.9.1',
  });

  assert.deepEqual(parseOptions(['--help']), { help: true });
  assert.deepEqual(parseOptions(['-h']), { help: true });

  for (const bad of [
    ['--unknown'],
    ['--arch'],
    ['--arch', '--version', '0.1.0'],
    ['--arch', 'x86_64', '--arch', 'aarch64'],
    ['positional'],
    ['--version', 'bad'],
    ['--arch', 'mips'],
  ]) {
    assert.throws(() => parseOptions(bad, { repoRoot, cwd }));
  }
});

test('resolveDefaultWebDir prefers target/desktop-web when index.html exists and falls back to web/dist', () => {
  const dir = mkdtempSync(join(tmpdir(), 'prismlab-web-dir-'));
  try {
    assert.equal(resolveDefaultWebDir(dir), join(dir, 'web', 'dist'));
    mkdirSync(join(dir, 'target', 'desktop-web'), { recursive: true });
    writeFileSync(join(dir, 'target', 'desktop-web', 'index.html'), '<!doctype html>', 'utf8');
    assert.equal(resolveDefaultWebDir(dir), join(dir, 'target', 'desktop-web'));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('renderInstallScript outputs LF-only POSIX sh installer with safe replacement and PATH hint', () => {
  const script = renderInstallScript();
  assert.ok(script.startsWith('#!/bin/sh\n'));
  assert.equal(/\r/.test(script), false, 'install.sh must use LF line endings');
  assert.match(script, /PREFIX=\$\{PREFIX:-"\$HOME\/\.local"\}/);
  assert.match(script, /ln -sf prismlab-web "\$BIN_DIR\/prismlab"/);
  assert.match(script, /SHARE_WEB_DIR="\$SHARE_BASE\/web"/);
  assert.match(script, /export PATH="/);
});

test('renderReadme covers English and Chinese quick start commands', () => {
  const readme = renderReadme({ version: '0.2.12', arch: 'x86_64' });
  assert.match(readme, /0\.2\.12/);
  assert.match(readme, /x86_64/);
  assert.match(readme, /\.\/bin\/prismlab/);
  assert.match(readme, /\.\/install\.sh/);
  assert.match(readme, /prismlab \[workspace\] --port 3847/);
  assert.match(readme, /ssh -L 3847:127\.0\.0\.1:3847 user@host/);
  assert.match(readme, /prismlab backup/);
  assert.match(readme, /快速上手/);
});

test('packageLinuxCli creates valid tarball layout and matching sha256 manifest', async () => {
  const root = mkdtempSync(join(tmpdir(), 'prismlab-pkg-e2e-'));
  try {
    const repoRoot = join(root, 'repo');
    const serviceDir = join(root, 'service');
    const webDir = join(root, 'web');
    const outputDir = join(root, 'out');
    const extractDir = join(root, 'extracted');

    mkdirSync(repoRoot, { recursive: true });
    mkdirSync(serviceDir, { recursive: true });
    mkdirSync(join(webDir, 'assets'), { recursive: true });
    mkdirSync(extractDir, { recursive: true });

    writeFileSync(join(repoRoot, 'LICENSE'), 'MIT Test License\n', 'utf8');
    writeFileSync(join(serviceDir, 'prismlab-web'), '#!/bin/sh\necho web\n', 'utf8');
    writeFileSync(join(serviceDir, 'prismlab-bridge'), '#!/bin/sh\necho bridge\n', 'utf8');
    writeFileSync(join(webDir, 'index.html'), '<html><body>PrismLab</body></html>\n', 'utf8');
    writeFileSync(join(webDir, 'assets', 'app.js'), 'console.log("ok");\n', 'utf8');

    const result = await packageLinuxCli(
      {
        serviceDir,
        webDir,
        outputDir,
        arch: 'x86_64',
        version: '0.2.12',
      },
      { repoRoot },
    );

    assert.equal(result.archiveName, 'PrismLab_0.2.12_linux_x86_64-cli.tar.gz');
    assert.equal(existsSync(result.archive), true);
    assert.equal(existsSync(result.sha256File), true);

    const expectedSha = createHash('sha256').update(readFileSync(result.archive)).digest('hex');
    assert.equal(result.sha256, expectedSha);
    assert.equal(
      readFileSync(result.sha256File, 'utf8'),
      `${expectedSha}  PrismLab_0.2.12_linux_x86_64-cli.tar.gz\n`,
    );

    const untar = spawnSync('tar', ['-xzf', result.archive, '-C', extractDir], {
      encoding: 'utf8',
      shell: false,
    });
    assert.equal(untar.status, 0, untar.stderr);

    const pkgRoot = join(extractDir, 'prismlab-0.2.12-linux-x86_64');
    assert.equal(existsSync(join(pkgRoot, 'bin', 'prismlab-web')), true);
    assert.equal(existsSync(join(pkgRoot, 'bin', 'prismlab-bridge')), true);
    assert.equal(lstatSync(join(pkgRoot, 'bin', 'prismlab')).isSymbolicLink(), true);
    assert.equal(readlinkSync(join(pkgRoot, 'bin', 'prismlab')), 'prismlab-web');
    assert.equal(
      readFileSync(join(pkgRoot, 'share', 'prismlab', 'web', 'index.html'), 'utf8'),
      '<html><body>PrismLab</body></html>\n',
    );
    assert.equal(
      readFileSync(join(pkgRoot, 'share', 'prismlab', 'web', 'assets', 'app.js'), 'utf8'),
      'console.log("ok");\n',
    );
    assert.equal(existsSync(join(pkgRoot, 'install.sh')), true);
    assert.equal(/\r/.test(readFileSync(join(pkgRoot, 'install.sh'), 'utf8')), false);
    assert.match(readFileSync(join(pkgRoot, 'README.txt'), 'utf8'), /0\.2\.12/);
    assert.equal(readFileSync(join(pkgRoot, 'LICENSE'), 'utf8'), 'MIT Test License\n');
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('packageLinuxCli fails clearly when required binaries or web index.html are missing', async () => {
  const root = mkdtempSync(join(tmpdir(), 'prismlab-pkg-err-'));
  try {
    await assert.rejects(
      packageLinuxCli({
        serviceDir: join(root, 'missing-srv'),
        webDir: join(root, 'missing-web'),
        outputDir: join(root, 'out'),
        arch: 'x86_64',
        version: '0.2.12',
      }),
      /Required prismlab-web binary is missing/,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

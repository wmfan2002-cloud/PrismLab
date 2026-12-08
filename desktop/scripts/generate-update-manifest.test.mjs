import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import {
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  classifyArtifactFilename,
  generateUpdateManifest,
  parseArguments,
  parseChangelogMarkdown,
} from './generate-update-manifest.mjs';

const VERSION = '0.2.12';
const SCRIPT_PATH = fileURLToPath(new URL('./generate-update-manifest.mjs', import.meta.url));

function sha256Of(text) {
  return createHash('sha256').update(text).digest('hex');
}

function makeTempDir(prefix) {
  return mkdtempSync(join(tmpdir(), prefix));
}

function createSymlinkOrJunction(targetFile, fallbackTargetDir, linkPath) {
  try {
    symlinkSync(targetFile, linkPath, 'file');
  } catch (error) {
    if (process.platform === 'win32' && error?.code === 'EPERM') {
      symlinkSync(fallbackTargetDir, linkPath, 'junction');
      return;
    }
    throw error;
  }
}

test('Windows-only default Tauri bundle scan remains 100% backward compatible', async () => {
  const root = makeTempDir('prismlab-manifest-win-');
  try {
    const tauriTarget = join(root, 'target');
    const nsisDir = join(tauriTarget, 'release', 'bundle', 'nsis');
    mkdirSync(nsisDir, { recursive: true });
    const exeName = `PrismLab_${VERSION}_x64-setup.exe`;
    const exeContent = 'fake-windows-nsis-installer-bytes';
    writeFileSync(join(nsisDir, exeName), exeContent);

    const changelogPath = join(root, 'CHANGELOG.md');
    writeFileSync(
      changelogPath,
      `# Changelog\n\n## [${VERSION}] - 2026-12-08 - Desktop Release\n- Added Linux packaging\n`,
    );

    const result = await generateUpdateManifest([], {
      versionOverride: VERSION,
      tauriRoots: [tauriTarget],
      defaultChangelogPath: changelogPath,
      now: () => new Date('2026-12-08T10:00:00.000Z'),
    });

    const expectedHash = sha256Of(exeContent);
    const expectedUrl = `https://prismlab.wmxs.tech/releases/${exeName}`;
    assert.equal(result.manifestOutput, join(nsisDir, 'latest.json'));
    assert.equal(result.checksumOutput, join(nsisDir, 'SHA256SUMS.txt'));
    assert.equal(result.changelogOutput, join(nsisDir, 'changelog.json'));

    const written = JSON.parse(readFileSync(result.manifestOutput, 'utf8'));
    assert.equal(written.version, VERSION);
    assert.equal(written.pub_date, '2026-12-08T10:00:00.000Z');
    assert.equal(written.notes, '- Added Linux packaging');
    assert.equal(written.download_url, expectedUrl);
    assert.deepEqual(written.platforms, {
      'windows-x86_64': {
        url: expectedUrl,
        sha256: expectedHash,
      },
    });
    assert.equal(
      readFileSync(result.checksumOutput, 'utf8'),
      `${expectedHash}  ${exeName}\n`,
    );
    assert.equal(
      readdirSync(nsisDir).some((name) => name.endsWith('.tmp')),
      false,
      'atomic writes must not leave temporary files behind',
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('generates a checksummed manifest containing Windows and both macOS architectures', async () => {
  const root = makeTempDir('prismlab-manifest-macos-');
  try {
    const tauriTarget = join(root, 'target');
    const nsisDir = join(tauriTarget, 'release', 'bundle', 'nsis');
    const outputDir = join(root, 'release-assets');
    const armPath = join(root, 'PrismLab-arm.dmg');
    const intelPath = join(root, 'PrismLab-intel.dmg');
    const windowsBytes = 'fake-windows-installer';
    const armBytes = 'fake-apple-silicon-dmg';
    const intelBytes = 'fake-intel-dmg';
    mkdirSync(nsisDir, { recursive: true });
    writeFileSync(join(nsisDir, `PrismLab_${VERSION}_x64-setup.exe`), windowsBytes);
    writeFileSync(armPath, armBytes);
    writeFileSync(intelPath, intelBytes);

    const result = await generateUpdateManifest(
      [
        '--output-dir', outputDir,
        '--macos-aarch64', armPath,
        '--macos-x86_64', intelPath,
      ],
      {
        versionOverride: VERSION,
        tauriRoots: [tauriTarget],
        defaultChangelogPath: join(root, 'missing-changelog.md'),
      },
    );

    assert.deepEqual(Object.keys(result.manifest.platforms), [
      'windows-x86_64',
      'macos-aarch64',
      'macos-x86_64',
    ]);
    assert.equal(
      result.manifest.platforms['macos-aarch64'].url,
      `https://prismlab.wmxs.tech/releases/PrismLab_${VERSION}_aarch64.dmg`,
    );
    assert.equal(
      result.manifest.platforms['macos-aarch64'].sha256,
      sha256Of(armBytes),
    );
    assert.equal(
      result.manifest.platforms['macos-x86_64'].sha256,
      sha256Of(intelBytes),
    );
    assert.equal(
      readFileSync(join(outputDir, `PrismLab_${VERSION}_aarch64.dmg`), 'utf8'),
      armBytes,
    );
    assert.equal(
      readFileSync(join(outputDir, `PrismLab_${VERSION}_x86_64.dmg`), 'utf8'),
      intelBytes,
    );
    assert.match(
      readFileSync(result.checksumOutput, 'utf8'),
      new RegExp(`${sha256Of(armBytes)}  PrismLab_${VERSION}_aarch64\\.dmg`),
    );
    assert.match(
      readFileSync(result.checksumOutput, 'utf8'),
      new RegExp(`${sha256Of(intelBytes)}  PrismLab_${VERSION}_x86_64\\.dmg`),
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('Linux-only default Tauri bundle scan prefers AppImage and records secondary deb + SHA256SUMS', async () => {
  const root = makeTempDir('prismlab-manifest-linux-');
  try {
    const tauriTarget = join(root, 'target');
    const appImageDir = join(tauriTarget, 'release', 'bundle', 'appimage');
    const debDir = join(tauriTarget, 'release', 'bundle', 'deb');
    const outDir = join(root, 'out');
    mkdirSync(appImageDir, { recursive: true });
    mkdirSync(debDir, { recursive: true });

    const appImageName = `PrismLab_${VERSION}_amd64.AppImage`;
    const debName = `PrismLab_${VERSION}_amd64.deb`;
    const appImageBytes = 'fake-linux-appimage';
    const debBytes = 'fake-linux-deb';
    writeFileSync(join(appImageDir, appImageName), appImageBytes);
    writeFileSync(join(debDir, debName), debBytes);

    const result = await generateUpdateManifest(
      ['--output-dir', outDir, '--notes', 'Linux desktop build'],
      {
        versionOverride: VERSION,
        tauriRoots: [tauriTarget],
        defaultChangelogPath: join(root, 'missing-changelog.md'),
      },
    );

    const appImageHash = sha256Of(appImageBytes);
    const debHash = sha256Of(debBytes);
    assert.equal(
      result.manifest.download_url,
      `https://prismlab.wmxs.tech/releases/${appImageName}`,
    );
    assert.deepEqual(result.manifest.platforms, {
      'linux-x86_64': {
        url: `https://prismlab.wmxs.tech/releases/${appImageName}`,
        sha256: appImageHash,
      },
      'linux-x86_64-deb': {
        url: `https://prismlab.wmxs.tech/releases/${debName}`,
        sha256: debHash,
      },
    });
    assert.equal(
      readFileSync(join(outDir, 'SHA256SUMS.txt'), 'utf8'),
      `${appImageHash}  ${appImageName}\n${debHash}  ${debName}\n`,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('Linux platform fallback prefers AppImage > deb > cli tarball', async () => {
  const root = makeTempDir('prismlab-manifest-fallback-');
  try {
    const debCliDir = join(root, 'deb-cli');
    mkdirSync(debCliDir, { recursive: true });
    const debName = `PrismLab_${VERSION}_amd64.deb`;
    const cliName = `PrismLab_${VERSION}_linux_x86_64-cli.tar.gz`;
    writeFileSync(join(debCliDir, debName), 'deb-payload');
    writeFileSync(join(debCliDir, cliName), 'cli-payload');

    const debResult = await generateUpdateManifest(
      ['--artifacts-dir', debCliDir, '--output-dir', join(root, 'out-deb')],
      {
        versionOverride: VERSION,
        defaultChangelogPath: join(root, 'none.md'),
      },
    );
    assert.equal(
      debResult.manifest.platforms['linux-x86_64'].url,
      `https://prismlab.wmxs.tech/releases/${debName}`,
    );
    assert.equal(
      debResult.manifest.platforms['linux-x86_64-cli'].url,
      `https://prismlab.wmxs.tech/releases/${cliName}`,
    );

    const cliOnlyDir = join(root, 'cli-only');
    mkdirSync(cliOnlyDir, { recursive: true });
    writeFileSync(join(cliOnlyDir, cliName), 'cli-only-payload');
    const cliResult = await generateUpdateManifest(
      ['--artifacts-dir', cliOnlyDir, '--output-dir', join(root, 'out-cli')],
      {
        versionOverride: VERSION,
        defaultChangelogPath: join(root, 'none.md'),
      },
    );
    assert.deepEqual(Object.keys(cliResult.manifest.platforms), ['linux-x86_64']);
    assert.equal(
      cliResult.manifest.platforms['linux-x86_64'].url,
      `https://prismlab.wmxs.tech/releases/${cliName}`,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('--merge-manifest preserves windows-x86_64 while updating Linux entries and writing multi-artifact SHA256SUMS', async () => {
  const root = makeTempDir('prismlab-manifest-merge-');
  try {
    const winArtifacts = join(root, 'win-artifacts');
    const linuxArtifacts = join(root, 'linux-artifacts');
    const winOut = join(root, 'win-out');
    const mergedOut = join(root, 'merged-out');
    mkdirSync(winArtifacts, { recursive: true });
    mkdirSync(linuxArtifacts, { recursive: true });

    const exeName = `PrismLab_${VERSION}_x64-setup.exe`;
    const exeBytes = 'windows-nsis-v0.2.12';
    writeFileSync(join(winArtifacts, exeName), exeBytes);

    await generateUpdateManifest(
      ['--artifacts-dir', winArtifacts, '--output-dir', winOut],
      {
        versionOverride: VERSION,
        defaultChangelogPath: join(root, 'none.md'),
      },
    );

    const appImageName = `PrismLab_${VERSION}_amd64.AppImage`;
    const debName = `PrismLab_${VERSION}_amd64.deb`;
    const cliName = `PrismLab_${VERSION}_linux_x86_64-cli.tar.gz`;
    const appImageBytes = 'linux-appimage-v0.2.12';
    const debBytes = 'linux-deb-v0.2.12';
    const cliBytes = 'linux-cli-v0.2.12';
    writeFileSync(join(linuxArtifacts, appImageName), appImageBytes);
    writeFileSync(join(linuxArtifacts, debName), debBytes);
    writeFileSync(join(linuxArtifacts, cliName), cliBytes);

    const merged = await generateUpdateManifest(
      [
        '--artifacts-dir',
        linuxArtifacts,
        '--merge-manifest',
        join(winOut, 'latest.json'),
        '--output-dir',
        mergedOut,
      ],
      {
        versionOverride: VERSION,
        defaultChangelogPath: join(root, 'none.md'),
      },
    );

    const winHash = sha256Of(exeBytes);
    const appImageHash = sha256Of(appImageBytes);
    const debHash = sha256Of(debBytes);
    const cliHash = sha256Of(cliBytes);

    assert.equal(
      merged.manifest.download_url,
      `https://prismlab.wmxs.tech/releases/${exeName}`,
    );
    assert.deepEqual(merged.manifest.platforms, {
      'windows-x86_64': {
        url: `https://prismlab.wmxs.tech/releases/${exeName}`,
        sha256: winHash,
      },
      'linux-x86_64': {
        url: `https://prismlab.wmxs.tech/releases/${appImageName}`,
        sha256: appImageHash,
      },
      'linux-x86_64-cli': {
        url: `https://prismlab.wmxs.tech/releases/${cliName}`,
        sha256: cliHash,
      },
      'linux-x86_64-deb': {
        url: `https://prismlab.wmxs.tech/releases/${debName}`,
        sha256: debHash,
      },
    });

    const expectedSums = [
      [appImageName, appImageHash],
      [debName, debHash],
      [cliName, cliHash],
      [exeName, winHash],
    ]
      .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
      .map(([name, hash]) => `${hash}  ${name}\n`)
      .join('');
    assert.equal(readFileSync(join(mergedOut, 'SHA256SUMS.txt'), 'utf8'), expectedSums);

    // Reject merging a manifest from a different release version.
    const wrongVersionManifest = join(root, 'stale-latest.json');
    writeFileSync(
      wrongVersionManifest,
      JSON.stringify({
        version: '0.2.11',
        platforms: {
          'windows-x86_64': {
            url: 'https://prismlab.wmxs.tech/releases/PrismLab_0.2.11_x64-setup.exe',
            sha256: winHash,
          },
        },
      }),
    );
    await assert.rejects(
      () =>
        generateUpdateManifest(
          [
            '--artifacts-dir',
            linuxArtifacts,
            '--merge-manifest',
            wrongVersionManifest,
            '--output-dir',
            join(root, 'bad-merge'),
          ],
          {
            versionOverride: VERSION,
            defaultChangelogPath: join(root, 'none.md'),
          },
        ),
      /Cannot merge manifest version 0\.2\.11/,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('multi-artifact directory writes deterministic sorted SHA256SUMS.txt for all formats', async () => {
  const root = makeTempDir('prismlab-manifest-multi-');
  try {
    const allDir = join(root, 'all');
    const outDir = join(root, 'out');
    mkdirSync(allDir, { recursive: true });
    const files = [
      [`PrismLab_${VERSION}_x64-setup.exe`, 'exe-data'],
      [`PrismLab_${VERSION}_linux_x86_64-cli.tar.gz`, 'cli-data'],
      [`PrismLab_${VERSION}_amd64.deb`, 'deb-data'],
      [`PrismLab_${VERSION}_amd64.AppImage`, 'appimage-data'],
    ];
    for (const [name, content] of files) {
      writeFileSync(join(allDir, name), content);
    }

    await generateUpdateManifest(
      ['--artifacts-dir', allDir, '--output-dir', outDir],
      {
        versionOverride: VERSION,
        defaultChangelogPath: join(root, 'none.md'),
      },
    );

    const lines = readFileSync(join(outDir, 'SHA256SUMS.txt'), 'utf8')
      .trim()
      .split('\n');
    assert.deepEqual(
      lines,
      [
        `${sha256Of('appimage-data')}  PrismLab_${VERSION}_amd64.AppImage`,
        `${sha256Of('deb-data')}  PrismLab_${VERSION}_amd64.deb`,
        `${sha256Of('cli-data')}  PrismLab_${VERSION}_linux_x86_64-cli.tar.gz`,
        `${sha256Of('exe-data')}  PrismLab_${VERSION}_x64-setup.exe`,
      ],
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('rejects symlink artifacts, symlink artifact dirs, and symlink output destinations', async () => {
  const root = makeTempDir('prismlab-manifest-symlink-');
  try {
    const externalDir = join(root, 'external');
    mkdirSync(externalDir, { recursive: true });
    const secretFile = join(externalDir, 'secret.bin');
    writeFileSync(secretFile, 'do-not-read-or-overwrite');

    // 1. Symlink matching an artifact name inside --artifacts-dir must be rejected.
    const symlinkArtifactDir = join(root, 'symlink-artifact');
    mkdirSync(symlinkArtifactDir, { recursive: true });
    createSymlinkOrJunction(
      secretFile,
      externalDir,
      join(symlinkArtifactDir, `PrismLab_${VERSION}_amd64.AppImage`),
    );
    await assert.rejects(
      () =>
        generateUpdateManifest(
          ['--artifacts-dir', symlinkArtifactDir, '--output-dir', join(root, 'out-1')],
          {
            versionOverride: VERSION,
            defaultChangelogPath: join(root, 'none.md'),
          },
        ),
      /regular file|symlink/i,
    );

    // 2. Symlink as --artifacts-dir itself must be rejected.
    const realArtifacts = join(root, 'real-artifacts');
    mkdirSync(realArtifacts, { recursive: true });
    writeFileSync(join(realArtifacts, `PrismLab_${VERSION}_amd64.deb`), 'real-deb');
    const linkedArtifactsDir = join(root, 'linked-artifacts');
    symlinkSync(realArtifacts, linkedArtifactsDir, process.platform === 'win32' ? 'junction' : 'dir');
    await assert.rejects(
      () =>
        generateUpdateManifest(
          ['--artifacts-dir', linkedArtifactsDir, '--output-dir', join(root, 'out-2')],
          {
            versionOverride: VERSION,
            defaultChangelogPath: join(root, 'none.md'),
          },
        ),
      /regular directory|symlink/i,
    );

    // 3. Symlink at destination latest.json must be rejected without modifying the target.
    const outWithSymlink = join(root, 'out-symlink');
    mkdirSync(outWithSymlink, { recursive: true });
    createSymlinkOrJunction(secretFile, externalDir, join(outWithSymlink, 'latest.json'));
    await assert.rejects(
      () =>
        generateUpdateManifest(
          ['--artifacts-dir', realArtifacts, '--output-dir', outWithSymlink],
          {
            versionOverride: VERSION,
            defaultChangelogPath: join(root, 'none.md'),
          },
        ),
      /symlink|non-regular/i,
    );
    assert.equal(readFileSync(secretFile, 'utf8'), 'do-not-read-or-overwrite');
    assert.equal(
      readdirSync(outWithSymlink).some((name) => name.endsWith('.tmp')),
      false,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('parses CLI options, classifies artifacts, and prints help cleanly', () => {
  assert.equal(parseArguments(['--help']).help, true);
  assert.deepEqual(
    parseArguments(['--artifacts-dir', './dist', '--merge-manifest=./old.json']),
    {
      baseUrl: 'https://prismlab.wmxs.tech/releases/',
      releasePageUrl: undefined,
      changelogUrl: 'https://prismlab.wmxs.tech/updates/changelog.json',
      changelogFile: undefined,
      outputDir: undefined,
      artifactsDir: './dist',
      mergeManifest: './old.json',
      macosAarch64: undefined,
      macosX86_64: undefined,
      notes: undefined,
      notesFile: undefined,
    },
  );
  assert.throws(() => parseArguments(['--unknown']));
  assert.throws(() => parseArguments(['--artifacts-dir']));
  assert.throws(() => parseArguments(['--notes', 'a', '--notes-file', 'b']));
  assert.throws(() => parseArguments(['--macos-aarch64', './arm.dmg']));

  assert.equal(classifyArtifactFilename(`PrismLab_${VERSION}_x64-setup.exe`, VERSION)?.platform, 'windows-x86_64');
  assert.equal(classifyArtifactFilename(`PrismLab_${VERSION}_amd64.AppImage`, VERSION)?.format, 'appimage');
  assert.equal(classifyArtifactFilename(`prismlab_${VERSION}_amd64.deb`, VERSION)?.format, 'deb');
  assert.equal(classifyArtifactFilename(`PrismLab_${VERSION}_linux_x86_64-cli.tar.gz`, VERSION)?.format, 'cli');
  assert.equal(classifyArtifactFilename('PrismLab_0.1.0_amd64.AppImage', VERSION), null);

  const entries = parseChangelogMarkdown('## [0.2.12] - 2026-12-08 - Linux\n- Item A\n');
  assert.equal(entries.length, 1);
  assert.equal(entries[0].version, '0.2.12');

  const helpRun = spawnSync(process.execPath, [SCRIPT_PATH, '--help'], { encoding: 'utf8' });
  assert.equal(helpRun.status, 0);
  assert.match(helpRun.stdout, /--artifacts-dir/);
  assert.match(helpRun.stdout, /--merge-manifest/);
});

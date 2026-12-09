import { createHash, randomBytes } from 'node:crypto';
import { constants as fsConstants, createReadStream } from 'node:fs';
import { copyFile, lstat, mkdir, readdir, readFile, rename, unlink, writeFile } from 'node:fs/promises';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const scriptDirectory = dirname(fileURLToPath(import.meta.url));
const desktopDirectory = resolve(scriptDirectory, '..');
const repoRoot = resolve(desktopDirectory, '..');
const defaultTauriConfigPath = join(desktopDirectory, 'src-tauri', 'tauri.conf.json');
const defaultBaseUrl = 'https://prismlab.wmxs.tech/releases/';
const defaultChangelogUrl = 'https://prismlab.wmxs.tech/updates/changelog.json';
const defaultReleaseRepo = 'https://github.com/wmfan2002-cloud/PrismLab/releases';
const SHA256_PATTERN = /^[a-fA-F0-9]{64}$/;
const PLATFORM_KEY_PATTERN = /^[a-z0-9_-]+$/;
const TARGET_TRIPLE_PATTERN = /^[A-Za-z0-9_]+-[A-Za-z0-9_-]+$/;

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function compareAscii(left, right) {
  if (left < right) return -1;
  if (left > right) return 1;
  return 0;
}

export function parseArguments(argv) {
  const options = {
    baseUrl: defaultBaseUrl,
    releasePageUrl: undefined,
    changelogUrl: defaultChangelogUrl,
    changelogFile: undefined,
    outputDir: undefined,
    artifactsDir: undefined,
    mergeManifest: undefined,
    macosAarch64: undefined,
    macosX86_64: undefined,
    notes: undefined,
    notesFile: undefined,
  };
  const flags = [
    '--base-url',
    '--release-page-url',
    '--changelog-url',
    '--changelog-file',
    '--output-dir',
    '--artifacts-dir',
    '--merge-manifest',
    '--macos-aarch64',
    '--macos-x86_64',
    '--notes-file',
    '--notes',
  ];
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index];
    const equals = argument.indexOf('=');
    const flag = equals < 0 ? argument : argument.slice(0, equals);
    const inlineValue = equals < 0 ? undefined : argument.slice(equals + 1);
    if (flag === '--help' || flag === '-h') {
      return { help: true };
    }
    if (!flags.includes(flag)) {
      throw new Error(`Unknown option: ${flag}`);
    }
    const value = inlineValue ?? argv[index + 1];
    if (value === undefined || (inlineValue === undefined && flags.includes(value))) {
      throw new Error(`Missing value for ${flag}`);
    }
    if (flag !== '--notes' && value.trim() === '') {
      throw new Error(`Invalid empty value for ${flag}`);
    }
    if (inlineValue === undefined) index += 1;
    if (flag === '--base-url') options.baseUrl = value;
    if (flag === '--release-page-url') options.releasePageUrl = value;
    if (flag === '--changelog-url') options.changelogUrl = value;
    if (flag === '--changelog-file') options.changelogFile = value;
    if (flag === '--output-dir') options.outputDir = value;
    if (flag === '--artifacts-dir') options.artifactsDir = value;
    if (flag === '--merge-manifest') options.mergeManifest = value;
    if (flag === '--macos-aarch64') options.macosAarch64 = value;
    if (flag === '--macos-x86_64') options.macosX86_64 = value;
    if (flag === '--notes-file') options.notesFile = value;
    if (flag === '--notes') options.notes = value;
  }
  if (options.notes !== undefined && options.notesFile !== undefined) {
    throw new Error('Use either --notes or --notes-file, not both.');
  }
  return options;
}

function printHelp() {
  console.log(`Usage: node scripts/generate-update-manifest.mjs [options]

Options:
  --base-url URL           Public base URL for release artifacts (default: ${defaultBaseUrl})
  --release-page-url URL   Release page URL (default: ${defaultReleaseRepo}/tag/v<version>)
  --changelog-url URL      Public changelog.json URL (default: ${defaultChangelogUrl})
  --changelog-file PATH    Parse CHANGELOG.md into changelog.json and current version notes
  --artifacts-dir PATH     Scan directory for Windows/Linux/macOS release artifacts matching version
  --merge-manifest PATH    Preserve other platforms from an existing latest.json for this version
  --macos-aarch64 PATH     Include or override the Apple Silicon DMG
  --macos-x86_64 PATH      Include or override the Intel DMG
  --output-dir PATH        Write latest.json, changelog.json, and SHA256SUMS.txt here
  --notes TEXT             Release notes for this version
  --notes-file PATH        Read release notes from a UTF-8 file
  --help                   Show this help`);
}

function validateWebUrl(raw, flagName, ensureTrailingSlash = false) {
  const parsed = new URL(raw);
  const safeScheme = parsed.protocol === 'https:'
    || (parsed.protocol === 'http:' && ['localhost', '127.0.0.1'].includes(parsed.hostname));
  if (!safeScheme || parsed.username || parsed.password || parsed.search || parsed.hash) {
    throw new Error(`${flagName} must be HTTPS or local HTTP without credentials, query, or fragment.`);
  }
  if (ensureTrailingSlash) {
    return parsed.href.endsWith('/') ? parsed.href : `${parsed.href}/`;
  }
  return parsed.href;
}

function trimSectionNotes(lines) {
  return lines
    .join('\n')
    .replace(/(?:\n+---+\s*)+$/g, '')
    .trim();
}

export function parseChangelogMarkdown(markdown, releaseRepo = defaultReleaseRepo) {
  const lines = markdown.replace(/\r\n?/g, '\n').split('\n');
  const entries = [];
  let current = null;

  for (const line of lines) {
    const match = /^##\s+\[?v?(\d+\.\d+\.\d+)\]?(?:\s*[-—–]\s*(\d{4}-\d{2}-\d{2}))?(?:\s*[-—–:]\s*(.+))?\s*$/.exec(
      line.trim(),
    );
    if (match) {
      if (current) {
        current.notes = trimSectionNotes(current.lines);
        delete current.lines;
        if (current.notes) entries.push(current);
      }
      const version = match[1];
      current = {
        version,
        date: match[2] ?? null,
        title: match[3]?.trim() || null,
        release_page_url: `${releaseRepo}/tag/v${version}`,
        lines: [],
      };
      continue;
    }
    if (current) {
      current.lines.push(line);
    }
  }
  if (current) {
    current.notes = trimSectionNotes(current.lines);
    delete current.lines;
    if (current.notes) entries.push(current);
  }
  return entries;
}

export function classifyArtifactFilename(filename, version) {
  if (typeof filename !== 'string' || !filename || filename.includes('/') || filename.includes('\\')) {
    return null;
  }
  const escaped = escapeRegExp(version);
  if (filename === `PrismLab_${version}_x64-setup.exe`) {
    return { platform: 'windows-x86_64', format: 'nsis', priority: 0 };
  }
  if (new RegExp(`^PrismLab_${escaped}_(?:amd64|x86_64)\\.AppImage$`, 'i').test(filename)) {
    return { platform: 'linux-x86_64', format: 'appimage', priority: 0 };
  }
  if (new RegExp(`^PrismLab_${escaped}_(?:amd64|x86_64)\\.deb$`, 'i').test(filename)) {
    return { platform: 'linux-x86_64', format: 'deb', priority: 1 };
  }
  if (new RegExp(`^PrismLab[_-]${escaped}[_-](?:linux[_-])?(?:x86_64|amd64)-cli\\.tar\\.gz$`, 'i').test(filename)) {
    return { platform: 'linux-x86_64', format: 'cli', priority: 2 };
  }
  if (new RegExp(`^PrismLab_${escaped}_(?:arm64|aarch64)\\.AppImage$`, 'i').test(filename)) {
    return { platform: 'linux-aarch64', format: 'appimage', priority: 0 };
  }
  if (new RegExp(`^PrismLab_${escaped}_(?:arm64|aarch64)\\.deb$`, 'i').test(filename)) {
    return { platform: 'linux-aarch64', format: 'deb', priority: 1 };
  }
  if (new RegExp(`^PrismLab[_-]${escaped}[_-](?:linux[_-])?(?:aarch64|arm64)-cli\\.tar\\.gz$`, 'i').test(filename)) {
    return { platform: 'linux-aarch64', format: 'cli', priority: 2 };
  }
  if (new RegExp(`^PrismLab_${escaped}_(?:aarch64|arm64)\\.dmg$`, 'i').test(filename)) {
    return { platform: 'macos-aarch64', format: 'dmg', priority: 0 };
  }
  if (new RegExp(`^PrismLab_${escaped}_(?:x86_64|x64)\\.dmg$`, 'i').test(filename)) {
    return { platform: 'macos-x86_64', format: 'dmg', priority: 0 };
  }
  return null;
}

export async function assertRegularFile(filePath, label = 'Artifact') {
  const stat = await lstat(filePath);
  if (stat.isSymbolicLink() || !stat.isFile()) {
    throw new Error(`${label} must be a regular file (symlinks are rejected): ${filePath}`);
  }
}

async function assertRegularDirectory(dirPath, label = 'Directory') {
  const stat = await lstat(dirPath);
  if (stat.isSymbolicLink() || !stat.isDirectory()) {
    throw new Error(`${label} must be a regular directory (symlinks are rejected): ${dirPath}`);
  }
}

async function scanDirectoryForArtifacts(dirPath, version, { allowedFormats = null, strictDir = false } = {}) {
  let stat;
  try {
    stat = await lstat(dirPath);
  } catch (error) {
    if (!strictDir && error?.code === 'ENOENT') {
      return [];
    }
    throw error;
  }
  if (stat.isSymbolicLink() || !stat.isDirectory()) {
    throw new Error(`Artifact directory must be a regular directory (symlinks are rejected): ${dirPath}`);
  }

  const names = (await readdir(dirPath)).sort(compareAscii);
  const found = [];
  for (const filename of names) {
    const classified = classifyArtifactFilename(filename, version);
    if (!classified) continue;
    if (allowedFormats && !allowedFormats.includes(classified.format)) continue;
    const fullPath = join(dirPath, filename);
    await assertRegularFile(fullPath, 'Artifact');
    found.push({
      ...classified,
      filename,
      path: fullPath,
    });
  }
  return found;
}

const BUNDLE_SUBDIRS = [
  ['nsis', ['nsis']],
  ['appimage', ['appimage']],
  ['deb', ['deb']],
  ['dmg', ['dmg']],
];

async function scanBundleRoot(bundleRoot, version, bySlot, { rejectDuplicateWithinRoot }) {
  const seenHere = new Map();
  for (const [subdir, allowedFormats] of BUNDLE_SUBDIRS) {
    const items = await scanDirectoryForArtifacts(join(bundleRoot, subdir), version, {
      allowedFormats,
      strictDir: false,
    });
    for (const item of items) {
      const slot = `${item.platform}:${item.format}`;
      if (seenHere.has(slot)) {
        if (rejectDuplicateWithinRoot) {
          throw new Error(`Duplicate ${item.platform} (${item.format}) artifacts found: ${seenHere.get(slot).filename} and ${item.filename}`);
        }
        continue;
      }
      seenHere.set(slot, item);
      if (!bySlot.has(slot)) {
        bySlot.set(slot, item);
      }
    }
  }
}

export async function discoverArtifacts({ version, artifactsDir, tauriRoots, allowEmpty = false } = {}) {
  const bySlot = new Map();

  if (artifactsDir) {
    const rootDir = resolve(artifactsDir);
    await assertRegularDirectory(rootDir, '--artifacts-dir');
    const directItems = await scanDirectoryForArtifacts(rootDir, version, { strictDir: true });
    for (const item of directItems) {
      const slot = `${item.platform}:${item.format}`;
      if (bySlot.has(slot)) {
        throw new Error(`Duplicate ${item.platform} (${item.format}) artifacts found: ${bySlot.get(slot).filename} and ${item.filename}`);
      }
      bySlot.set(slot, item);
    }
    for (const [subdir, allowedFormats] of BUNDLE_SUBDIRS) {
      const subItems = await scanDirectoryForArtifacts(join(rootDir, subdir), version, {
        allowedFormats,
        strictDir: false,
      });
      for (const item of subItems) {
        const slot = `${item.platform}:${item.format}`;
        if (bySlot.has(slot)) {
          throw new Error(`Duplicate ${item.platform} (${item.format}) artifacts found: ${bySlot.get(slot).filename} and ${item.filename}`);
        }
        bySlot.set(slot, item);
      }
    }
  } else {
    const roots = (tauriRoots ?? [
      process.env.CARGO_TARGET_DIR && resolve(process.env.CARGO_TARGET_DIR),
      join(desktopDirectory, 'src-tauri', 'target'),
      join(desktopDirectory, 'target'),
      resolve(desktopDirectory, '..', 'target'),
    ]).filter(Boolean);

    for (const root of roots) {
      await scanBundleRoot(join(root, 'release', 'bundle'), version, bySlot, {
        rejectDuplicateWithinRoot: true,
      });
    }

    if (bySlot.size === 0) {
      for (const root of roots) {
        let entries = [];
        try {
          const stat = await lstat(root);
          if (stat.isSymbolicLink() || !stat.isDirectory()) continue;
          entries = (await readdir(root)).sort(compareAscii);
        } catch {
          continue;
        }
        for (const entry of entries) {
          if (!TARGET_TRIPLE_PATTERN.test(entry)) continue;
          const tripleDir = join(root, entry);
          let tripleStat;
          try {
            tripleStat = await lstat(tripleDir);
          } catch {
            continue;
          }
          if (tripleStat.isSymbolicLink() || !tripleStat.isDirectory()) continue;
          await scanBundleRoot(join(tripleDir, 'release', 'bundle'), version, bySlot, {
            rejectDuplicateWithinRoot: true,
          });
        }
      }
    }
  }

  if (bySlot.size === 0 && !allowEmpty) {
    throw new Error(
      `No release artifacts found for PrismLab ${version}. Build a Windows NSIS, Linux AppImage/deb, or macOS DMG bundle, or pass --artifacts-dir / --macos-aarch64 / --macos-x86_64.`,
    );
  }

  return [...bySlot.values()].sort((left, right) => compareAscii(left.filename, right.filename));
}

async function sha256File(filePath) {
  await assertRegularFile(filePath, 'Artifact');
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(filePath)) hash.update(chunk);
  return hash.digest('hex');
}

async function loadMergeManifest(manifestPath, expectedVersion) {
  const resolved = resolve(manifestPath);
  await assertRegularFile(resolved, '--merge-manifest');
  const parsed = JSON.parse(await readFile(resolved, 'utf8'));
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
    throw new Error('Existing manifest for --merge-manifest must be a JSON object.');
  }
  if (parsed.version !== expectedVersion) {
    throw new Error(
      `Cannot merge manifest version ${String(parsed.version)} into release version ${expectedVersion}.`,
    );
  }
  const preserved = {};
  if (parsed.platforms !== undefined) {
    if (!parsed.platforms || typeof parsed.platforms !== 'object' || Array.isArray(parsed.platforms)) {
      throw new Error('Existing manifest platforms field must be a JSON object.');
    }
    for (const [key, entry] of Object.entries(parsed.platforms)) {
      if (!PLATFORM_KEY_PATTERN.test(key)) {
        throw new Error(`Invalid platform key in --merge-manifest: ${key}`);
      }
      if (!entry || typeof entry !== 'object' || Array.isArray(entry)) {
        throw new Error(`Invalid platform entry in --merge-manifest for ${key}`);
      }
      const url = validateWebUrl(entry.url, `--merge-manifest platforms.${key}.url`);
      if (typeof entry.sha256 !== 'string' || !SHA256_PATTERN.test(entry.sha256)) {
        throw new Error(`Invalid sha256 in --merge-manifest for ${key}`);
      }
      preserved[key] = {
        url,
        sha256: entry.sha256.toLowerCase(),
      };
    }
  }
  return preserved;
}

export async function writeFileAtomicSafe(destPath, content) {
  const parentDir = dirname(destPath);
  await assertRegularDirectory(parentDir, 'Output directory');
  try {
    const destStat = await lstat(destPath);
    if (destStat.isSymbolicLink() || !destStat.isFile()) {
      throw new Error(`Refusing to overwrite symlink or non-regular file at ${destPath}`);
    }
  } catch (error) {
    if (error?.code !== 'ENOENT') {
      throw error;
    }
  }

  const tmpPath = join(
    parentDir,
    `.${basename(destPath)}.${process.pid}.${randomBytes(8).toString('hex')}.tmp`,
  );
  try {
    await writeFile(tmpPath, content, { encoding: 'utf8', flag: 'wx' });
    await rename(tmpPath, destPath);
  } catch (error) {
    await unlink(tmpPath).catch(() => {});
    throw error;
  }
}

function isSameFileStat(leftStat, rightStat) {
  return leftStat.ino !== 0n && rightStat.ino !== 0n
    && leftStat.dev === rightStat.dev
    && leftStat.ino === rightStat.ino;
}

export async function copyFileAtomicSafe(sourcePath, destPath, label = 'Artifact') {
  const sourceStat = await lstat(sourcePath, { bigint: true });
  if (sourceStat.isSymbolicLink() || !sourceStat.isFile()) {
    throw new Error(`${label} must be a regular file (symlinks are rejected): ${sourcePath}`);
  }
  const parentDir = dirname(destPath);
  await assertRegularDirectory(parentDir, 'Output directory');
  try {
    const destStat = await lstat(destPath, { bigint: true });
    if (destStat.isSymbolicLink() || !destStat.isFile()) {
      throw new Error(`Refusing to overwrite symlink or non-regular file at ${destPath}`);
    }
    if (isSameFileStat(sourceStat, destStat)) {
      return false;
    }
  } catch (error) {
    if (error?.code !== 'ENOENT') {
      throw error;
    }
  }

  const tmpPath = join(
    parentDir,
    `.${basename(destPath)}.${process.pid}.${randomBytes(8).toString('hex')}.tmp`,
  );
  try {
    await copyFile(sourcePath, tmpPath, fsConstants.COPYFILE_EXCL);
    try {
      const destStatBeforeRename = await lstat(destPath, { bigint: true });
      if (destStatBeforeRename.isSymbolicLink() || !destStatBeforeRename.isFile()) {
        throw new Error(`Refusing to overwrite symlink or non-regular file at ${destPath}`);
      }
      if (isSameFileStat(sourceStat, destStatBeforeRename)) {
        await unlink(tmpPath).catch(() => {});
        return false;
      }
    } catch (error) {
      if (error?.code !== 'ENOENT') {
        throw error;
      }
    }
    await rename(tmpPath, destPath);
    return true;
  } catch (error) {
    await unlink(tmpPath).catch(() => {});
    throw error;
  }
}

function sortPlatformEntries(platforms) {
  const rank = (key) => {
    if (key === 'windows-x86_64') return 0;
    if (key === 'linux-x86_64') return 1;
    if (key.startsWith('linux-x86_64-')) return 2;
    return 3;
  };
  const ordered = {};
  for (const key of Object.keys(platforms).sort((a, b) => rank(a) - rank(b) || compareAscii(a, b))) {
    ordered[key] = platforms[key];
  }
  return ordered;
}

function selectPrimaryArtifact(artifacts) {
  const windows = artifacts.find((item) => item.platform === 'windows-x86_64');
  if (windows) return windows;
  const linuxX64 = artifacts
    .filter((item) => item.platform === 'linux-x86_64')
    .sort((a, b) => a.priority - b.priority || compareAscii(a.filename, b.filename))[0];
  if (linuxX64) return linuxX64;
  const macosArm = artifacts.find((item) => item.platform === 'macos-aarch64');
  if (macosArm) return macosArm;
  return [...artifacts].sort((a, b) => a.priority - b.priority || compareAscii(a.filename, b.filename))[0];
}

export async function generateUpdateManifest(
  argv = [],
  {
    tauriConfigPath = defaultTauriConfigPath,
    defaultChangelogPath = join(repoRoot, 'CHANGELOG.md'),
    tauriRoots = undefined,
    versionOverride = undefined,
    now = () => new Date(),
  } = {},
) {
  const options = parseArguments(argv);
  if (options.help) {
    printHelp();
    return { help: true };
  }

  let version = versionOverride;
  if (version === undefined) {
    const config = JSON.parse(await readFile(tauriConfigPath, 'utf8'));
    version = config.version;
  }
  if (typeof version !== 'string' || !/^\d+\.\d+\.\d+$/.test(version)) {
    throw new Error('Tauri config must contain a numeric major.minor.patch version.');
  }

  const baseUrl = validateWebUrl(options.baseUrl, '--base-url', true);
  const releasePageUrl = validateWebUrl(
    options.releasePageUrl ?? `${defaultReleaseRepo}/tag/v${version}`,
    '--release-page-url',
  );
  const changelogUrl = validateWebUrl(options.changelogUrl, '--changelog-url');

  const hasExplicitMacos = Boolean(options.macosAarch64 || options.macosX86_64);
  const discovered = await discoverArtifacts({
    version,
    artifactsDir: options.artifactsDir,
    tauriRoots,
    allowEmpty: hasExplicitMacos,
  });

  const primaryArtifact = discovered.length > 0 ? selectPrimaryArtifact(discovered) : null;
  const defaultOutputDir = options.artifactsDir
    ? resolve(options.artifactsDir)
    : (primaryArtifact
      ? dirname(primaryArtifact.path)
      : dirname(resolve(options.macosAarch64 ?? options.macosX86_64)));
  const targetDir = options.outputDir ? resolve(options.outputDir) : defaultOutputDir;
  await mkdir(targetDir, { recursive: true });
  await assertRegularDirectory(targetDir, 'Output directory');

  const artifactsBySlot = new Map();
  for (const item of discovered) {
    artifactsBySlot.set(`${item.platform}:${item.format}`, item);
  }
  for (const [platform, source, architecture] of [
    ['macos-aarch64', options.macosAarch64, 'aarch64'],
    ['macos-x86_64', options.macosX86_64, 'x86_64'],
  ]) {
    if (!source) continue;
    const sourcePath = resolve(source);
    if (!/\.dmg$/i.test(basename(sourcePath))) {
      throw new Error(`macOS artifact must be a .dmg file: ${sourcePath}`);
    }
    const filename = `PrismLab_${version}_${architecture}.dmg`;
    const targetPath = join(targetDir, filename);
    await copyFileAtomicSafe(sourcePath, targetPath, 'macOS artifact');
    for (const [slot, existing] of artifactsBySlot.entries()) {
      if (existing.platform === platform) {
        artifactsBySlot.delete(slot);
      }
    }
    artifactsBySlot.set(`${platform}:dmg`, {
      platform,
      format: 'dmg',
      priority: 0,
      filename,
      path: targetPath,
    });
  }
  const artifactsToHash = [...artifactsBySlot.values()].sort((left, right) =>
    compareAscii(left.filename, right.filename),
  );

  const mergedPlatforms = options.mergeManifest
    ? await loadMergeManifest(options.mergeManifest, version)
    : {};

  const hashedArtifacts = [];
  for (const artifact of artifactsToHash) {
    const sha256 = await sha256File(artifact.path);
    hashedArtifacts.push({
      ...artifact,
      sha256,
      url: new URL(artifact.filename, baseUrl).href,
    });
  }

  const byPlatform = new Map();
  for (const item of hashedArtifacts) {
    if (!byPlatform.has(item.platform)) byPlatform.set(item.platform, []);
    byPlatform.get(item.platform).push(item);
  }

  for (const [platform, items] of byPlatform.entries()) {
    for (const existingKey of Object.keys(mergedPlatforms)) {
      if (existingKey === platform || existingKey.startsWith(`${platform}-`)) {
        delete mergedPlatforms[existingKey];
      }
    }
    items.sort((a, b) => a.priority - b.priority || compareAscii(a.filename, b.filename));
    const [primary, ...extras] = items;
    mergedPlatforms[platform] = {
      url: primary.url,
      sha256: primary.sha256,
    };
    for (const extra of extras) {
      mergedPlatforms[`${platform}-${extra.format}`] = {
        url: extra.url,
        sha256: extra.sha256,
      };
    }
  }

  const platforms = sortPlatformEntries(mergedPlatforms);

  let changelogEntries = [];
  const changelogPath = options.changelogFile
    ? resolve(options.changelogFile)
    : defaultChangelogPath;
  try {
    const rawChangelog = await readFile(changelogPath, 'utf8');
    changelogEntries = parseChangelogMarkdown(rawChangelog);
  } catch (error) {
    if (options.changelogFile) {
      throw error;
    }
  }

  const matchedEntry = changelogEntries.find((entry) => entry.version === version);
  const notes = options.notesFile
    ? await readFile(resolve(options.notesFile), 'utf8')
    : (options.notes ?? matchedEntry?.notes ?? '');

  const downloadUrl = platforms['windows-x86_64']?.url
    ?? platforms['linux-x86_64']?.url
    ?? platforms['macos-aarch64']?.url
    ?? Object.values(platforms)[0]?.url;

  const manifest = {
    version,
    pub_date: now().toISOString(),
    notes: notes.trim(),
    release_page_url: releasePageUrl,
    changelog_url: changelogUrl,
    download_url: downloadUrl,
    platforms,
    ...(changelogEntries.length > 0 ? { changelog: changelogEntries.slice(0, 12) } : {}),
  };

  const contents = `${JSON.stringify(manifest, null, 2)}\n`;
  if (Buffer.byteLength(contents, 'utf8') > 256 * 1024) {
    throw new Error('Generated manifest exceeds the 256 KiB update-manifest limit.');
  }

  const manifestOutput = join(targetDir, 'latest.json');
  await writeFileAtomicSafe(manifestOutput, contents);
  console.log(`Wrote ${manifestOutput}`);

  let changelogOutput = null;
  if (changelogEntries.length > 0) {
    changelogOutput = join(targetDir, 'changelog.json');
    const changelogJson = `${JSON.stringify({ entries: changelogEntries }, null, 2)}\n`;
    await writeFileAtomicSafe(changelogOutput, changelogJson);
    console.log(`Wrote ${changelogOutput}`);
  }

  const checksums = new Map();
  for (const item of hashedArtifacts) {
    checksums.set(item.filename, item.sha256);
  }
  for (const entry of Object.values(platforms)) {
    const pathname = new URL(entry.url).pathname;
    const filename = basename(pathname);
    if (
      filename
      && filename !== '.'
      && filename !== '..'
      && !filename.includes('/')
      && !filename.includes('\\')
      && !checksums.has(filename)
    ) {
      checksums.set(filename, entry.sha256);
    }
  }
  const checksumLines = [...checksums.entries()]
    .sort(([left], [right]) => compareAscii(left, right))
    .map(([filename, sha256]) => `${sha256}  ${filename}\n`)
    .join('');

  const checksumOutput = join(targetDir, 'SHA256SUMS.txt');
  await writeFileAtomicSafe(checksumOutput, checksumLines);
  console.log(`Wrote ${checksumOutput}`);

  return {
    manifest,
    manifestOutput,
    changelogOutput,
    checksumOutput,
    checksumLines,
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  generateUpdateManifest(process.argv.slice(2)).catch((error) => {
    console.error(`Update manifest generation failed: ${error.message}`);
    process.exitCode = 1;
  });
}

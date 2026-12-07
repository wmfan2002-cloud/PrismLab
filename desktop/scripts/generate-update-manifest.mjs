import { createHash } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { access, mkdir, readFile, writeFile } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const scriptDirectory = dirname(fileURLToPath(import.meta.url));
const desktopDirectory = resolve(scriptDirectory, '..');
const repoRoot = resolve(desktopDirectory, '..');
const tauriConfigPath = join(desktopDirectory, 'src-tauri', 'tauri.conf.json');
const defaultBaseUrl = 'https://prismlab.wmxs.tech/releases/';
const defaultChangelogUrl = 'https://prismlab.wmxs.tech/updates/changelog.json';
const defaultReleaseRepo = 'https://github.com/wmfan2002-cloud/PrismLab/releases';

function parseArguments(argv) {
  const options = {
    baseUrl: defaultBaseUrl,
    releasePageUrl: undefined,
    changelogUrl: defaultChangelogUrl,
    changelogFile: undefined,
    outputDir: undefined,
    notes: undefined,
    notesFile: undefined,
  };
  const flags = [
    '--base-url',
    '--release-page-url',
    '--changelog-url',
    '--changelog-file',
    '--output-dir',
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
    if (inlineValue === undefined) index += 1;
    if (flag === '--base-url') options.baseUrl = value;
    if (flag === '--release-page-url') options.releasePageUrl = value;
    if (flag === '--changelog-url') options.changelogUrl = value;
    if (flag === '--changelog-file') options.changelogFile = value;
    if (flag === '--output-dir') options.outputDir = value;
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
  --base-url URL           Public base URL for the installer (default: ${defaultBaseUrl})
  --release-page-url URL   Release page URL (default: ${defaultReleaseRepo}/tag/v<version>)
  --changelog-url URL      Public changelog.json URL (default: ${defaultChangelogUrl})
  --changelog-file PATH    Parse CHANGELOG.md into changelog.json and current version notes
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

async function findInstaller(version) {
  const filename = `PrismLab_${version}_x64-setup.exe`;
  const roots = [
    process.env.CARGO_TARGET_DIR && resolve(process.env.CARGO_TARGET_DIR),
    join(desktopDirectory, 'src-tauri', 'target'),
    join(desktopDirectory, 'target'),
    resolve(desktopDirectory, '..', 'target'),
  ].filter(Boolean);

  for (const root of roots) {
    const candidate = join(root, 'release', 'bundle', 'nsis', filename);
    try {
      await access(candidate);
      return candidate;
    } catch {
      // Continue through the known Tauri output roots.
    }
  }
  throw new Error(`Installer not found: ${filename}. Build the Windows NSIS bundle first.`);
}

async function sha256File(path) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest('hex');
}

async function main() {
  const options = parseArguments(process.argv.slice(2));
  if (options.help) {
    printHelp();
    return;
  }

  const config = JSON.parse(await readFile(tauriConfigPath, 'utf8'));
  const version = config.version;
  if (typeof version !== 'string' || !/^\d+\.\d+\.\d+$/.test(version)) {
    throw new Error('Tauri config must contain a numeric major.minor.patch version.');
  }
  const installer = await findInstaller(version);
  const installerName = `PrismLab_${version}_x64-setup.exe`;
  const baseUrl = validateWebUrl(options.baseUrl, '--base-url', true);
  const releasePageUrl = validateWebUrl(
    options.releasePageUrl ?? `${defaultReleaseRepo}/tag/v${version}`,
    '--release-page-url',
  );
  const changelogUrl = validateWebUrl(options.changelogUrl, '--changelog-url');

  let changelogEntries = [];
  const defaultChangelogPath = join(repoRoot, 'CHANGELOG.md');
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

  const sha256 = await sha256File(installer);
  const downloadUrl = new URL(installerName, baseUrl).href;
  const manifest = {
    version,
    pub_date: new Date().toISOString(),
    notes: notes.trim(),
    release_page_url: releasePageUrl,
    changelog_url: changelogUrl,
    download_url: downloadUrl,
    platforms: {
      'windows-x86_64': {
        url: downloadUrl,
        sha256,
      },
    },
    ...(changelogEntries.length > 0 ? { changelog: changelogEntries.slice(0, 12) } : {}),
  };

  const contents = `${JSON.stringify(manifest, null, 2)}\n`;
  if (Buffer.byteLength(contents, 'utf8') > 256 * 1024) {
    throw new Error('Generated manifest exceeds the 256 KiB update-manifest limit.');
  }

  const targetDir = options.outputDir ? resolve(options.outputDir) : dirname(installer);
  await mkdir(targetDir, { recursive: true });

  const manifestOutput = join(targetDir, 'latest.json');
  await writeFile(manifestOutput, contents, 'utf8');
  console.log(`Wrote ${manifestOutput}`);

  if (changelogEntries.length > 0) {
    const changelogOutput = join(targetDir, 'changelog.json');
    const changelogJson = `${JSON.stringify({ entries: changelogEntries }, null, 2)}\n`;
    await writeFile(changelogOutput, changelogJson, 'utf8');
    console.log(`Wrote ${changelogOutput}`);
  }

  const checksumOutput = join(targetDir, 'SHA256SUMS.txt');
  await writeFile(checksumOutput, `${sha256}  ${installerName}\n`, 'utf8');
  console.log(`Wrote ${checksumOutput}`);
}

main().catch((error) => {
  console.error(`Update manifest generation failed: ${error.message}`);
  process.exitCode = 1;
});

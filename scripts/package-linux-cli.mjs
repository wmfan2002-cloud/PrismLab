import { spawnSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import {
  chmodSync,
  closeSync,
  cpSync,
  createReadStream,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
  writeSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const DEFAULT_REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const SEMVER_PATTERN = /^\d+\.\d+\.\d+(?:[-+][\w.+-]+)?$/;
const VALUE_FLAGS = new Set([
  '--service-dir',
  '--web-dir',
  '--output-dir',
  '--arch',
  '--version',
]);

export function resolveArch(arch, platformArch = process.arch) {
  if (arch === undefined || arch === null || arch === '') {
    if (platformArch === 'arm64' || platformArch === 'aarch64') {
      return 'aarch64';
    }
    return 'x86_64';
  }

  const normalized = String(arch).trim();
  if (normalized === 'x86_64' || normalized === 'x64') {
    return 'x86_64';
  }
  if (normalized === 'aarch64' || normalized === 'arm64') {
    return 'aarch64';
  }
  throw new Error(`Unsupported Linux architecture "${arch}". Expected x86_64 or aarch64.`);
}

export function readWorkspaceVersion(cargoTomlPath = join(DEFAULT_REPO_ROOT, 'Cargo.toml')) {
  const targetPath = cargoTomlPath.endsWith('.toml')
    ? cargoTomlPath
    : join(cargoTomlPath, 'Cargo.toml');
  const content = readFileSync(targetPath, 'utf8');
  const workspaceSection = content.match(
    /\[workspace\.package\][\s\S]*?(?=\r?\n\[[^\]]+\]|$)/,
  )?.[0];
  const source = workspaceSection ?? content;
  const version = source.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
  if (!version || !SEMVER_PATTERN.test(version)) {
    throw new Error(`Could not read a valid workspace version from ${targetPath}.`);
  }
  return version;
}

export function parseOptions(
  argv,
  { repoRoot = DEFAULT_REPO_ROOT, cwd = process.cwd(), platformArch = process.arch } = {},
) {
  const seen = new Set();
  const parsed = {};

  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === '--help' || arg === '-h') {
      return { help: true };
    }
    if (!arg.startsWith('--')) {
      throw new Error(`Unexpected positional argument: ${arg}`);
    }

    const eqIndex = arg.indexOf('=');
    const flag = eqIndex === -1 ? arg : arg.slice(0, eqIndex);
    if (!VALUE_FLAGS.has(flag)) {
      throw new Error(`Unknown option: ${flag}`);
    }
    if (seen.has(flag)) {
      throw new Error(`Duplicate option: ${flag}`);
    }
    seen.add(flag);

    let value;
    if (eqIndex !== -1) {
      value = arg.slice(eqIndex + 1);
    } else {
      index += 1;
      value = argv[index];
    }
    if (value === undefined || value === '' || (eqIndex === -1 && value.startsWith('--'))) {
      throw new Error(`Missing value for ${flag}`);
    }
    parsed[flag] = value;
  }

  const version = parsed['--version'];
  if (version !== undefined && !SEMVER_PATTERN.test(version)) {
    throw new Error(`Invalid version "${version}". Expected semantic version (e.g. 0.2.12).`);
  }

  return {
    help: false,
    serviceDir: parsed['--service-dir']
      ? resolve(cwd, parsed['--service-dir'])
      : resolve(repoRoot, 'target', 'release'),
    webDir: parsed['--web-dir'] ? resolve(cwd, parsed['--web-dir']) : undefined,
    outputDir: parsed['--output-dir']
      ? resolve(cwd, parsed['--output-dir'])
      : resolve(repoRoot, 'target', 'linux-release'),
    arch: resolveArch(parsed['--arch'], platformArch),
    version,
  };
}

export function resolveDefaultWebDir(repoRoot = DEFAULT_REPO_ROOT) {
  const desktopWeb = join(repoRoot, 'target', 'desktop-web');
  if (existsSync(join(desktopWeb, 'index.html'))) {
    return desktopWeb;
  }
  return join(repoRoot, 'web', 'dist');
}

export function renderInstallScript() {
  return [
    '#!/bin/sh',
    'set -eu',
    '',
    'SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)',
    'PREFIX=${PREFIX:-"$HOME/.local"}',
    'BIN_DIR="$PREFIX/bin"',
    'SHARE_BASE="$PREFIX/share/prismlab"',
    'SHARE_WEB_DIR="$SHARE_BASE/web"',
    '',
    'for required in \\',
    '  "$SCRIPT_DIR/bin/prismlab-web" \\',
    '  "$SCRIPT_DIR/bin/prismlab-bridge" \\',
    '  "$SCRIPT_DIR/share/prismlab/web/index.html"; do',
    '  if [ ! -e "$required" ]; then',
    '    printf \'Error: missing package file: %s\\n\' "$required" >&2',
    '    exit 1',
    '  fi',
    'done',
    '',
    'mkdir -p "$BIN_DIR" "$SHARE_BASE"',
    '',
    'install_binary() {',
    '  src="$1"',
    '  dst="$2"',
    '  tmp="${dst}.tmp.$$"',
    '  cp -f "$src" "$tmp"',
    '  chmod 0755 "$tmp"',
    '  mv -f "$tmp" "$dst"',
    '}',
    '',
    'install_binary "$SCRIPT_DIR/bin/prismlab-web" "$BIN_DIR/prismlab-web"',
    'install_binary "$SCRIPT_DIR/bin/prismlab-bridge" "$BIN_DIR/prismlab-bridge"',
    'ln -sf prismlab-web "$BIN_DIR/prismlab"',
    '',
    'STAGE_WEB_DIR="$SHARE_BASE/.web.tmp.$$"',
    'OLD_WEB_DIR="$SHARE_BASE/.web.old.$$"',
    'cleanup() {',
    '  rm -rf "$STAGE_WEB_DIR" "$OLD_WEB_DIR"',
    '}',
    'trap cleanup EXIT INT TERM',
    '',
    'rm -rf "$STAGE_WEB_DIR" "$OLD_WEB_DIR"',
    'mkdir -p "$STAGE_WEB_DIR"',
    'cp -R "$SCRIPT_DIR/share/prismlab/web/." "$STAGE_WEB_DIR/"',
    '',
    'if [ -e "$SHARE_WEB_DIR" ] || [ -L "$SHARE_WEB_DIR" ]; then',
    '  mv "$SHARE_WEB_DIR" "$OLD_WEB_DIR"',
    'fi',
    'mv "$STAGE_WEB_DIR" "$SHARE_WEB_DIR"',
    'rm -rf "$OLD_WEB_DIR"',
    '',
    'printf \'Installed PrismLab CLI to %s\\n\' "$PREFIX"',
    'printf \'  Binary: %s/prismlab -> prismlab-web\\n\' "$BIN_DIR"',
    'printf \'  Web UI: %s\\n\' "$SHARE_WEB_DIR"',
    '',
    'case ":${PATH:-}:" in',
    '  *":$BIN_DIR:"*) ;;',
    '  *)',
    '    printf \'\\nNote: %s is not in your PATH.\\n\' "$BIN_DIR"',
    '    printf \'Add it to your shell profile (e.g. ~/.bashrc or ~/.zshrc):\\n\'',
    '    printf \'  export PATH="%s:$PATH"\\n\' "$BIN_DIR"',
    '    ;;',
    'esac',
    '',
  ].join('\n');
}

export function renderReadme({ version = '0.0.0', arch = 'x86_64' } = {}) {
  return [
    `PrismLab Linux CLI & Headless Server (${version}, ${arch})`,
    '====================================================================',
    '',
    'Quick Start (English)',
    '---------------------',
    '1. Run directly from the extracted directory:',
    '     ./bin/prismlab',
    '     ./bin/prismlab /path/to/workspace --port 3847',
    '',
    '2. Or install into ~/.local (override with PREFIX=/usr/local):',
    '     ./install.sh',
    '     prismlab [workspace] --port 3847',
    '',
    '3. Access a remote headless server safely over SSH port forwarding:',
    '     ssh -L 3847:127.0.0.1:3847 user@host',
    '   Then open the printed http://127.0.0.1:3847/?token=... URL locally.',
    '',
    '4. Local backup & restore CLI:',
    '     prismlab backup --help',
    '     prismlab backup ...',
    '',
    '快速上手 (中文)',
    '---------------',
    '1. 在解压目录直接运行：',
    '     ./bin/prismlab',
    '     ./bin/prismlab /path/to/workspace --port 3847',
    '',
    '2. 或安装到 ~/.local（可通过 PREFIX=/usr/local 自定义路径）：',
    '     ./install.sh',
    '     prismlab [workspace] --port 3847',
    '',
    '3. 在远端服务器无头运行时，通过 SSH 端口转发从本机安全访问：',
    '     ssh -L 3847:127.0.0.1:3847 user@host',
    '   随后在本地浏览器打开服务端输出的 http://127.0.0.1:3847/?token=... 链接。',
    '',
    '4. 本机状态备份与恢复：',
    '     prismlab backup --help',
    '     prismlab backup ...',
    '',
  ].join('\n');
}

export function printHelp() {
  console.log(`Usage: node scripts/package-linux-cli.mjs [options]

Options:
  --service-dir <dir>   Directory containing prismlab-web and prismlab-bridge (default: target/release)
  --web-dir <dir>       Built Web UI directory containing index.html (default: target/desktop-web or web/dist)
  --output-dir <dir>    Directory to write archive and .sha256 file (default: target/linux-release)
  --arch <arch>         Target Linux architecture: x86_64 or aarch64 (default: inferred from host)
  --version <ver>       Package version (default: workspace.package.version in Cargo.toml)
  --help, -h            Show this help message`);
}

export function createTarGz(stagingParent, rootDirName, archivePath) {
  const gnuArgs = ['-czf', archivePath, '--owner=0', '--group=0', '-C', stagingParent, rootDirName];
  const gnuResult = spawnSync('tar', gnuArgs, { encoding: 'utf8', shell: false });
  if (gnuResult.status === 0) {
    return;
  }

  const fallbackArgs = ['-czf', archivePath, '-C', stagingParent, rootDirName];
  const fallbackResult = spawnSync('tar', fallbackArgs, { encoding: 'utf8', shell: false });
  if (fallbackResult.error || fallbackResult.status !== 0) {
    const detail = fallbackResult.stderr || fallbackResult.error?.message || gnuResult.stderr || '';
    throw new Error(`tar failed while creating ${archivePath}: ${detail.trim()}`);
  }
}

export async function sha256File(filePath) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(filePath)) {
    hash.update(chunk);
  }
  return hash.digest('hex');
}

function assertRegularNonSymlinkFile(filePath, label) {
  let stats;
  try {
    stats = lstatSync(filePath);
  } catch {
    throw new Error(`Required ${label} is missing: ${filePath}`);
  }
  if (stats.isSymbolicLink()) {
    throw new Error(`Refusing symbolic link for ${label}: ${filePath}`);
  }
  if (!stats.isFile()) {
    throw new Error(`Required ${label} is not a regular file: ${filePath}`);
  }
}

export function assertNoSymlinks(rootPath) {
  const rootStats = lstatSync(rootPath);
  if (rootStats.isSymbolicLink()) {
    throw new Error(`Refusing symbolic link in package input: ${rootPath}`);
  }
  if (!rootStats.isDirectory()) {
    return;
  }
  for (const entry of readdirSync(rootPath, { withFileTypes: true })) {
    const entryPath = join(rootPath, entry.name);
    const stats = lstatSync(entryPath);
    if (stats.isSymbolicLink()) {
      throw new Error(`Refusing symbolic link in package input: ${entryPath}`);
    }
    if (stats.isDirectory()) {
      assertNoSymlinks(entryPath);
    }
  }
}

function rejectSymlinkDestination(targetPath) {
  try {
    if (lstatSync(targetPath).isSymbolicLink()) {
      throw new Error(`Refusing to overwrite symbolic link destination: ${targetPath}`);
    }
  } catch (error) {
    if (error && error.code !== 'ENOENT') {
      throw error;
    }
  }
}

function writeFileAtomicSafe(targetPath, contents) {
  rejectSymlinkDestination(targetPath);
  const tempPath = join(
    dirname(targetPath),
    `.${basename(targetPath)}.tmp-${process.pid}-${randomBytes(6).toString('hex')}`,
  );
  let fd;
  try {
    fd = openSync(tempPath, 'wx', 0o644);
    writeSync(fd, contents, 0, 'utf8');
    closeSync(fd);
    fd = undefined;
    rejectSymlinkDestination(targetPath);
    renameSync(tempPath, targetPath);
  } catch (error) {
    if (fd !== undefined) {
      try { closeSync(fd); } catch {}
    }
    try { rmSync(tempPath, { force: true }); } catch {}
    throw error;
  }
}

export async function packageLinuxCli(
  options,
  { repoRoot = DEFAULT_REPO_ROOT } = {},
) {
  const version = options.version ?? readWorkspaceVersion(join(repoRoot, 'Cargo.toml'));
  const arch = resolveArch(options.arch);
  const serviceDir = options.serviceDir;
  const webDir = options.webDir ?? resolveDefaultWebDir(repoRoot);
  const outputDir = options.outputDir;

  const webBin = join(serviceDir, 'prismlab-web');
  const bridgeBin = join(serviceDir, 'prismlab-bridge');
  assertRegularNonSymlinkFile(webBin, 'prismlab-web binary');
  assertRegularNonSymlinkFile(bridgeBin, 'prismlab-bridge binary');
  assertNoSymlinks(webDir);
  assertRegularNonSymlinkFile(join(webDir, 'index.html'), 'Web UI index.html');

  const rootDirName = `prismlab-${version}-linux-${arch}`;
  const archiveName = `PrismLab_${version}_linux_${arch}-cli.tar.gz`;
  const archivePath = join(outputDir, archiveName);
  const sha256Path = `${archivePath}.sha256`;

  const stagingParent = mkdtempSync(join(tmpdir(), 'prismlab-linux-cli-'));
  let tempArchivePath;
  try {
    const stageRoot = join(stagingParent, rootDirName);
    const binDir = join(stageRoot, 'bin');
    const shareWebDir = join(stageRoot, 'share', 'prismlab', 'web');
    mkdirSync(binDir, { recursive: true });
    mkdirSync(dirname(shareWebDir), { recursive: true });

    const stagedWebBin = join(binDir, 'prismlab-web');
    const stagedBridgeBin = join(binDir, 'prismlab-bridge');
    cpSync(webBin, stagedWebBin, { dereference: false });
    cpSync(bridgeBin, stagedBridgeBin, { dereference: false });
    chmodSync(stagedWebBin, 0o755);
    chmodSync(stagedBridgeBin, 0o755);
    symlinkSync('prismlab-web', join(binDir, 'prismlab'));

    cpSync(webDir, shareWebDir, { recursive: true, dereference: false });

    const installPath = join(stageRoot, 'install.sh');
    writeFileSync(installPath, renderInstallScript(), 'utf8');
    chmodSync(installPath, 0o755);

    writeFileSync(join(stageRoot, 'README.txt'), renderReadme({ version, arch }), 'utf8');

    const licenseSource = join(repoRoot, 'LICENSE');
    if (existsSync(licenseSource)) {
      const licenseStats = lstatSync(licenseSource);
      if (licenseStats.isFile() && !licenseStats.isSymbolicLink()) {
        cpSync(licenseSource, join(stageRoot, 'LICENSE'), { dereference: false });
      }
    }

    mkdirSync(outputDir, { recursive: true });
    rejectSymlinkDestination(outputDir);
    rejectSymlinkDestination(archivePath);
    rejectSymlinkDestination(sha256Path);

    tempArchivePath = join(
      outputDir,
      `.${archiveName}.tmp-${process.pid}-${randomBytes(6).toString('hex')}`,
    );
    const reserved = openSync(tempArchivePath, 'wx', 0o644);
    closeSync(reserved);
    createTarGz(stagingParent, rootDirName, tempArchivePath);
    rejectSymlinkDestination(archivePath);
    renameSync(tempArchivePath, archivePath);
    tempArchivePath = undefined;
  } catch (error) {
    if (tempArchivePath) {
      try { rmSync(tempArchivePath, { force: true }); } catch {}
    }
    throw error;
  } finally {
    rmSync(stagingParent, { recursive: true, force: true });
  }

  const sha256 = await sha256File(archivePath);
  const bytes = lstatSync(archivePath).size;
  writeFileAtomicSafe(sha256Path, `${sha256}  ${basename(archivePath)}\n`);

  return {
    version,
    arch,
    archive: archivePath,
    archiveName,
    sha256File: sha256Path,
    sha256,
    bytes,
  };
}

async function main() {
  const options = parseOptions(process.argv.slice(2));
  if (options.help) {
    printHelp();
    return;
  }
  const result = await packageLinuxCli(options);
  console.log(JSON.stringify(result));
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main().catch((error) => {
    console.error(`Linux CLI packaging failed: ${error.message}`);
    process.exitCode = 1;
  });
}

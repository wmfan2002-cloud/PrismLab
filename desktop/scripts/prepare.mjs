import { spawnSync } from 'node:child_process';
import { cpSync, existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, realpathSync, rmSync } from 'node:fs';
import { dirname, isAbsolute, join, relative, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const desktop = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const repository = resolve(desktop, '..');
const TARGET_TRIPLE_PATTERN = /^[A-Za-z0-9_]+-[A-Za-z0-9_-]+$/;

export function parseOptions(args) {
  const options = { release: false };
  while (args.length) {
    const flag = args.shift();
    if (flag === '--release' && !options.release) options.release = true;
    else if (flag === '--target' && !options.target && args[0] && !args[0].startsWith('--')) {
      const triple = args.shift();
      if (!TARGET_TRIPLE_PATTERN.test(triple)) {
        throw new Error(`Invalid Rust target triple: ${triple}`);
      }
      options.target = triple;
    }
    else if (['--service-dir', '--web-dir'].includes(flag) && !options[flag] && args[0] && !args[0].startsWith('--')) options[flag] = resolve(args.shift());
    else throw new Error('Use --release, optional --target <triple>, or an explicit --service-dir / --web-dir pair.');
  }
  if (Boolean(options['--service-dir']) !== Boolean(options['--web-dir'])) throw new Error('Prepared service and Web assets must be supplied together.');
  return options;
}

export function resolveBuildJobs(env = process.env) {
  const raw = env?.PRISMLAB_BUILD_JOBS;
  if (raw === undefined || raw === '') return '1';
  const text = typeof raw === 'string' ? raw.trim() : String(raw).trim();
  if (!/^[1-9]\d*$/.test(text)) {
    throw new Error('PRISMLAB_BUILD_JOBS must be an integer between 1 and 32.');
  }
  const parsed = Number(text);
  if (!Number.isSafeInteger(parsed) || parsed < 1 || parsed > 32) {
    throw new Error('PRISMLAB_BUILD_JOBS must be an integer between 1 and 32.');
  }
  return String(parsed);
}

export function cargoBuildArgs({ release = false, target, buildRoot, env = process.env }) {
  const jobs = resolveBuildJobs(env);
  return [
    'build',
    '-p',
    'prismlab-web',
    '--bins',
    '--jobs',
    jobs,
    '--locked',
    '--offline',
    '--target-dir',
    buildRoot,
    ...(target ? ['--target', target] : []),
    ...(release ? ['--release'] : []),
  ];
}

export function validateVersions(versions) {
  const version = versions[0];
  if (typeof version !== 'string' || !/^\d+\.\d+\.\d+(?:[-+][\w.+-]+)?$/.test(version) || versions.some(value => value !== version)) {
    throw new Error('Backend, desktop Cargo, desktop npm and Tauri release versions must match before packaging.');
  }
  return version;
}

function releaseVersion() {
  const json = path => JSON.parse(readFileSync(path, 'utf8')).version;
  const cargo = path => readFileSync(path, 'utf8').match(/^version\s*=\s*"([^"]+)"/m)?.[1];
  return validateVersions([json(join(desktop, 'package.json')), cargo(join(desktop, 'src-tauri/Cargo.toml')), cargo(join(repository, 'Cargo.toml')), json(join(desktop, 'src-tauri/tauri.conf.json'))]);
}

export function cargoBuildEnv(platform, release, baseEnv = process.env) {
  if (platform !== 'win32' || !release) return baseEnv;
  const current = (baseEnv.RUSTFLAGS ?? '').trim();
  if (current.includes('crt-static')) return baseEnv;
  const flag = '-C target-feature=+crt-static';
  return { ...baseEnv, RUSTFLAGS: current ? `${current} ${flag}` : flag };
}

function run(program, args, cwd, env = process.env) {
  const result = spawnSync(program, args, { cwd, env, stdio: 'inherit', shell: false });
  if (result.error || result.status !== 0) throw new Error(`${program} failed. Prepare its dependencies explicitly before retrying.`);
}

export function assertNoSymlinks(entryPath) {
  const stat = lstatSync(entryPath);
  if (stat.isSymbolicLink()) {
    throw new Error(`Refusing to bundle symbolic link in Web assets: ${entryPath}`);
  }
  if (stat.isDirectory()) {
    for (const entry of readdirSync(entryPath)) {
      assertNoSymlinks(join(entryPath, entry));
    }
  }
}

export function replaceResources(source, destination) {
  assertNoSymlinks(source);
  const parent = realpathSync(dirname(destination));
  const root = realpathSync(desktop);
  const inside = relative(root, parent);
  if (inside.startsWith('..') || isAbsolute(inside) || (existsSync(destination) && lstatSync(destination).isSymbolicLink())) throw new Error('Resource output must stay inside desktop/.');
  const sourcePath = realpathSync(source);
  const sourceWithinOutput = relative(destination, sourcePath);
  const outputWithinSource = relative(sourcePath, destination);
  if (!sourceWithinOutput.startsWith('..') && !isAbsolute(sourceWithinOutput)
      || !outputWithinSource.startsWith('..') && !isAbsolute(outputWithinSource)) throw new Error('Web input and desktop output must not overlap.');
  rmSync(destination, { recursive: true, force: true });
  cpSync(source, destination, { recursive: true, dereference: false });
}

export function prepare(args) {
  const options = parseOptions([...args]);
  const version = releaseVersion();
  let triple = options.target;
  if (!triple) {
    const target = spawnSync('rustc', ['--print', 'host-tuple'], { encoding: 'utf8' });
    if (target.status !== 0 || !/^[\w-]+$/.test(target.stdout.trim())) throw new Error('Could not determine the native Rust target.');
    triple = target.stdout.trim();
  }
  const extension = triple.includes('windows') ? '.exe' : '';
  const profile = options.release ? 'release' : 'debug';
  const buildRoot = join(repository, 'target', 'desktop-service');
  const service = options['--service-dir']
    || (options.target ? join(buildRoot, options.target, profile) : join(buildRoot, profile));
  const web = options['--web-dir'] || join(repository, 'target', 'desktop-web');
  if (!options['--service-dir']) {
    if (!existsSync(join(repository, 'web', 'node_modules'))) throw new Error('Web dependencies missing. Run npm --prefix web ci in the repository first.');
    const cargoArgs = cargoBuildArgs({ release: options.release, target: options.target, buildRoot, env: process.env });
    run(process.execPath, [join(repository, 'web/node_modules/typescript/bin/tsc'), '-b'], join(repository, 'web'));
    run(process.execPath, [join(repository, 'web/node_modules/vite/bin/vite.js'), 'build', '--outDir', web, '--emptyOutDir'], join(repository, 'web'));
    run('cargo', cargoArgs, repository, cargoBuildEnv(process.platform, options.release));
  }
  for (const file of [join(service, `prismlab-web${extension}`), join(service, `prismlab-bridge${extension}`), join(web, 'index.html')]) {
    if (!existsSync(file)) throw new Error(`Required build output is missing: ${file}`);
  }
  const binaries = join(desktop, 'src-tauri', 'binaries');
  const resources = join(desktop, 'src-tauri', 'resources');
  mkdirSync(binaries, { recursive: true });
  mkdirSync(resources, { recursive: true });
  for (const name of ['prismlab-web', 'prismlab-bridge']) cpSync(join(service, name + extension), join(binaries, `${name}-${triple}${extension}`));
  replaceResources(web, join(resources, 'web'));
  console.log(`Prepared ${triple} sidecars and one Web asset copy for PrismLab Desktop ${version}.`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try { prepare(process.argv.slice(2)); }
  catch (error) { console.error(error.message); process.exitCode = 1; }
}

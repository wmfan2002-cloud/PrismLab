import { spawnSync } from 'node:child_process';
import { cpSync, existsSync, lstatSync, mkdirSync, readFileSync, realpathSync, rmSync } from 'node:fs';
import { dirname, isAbsolute, join, relative, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const desktop = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const repository = resolve(desktop, '..');

export function parseOptions(args) {
  const options = { release: false };
  while (args.length) {
    const flag = args.shift();
    if (flag === '--release' && !options.release) options.release = true;
    else if (['--service-dir', '--web-dir'].includes(flag) && !options[flag] && args[0] && !args[0].startsWith('--')) options[flag] = resolve(args.shift());
    else throw new Error('Use --release or an explicit --service-dir / --web-dir pair.');
  }
  if (Boolean(options['--service-dir']) !== Boolean(options['--web-dir'])) throw new Error('Prepared service and Web assets must be supplied together.');
  return options;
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

function replaceResources(source, destination) {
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
  const target = spawnSync('rustc', ['--print', 'host-tuple'], { encoding: 'utf8' });
  if (target.status !== 0 || !/^[\w-]+$/.test(target.stdout.trim())) throw new Error('Could not determine the native Rust target.');
  const triple = target.stdout.trim();
  const extension = process.platform === 'win32' ? '.exe' : '';
  const profile = options.release ? 'release' : 'debug';
  const buildRoot = join(repository, 'target', 'desktop-service');
  const service = options['--service-dir'] || join(buildRoot, profile);
  const web = options['--web-dir'] || join(repository, 'target', 'desktop-web');
  if (!options['--service-dir']) {
    if (!existsSync(join(repository, 'web', 'node_modules'))) throw new Error('Web dependencies missing. Run npm --prefix web ci in the repository first.');
    run(process.execPath, [join(repository, 'web/node_modules/typescript/bin/tsc'), '-b'], join(repository, 'web'));
    run(process.execPath, [join(repository, 'web/node_modules/vite/bin/vite.js'), 'build', '--outDir', web, '--emptyOutDir'], join(repository, 'web'));
    run('cargo', ['build', '-p', 'prismlab-web', '--bins', '--jobs', '1', '--locked', '--offline', '--target-dir', buildRoot, ...(options.release ? ['--release'] : [])], repository, cargoBuildEnv(process.platform, options.release));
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

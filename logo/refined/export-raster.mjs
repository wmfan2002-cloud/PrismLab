import { execFileSync } from 'node:child_process';
import { copyFile, mkdir, mkdtemp, readFile, rmdir, unlink } from 'node:fs/promises';
import { Buffer } from 'node:buffer';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const require = createRequire(import.meta.url);
const sharp = require('sharp');
const source = fileURLToPath(new URL('.', import.meta.url));
const desktop = fileURLToPath(new URL('../../desktop/src-tauri/icons/', import.meta.url));
const packIcons = fileURLToPath(new URL('./pack-icons.py', import.meta.url));
const destination = process.argv[2] ? resolve(process.argv[2]) : null;

const publicSizes = [16, 20, 24, 32, 40, 48, 64, 128, 256, 512, 1024];
const faviconSizes = [16, 32, 48];
const svgAtSize = new Map([16, 20, 24, 40].map(size => [size, `small/app-${size}.svg`]));
const desktopPngs = new Map([
  ['32x32.png', 32], ['64x64.png', 64], ['128x128.png', 128],
  ['128x128@2x.png', 256], ['icon.png', 512], ['StoreLogo.png', 50],
  ...[30, 44, 71, 89, 107, 142, 150, 284, 310].map(size => [`Square${size}x${size}Logo.png`, size]),
]);

function svgName(size) {
  return svgAtSize.get(size) ?? (size < 96 ? 'app-icon-small.svg' : 'app-icon.svg');
}

async function render(name, size, output) {
  const svg = (await readFile(join(source, name), 'utf8')).replace(/<svg\b[^>]*>/, opener =>
    opener.replace(/\b(width|height)="[^"]+"/g, (_, attr) => `${attr}="${size}"`));
  const { width, height } = await sharp(Buffer.from(svg)).png().toFile(output);
  if (width !== size || height !== size) throw new Error(`Unexpected SVG viewport: ${name}`);
}

const stage = await mkdtemp(join(tmpdir(), 'prismlab-brand-'));
const sizes = new Set([...publicSizes, ...desktopPngs.values()]);
const containers = ['icon.ico', 'icon.icns'];
const favicons = faviconSizes.map(size => [size, `favicon-${size}.png`]);
try {
  for (const size of sizes) await render(svgName(size), size, join(stage, `${size}.png`));
  for (const [size, name] of favicons) await render('favicon.svg', size, join(stage, name));
  execFileSync(process.env.PYTHON || 'python', [packIcons, stage], { stdio: 'inherit' });

  const png = destination ? join(destination, 'png') : join(source, 'png');
  const desktopOutput = destination ? join(destination, 'desktop-icons') : desktop;
  await mkdir(png, { recursive: true });
  if (desktopOutput !== desktop) await mkdir(desktopOutput, { recursive: true });
  for (const size of publicSizes) await copyFile(join(stage, `${size}.png`), join(png, `app-${size}.png`));
  for (const [, name] of favicons) await copyFile(join(stage, name), join(png, name));
  for (const [name, size] of desktopPngs) await copyFile(join(stage, `${size}.png`), join(desktopOutput, name));
  for (const name of containers) await copyFile(join(stage, name), join(desktopOutput, name));
  if (!destination) await copyFile(join(stage, 'icon.icns'), join(source, 'prismlab.icns'));
} finally {
  for (const name of [...Array.from(sizes, size => `${size}.png`), ...favicons.map(([, name]) => name), ...containers]) {
    await unlink(join(stage, name)).catch(error => {
      if (error.code !== 'ENOENT') throw error;
    });
  }
  await rmdir(stage);
}

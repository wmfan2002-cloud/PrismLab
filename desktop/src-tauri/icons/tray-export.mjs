import { Buffer } from 'node:buffer';
import { createRequire } from 'node:module';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { join } from 'node:path';

const sharp = createRequire(import.meta.url)('sharp');
const output = fileURLToPath(new URL('.', import.meta.url));
const source = fileURLToPath(new URL('../../../logo/refined/', import.meta.url));

for (const size of [16, 20, 24, 28, 32]) {
  const master = size <= 20 ? 'tray-small.svg' : 'tray.svg';
  const svg = (await readFile(join(source, master), 'utf8')).replace(/<svg\b[^>]*>/, opener =>
    opener.replace(/\b(width|height)="[^"]+"/g, (_, dimension) => `${dimension}="${size}"`));
  const { width, height } = await sharp(Buffer.from(svg)).png().toFile(join(output, `tray-${size}.png`));
  if (width !== size || height !== size) throw new Error(`Unexpected ${size}px tray canvas`);
}

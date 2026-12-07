import { defineConfig } from 'vitest/config';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';
import { fileURLToPath } from 'node:url';
import { viteStaticCopy } from 'vite-plugin-static-copy';
import pdfPackage from 'pdfjs-dist/package.json' with { type: 'json' };

const pdfVersion = pdfPackage.version;

export default defineConfig({
  resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) } },
  plugins: [react(), tailwindcss(), viteStaticCopy({ targets: [
    ...['cmaps', 'standard_fonts', 'wasm', 'iccs'].map(directory => ({ src: `node_modules/pdfjs-dist/${directory}/*`, dest: `pdfjs/${pdfVersion}/${directory}`, rename: { stripBase: true as const } })),
    { src: 'node_modules/pdfjs-dist/LICENSE', dest: `pdfjs/${pdfVersion}`, rename: { stripBase: true } },
    { src: '../docs/licenses/*.txt', dest: 'licenses', rename: { stripBase: true } },
    { src: 'THIRD_PARTY_NOTICES.md', dest: 'licenses', rename: { stripBase: true } },
  ] })],
  test: {
    environment: 'jsdom', setupFiles: ['./src/test/setup.ts'], restoreMocks: true, testTimeout: 20_000,
    css: { include: [/chat\.css\?raw$/, /chatControls\.css\?raw$/, /navigation-groups\.css\?raw$/] },
    coverage: {
      provider: 'v8', reporter: ['text', 'lcov', 'json-summary'],
      include: ['src/**/*.{ts,tsx}'], exclude: ['src/test/**', 'src/**/*.test.{ts,tsx}'],
      thresholds: {
        // Global ratchet floor plus strict 80% gates on core UI domains.
        lines: 68,
        functions: 64,
        'src/artifacts/**': { lines: 80, functions: 80 },
        'src/chat/feed/**': { lines: 80, functions: 80 },
        'src/components/ui/**': { lines: 80, functions: 80 },
        'src/customization/**': { lines: 80, functions: 80 },
        'src/events/**': { lines: 80, functions: 80 },
        'src/execution/**': { lines: 80, functions: 80 },
        'src/lib/**': { lines: 80, functions: 80 },
        'src/monitor/**': { lines: 80, functions: 80 },
        'src/panes/**': { lines: 80, functions: 80 },
        'src/progress/**': { lines: 80, functions: 80 },
        'src/task-center/**': { lines: 80, functions: 80 },
      },
    },
  },
});

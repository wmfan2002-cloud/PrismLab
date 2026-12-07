#!/usr/bin/env node
/**
 * Zero-dependency UI Craft & Strict-CSP invariant gate for PrismLab web/src.
 * Inspired by website-rebuild-skill's "Tables Are Assertions, Not Docs" rule:
 * enforces strict CSP (zero inline style= / <style> / CSSOM .style. / dangerouslySetInnerHTML),
 * centralized CSS cascade ownership, 4-preset light/dark token symmetry,
 * zero duplicate @keyframes, and Blink scrollbar-width safety.
 */
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT_DIR = fileURLToPath(new URL('.', import.meta.url));
const WEB_ROOT = resolve(SCRIPT_DIR, '..');
const SRC_ROOT = join(WEB_ROOT, 'src');

function walk(dir, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) walk(full, out);
    else out.push(full);
  }
  return out;
}

function normRel(full) {
  return relative(WEB_ROOT, full).replace(/\\/g, '/');
}

function lineNumberAt(text, index) {
  let line = 1;
  for (let i = 0; i < index; i += 1) {
    if (text.charCodeAt(i) === 10) line += 1;
  }
  return line;
}

const files = walk(SRC_ROOT);
const errors = [];

// 1. Strict CSP & centralized CSS import checks across production TS/TSX
const CSP_EXEMPT = new Set([
  'src/chat/htmlRenderGuard.ts', // static regexes that detect/strip <style> and style=
  'src/files/safeSvg.ts', // detached DOMParser sanitizer for untrusted SVG rendered via <img>
]);
const XML_SERIALIZER_FILES = new Set([
  'src/diagrams/export.ts',
  'src/diagrams/mxCodec.ts',
]);

for (const file of files) {
  const rel = normRel(file);
  if (!/\.(ts|tsx)$/.test(rel)) continue;
  if (/\.test\.(ts|tsx)$/.test(rel) || rel.startsWith('src/test/')) continue;

  const text = readFileSync(file, 'utf8');

  // Direct component CSS imports (only main.tsx may import ./styles.css)
  if (rel !== 'src/main.tsx') {
    for (const match of text.matchAll(/^\s*import\s+(?:[^'"]*\s+from\s+)?['"]([^'"]+\.css)['"]/gm)) {
      errors.push(`[CSS-CASCADE] ${rel}:${lineNumberAt(text, match.index)} direct CSS import "${match[1]}" (register in src/styles.css instead)`);
    }
  }

  if (CSP_EXEMPT.has(rel)) continue;

  // JSX inline style= (excluding fontStyle= and mxGraph XML serializer templates)
  if (rel.endsWith('.tsx')) {
    for (const match of text.matchAll(/(?<![A-Za-z0-9_$-])style\s*=\s*(?:\{|["'])/g)) {
      errors.push(`[STRICT-CSP] ${rel}:${lineNumberAt(text, match.index)} forbidden JSX style= attribute`);
    }
  } else if (!XML_SERIALIZER_FILES.has(rel)) {
    for (const match of text.matchAll(/<style[\s>]/gi)) {
      errors.push(`[STRICT-CSP] ${rel}:${lineNumberAt(text, match.index)} forbidden <style> tag`);
    }
  }

  // <style tag in TSX
  if (rel.endsWith('.tsx')) {
    for (const match of text.matchAll(/<style[\s>]/gi)) {
      errors.push(`[STRICT-CSP] ${rel}:${lineNumberAt(text, match.index)} forbidden <style> tag`);
    }
  }

  // DOM CSSOM .style mutations & setAttribute('style', ...)
  for (const match of text.matchAll(/\.style\.[A-Za-z_][A-Za-z0-9_]*\s*=|\.style\.setProperty\s*\(|\.style\.cssText\s*=|setAttribute\s*\(\s*['"]style['"]/g)) {
    errors.push(`[STRICT-CSP] ${rel}:${lineNumberAt(text, match.index)} forbidden DOM CSSOM .style mutation`);
  }

  // dangerouslySetInnerHTML / .innerHTML = (strip comments so doc comments explaining why raw HTML is avoided don't false-positive)
  const codeWithoutComments = text
    .replace(/\/\*[\s\S]*?\*\//g, match => match.replace(/[^\n]/g, ' '))
    .replace(/^\s*\/\/.*$/gm, '');
  for (const match of codeWithoutComments.matchAll(/\bdangerouslySetInnerHTML\b|\.innerHTML\s*=/g)) {
    errors.push(`[STRICT-CSP] ${rel}:${lineNumberAt(codeWithoutComments, match.index)} forbidden raw HTML injection`);
  }
}

// 2. CSS checks: duplicate @keyframes & unguarded Blink scrollbar-width: thin
const keyframesSeen = new Map();
for (const file of files) {
  const rel = normRel(file);
  if (!rel.endsWith('.css')) continue;
  const text = readFileSync(file, 'utf8');
  const stripped = text.replace(/\/\*[\s\S]*?\*\//g, match => match.replace(/[^\n]/g, ' '));

  for (const match of stripped.matchAll(/@keyframes\s+([A-Za-z0-9_-]+)/g)) {
    const name = match[1];
    const loc = `${rel}:${lineNumberAt(stripped, match.index)}`;
    if (keyframesSeen.has(name)) {
      errors.push(`[CSS-DUP-KEYFRAMES] @keyframes ${name} defined in both ${keyframesSeen.get(name)} and ${loc}`);
    } else {
      keyframesSeen.set(name, loc);
    }
  }

  // Track enclosing @supports / @media brace depth so bare scrollbar-width: thin is caught
  const lines = stripped.split('\n');
  const guardStack = [];
  let pendingGuard = false;
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    if (/@supports\s+not\s+selector\(\s*::-webkit-scrollbar\s*\)|@media\s+not\s+all\s+and\s*\(hover:\s*hover\)\s+and\s*\(pointer:\s*fine\)/.test(line)) {
      pendingGuard = true;
    }
    if (/scrollbar-width\s*:\s*(?:thin|auto)\b|scrollbar-color\s*:/.test(line)) {
      const guarded = guardStack.some(Boolean) || (pendingGuard && line.includes('{'));
      if (!guarded) {
        errors.push(`[BLINK-SCROLLBAR] ${rel}:${i + 1} bare scrollbar-width/scrollbar-color outside @supports not selector(::-webkit-scrollbar)`);
      }
    }
    for (const ch of line) {
      if (ch === '{') {
        guardStack.push(pendingGuard);
        pendingGuard = false;
      } else if (ch === '}') {
        guardStack.pop();
      }
    }
  }
}

// 3. 4-Preset Light/Dark token key symmetry in src/styles/tokens.css
const tokensPath = join(SRC_ROOT, 'styles', 'tokens.css');
const tokensText = readFileSync(tokensPath, 'utf8');
const REQUIRED_PRESET_KEYS = [
  '--color-canvas',
  '--color-nav-bg',
  '--color-rail-bg',
  '--color-surface',
  '--color-surface-raised',
  '--color-surface-sunken',
  '--color-user-bubble',
  '--color-ink',
  '--color-ink-secondary',
  '--color-ink-subtle',
  '--color-ink-muted',
  '--color-glyph-faint',
  '--color-hover-subtle',
  '--color-line',
  '--color-line-strong',
  '--color-input-line',
  '--color-control-line',
  '--color-border-float',
  '--color-accent',
  '--color-accent-hover',
  '--color-selection',
  '--glass-bg',
  '--glass-border',
];

for (const preset of ['paper', 'iris', 'graphite']) {
  for (const [polarity, selector] of [
    ['light', `:root:not([data-theme='dark'])[data-theme-preset='${preset}']`],
    ['dark', `:root[data-theme='dark'][data-theme-preset='${preset}']`],
  ]) {
    const idx = tokensText.indexOf(selector);
    if (idx < 0) {
      errors.push(`[TOKEN-PARITY] Missing selector ${selector} in src/styles/tokens.css`);
      continue;
    }
    const open = tokensText.indexOf('{', idx);
    const close = tokensText.indexOf('}', open);
    const block = tokensText.slice(open + 1, close);
    for (const key of REQUIRED_PRESET_KEYS) {
      if (!new RegExp(`${key}\\s*:`).test(block)) {
        errors.push(`[TOKEN-PARITY] ${preset} (${polarity}) missing ${key} in src/styles/tokens.css`);
      }
    }
  }
}

if (errors.length > 0) {
  console.error(`UI craft & strict-CSP gate FAILED (${errors.length} issue(s)):`);
  for (const err of errors) console.error(`  - ${err}`);
  process.exit(1);
}

console.log(`UI craft & strict-CSP gate PASSED (${files.length} files scanned, 0 violations).`);

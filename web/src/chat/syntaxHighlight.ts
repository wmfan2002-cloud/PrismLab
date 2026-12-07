/**
 * Zero-dependency lexical syntax highlighter for PrismLab OMP Studio.
 * Produces structured token lines for safe React rendering (no innerHTML, no inline styles).
 * Linear O(N) scanning with strict character and line caps so large files never stall rendering.
 */

export type SyntaxTokenKind =
  | 'keyword'
  | 'string'
  | 'number'
  | 'title'
  | 'type'
  | 'attr'
  | 'comment'
  | 'operator'
  | 'punct';

export interface HighlightToken {
  text: string;
  kind?: SyntaxTokenKind;
}

export type HighlightLine = HighlightToken[];

export type SupportedLanguage =
  | 'python'
  | 'ts'
  | 'rust'
  | 'json'
  | 'shell'
  | 'sql'
  | 'latex'
  | 'yaml'
  | 'toml'
  | 'css'
  | 'html'
  | 'markdown';

export const MAX_HIGHLIGHT_CHARS = 60_000;
export const MAX_HIGHLIGHT_LINES = 1_200;

export const TOKEN_CLASS_MAP: Readonly<Record<SyntaxTokenKind, string>> = {
  keyword: 'syn-kw',
  string: 'syn-str',
  number: 'syn-num',
  title: 'syn-title',
  type: 'syn-type',
  attr: 'syn-attr',
  comment: 'syn-com',
  operator: 'syn-op',
  punct: 'syn-punct',
};

export function tokenClassName(kind?: SyntaxTokenKind): string | undefined {
  return kind ? TOKEN_CLASS_MAP[kind] : undefined;
}

const LANGUAGE_ALIASES: Readonly<Record<string, SupportedLanguage>> = {
  py: 'python',
  python: 'python',
  python3: 'python',
  pyi: 'python',
  cython: 'python',
  ts: 'ts',
  tsx: 'ts',
  mts: 'ts',
  cts: 'ts',
  typescript: 'ts',
  js: 'ts',
  jsx: 'ts',
  mjs: 'ts',
  cjs: 'ts',
  javascript: 'ts',
  rs: 'rust',
  rust: 'rust',
  json: 'json',
  jsonc: 'json',
  json5: 'json',
  sh: 'shell',
  bash: 'shell',
  zsh: 'shell',
  shell: 'shell',
  shellsession: 'shell',
  console: 'shell',
  fish: 'shell',
  ps1: 'shell',
  psm1: 'shell',
  powershell: 'shell',
  pwsh: 'shell',
  bat: 'shell',
  cmd: 'shell',
  sql: 'sql',
  sqlite: 'sql',
  postgres: 'sql',
  postgresql: 'sql',
  mysql: 'sql',
  plsql: 'sql',
  tsql: 'sql',
  tex: 'latex',
  latex: 'latex',
  bib: 'latex',
  bibtex: 'latex',
  sty: 'latex',
  cls: 'latex',
  yaml: 'yaml',
  yml: 'yaml',
  toml: 'toml',
  css: 'css',
  scss: 'css',
  sass: 'css',
  less: 'css',
  html: 'html',
  htm: 'html',
  xml: 'html',
  svg: 'html',
  xhtml: 'html',
  drawio: 'html',
  md: 'markdown',
  markdown: 'markdown',
  mdx: 'markdown',
};

export function normalizeLanguage(language?: string | null): SupportedLanguage | null {
  if (!language) return null;
  const cleaned = language
    .trim()
    .toLowerCase()
    .replace(/^language-/, '')
    .replace(/^\./, '')
    .split(/[\s,{]/, 1)[0];
  if (!cleaned) return null;
  return LANGUAGE_ALIASES[cleaned] ?? null;
}

function splitPlainLines(code: string): HighlightLine[] {
  if (!code) return [];
  return code.split('\n').map(line => (line.length > 0 ? [{ text: line }] : []));
}

function countLinesUpTo(code: string, limit: number): number {
  let lines = 1;
  for (let i = 0; i < code.length; i++) {
    if (code.charCodeAt(i) === 10) {
      lines += 1;
      if (lines > limit) return lines;
    }
  }
  return lines;
}

function pushToken(out: HighlightToken[], text: string, kind?: SyntaxTokenKind): void {
  if (!text) return;
  const prev = out[out.length - 1];
  if (prev && prev.kind === kind) {
    prev.text += text;
  } else {
    out.push(kind ? { text, kind } : { text });
  }
}

function tokensToLines(tokens: readonly HighlightToken[]): HighlightLine[] {
  const lines: HighlightLine[] = [[]];
  for (const token of tokens) {
    if (!token.text.includes('\n')) {
      pushToken(lines[lines.length - 1], token.text, token.kind);
      continue;
    }
    const parts = token.text.split('\n');
    for (let i = 0; i < parts.length; i++) {
      if (i > 0) lines.push([]);
      if (parts[i].length > 0) {
        pushToken(lines[lines.length - 1], parts[i], token.kind);
      }
    }
  }
  return lines;
}

function isIdentStart(ch: number): boolean {
  return (ch >= 65 && ch <= 90) || (ch >= 97 && ch <= 122) || ch === 95 || ch === 36;
}

function isIdentPart(ch: number): boolean {
  return isIdentStart(ch) || (ch >= 48 && ch <= 57);
}

function isDigit(ch: number): boolean {
  return ch >= 48 && ch <= 57;
}

function isPascalCase(word: string): boolean {
  return /^[A-Z][A-Za-z0-9_]*$/.test(word) && /[a-z]/.test(word);
}

function scanQuotedString(code: string, start: number, quote: string, multiline: boolean): number {
  let i = start + 1;
  while (i < code.length) {
    const ch = code[i];
    if (ch === '\\') {
      i += 2;
      continue;
    }
    if (!multiline && ch === '\n') {
      return i;
    }
    if (ch === quote) {
      return i + 1;
    }
    i += 1;
  }
  return code.length;
}

function scanTripleQuoted(code: string, start: number, quote: string): number {
  const delim = quote + quote + quote;
  let i = start + 3;
  while (i < code.length) {
    if (code[i] === '\\') {
      i += 2;
      continue;
    }
    if (code.startsWith(delim, i)) {
      return i + 3;
    }
    i += 1;
  }
  return code.length;
}

function scanLineComment(code: string, start: number): number {
  const nl = code.indexOf('\n', start);
  return nl === -1 ? code.length : nl;
}

function scanBlockComment(code: string, start: number, nested = false): number {
  let i = start + 2;
  let depth = 1;
  while (i < code.length) {
    if (nested && code[i] === '/' && code[i + 1] === '*') {
      depth += 1;
      i += 2;
      continue;
    }
    if (code[i] === '*' && code[i + 1] === '/') {
      depth -= 1;
      i += 2;
      if (depth === 0) return i;
      continue;
    }
    i += 1;
  }
  return code.length;
}

const NUMBER_RE = /^(?:0[xX][0-9a-fA-F_]+|0[bB][01_]+|0[oO][0-7_]+|\d[\d_]*(?:\.[\d_]+)?(?:[eE][+-]?[\d_]+)?|\.\d[\d_]*(?:[eE][+-]?[\d_]+)?)(?:[a-zA-Z_][a-zA-Z0-9_]*)?/;

function matchNumberAt(code: string, pos: number): number {
  const slice = code.slice(pos, pos + 64);
  const m = NUMBER_RE.exec(slice);
  return m ? pos + m[0].length : pos;
}

function nextNonSpaceChar(code: string, pos: number): string {
  let i = pos;
  while (i < code.length && (code[i] === ' ' || code[i] === '\t')) i += 1;
  return code[i] ?? '';
}

// ---------------------------------------------------------------------------
// Python Scanner
// ---------------------------------------------------------------------------

const PY_KEYWORDS = new Set([
  'False', 'None', 'True', 'and', 'as', 'assert', 'async', 'await', 'break', 'case',
  'class', 'continue', 'def', 'del', 'elif', 'else', 'except', 'finally', 'for', 'from',
  'global', 'if', 'import', 'in', 'is', 'lambda', 'match', 'nonlocal', 'not', 'or',
  'pass', 'raise', 'return', 'try', 'while', 'with', 'yield',
]);

const PY_TYPES = new Set([
  'int', 'float', 'str', 'bool', 'bytes', 'bytearray', 'list', 'dict', 'set', 'frozenset',
  'tuple', 'object', 'type', 'range', 'complex', 'Any', 'Optional', 'Union', 'Literal',
  'Sequence', 'Mapping', 'Iterable', 'Iterator', 'Callable', 'Tuple', 'List', 'Dict', 'Set',
  'Final', 'ClassVar', 'Protocol', 'TypedDict', 'NamedTuple', 'Path', 'NDArray', 'Tensor',
]);

function scanPython(code: string): HighlightToken[] {
  const out: HighlightToken[] = [];
  let i = 0;
  let expectTitle = false;

  while (i < code.length) {
    const ch = code[i];
    const cc = code.charCodeAt(i);

    if (ch === '#') {
      const end = scanLineComment(code, i);
      pushToken(out, code.slice(i, end), 'comment');
      i = end;
      continue;
    }

    // String with optional prefix (f, r, b, u, fr, rf, rb, br)
    if (ch === '"' || ch === "'") {
      const end = code.startsWith(ch + ch + ch, i)
        ? scanTripleQuoted(code, i, ch)
        : scanQuotedString(code, i, ch, false);
      pushToken(out, code.slice(i, end), 'string');
      i = end;
      expectTitle = false;
      continue;
    }
    const prefixMatch = /^[fFrRbBuU]{1,2}(?=["'])/.exec(code.slice(i, i + 3));
    if (prefixMatch) {
      const qIdx = i + prefixMatch[0].length;
      const q = code[qIdx];
      const end = code.startsWith(q + q + q, qIdx)
        ? scanTripleQuoted(code, qIdx, q)
        : scanQuotedString(code, qIdx, q, false);
      pushToken(out, code.slice(i, end), 'string');
      i = end;
      expectTitle = false;
      continue;
    }

    // Decorator
    if (ch === '@') {
      const m = /^@[A-Za-z_][A-Za-z0-9_.]*/.exec(code.slice(i, i + 128));
      if (m) {
        pushToken(out, m[0], 'attr');
        i += m[0].length;
        expectTitle = false;
        continue;
      }
    }

    // Numbers
    if (isDigit(cc) || (ch === '.' && i + 1 < code.length && isDigit(code.charCodeAt(i + 1)))) {
      const end = matchNumberAt(code, i);
      if (end > i) {
        pushToken(out, code.slice(i, end), 'number');
        i = end;
        expectTitle = false;
        continue;
      }
    }

    // Identifiers & keywords
    if (isIdentStart(cc) && ch !== '$') {
      let end = i + 1;
      while (end < code.length && isIdentPart(code.charCodeAt(end)) && code[end] !== '$') end += 1;
      const word = code.slice(i, end);
      let kind: SyntaxTokenKind | undefined;
      if (expectTitle) {
        kind = 'title';
        expectTitle = false;
      } else if (PY_KEYWORDS.has(word)) {
        kind = 'keyword';
        expectTitle = word === 'def' || word === 'class';
      } else if (PY_TYPES.has(word) || isPascalCase(word)) {
        kind = 'type';
      } else if (nextNonSpaceChar(code, end) === '(') {
        kind = 'title';
      }
      pushToken(out, word, kind);
      i = end;
      continue;
    }

    // Multi-char operators
    const op2 = code.slice(i, i + 2);
    if (
      op2 === '==' || op2 === '!=' || op2 === '<=' || op2 === '>=' || op2 === '->' ||
      op2 === ':=' || op2 === '**' || op2 === '//' || op2 === '+=' || op2 === '-=' ||
      op2 === '*=' || op2 === '/=' || op2 === '<<' || op2 === '>>'
    ) {
      pushToken(out, op2, 'operator');
      i += 2;
      continue;
    }

    if ('+-*/%=<>!&|^~'.includes(ch)) {
      pushToken(out, ch, 'operator');
      i += 1;
      continue;
    }

    if ('()[]{}:.,;'.includes(ch)) {
      pushToken(out, ch, 'punct');
      i += 1;
      continue;
    }

    pushToken(out, ch);
    i += 1;
  }

  return out;
}

// ---------------------------------------------------------------------------
// TypeScript / JavaScript / TSX / JSX Scanner
// ---------------------------------------------------------------------------

const TS_KEYWORDS = new Set([
  'abstract', 'as', 'async', 'await', 'break', 'case', 'catch', 'class', 'const', 'continue',
  'debugger', 'declare', 'default', 'delete', 'do', 'else', 'enum', 'export', 'extends',
  'false', 'finally', 'for', 'from', 'function', 'get', 'if', 'implements', 'import', 'in',
  'infer', 'instanceof', 'interface', 'is', 'keyof', 'let', 'namespace', 'new', 'null', 'of',
  'override', 'private', 'protected', 'public', 'readonly', 'return', 'satisfies', 'set',
  'static', 'super', 'switch', 'this', 'throw', 'true', 'try', 'type', 'typeof', 'undefined',
  'var', 'void', 'while', 'with', 'yield',
]);

const TS_TYPES = new Set([
  'any', 'bigint', 'boolean', 'never', 'number', 'object', 'string', 'symbol', 'unknown',
  'Array', 'ReadonlyArray', 'Record', 'Partial', 'Required', 'Pick', 'Omit', 'Exclude',
  'Extract', 'ReturnType', 'Parameters', 'Promise', 'Map', 'Set', 'WeakMap', 'WeakSet',
  'Date', 'RegExp', 'Error', 'Response', 'Request', 'URL', 'HTMLElement', 'Element', 'Node',
]);

const TS_TITLE_DECL = new Set(['function', 'class', 'interface', 'type', 'enum', 'namespace']);

function scanTypeScript(code: string): HighlightToken[] {
  const out: HighlightToken[] = [];
  let i = 0;
  let expectTitle = false;

  while (i < code.length) {
    const ch = code[i];
    const cc = code.charCodeAt(i);

    if (ch === '/' && code[i + 1] === '/') {
      const end = scanLineComment(code, i);
      pushToken(out, code.slice(i, end), 'comment');
      i = end;
      continue;
    }
    if (ch === '/' && code[i + 1] === '*') {
      const end = scanBlockComment(code, i, false);
      pushToken(out, code.slice(i, end), 'comment');
      i = end;
      continue;
    }

    if (ch === '"' || ch === "'" || ch === '`') {
      const end = scanQuotedString(code, i, ch, ch === '`');
      pushToken(out, code.slice(i, end), 'string');
      i = end;
      expectTitle = false;
      continue;
    }

    if (ch === '@') {
      const m = /^@[A-Za-z_$][A-Za-z0-9_$.]*/.exec(code.slice(i, i + 128));
      if (m) {
        pushToken(out, m[0], 'attr');
        i += m[0].length;
        expectTitle = false;
        continue;
      }
    }

    if (isDigit(cc) || (ch === '.' && i + 1 < code.length && isDigit(code.charCodeAt(i + 1)))) {
      const end = matchNumberAt(code, i);
      if (end > i) {
        pushToken(out, code.slice(i, end), 'number');
        i = end;
        expectTitle = false;
        continue;
      }
    }

    if (isIdentStart(cc)) {
      let end = i + 1;
      while (end < code.length && isIdentPart(code.charCodeAt(end))) end += 1;
      const word = code.slice(i, end);
      let kind: SyntaxTokenKind | undefined;
      if (expectTitle) {
        kind = 'title';
        expectTitle = false;
      } else if (TS_KEYWORDS.has(word)) {
        kind = 'keyword';
        expectTitle = TS_TITLE_DECL.has(word);
      } else if (TS_TYPES.has(word) || isPascalCase(word)) {
        kind = 'type';
      } else if (nextNonSpaceChar(code, end) === '(') {
        kind = 'title';
      }
      pushToken(out, word, kind);
      i = end;
      continue;
    }

    const op3 = code.slice(i, i + 3);
    if (op3 === '===' || op3 === '!==' || op3 === '...' || op3 === '??=' || op3 === '&&=' || op3 === '||=') {
      pushToken(out, op3, 'operator');
      i += 3;
      continue;
    }
    const op2 = code.slice(i, i + 2);
    if (
      op2 === '=>' || op2 === '==' || op2 === '!=' || op2 === '<=' || op2 === '>=' ||
      op2 === '&&' || op2 === '||' || op2 === '??' || op2 === '?.' || op2 === '++' ||
      op2 === '--' || op2 === '+=' || op2 === '-=' || op2 === '*=' || op2 === '/=' ||
      op2 === '**'
    ) {
      pushToken(out, op2, 'operator');
      i += 2;
      continue;
    }

    if ('+-*/%=<>!&|^~?:'.includes(ch)) {
      pushToken(out, ch, 'operator');
      i += 1;
      continue;
    }

    if ('()[]{}.,;'.includes(ch)) {
      pushToken(out, ch, 'punct');
      i += 1;
      if (ch === ';' || ch === '{') expectTitle = false;
      continue;
    }

    pushToken(out, ch);
    i += 1;
  }

  return out;
}

// ---------------------------------------------------------------------------
// Rust Scanner
// ---------------------------------------------------------------------------

const RUST_KEYWORDS = new Set([
  'as', 'async', 'await', 'break', 'const', 'continue', 'crate', 'dyn', 'else', 'enum',
  'extern', 'false', 'fn', 'for', 'if', 'impl', 'in', 'let', 'loop', 'match', 'mod',
  'move', 'mut', 'pub', 'ref', 'return', 'self', 'Self', 'static', 'struct', 'super',
  'trait', 'true', 'type', 'unsafe', 'use', 'where', 'while',
]);

const RUST_TYPES = new Set([
  'bool', 'char', 'str', 'u8', 'u16', 'u32', 'u64', 'u128', 'usize', 'i8', 'i16', 'i32',
  'i64', 'i128', 'isize', 'f32', 'f64', 'String', 'Vec', 'Option', 'Result', 'Box', 'Arc',
  'Rc', 'RefCell', 'Cell', 'Mutex', 'RwLock', 'HashMap', 'HashSet', 'BTreeMap', 'BTreeSet',
  'Path', 'PathBuf', 'Cow', 'Pin', 'Future', 'PinBox', 'Value', 'Json',
]);

const RUST_TITLE_DECL = new Set(['fn', 'struct', 'enum', 'trait', 'mod', 'type']);

function scanRust(code: string): HighlightToken[] {
  const out: HighlightToken[] = [];
  let i = 0;
  let expectTitle = false;

  while (i < code.length) {
    const ch = code[i];
    const cc = code.charCodeAt(i);

    if (ch === '/' && code[i + 1] === '/') {
      const end = scanLineComment(code, i);
      pushToken(out, code.slice(i, end), 'comment');
      i = end;
      continue;
    }
    if (ch === '/' && code[i + 1] === '*') {
      const end = scanBlockComment(code, i, true);
      pushToken(out, code.slice(i, end), 'comment');
      i = end;
      continue;
    }

    // Attributes: #[...] or #![...]
    if (ch === '#' && (code[i + 1] === '[' || (code[i + 1] === '!' && code[i + 2] === '['))) {
      let end = code[i + 1] === '!' ? i + 3 : i + 2;
      let depth = 1;
      while (end < code.length && depth > 0) {
        if (code[end] === '[') depth += 1;
        else if (code[end] === ']') depth -= 1;
        else if (code[end] === '"') {
          end = scanQuotedString(code, end, '"', true);
          continue;
        }
        end += 1;
      }
      pushToken(out, code.slice(i, end), 'attr');
      i = end;
      continue;
    }

    // Raw strings r#"..."# or br#"..."#
    const rawMatch = /^b?r(#*)"/.exec(code.slice(i, i + 16));
    if (rawMatch) {
      const hashes = rawMatch[1];
      const closing = '"' + hashes;
      const bodyStart = i + rawMatch[0].length;
      const closeIdx = code.indexOf(closing, bodyStart);
      const end = closeIdx === -1 ? code.length : closeIdx + closing.length;
      pushToken(out, code.slice(i, end), 'string');
      i = end;
      expectTitle = false;
      continue;
    }

    // Normal or byte string
    if (ch === '"' || (ch === 'b' && code[i + 1] === '"')) {
      const qStart = ch === '"' ? i : i + 1;
      const end = scanQuotedString(code, qStart, '"', true);
      pushToken(out, code.slice(i, end), 'string');
      i = end;
      expectTitle = false;
      continue;
    }

    // Char literal or lifetime
    if (ch === "'") {
      const charMatch = /^'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^'\\\n])'/.exec(code.slice(i, i + 16));
      if (charMatch) {
        pushToken(out, charMatch[0], 'string');
        i += charMatch[0].length;
        expectTitle = false;
        continue;
      }
      const lifeMatch = /^'(?:_|[A-Za-z_][A-Za-z0-9_]*)/.exec(code.slice(i, i + 64));
      if (lifeMatch) {
        pushToken(out, lifeMatch[0], 'attr');
        i += lifeMatch[0].length;
        continue;
      }
    }

    if (isDigit(cc)) {
      const end = matchNumberAt(code, i);
      if (end > i) {
        pushToken(out, code.slice(i, end), 'number');
        i = end;
        expectTitle = false;
        continue;
      }
    }

    if (isIdentStart(cc) && ch !== '$') {
      let end = i + 1;
      while (end < code.length && isIdentPart(code.charCodeAt(end)) && code[end] !== '$') end += 1;
      const word = code.slice(i, end);
      if (code[end] === '!') {
        pushToken(out, `${word}!`, 'title');
        i = end + 1;
        expectTitle = false;
        continue;
      }
      let kind: SyntaxTokenKind | undefined;
      if (expectTitle) {
        kind = 'title';
        expectTitle = false;
      } else if (RUST_KEYWORDS.has(word)) {
        kind = 'keyword';
        expectTitle = RUST_TITLE_DECL.has(word);
      } else if (RUST_TYPES.has(word) || isPascalCase(word)) {
        kind = 'type';
      } else if (nextNonSpaceChar(code, end) === '(') {
        kind = 'title';
      }
      pushToken(out, word, kind);
      i = end;
      continue;
    }

    const op2 = code.slice(i, i + 2);
    if (
      op2 === '::' || op2 === '->' || op2 === '=>' || op2 === '..' || op2 === '==' ||
      op2 === '!=' || op2 === '<=' || op2 === '>=' || op2 === '&&' || op2 === '||' ||
      op2 === '+=' || op2 === '-=' || op2 === '*=' || op2 === '/='
    ) {
      pushToken(out, op2, op2 === '::' ? 'punct' : 'operator');
      i += 2;
      continue;
    }

    if ('+-*/%=<>!&|^~?'.includes(ch)) {
      pushToken(out, ch, 'operator');
      i += 1;
      continue;
    }

    if ('()[]{}:.,;'.includes(ch)) {
      pushToken(out, ch, 'punct');
      i += 1;
      continue;
    }

    pushToken(out, ch);
    i += 1;
  }

  return out;
}

// ---------------------------------------------------------------------------
// JSON / JSONC Scanner
// ---------------------------------------------------------------------------

function scanJson(code: string): HighlightToken[] {
  const out: HighlightToken[] = [];
  let i = 0;

  while (i < code.length) {
    const ch = code[i];
    const cc = code.charCodeAt(i);

    if (ch === '/' && code[i + 1] === '/') {
      const end = scanLineComment(code, i);
      pushToken(out, code.slice(i, end), 'comment');
      i = end;
      continue;
    }
    if (ch === '/' && code[i + 1] === '*') {
      const end = scanBlockComment(code, i, false);
      pushToken(out, code.slice(i, end), 'comment');
      i = end;
      continue;
    }

    if (ch === '"' || ch === "'") {
      const end = scanQuotedString(code, i, ch, false);
      const isKey = nextNonSpaceChar(code, end) === ':';
      pushToken(out, code.slice(i, end), isKey ? 'attr' : 'string');
      i = end;
      continue;
    }

    if (isDigit(cc) || (ch === '-' && i + 1 < code.length && isDigit(code.charCodeAt(i + 1)))) {
      const m = /^-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/.exec(code.slice(i, i + 48));
      if (m) {
        pushToken(out, m[0], 'number');
        i += m[0].length;
        continue;
      }
    }

    const kw = /^(?:true|false|null)\b/.exec(code.slice(i, i + 8));
    if (kw) {
      pushToken(out, kw[0], 'keyword');
      i += kw[0].length;
      continue;
    }

    if ('{}[]:,'.includes(ch)) {
      pushToken(out, ch, 'punct');
      i += 1;
      continue;
    }

    pushToken(out, ch);
    i += 1;
  }

  return out;
}

// ---------------------------------------------------------------------------
// Bash / Shell / PowerShell Scanner
// ---------------------------------------------------------------------------

const SHELL_KEYWORDS = new Set([
  'if', 'then', 'else', 'elif', 'fi', 'for', 'in', 'do', 'done', 'while', 'until', 'case',
  'esac', 'function', 'return', 'exit', 'export', 'local', 'readonly', 'declare', 'typeset',
  'set', 'unset', 'shift', 'source', 'exec', 'eval', 'trap', 'cd', 'echo', 'printf', 'test',
  'sudo', 'true', 'false', 'param', 'foreach', 'switch', 'try', 'catch', 'finally', 'throw',
  'begin', 'process', 'end', 'filter',
]);

function scanShell(code: string): HighlightToken[] {
  const out: HighlightToken[] = [];
  let i = 0;

  while (i < code.length) {
    const ch = code[i];
    const cc = code.charCodeAt(i);

    // Comment when preceded by start-of-line or whitespace
    if (ch === '#' && (i === 0 || /\s/.test(code[i - 1]))) {
      const end = scanLineComment(code, i);
      pushToken(out, code.slice(i, end), 'comment');
      i = end;
      continue;
    }

    if (ch === '"' || ch === "'" || ch === '`') {
      const end = scanQuotedString(code, i, ch, ch !== "'");
      pushToken(out, code.slice(i, end), 'string');
      i = end;
      continue;
    }

    // Variable expansion $VAR, ${VAR}, $env:PATH, $1, $?
    if (ch === '$') {
      const m = /^\$(?:\{[^}\n]+\}|[A-Za-z_][A-Za-z0-9_:]*|[0-9?*@#$-])/.exec(code.slice(i, i + 96));
      if (m) {
        const lower = m[0].toLowerCase();
        const isBoolNull = lower === '$true' || lower === '$false' || lower === '$null';
        pushToken(out, m[0], isBoolNull ? 'keyword' : 'attr');
        i += m[0].length;
        continue;
      }
    }

    // CLI flag (--flag or -f) after whitespace
    if (ch === '-' && (i === 0 || /\s/.test(code[i - 1]))) {
      const m = /^--?[A-Za-z0-9][A-Za-z0-9_-]*/.exec(code.slice(i, i + 64));
      if (m) {
        pushToken(out, m[0], 'attr');
        i += m[0].length;
        continue;
      }
    }

    if (isDigit(cc) && (i === 0 || /[\s=([:,]/.test(code[i - 1]))) {
      const end = matchNumberAt(code, i);
      if (end > i) {
        pushToken(out, code.slice(i, end), 'number');
        i = end;
        continue;
      }
    }

    if (isIdentStart(cc) && ch !== '$') {
      let end = i + 1;
      while (end < code.length && (isIdentPart(code.charCodeAt(end)) || code[end] === '-')) end += 1;
      const word = code.slice(i, end);
      if (SHELL_KEYWORDS.has(word.toLowerCase())) {
        pushToken(out, word, 'keyword');
      } else if (/^[A-Z][a-z]+-[A-Z][A-Za-z0-9]+$/.test(word)) {
        // PowerShell Verb-Noun cmdlet
        pushToken(out, word, 'title');
      } else if (code[end] === '=') {
        pushToken(out, word, 'attr');
      } else {
        pushToken(out, word);
      }
      i = end;
      continue;
    }

    const op2 = code.slice(i, i + 2);
    if (op2 === '&&' || op2 === '||' || op2 === '>>' || op2 === '<<' || op2 === '2>' || op2 === '|&') {
      pushToken(out, op2, 'operator');
      i += 2;
      continue;
    }

    if ('|><=&'.includes(ch)) {
      pushToken(out, ch, 'operator');
      i += 1;
      continue;
    }

    if ('()[]{};'.includes(ch)) {
      pushToken(out, ch, 'punct');
      i += 1;
      continue;
    }

    pushToken(out, ch);
    i += 1;
  }

  return out;
}

// ---------------------------------------------------------------------------
// SQL Scanner
// ---------------------------------------------------------------------------

const SQL_KEYWORDS = new Set([
  'SELECT', 'FROM', 'WHERE', 'JOIN', 'INNER', 'LEFT', 'RIGHT', 'FULL', 'OUTER', 'CROSS',
  'ON', 'AS', 'GROUP', 'BY', 'ORDER', 'HAVING', 'LIMIT', 'OFFSET', 'FETCH', 'NEXT',
  'INSERT', 'INTO', 'VALUES', 'UPDATE', 'SET', 'DELETE', 'MERGE', 'CREATE', 'ALTER', 'DROP',
  'TABLE', 'INDEX', 'VIEW', 'TRIGGER', 'FUNCTION', 'PROCEDURE', 'SCHEMA', 'DATABASE',
  'WITH', 'RECURSIVE', 'UNION', 'INTERSECT', 'EXCEPT', 'ALL', 'DISTINCT', 'AND', 'OR',
  'NOT', 'IN', 'EXISTS', 'IS', 'NULL', 'LIKE', 'ILIKE', 'BETWEEN', 'CASE', 'WHEN', 'THEN',
  'ELSE', 'END', 'ASC', 'DESC', 'NULLS', 'FIRST', 'LAST', 'PRIMARY', 'KEY', 'FOREIGN',
  'REFERENCES', 'UNIQUE', 'CHECK', 'DEFAULT', 'CONSTRAINT', 'IF', 'REPLACE', 'RETURNING',
  'BEGIN', 'COMMIT', 'ROLLBACK', 'TRANSACTION', 'EXPLAIN', 'ANALYZE', 'TRUE', 'FALSE',
  'OVER', 'PARTITION', 'WINDOW', 'CAST',
]);

const SQL_TYPES = new Set([
  'INT', 'INTEGER', 'BIGINT', 'SMALLINT', 'TINYINT', 'SERIAL', 'BIGSERIAL', 'TEXT',
  'VARCHAR', 'NVARCHAR', 'CHAR', 'BOOLEAN', 'BOOL', 'FLOAT', 'REAL', 'DOUBLE', 'PRECISION',
  'DECIMAL', 'NUMERIC', 'DATE', 'TIME', 'TIMESTAMP', 'TIMESTAMPTZ', 'INTERVAL', 'JSON',
  'JSONB', 'UUID', 'BLOB', 'BYTEA',
]);

function scanSql(code: string): HighlightToken[] {
  const out: HighlightToken[] = [];
  let i = 0;

  while (i < code.length) {
    const ch = code[i];
    const cc = code.charCodeAt(i);

    if (ch === '-' && code[i + 1] === '-') {
      const end = scanLineComment(code, i);
      pushToken(out, code.slice(i, end), 'comment');
      i = end;
      continue;
    }
    if (ch === '/' && code[i + 1] === '*') {
      const end = scanBlockComment(code, i, false);
      pushToken(out, code.slice(i, end), 'comment');
      i = end;
      continue;
    }

    if (ch === "'") {
      let end = i + 1;
      while (end < code.length) {
        if (code[end] === "'") {
          if (code[end + 1] === "'") {
            end += 2;
            continue;
          }
          end += 1;
          break;
        }
        end += 1;
      }
      pushToken(out, code.slice(i, end), 'string');
      i = end;
      continue;
    }

    if (ch === '"' || ch === '`') {
      const end = scanQuotedString(code, i, ch, false);
      pushToken(out, code.slice(i, end), 'attr');
      i = end;
      continue;
    }

    if (isDigit(cc)) {
      const end = matchNumberAt(code, i);
      if (end > i) {
        pushToken(out, code.slice(i, end), 'number');
        i = end;
        continue;
      }
    }

    if (isIdentStart(cc) && ch !== '$') {
      let end = i + 1;
      while (end < code.length && isIdentPart(code.charCodeAt(end)) && code[end] !== '$') end += 1;
      const word = code.slice(i, end);
      const upper = word.toUpperCase();
      if (SQL_KEYWORDS.has(upper)) {
        pushToken(out, word, 'keyword');
      } else if (SQL_TYPES.has(upper)) {
        pushToken(out, word, 'type');
      } else if (nextNonSpaceChar(code, end) === '(') {
        pushToken(out, word, 'title');
      } else {
        pushToken(out, word);
      }
      i = end;
      continue;
    }

    const op2 = code.slice(i, i + 2);
    if (op2 === '<>' || op2 === '!=' || op2 === '<=' || op2 === '>=' || op2 === '||' || op2 === '::') {
      pushToken(out, op2, 'operator');
      i += 2;
      continue;
    }
    if ('+-*/%=<>'.includes(ch)) {
      pushToken(out, ch, 'operator');
      i += 1;
      continue;
    }
    if ('(),.;'.includes(ch)) {
      pushToken(out, ch, 'punct');
      i += 1;
      continue;
    }

    pushToken(out, ch);
    i += 1;
  }

  return out;
}

// ---------------------------------------------------------------------------
// LaTeX / TeX Scanner
// ---------------------------------------------------------------------------

const LATEX_STRUCTURAL = new Set([
  '\\documentclass', '\\usepackage', '\\begin', '\\end', '\\section', '\\subsection',
  '\\subsubsection', '\\paragraph', '\\chapter', '\\part', '\\title', '\\author',
  '\\maketitle', '\\newcommand', '\\renewcommand', '\\def', '\\let', '\\input', '\\include',
  '\\bibliography', '\\bibliographystyle', '\\label', '\\ref', '\\eqref', '\\cite',
  '\\citep', '\\citet', '\\item',
]);

function scanLatex(code: string): HighlightToken[] {
  const out: HighlightToken[] = [];
  let i = 0;

  while (i < code.length) {
    const ch = code[i];

    if (ch === '%') {
      const end = scanLineComment(code, i);
      pushToken(out, code.slice(i, end), 'comment');
      i = end;
      continue;
    }

    if (ch === '\\') {
      // Escaped math delimiter or single-symbol control sequence
      const next = code[i + 1];
      if (!next) {
        pushToken(out, ch, 'punct');
        i += 1;
        continue;
      }
      if (next === '[' || next === ']' || next === '(' || next === ')') {
        pushToken(out, code.slice(i, i + 2), 'operator');
        i += 2;
        continue;
      }
      if (/[A-Za-z@]/.test(next)) {
        let end = i + 2;
        while (end < code.length && /[A-Za-z@*]/.test(code[end])) end += 1;
        const cmd = code.slice(i, end);
        const isStruct = LATEX_STRUCTURAL.has(cmd.replace(/\*$/, ''));
        pushToken(out, cmd, isStruct ? 'keyword' : 'title');
        i = end;
        // Highlight environment name inside \begin{env} / \end{env}
        if ((cmd === '\\begin' || cmd === '\\end') && code[i] === '{') {
          const close = code.indexOf('}', i + 1);
          if (close !== -1 && close - i <= 64) {
            pushToken(out, '{', 'punct');
            pushToken(out, code.slice(i + 1, close), 'type');
            pushToken(out, '}', 'punct');
            i = close + 1;
          }
        }
        continue;
      }
      pushToken(out, code.slice(i, i + 2), 'punct');
      i += 2;
      continue;
    }

    if (ch === '$') {
      const len = code[i + 1] === '$' ? 2 : 1;
      pushToken(out, code.slice(i, i + len), 'operator');
      i += len;
      continue;
    }

    if (ch === '[' || ch === ']') {
      pushToken(out, ch, 'punct');
      i += 1;
      continue;
    }
    if ('{}&^_~'.includes(ch)) {
      pushToken(out, ch, ch === '{' || ch === '}' ? 'punct' : 'operator');
      i += 1;
      continue;
    }

    if (isDigit(code.charCodeAt(i)) && (i === 0 || !/[A-Za-z]/.test(code[i - 1]))) {
      const end = matchNumberAt(code, i);
      if (end > i) {
        pushToken(out, code.slice(i, end), 'number');
        i = end;
        continue;
      }
    }

    pushToken(out, ch);
    i += 1;
  }

  return out;
}

// ---------------------------------------------------------------------------
// YAML & TOML Scanners
// ---------------------------------------------------------------------------

function scanYaml(code: string): HighlightToken[] {
  const out: HighlightToken[] = [];
  const lines = code.split('\n');

  for (let idx = 0; idx < lines.length; idx++) {
    if (idx > 0) pushToken(out, '\n');
    const line = lines[idx];
    if (!line) continue;

    // Document markers --- / ...
    if (/^(?:---|\.\.\.)(?:\s|$)/.test(line)) {
      pushToken(out, line.slice(0, 3), 'punct');
      if (line.length > 3) pushToken(out, line.slice(3));
      continue;
    }

    let pos = 0;
    const indent = /^[ \t]*/.exec(line)![0];
    if (indent) {
      pushToken(out, indent);
      pos = indent.length;
    }
    if (pos >= line.length) continue;

    if (line[pos] === '#') {
      pushToken(out, line.slice(pos), 'comment');
      continue;
    }

    // List item prefix "- "
    if (line[pos] === '-' && (pos + 1 === line.length || line[pos + 1] === ' ')) {
      pushToken(out, '-', 'operator');
      pos += 1;
      if (line[pos] === ' ') {
        pushToken(out, ' ');
        pos += 1;
      }
    }

    // Key: value
    const keyMatch = /^([A-Za-z0-9_.-]+|"[^"\n]*"|'[^'\n]*')([ \t]*:)(?=[ \t]|$)/.exec(line.slice(pos));
    if (keyMatch) {
      pushToken(out, keyMatch[1], 'attr');
      pushToken(out, keyMatch[2], 'punct');
      pos += keyMatch[0].length;
    }

    scanYamlValue(line.slice(pos), out);
  }

  return out;
}

function scanYamlValue(segment: string, out: HighlightToken[]): void {
  let i = 0;
  while (i < segment.length) {
    const ch = segment[i];
    if (ch === '#' && (i === 0 || /\s/.test(segment[i - 1]))) {
      pushToken(out, segment.slice(i), 'comment');
      return;
    }
    if (ch === '"' || ch === "'") {
      const end = scanQuotedString(segment, i, ch, false);
      pushToken(out, segment.slice(i, end), 'string');
      i = end;
      continue;
    }
    if ((ch === '&' || ch === '*') && i + 1 < segment.length && /[A-Za-z0-9_-]/.test(segment[i + 1])) {
      const m = /^[&*][A-Za-z0-9_-]+/.exec(segment.slice(i));
      if (m) {
        pushToken(out, m[0], 'type');
        i += m[0].length;
        continue;
      }
    }
    if (ch === '!' && segment[i + 1] === '!') {
      const m = /^!![A-Za-z0-9_/-]+/.exec(segment.slice(i));
      if (m) {
        pushToken(out, m[0], 'type');
        i += m[0].length;
        continue;
      }
    }
    const kw = /^(?:true|false|null|yes|no|on|off|~)(?=$|[\s,\]}])/.exec(segment.slice(i));
    if (kw && (i === 0 || /[\s\[{,:]/.test(segment[i - 1]))) {
      pushToken(out, kw[0], 'keyword');
      i += kw[0].length;
      continue;
    }
    const num = /^-?(?:0x[0-9a-fA-F]+|\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)(?=$|[\s,\]}])/.exec(segment.slice(i));
    if (num && (i === 0 || /[\s\[{,:]/.test(segment[i - 1]))) {
      pushToken(out, num[0], 'number');
      i += num[0].length;
      continue;
    }
    if ('[]{},|>'.includes(ch)) {
      pushToken(out, ch, 'punct');
      i += 1;
      continue;
    }
    pushToken(out, ch);
    i += 1;
  }
}

function scanToml(code: string): HighlightToken[] {
  const out: HighlightToken[] = [];
  let i = 0;
  let lineStart = true;

  while (i < code.length) {
    const ch = code[i];
    if (ch === '\n') {
      pushToken(out, '\n');
      i += 1;
      lineStart = true;
      continue;
    }
    if (ch === ' ' || ch === '\t' || ch === '\r') {
      pushToken(out, ch);
      i += 1;
      continue;
    }
    if (ch === '#') {
      const end = scanLineComment(code, i);
      pushToken(out, code.slice(i, end), 'comment');
      i = end;
      lineStart = false;
      continue;
    }

    // Table header [section] or [[array.table]]
    if (lineStart && ch === '[') {
      const m = /^(\[\[?)([^\]\n]+)(\]\]?)/.exec(code.slice(i));
      if (m) {
        pushToken(out, m[1], 'punct');
        pushToken(out, m[2], 'title');
        pushToken(out, m[3], 'punct');
        i += m[0].length;
        lineStart = false;
        continue;
      }
    }

    // Key = value
    if (lineStart) {
      const keyMatch = /^([A-Za-z0-9_.-]+|"[^"\n]*"|'[^'\n]*')([ \t]*=)/.exec(code.slice(i));
      if (keyMatch) {
        pushToken(out, keyMatch[1], 'attr');
        pushToken(out, keyMatch[2], 'operator');
        i += keyMatch[0].length;
        lineStart = false;
        continue;
      }
    }

    lineStart = false;

    if (ch === '"' || ch === "'") {
      const end = code.startsWith(ch + ch + ch, i)
        ? scanTripleQuoted(code, i, ch)
        : scanQuotedString(code, i, ch, false);
      pushToken(out, code.slice(i, end), 'string');
      i = end;
      continue;
    }

    const kw = /^(?:true|false)\b/.exec(code.slice(i, i + 8));
    if (kw) {
      pushToken(out, kw[0], 'keyword');
      i += kw[0].length;
      continue;
    }

    // Dates or numbers
    const dateOrNum = /^(?:\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})?)?|[+-]?(?:0x[0-9a-fA-F_]+|0o[0-7_]+|0b[01_]+|\d[\d_]*(?:\.[\d_]+)?(?:[eE][+-]?[\d_]+)?))/.exec(
      code.slice(i, i + 40),
    );
    if (dateOrNum) {
      pushToken(out, dateOrNum[0], 'number');
      i += dateOrNum[0].length;
      continue;
    }

    if ('{}[],.='.includes(ch)) {
      pushToken(out, ch, ch === '=' ? 'operator' : 'punct');
      i += 1;
      continue;
    }

    pushToken(out, ch);
    i += 1;
  }

  return out;
}

// ---------------------------------------------------------------------------
// CSS / SCSS Scanner
// ---------------------------------------------------------------------------

function scanCss(code: string): HighlightToken[] {
  const out: HighlightToken[] = [];
  let i = 0;

  while (i < code.length) {
    const ch = code[i];
    const cc = code.charCodeAt(i);

    if (ch === '/' && code[i + 1] === '*') {
      const end = scanBlockComment(code, i, false);
      pushToken(out, code.slice(i, end), 'comment');
      i = end;
      continue;
    }
    if (ch === '/' && code[i + 1] === '/') {
      const end = scanLineComment(code, i);
      pushToken(out, code.slice(i, end), 'comment');
      i = end;
      continue;
    }
    if (ch === '"' || ch === "'") {
      const end = scanQuotedString(code, i, ch, false);
      pushToken(out, code.slice(i, end), 'string');
      i = end;
      continue;
    }
    if (ch === '@') {
      const m = /^@[A-Za-z_-][A-Za-z0-9_-]*/.exec(code.slice(i, i + 48));
      if (m) {
        pushToken(out, m[0], 'keyword');
        i += m[0].length;
        continue;
      }
    }
    if (ch === '!' && /^!important\b/i.test(code.slice(i, i + 12))) {
      pushToken(out, code.slice(i, i + 10), 'keyword');
      i += 10;
      continue;
    }
    if (ch === '#') {
      const hex = /^#[0-9a-fA-F]{3,8}\b/.exec(code.slice(i, i + 12));
      if (hex) {
        pushToken(out, hex[0], 'number');
        i += hex[0].length;
        continue;
      }
    }
    if (ch === '-' && code[i + 1] === '-') {
      const prop = /^--[A-Za-z0-9_-]+/.exec(code.slice(i, i + 80));
      if (prop) {
        pushToken(out, prop[0], 'attr');
        i += prop[0].length;
        continue;
      }
    }
    if (isDigit(cc) || (ch === '.' && i + 1 < code.length && isDigit(code.charCodeAt(i + 1)))) {
      const num = /^(?:\d+(?:\.\d+)?|\.\d+)(?:%|px|rem|em|vh|vw|dvh|dvw|ch|ms|s|deg|rad|fr|vmin|vmax)?/.exec(
        code.slice(i, i + 32),
      );
      if (num) {
        pushToken(out, num[0], 'number');
        i += num[0].length;
        continue;
      }
    }
    if (/[A-Za-z_-]/.test(ch)) {
      const m = /^[A-Za-z_-][A-Za-z0-9_-]*/.exec(code.slice(i, i + 80));
      if (m) {
        const end = i + m[0].length;
        const nextCh = nextNonSpaceChar(code, end);
        if (nextCh === '(') {
          pushToken(out, m[0], 'title');
        } else if (nextCh === ':') {
          pushToken(out, m[0], 'attr');
        } else {
          pushToken(out, m[0]);
        }
        i = end;
        continue;
      }
    }
    if ('{}();:,[]'.includes(ch)) {
      pushToken(out, ch, 'punct');
      i += 1;
      continue;
    }

    pushToken(out, ch);
    i += 1;
  }

  return out;
}

// ---------------------------------------------------------------------------
// HTML / XML Scanner
// ---------------------------------------------------------------------------

function scanHtml(code: string): HighlightToken[] {
  const out: HighlightToken[] = [];
  let i = 0;

  while (i < code.length) {
    const ch = code[i];

    // Comments <!-- ... -->
    if (code.startsWith('<!--', i)) {
      const close = code.indexOf('-->', i + 4);
      const end = close === -1 ? code.length : close + 3;
      pushToken(out, code.slice(i, end), 'comment');
      i = end;
      continue;
    }

    // Doctype / Processing instructions
    if (code.startsWith('<!', i) || code.startsWith('<?', i)) {
      const close = code.indexOf('>', i + 2);
      const end = close === -1 ? code.length : close + 1;
      pushToken(out, code.slice(i, end), 'keyword');
      i = end;
      continue;
    }

    // Tag <tag attr="val"> or </tag>
    if (ch === '<' && (code[i + 1] === '/' || /[A-Za-z_]/.test(code[i + 1] ?? ''))) {
      const isClose = code[i + 1] === '/';
      pushToken(out, isClose ? '</' : '<', 'punct');
      i += isClose ? 2 : 1;

      const nameMatch = /^[A-Za-z_][A-Za-z0-9_.:-]*/.exec(code.slice(i, i + 80));
      if (nameMatch) {
        pushToken(out, nameMatch[0], 'keyword');
        i += nameMatch[0].length;
      }

      while (i < code.length) {
        if (code[i] === '>') {
          pushToken(out, '>', 'punct');
          i += 1;
          break;
        }
        if (code[i] === '/' && code[i + 1] === '>') {
          pushToken(out, '/>', 'punct');
          i += 2;
          break;
        }
        if (code[i] === '"' || code[i] === "'") {
          const end = scanQuotedString(code, i, code[i], true);
          pushToken(out, code.slice(i, end), 'string');
          i = end;
          continue;
        }
        if (code[i] === '=') {
          pushToken(out, '=', 'punct');
          i += 1;
          continue;
        }
        if (/[A-Za-z_:@]/.test(code[i])) {
          const attrMatch = /^[A-Za-z_:@][A-Za-z0-9_.:-]*/.exec(code.slice(i, i + 80));
          if (attrMatch) {
            pushToken(out, attrMatch[0], 'attr');
            i += attrMatch[0].length;
            continue;
          }
        }
        pushToken(out, code[i]);
        i += 1;
      }
      continue;
    }

    // Entities &amp;
    if (ch === '&') {
      const ent = /^&(?:#[0-9]+|#x[0-9a-fA-F]+|[A-Za-z][A-Za-z0-9]+);/.exec(code.slice(i, i + 20));
      if (ent) {
        pushToken(out, ent[0], 'type');
        i += ent[0].length;
        continue;
      }
    }

    pushToken(out, ch);
    i += 1;
  }

  return out;
}

// ---------------------------------------------------------------------------
// Markdown Scanner
// ---------------------------------------------------------------------------

function scanMarkdown(code: string): HighlightToken[] {
  const out: HighlightToken[] = [];
  const lines = code.split('\n');
  let inFence = false;

  for (let idx = 0; idx < lines.length; idx++) {
    if (idx > 0) pushToken(out, '\n');
    const line = lines[idx];
    if (!line) continue;

    const fence = /^([ \t]*)(`{3,}|~{3,})(.*)$/.exec(line);
    if (fence) {
      inFence = !inFence;
      if (fence[1]) pushToken(out, fence[1]);
      pushToken(out, fence[2], 'punct');
      if (fence[3]) pushToken(out, fence[3], 'type');
      continue;
    }
    if (inFence) {
      pushToken(out, line, 'string');
      continue;
    }

    const heading = /^([ \t]*#{1,6}[ \t]+)(.*)$/.exec(line);
    if (heading) {
      pushToken(out, heading[1], 'keyword');
      pushToken(out, heading[2], 'title');
      continue;
    }

    if (/^[ \t]*>/.test(line)) {
      pushToken(out, line, 'comment');
      continue;
    }

    let pos = 0;
    const listPrefix = /^([ \t]*)(?:[-*+]|\d+\.)([ \t]+)/.exec(line);
    if (listPrefix) {
      if (listPrefix[1]) pushToken(out, listPrefix[1]);
      pushToken(out, listPrefix[0].slice(listPrefix[1].length, listPrefix[0].length - listPrefix[2].length), 'operator');
      pushToken(out, listPrefix[2]);
      pos = listPrefix[0].length;
    }

    // Inline code, bold, links
    let i = pos;
    while (i < line.length) {
      if (line[i] === '`') {
        const close = line.indexOf('`', i + 1);
        if (close !== -1) {
          pushToken(out, line.slice(i, close + 1), 'string');
          i = close + 1;
          continue;
        }
      }
      if (line.startsWith('**', i)) {
        const close = line.indexOf('**', i + 2);
        if (close !== -1) {
          pushToken(out, line.slice(i, close + 2), 'keyword');
          i = close + 2;
          continue;
        }
      }
      if (line[i] === '[') {
        const m = /^(\[[^\]\n]+\])(\([^)\n]+\))/.exec(line.slice(i));
        if (m) {
          pushToken(out, m[1], 'title');
          pushToken(out, m[2], 'string');
          i += m[0].length;
          continue;
        }
      }
      pushToken(out, line[i]);
      i += 1;
    }
  }

  return out;
}

// ---------------------------------------------------------------------------
// Public Entrypoint
// ---------------------------------------------------------------------------

/**
 * Highlights source code into per-line token arrays for safe React rendering.
 * Falls back cleanly to plain unhighlighted lines for unknown languages or files
 * exceeding `MAX_HIGHLIGHT_CHARS` (60,000 chars) or `MAX_HIGHLIGHT_LINES` (1,200 lines).
 */
export function highlightCode(code: string, language?: string): HighlightLine[] {
  if (!code) return [];

  const normalized = normalizeLanguage(language);
  if (!normalized || code.length > MAX_HIGHLIGHT_CHARS || countLinesUpTo(code, MAX_HIGHLIGHT_LINES) > MAX_HIGHLIGHT_LINES) {
    return splitPlainLines(code);
  }

  let tokens: HighlightToken[];
  switch (normalized) {
    case 'python':
      tokens = scanPython(code);
      break;
    case 'ts':
      tokens = scanTypeScript(code);
      break;
    case 'rust':
      tokens = scanRust(code);
      break;
    case 'json':
      tokens = scanJson(code);
      break;
    case 'shell':
      tokens = scanShell(code);
      break;
    case 'sql':
      tokens = scanSql(code);
      break;
    case 'latex':
      tokens = scanLatex(code);
      break;
    case 'yaml':
      tokens = scanYaml(code);
      break;
    case 'toml':
      tokens = scanToml(code);
      break;
    case 'css':
      tokens = scanCss(code);
      break;
    case 'html':
      tokens = scanHtml(code);
      break;
    case 'markdown':
      tokens = scanMarkdown(code);
      break;
  }

  return tokensToLines(tokens);
}

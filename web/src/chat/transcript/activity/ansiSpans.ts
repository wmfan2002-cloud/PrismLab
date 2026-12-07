export type AnsiSpan = { text: string; className: string };

const ANSI_NAMES = ['black', 'red', 'green', 'yellow', 'blue', 'magenta', 'cyan', 'white'] as const;
const ANSI_TOKEN = /\u001b(?:\[([0-9;]*)m|\[[0-9;?]*[ -/]*[@-~]|\][^\u0007\u001b]*(?:\u0007|\u001b\\))/g;

type StyleState = {
  fg: string;
  bg: string;
  bold: boolean;
  dim: boolean;
  italic: boolean;
  underline: boolean;
  strike: boolean;
};

function emptyState(): StyleState {
  return { fg: '', bg: '', bold: false, dim: false, italic: false, underline: false, strike: false };
}

function stateToClass(state: StyleState): string {
  const parts: string[] = [];
  if (state.fg) parts.push(state.fg);
  if (state.bg) parts.push(state.bg);
  if (state.bold) parts.push('ansi-bold');
  if (state.dim) parts.push('ansi-dim');
  if (state.italic) parts.push('ansi-italic');
  if (state.underline) parts.push('ansi-underline');
  if (state.strike) parts.push('ansi-strike');
  return parts.join(' ');
}

function indexedClass(prefix: 'fg' | 'bg', index: number): string {
  if (index >= 0 && index < 8) return `ansi-${prefix}-${ANSI_NAMES[index]}`;
  if (index >= 8 && index < 16) return `ansi-${prefix}-bright-${ANSI_NAMES[index - 8]}`;
  return '';
}

function applySgr(state: StyleState, raw: string) {
  const codes = raw === '' ? [0] : raw.split(';').map(part => (part === '' ? 0 : Number(part)));
  for (let i = 0; i < codes.length; i++) {
    const code = codes[i];
    if (Number.isNaN(code)) continue;
    if (code === 0) {
      state.fg = ''; state.bg = '';
      state.bold = false; state.dim = false; state.italic = false; state.underline = false; state.strike = false;
    } else if (code === 1) state.bold = true;
    else if (code === 2) state.dim = true;
    else if (code === 3) state.italic = true;
    else if (code === 4) state.underline = true;
    else if (code === 9) state.strike = true;
    else if (code === 22) { state.bold = false; state.dim = false; }
    else if (code === 23) state.italic = false;
    else if (code === 24) state.underline = false;
    else if (code === 29) state.strike = false;
    else if (code >= 30 && code <= 37) state.fg = `ansi-fg-${ANSI_NAMES[code - 30]}`;
    else if (code === 39) state.fg = '';
    else if (code >= 90 && code <= 97) state.fg = `ansi-fg-bright-${ANSI_NAMES[code - 90]}`;
    else if (code >= 40 && code <= 47) state.bg = `ansi-bg-${ANSI_NAMES[code - 40]}`;
    else if (code === 49) state.bg = '';
    else if (code >= 100 && code <= 107) state.bg = `ansi-bg-bright-${ANSI_NAMES[code - 100]}`;
    else if (code === 38 || code === 48) {
      const mode = codes[i + 1];
      const prefix = code === 38 ? 'fg' : 'bg';
      if (mode === 5 && i + 2 < codes.length) {
        const mapped = indexedClass(prefix, codes[i + 2]);
        if (prefix === 'fg') state.fg = mapped; else state.bg = mapped;
        i += 2;
      } else if (mode === 2 && i + 4 < codes.length) {
        i += 4;
      }
    }
  }
}

/** Remove ANSI escape codes for plain-text previews and clipboard copy. */
export function stripAnsi(input: string): string {
  if (!input.includes('\u001b')) return input;
  return input.replace(ANSI_TOKEN, '');
}

/** Parse SGR ANSI escape sequences into CSP-safe CSS class spans (zero inline styles). */
export function parseAnsiSpans(input: string): AnsiSpan[] {
  if (!input) return [];
  if (!input.includes('\u001b')) return [{ text: input, className: '' }];
  const spans: AnsiSpan[] = [];
  const state = emptyState();
  let lastIndex = 0;
  ANSI_TOKEN.lastIndex = 0;

  const push = (chunk: string) => {
    if (!chunk) return;
    const className = stateToClass(state);
    const previous = spans.at(-1);
    if (previous && previous.className === className) previous.text += chunk;
    else spans.push({ text: chunk, className });
  };

  let match: RegExpExecArray | null;
  while ((match = ANSI_TOKEN.exec(input)) !== null) {
    if (match.index > lastIndex) push(input.slice(lastIndex, match.index));
    if (match[1] !== undefined) applySgr(state, match[1]);
    lastIndex = ANSI_TOKEN.lastIndex;
  }
  if (lastIndex < input.length) push(input.slice(lastIndex));
  return spans;
}

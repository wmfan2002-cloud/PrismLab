/**
 * Inert HTML-to-Markdown rich clipboard extractor for ChatComposer.
 * Uses DOMParser('text/html') so zero scripts run and zero remote URLs are fetched.
 * Leaves code-editor pastes untouched as plain text while converting docs/tables/lists
 * to clean GFM Markdown and extracting inline data-URI images as real File attachments.
 */

export interface RichPasteResult {
  markdown: string | null;
  imageFiles: File[];
}

export const MAX_RICH_PASTE_IMAGES = 5;
export const MAX_RICH_PASTE_IMAGE_BYTES = 10 * 1024 * 1024; // 10 MiB

const STRIP_TAGS = new Set([
  'SCRIPT',
  'STYLE',
  'NOSCRIPT',
  'TEMPLATE',
  'IFRAME',
  'OBJECT',
  'EMBED',
  'META',
  'LINK',
  'HEAD',
  'SVG',
  'CANVAS',
]);

const RICH_SEMANTIC_SELECTOR =
  'h1, h2, h3, h4, h5, h6, table, ul, ol, blockquote, strong, b, em, i, del, s, strike, code, a[href], hr';

const SAFE_IMAGE_MIMES: Readonly<Record<string, { mime: string; ext: string }>> = {
  png: { mime: 'image/png', ext: 'png' },
  jpeg: { mime: 'image/jpeg', ext: 'jpg' },
  jpg: { mime: 'image/jpeg', ext: 'jpg' },
  webp: { mime: 'image/webp', ext: 'webp' },
  gif: { mime: 'image/gif', ext: 'gif' },
  bmp: { mime: 'image/bmp', ext: 'bmp' },
  avif: { mime: 'image/avif', ext: 'avif' },
};

const DATA_IMAGE_RE = /^data:image\/([a-z0-9+.-]+);base64,([A-Za-z0-9+/=\s]+)$/i;

function decodeDataImageToFile(dataUrl: string, index: number): File | null {
  const match = DATA_IMAGE_RE.exec(dataUrl.trim());
  if (!match) return null;

  const subtype = match[1].toLowerCase();
  const format = SAFE_IMAGE_MIMES[subtype];
  if (!format) return null;

  const b64 = match[2].replace(/\s+/g, '');
  if (!b64) return null;

  // Estimate decoded byte size before allocating to enforce the 10 MiB cap strictly.
  const padding = b64.endsWith('==') ? 2 : b64.endsWith('=') ? 1 : 0;
  const estimatedBytes = Math.floor((b64.length * 3) / 4) - padding;
  if (estimatedBytes <= 0 || estimatedBytes > MAX_RICH_PASTE_IMAGE_BYTES) {
    return null;
  }

  try {
    const binary = atob(b64);
    if (binary.length === 0 || binary.length > MAX_RICH_PASTE_IMAGE_BYTES) {
      return null;
    }
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) {
      bytes[i] = binary.charCodeAt(i);
    }
    return new File([bytes], `pasted-image-${index + 1}.${format.ext}`, { type: format.mime });
  } catch {
    return null;
  }
}

function isSafeHttpUrl(rawHref: string): string | null {
  const trimmed = rawHref.trim();
  if (!trimmed) return null;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol === 'http:' || parsed.protocol === 'https:') {
      return parsed.href;
    }
    return null;
  } catch {
    return null;
  }
}

function extractCodeLanguage(preEl: Element, codeEl: Element | null): string {
  const candidates = [
    codeEl?.getAttribute('class') ?? '',
    preEl.getAttribute('class') ?? '',
    codeEl?.getAttribute('data-language') ?? '',
    codeEl?.getAttribute('data-lang') ?? '',
    preEl.getAttribute('data-language') ?? '',
    preEl.getAttribute('data-lang') ?? '',
  ];
  for (const raw of candidates) {
    if (!raw) continue;
    const match = /\b(?:language|lang)-([a-zA-Z0-9_+#.-]+)/i.exec(raw);
    if (match) return match[1].toLowerCase();
  }
  const direct = (
    codeEl?.getAttribute('data-language') ??
    codeEl?.getAttribute('data-lang') ??
    preEl.getAttribute('data-language') ??
    preEl.getAttribute('data-lang') ??
    ''
  ).trim();
  if (direct && /^[a-zA-Z0-9_+#.-]{1,32}$/.test(direct)) {
    return direct.toLowerCase();
  }
  return '';
}

function formatInlineCode(text: string): string {
  if (!text) return '';
  const runs = text.match(/`+/g);
  const maxRun = runs ? Math.max(...runs.map(r => r.length)) : 0;
  const fence = '`'.repeat(maxRun + 1);
  const needsPad = text.startsWith('`') || text.endsWith('`') || (text.startsWith(' ') && text.endsWith(' ') && text.trim().length > 0);
  return needsPad ? `${fence} ${text} ${fence}` : `${fence}${text}${fence}`;
}

function formatCodeFence(code: string, lang: string): string {
  const normalized = code.replace(/\r\n?/g, '\n').replace(/\n$/, '');
  const runs = normalized.match(/^`{3,}/gm);
  const maxRun = runs ? Math.max(...runs.map(r => r.length)) : 2;
  const fence = '`'.repeat(Math.max(3, maxRun + 1));
  return `${fence}${lang}\n${normalized}\n${fence}`;
}

function isBoldStyle(el: Element): boolean {
  const styleAttr = el.getAttribute('style') ?? '';
  if (!styleAttr) return false;
  const match = /font-weight\s*:\s*([^;]+)/i.exec(styleAttr);
  if (!match) return false;
  const val = match[1].trim().toLowerCase();
  if (val === 'bold' || val === 'bolder') return true;
  const num = Number.parseInt(val, 10);
  return Number.isFinite(num) && num >= 600;
}

function isItalicStyle(el: Element): boolean {
  const styleAttr = el.getAttribute('style') ?? '';
  return /font-style\s*:\s*italic\b/i.test(styleAttr);
}

function isStrikeStyle(el: Element): boolean {
  const styleAttr = el.getAttribute('style') ?? '';
  return /text-decoration(?:-line)?\s*:[^;]*\bline-through\b/i.test(styleAttr);
}

function isPlainCodeEditorHtml(body: HTMLElement): boolean {
  // Single plain <pre> (with no language-* class and no rich formatting around it) should stay plain text.
  const pres = body.querySelectorAll('pre');
  if (pres.length === 1) {
    const pre = pres[0];
    const codeEl = pre.querySelector('code');
    const lang = extractCodeLanguage(pre, codeEl);
    const hasOtherRich = Boolean(
      body.querySelector('h1, h2, h3, h4, h5, h6, table, ul, ol, blockquote, strong, b, em, i, del, s, a[href], img[src^="data:image/"]'),
    );
    const bodyText = (body.textContent ?? '').trim();
    const preText = (pre.textContent ?? '').trim();
    if (!lang && !hasOtherRich && bodyText === preText) {
      return true;
    }
  }
  return false;
}

interface ConvertContext {
  listDepth: number;
  inTableCell: boolean;
  hasRichFormatting: boolean;
  imageFiles: File[];
}

function collapseInlineSpaces(text: string): string {
  return text.replace(/[\r\n\t]+/g, ' ').replace(/ {2,}/g, ' ');
}

function wrapInline(content: string, marker: string): string {
  if (!content.trim()) return content;
  const lead = /^\s*/.exec(content)![0];
  const trail = /\s*$/.exec(content)![0];
  const core = content.slice(lead.length, content.length - trail.length);
  return `${lead}${marker}${core}${marker}${trail}`;
}

function directRowsOfTable(table: Element): Element[] {
  const rows: Element[] = [];
  for (let i = 0; i < table.children.length; i++) {
    const child = table.children[i];
    const tag = child.tagName.toUpperCase();
    if (tag === 'TR') {
      rows.push(child);
    } else if (tag === 'THEAD' || tag === 'TBODY' || tag === 'TFOOT') {
      for (let j = 0; j < child.children.length; j++) {
        if (child.children[j].tagName.toUpperCase() === 'TR') {
          rows.push(child.children[j]);
        }
      }
    }
  }
  return rows;
}

function detectCellAlign(cell: Element): 'left' | 'center' | 'right' | null {
  const alignAttr = (cell.getAttribute('align') ?? '').trim().toLowerCase();
  if (alignAttr === 'left' || alignAttr === 'center' || alignAttr === 'right') {
    return alignAttr;
  }
  const styleAttr = cell.getAttribute('style') ?? '';
  const m = /text-align\s*:\s*(left|center|right)\b/i.exec(styleAttr);
  if (m) return m[1].toLowerCase() as 'left' | 'center' | 'right';
  return null;
}

function convertTable(table: Element, ctx: ConvertContext): string {
  const trEls = directRowsOfTable(table);
  if (trEls.length === 0) return '';

  const rows: string[][] = [];
  const aligns: Array<'left' | 'center' | 'right' | null> = [];
  const prevInCell = ctx.inTableCell;
  ctx.inTableCell = true;

  try {
    for (const tr of trEls) {
      const cells: string[] = [];
      for (let i = 0; i < tr.children.length; i++) {
        const cell = tr.children[i];
        const tag = cell.tagName.toUpperCase();
        if (tag !== 'TH' && tag !== 'TD') continue;

        const rawText = convertChildren(cell, ctx)
          .replace(/\r\n?/g, '\n')
          .replace(/\n+/g, ' ')
          .replace(/\s{2,}/g, ' ')
          .trim()
          .replace(/\|/g, '\\|');

        const colspanRaw = Number.parseInt(cell.getAttribute('colspan') ?? '1', 10);
        const colspan = Number.isFinite(colspanRaw) && colspanRaw > 1 ? Math.min(colspanRaw, 20) : 1;
        const align = detectCellAlign(cell);

        const colIdx = cells.length;
        if (aligns[colIdx] === undefined && align) {
          aligns[colIdx] = align;
        }
        cells.push(rawText);
        for (let k = 1; k < colspan; k++) {
          cells.push('');
        }
      }
      if (cells.length > 0) {
        rows.push(cells);
      }
    }
  } finally {
    ctx.inTableCell = prevInCell;
  }

  if (rows.length === 0) return '';
  const colCount = Math.max(...rows.map(r => r.length));
  if (colCount === 0) return '';

  ctx.hasRichFormatting = true;

  const padRow = (row: string[]) => {
    const padded = [...row];
    while (padded.length < colCount) padded.push('');
    return `| ${padded.join(' | ')} |`;
  };

  const sepCells: string[] = [];
  for (let c = 0; c < colCount; c++) {
    const a = aligns[c];
    sepCells.push(a === 'center' ? ':---:' : a === 'right' ? '---:' : a === 'left' ? ':---' : '---');
  }

  const header = padRow(rows[0]);
  const separator = `| ${sepCells.join(' | ')} |`;
  const body = rows.slice(1).map(padRow);
  return [header, separator, ...body].join('\n');
}

function convertList(listEl: Element, ordered: boolean, ctx: ConvertContext): string {
  const startRaw = ordered ? Number.parseInt(listEl.getAttribute('start') ?? '1', 10) : 1;
  let counter = Number.isFinite(startRaw) ? startRaw : 1;
  const indent = '  '.repeat(ctx.listDepth);
  const lines: string[] = [];

  ctx.hasRichFormatting = true;
  ctx.listDepth += 1;

  try {
    for (let i = 0; i < listEl.children.length; i++) {
      const li = listEl.children[i];
      if (li.tagName.toUpperCase() !== 'LI') continue;

      const marker = ordered ? `${counter}. ` : '- ';
      counter += 1;

      let taskPrefix = '';
      const nestedBlocks: string[] = [];
      const inlineParts: string[] = [];

      for (let j = 0; j < li.childNodes.length; j++) {
        const child = li.childNodes[j];
        if (child.nodeType === Node.ELEMENT_NODE) {
          const el = child as Element;
          const tag = el.tagName.toUpperCase();
          if (tag === 'INPUT' && (el.getAttribute('type') ?? '').toLowerCase() === 'checkbox') {
            taskPrefix = el.hasAttribute('checked') ? '[x] ' : '[ ] ';
            continue;
          }
          if (tag === 'UL' || tag === 'OL') {
            const sub = convertList(el, tag === 'OL', ctx);
            if (sub) nestedBlocks.push(sub);
            continue;
          }
        }
        const piece = convertNode(child, ctx);
        if (piece) inlineParts.push(piece);
      }

      const itemText = inlineParts
        .join('')
        .replace(/^\n+|\n+$/g, '')
        .replace(/\n{2,}/g, '\n');

      const itemLines = itemText ? itemText.split('\n') : [''];
      const firstLine = `${indent}${marker}${taskPrefix}${itemLines[0].trimStart()}`.trimEnd();
      lines.push(firstLine);
      for (let k = 1; k < itemLines.length; k++) {
        const continuation = itemLines[k].trim();
        if (continuation) {
          lines.push(`${indent}  ${continuation}`);
        }
      }
      for (const nested of nestedBlocks) {
        lines.push(nested);
      }
    }
  } finally {
    ctx.listDepth -= 1;
  }

  return lines.join('\n');
}

function convertChildren(parent: Node, ctx: ConvertContext): string {
  let result = '';
  for (let i = 0; i < parent.childNodes.length; i++) {
    result += convertNode(parent.childNodes[i], ctx);
  }
  return result;
}

function convertNode(node: Node, ctx: ConvertContext): string {
  if (node.nodeType === Node.TEXT_NODE) {
    const raw = node.textContent ?? '';
    return collapseInlineSpaces(raw);
  }

  if (node.nodeType !== Node.ELEMENT_NODE) {
    return '';
  }

  const el = node as Element;
  const tag = el.tagName.toUpperCase();

  if (STRIP_TAGS.has(tag)) {
    return '';
  }

  if (tag === 'IMG') {
    const src = el.getAttribute('src') ?? '';
    if (src.trim().toLowerCase().startsWith('data:image/')) {
      if (ctx.imageFiles.length < MAX_RICH_PASTE_IMAGES) {
        const file = decodeDataImageToFile(src, ctx.imageFiles.length);
        if (file) {
          ctx.imageFiles.push(file);
        }
      }
      return '';
    }
    const alt = (el.getAttribute('alt') ?? '').trim();
    return alt ? `[${alt}]` : '';
  }

  if (tag === 'BR') {
    return ctx.inTableCell ? ' ' : '\n';
  }

  if (tag === 'HR') {
    ctx.hasRichFormatting = true;
    return '\n\n---\n\n';
  }

  if (/^H[1-6]$/.test(tag)) {
    const level = Number.parseInt(tag[1], 10);
    const content = convertChildren(el, ctx).replace(/\s+/g, ' ').trim();
    if (!content) return '';
    ctx.hasRichFormatting = true;
    return `\n\n${'#'.repeat(level)} ${content}\n\n`;
  }

  if (tag === 'PRE') {
    const codeEl = el.querySelector('code');
    const lang = extractCodeLanguage(el, codeEl);
    const rawCode = (codeEl ?? el).textContent ?? '';
    if (!rawCode.trim()) return '';
    ctx.hasRichFormatting = true;
    return `\n\n${formatCodeFence(rawCode, lang)}\n\n`;
  }

  if (tag === 'CODE' || tag === 'KBD') {
    const text = (el.textContent ?? '').replace(/\r\n?/g, '\n');
    if (!text) return '';
    ctx.hasRichFormatting = true;
    return formatInlineCode(text);
  }

  if (tag === 'STRONG' || tag === 'B') {
    const inner = convertChildren(el, ctx);
    if (!inner.trim()) return inner;
    ctx.hasRichFormatting = true;
    return wrapInline(inner, '**');
  }

  if (tag === 'EM' || tag === 'I') {
    const inner = convertChildren(el, ctx);
    if (!inner.trim()) return inner;
    ctx.hasRichFormatting = true;
    return wrapInline(inner, '*');
  }

  if (tag === 'DEL' || tag === 'S' || tag === 'STRIKE') {
    const inner = convertChildren(el, ctx);
    if (!inner.trim()) return inner;
    ctx.hasRichFormatting = true;
    return wrapInline(inner, '~~');
  }

  if (tag === 'A') {
    const inner = convertChildren(el, ctx).trim();
    const safeUrl = isSafeHttpUrl(el.getAttribute('href') ?? '');
    if (!safeUrl) return inner;
    ctx.hasRichFormatting = true;
    if (!inner || inner === safeUrl) return safeUrl;
    const escapedText = inner.replace(/\[/g, '\\[').replace(/\]/g, '\\]');
    const escapedUrl = safeUrl.replace(/\)/g, '%29');
    return `[${escapedText}](${escapedUrl})`;
  }

  if (tag === 'BLOCKQUOTE') {
    const inner = convertChildren(el, ctx).trim();
    if (!inner) return '';
    ctx.hasRichFormatting = true;
    const quoted = inner
      .split('\n')
      .map(line => (line.trim() ? `> ${line}` : '>'))
      .join('\n');
    return `\n\n${quoted}\n\n`;
  }

  if (tag === 'UL') {
    const listMd = convertList(el, false, ctx);
    return listMd ? `\n\n${listMd}\n\n` : '';
  }

  if (tag === 'OL') {
    const listMd = convertList(el, true, ctx);
    return listMd ? `\n\n${listMd}\n\n` : '';
  }

  if (tag === 'TABLE') {
    const tableMd = convertTable(el, ctx);
    return tableMd ? `\n\n${tableMd}\n\n` : '';
  }

  if (tag === 'P') {
    const inner = convertChildren(el, ctx).trim();
    if (!inner) return '';
    return ctx.inTableCell ? `${inner} ` : `\n\n${inner}\n\n`;
  }

  if (tag === 'DIV' || tag === 'SECTION' || tag === 'ARTICLE' || tag === 'MAIN' || tag === 'HEADER' || tag === 'FOOTER' || tag === 'FIGURE') {
    const inner = convertChildren(el, ctx);
    if (!inner.trim()) return '';
    return ctx.inTableCell ? `${inner.trim()} ` : `\n${inner.trim()}\n`;
  }

  if (tag === 'SPAN') {
    let inner = convertChildren(el, ctx);
    if (!inner.trim()) return inner;
    if (isBoldStyle(el)) {
      ctx.hasRichFormatting = true;
      inner = wrapInline(inner, '**');
    }
    if (isItalicStyle(el)) {
      ctx.hasRichFormatting = true;
      inner = wrapInline(inner, '*');
    }
    if (isStrikeStyle(el)) {
      ctx.hasRichFormatting = true;
      inner = wrapInline(inner, '~~');
    }
    return inner;
  }

  return convertChildren(el, ctx);
}

/**
 * Converts HTML string directly to GFM Markdown and extracts inline data-URI images.
 * Uses inert DOMParser (0 network fetches, 0 script execution).
 */
export function convertHtmlToRichPaste(html: string): RichPasteResult {
  const trimmed = html.trim();
  if (!trimmed || typeof DOMParser === 'undefined') {
    return { markdown: null, imageFiles: [] };
  }

  const doc = new DOMParser().parseFromString(trimmed, 'text/html');
  const body = doc.body;
  if (!body) {
    return { markdown: null, imageFiles: [] };
  }

  if (isPlainCodeEditorHtml(body)) {
    return { markdown: null, imageFiles: [] };
  }

  const ctx: ConvertContext = {
    listDepth: 0,
    inTableCell: false,
    hasRichFormatting: Boolean(body.querySelector(RICH_SEMANTIC_SELECTOR)),
    imageFiles: [],
  };

  const rawMd = convertChildren(body, ctx);
  const cleaned = rawMd
    .replace(/\r\n?/g, '\n')
    .replace(/[ \t]+\n/g, '\n')
    .replace(/\n{3,}/g, '\n\n')
    .trim();

  return {
    markdown: ctx.hasRichFormatting && cleaned.length > 0 ? cleaned : null,
    imageFiles: ctx.imageFiles,
  };
}

/**
 * Extracts GFM Markdown and inline data-URI image Files from a clipboard `DataTransfer`.
 * Returns `markdown: null` for plain text or code-editor pastes so the native plain-text
 * paste path runs unmodified.
 */
export function extractRichPaste(clipboardData: DataTransfer | null | undefined): RichPasteResult {
  if (!clipboardData) {
    return { markdown: null, imageFiles: [] };
  }

  const types = Array.from(clipboardData.types ?? []);
  const isVsCodePaste =
    types.includes('vscode-editor-data') ||
    types.includes('application/vscode-editor-data') ||
    Boolean(clipboardData.getData('vscode-editor-data'));
  if (isVsCodePaste) {
    return { markdown: null, imageFiles: [] };
  }

  const html = clipboardData.getData('text/html');
  if (!html || !html.trim()) {
    return { markdown: null, imageFiles: [] };
  }

  return convertHtmlToRichPaste(html);
}

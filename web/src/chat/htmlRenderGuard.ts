/**
 * Static pre-flight guard for sandboxed HTML visual outputs (F1).
 *
 * The Lab shows agent-produced self-contained HTML (charts, trees, dashboards, result pages)
 * inside an opaque-origin iframe. The document comes from a dedicated sandbox route that carries
 * its own CSP; the app page keeps `script-src 'self'; style-src 'self'` and zero inline styles.
 *
 * This module runs before publishing, so the agent and the reader learn that a page would render
 * blank, grow the frame without bound, or try to reach out of its sandbox. It is a usability
 * check, not the security boundary: the boundary is the sandbox route's CSP plus
 * `sandbox` without `allow-same-origin` (see docs/research/HTML_SANDBOX_CSP_SPIKE_2026-11-26.md).
 *
 * Everything here is pure and DOM-free so it can run in the composer, in a test and (later) on the
 * server before a snapshot is frozen.
 */

/** Default publish ceiling. Larger pages are rejected before any other scan runs. */
export const DEFAULT_MAX_HTML_BYTES = 512 * 1024;

/** Height floor of the inline frame, in CSS pixels. */
export const MIN_FRAME_HEIGHT_PX = 80;

/** Height ceiling of the inline frame, in CSS pixels. Also the backstop for runtime-injected `vh`. */
export const MAX_FRAME_HEIGHT_PX = 2000;

/**
 * Discrete frame heights. Each entry is one `[data-height-step='<n>'] { height: <n>px }` rule in
 * the frame stylesheet, so a measured content height never needs an inline `style` attribute.
 * Dense at reading sizes, coarser for tall dashboards.
 */
export const HTML_FRAME_HEIGHT_STEPS: readonly number[] = [
  80, 120, 160, 200, 240, 280, 320, 360, 400, 440, 480, 520, 560, 600, 640, 680, 720, 760, 800,
  860, 920, 980, 1040, 1100, 1160, 1220, 1280, 1360, 1440, 1520, 1600, 1700, 1800, 1900, 2000,
];

/** Stable machine codes so the UI and the agent can act on a finding without parsing prose. */
export type HtmlGuardCode =
  | 'size-limit'
  | 'not-a-document'
  | 'viewport-height-unit'
  | 'full-height-root'
  | 'parent-access'
  | 'cookie-access'
  | 'storage-access'
  | 'base-element'
  | 'meta-refresh'
  | 'external-resource';

export type HtmlGuardSeverity = 'error' | 'warning';

export interface HtmlGuardFinding {
  readonly code: HtmlGuardCode;
  readonly severity: HtmlGuardSeverity;
  /** One sentence a reader can act on, in the voice of the workbench. */
  readonly message: string;
  /** The offending source text, whitespace-collapsed and short, for a UI hint. */
  readonly evidence?: string;
}

export interface HtmlGuardReport {
  /** False when at least one `error` finding is present; warnings do not block publishing. */
  readonly ok: boolean;
  readonly byteLength: number;
  readonly findings: readonly HtmlGuardFinding[];
}

export interface SandboxedHtmlOptions {
  /** Publish ceiling in UTF-8 bytes. Defaults to {@link DEFAULT_MAX_HTML_BYTES}. */
  readonly maxBytes?: number;
  /** Require the page to start with `<!doctype html>` or `<html>`. Defaults to `true`. */
  readonly requireDocumentStart?: boolean;
}

/** A sanitized frame height: `step` is the quantized pixel value, `token` is the attribute value. */
export interface HtmlFrameHeight {
  readonly step: number;
  readonly px: number;
  readonly token: string;
}

/**
 * Scan stylesheets and `style` attributes only, skipping comments whole. Unclosed comments, tags
 * and quotes are consumed through EOF so the alternatives stay linear on hostile input.
 *
 * Adapted from T3 Code (`repo/t3code/apps/server/src/htmlRender/HtmlRender.ts`), where the same
 * shape guards its viewport-height rejection.
 */
const CSS_SOURCE =
  /<!--[\s\S]*?(?:-->|$)|<style\b[^>]*(?:>|$)([\s\S]*?)(?:<\/style\s*>|$)|\sstyle\s*=\s*(?:"([^"]*)(?:"|$)|'([^']*)(?:'|$)|([^\s>]+))/gi;

/** CSS comments are inert: blank them before any layout test, so a comment mentioning `100vh` is never CSS. */
const CSS_COMMENT = /\/\*[\s\S]*?(?:\*\/|$)/g;

/**
 * Any viewport-relative height: `100vh`, `80dvh`, `100svh`, `42lvh`. The lookbehind skips base64
 * runs, such as an inlined font or image that happens to contain `1vh`.
 */
const VIEWPORT_HEIGHT_UNIT = /(?<![\w.+/])(?:\d+(?:\.\d+)?|\.\d+)[sld]?vh(?![\w-])/i;

/** A plain style rule; nested at-rules are reached because the scan restarts after each `{`. */
const STYLE_RULE = /([^{}]+)\{([^{}]*)\}/g;

/** `height: 100%` on the element the rule actually targets. */
const FULL_HEIGHT_DECLARATION = /^(?:min-)?height\s*:\s*100%\s*(?:!\s*important)?$/i;

/** `<html style="...">` / `<body style="...">`, which the stylesheet scan cannot attribute. */
const ROOT_TAG_STYLE =
  /<(html|body)\b[^>]*?\bstyle\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/gi;

/** `<meta ...>` tags, tested individually so attribute order does not matter. */
const META_TAG = /<meta\b[^>]*>/gi;

const HTML_COMMENT = /<!--[\s\S]*?(?:-->|$)/g;

const DOCUMENT_START = /^\uFEFF?\s*(?:<!doctype\s+html|<html[\s>])/i;

/** `<script ...>` open tag (quotes respected), its body, and the close tag or EOF. */
const SCRIPT_BLOCK = /<script\b((?:[^>"']|"[^"]*"|'[^']*')*)>([\s\S]*?)(<\/script\s*>|$)/gi;

/** Any element open tag; a quoted attribute may contain `>` without ending the tag. */
const TAG = /<[a-z][a-z0-9-]*(?:[^>"']|"[^"]*"|'[^']*')*>/gi;

/** One attribute of an open tag. Quoted values stay whole, so their text is never read as markup. */
const ATTRIBUTE = /\s+([^\s"'>/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?/g;

/**
 * Media types a browser executes. An explicit other `type` turns a `<script>` into a data block,
 * so its text never reaches `window.parent`, cookies or storage.
 */
const EXECUTABLE_SCRIPT_TYPES: ReadonlySet<string> = new Set([
  '',
  'module',
  'text/javascript',
  'application/javascript',
  'text/ecmascript',
  'application/ecmascript',
  'text/jsx',
  'text/babel',
]);

type SourceRange = readonly [start: number, end: number];

interface ForbiddenPattern {
  readonly code: HtmlGuardCode;
  readonly severity: HtmlGuardSeverity;
  readonly pattern: RegExp;
  /** `executable` checks only script bodies and inline handlers; `document` covers the whole page. */
  readonly scope: 'document' | 'executable';
  readonly message: string;
}

/**
 * Escape and credential patterns. Each one either cannot work in an opaque origin (so the page
 * fails silently) or attempts to leave the sandbox; both are worth stopping before publishing.
 * Access checks are scoped to code that actually runs, so documentation and `<code>` samples that
 * merely name `window.parent` or `localStorage` stay publishable.
 */
const FORBIDDEN_PATTERNS: readonly ForbiddenPattern[] = [
  {
    code: 'parent-access',
    severity: 'error',
    pattern:
      /\b(?:window|globalThis|self)\s*(?:\??\.\s*(?:parent|top)\b|(?:\?\.)?\[\s*["'](?:parent|top)["']\s*\])|(?<![.$])\b(?:parent|top)\s*(?:\??\.\s*(?:document|location|frames|postMessage)\b|(?:\?\.)?\[\s*["'](?:document|location|frames|postMessage)["']\s*\])/i,
    scope: 'executable',
    message:
      '页面读取了 window.parent / window.top 或直接调用 parent/top.postMessage。沙箱文档是不透明来源，读父页面会抛 SecurityError；请让页面自己承载交互，不要访问宿主。',
  },
  {
    code: 'cookie-access',
    severity: 'error',
    pattern: /\bdocument\s*(?:\.\s*cookie\b|\[\s*["']cookie["']\s*\])/i,
    scope: 'executable',
    message:
      '页面读取了 document.cookie。沙箱文档没有本站 Cookie，读到的是空值；工作台不会把会话凭据交给产物页面。',
  },
  {
    code: 'storage-access',
    severity: 'error',
    pattern: /\b(?:localStorage|sessionStorage|indexedDB)\b/,
    scope: 'executable',
    message:
      '页面使用了 localStorage / sessionStorage / indexedDB。不透明来源下访问会抛 SecurityError，图表通常在初始化阶段就中断；请把状态放在内存里。',
  },
  {
    code: 'base-element',
    severity: 'error',
    pattern: /<base\b/i,
    scope: 'document',
    message:
      '<base> 会重写页面里所有相对地址，沙箱内没有需要它的场景；请删除，或写成完整路径。',
  },
  {
    code: 'external-resource',
    severity: 'warning',
    pattern: /(?:\b(?:src|href)\s*=\s*["']?(?:https?:)?\/\/|url\(\s*["']?(?:https?:)?\/\/)/i,
    scope: 'document',
    message:
      '页面引用了外部网址。沙箱文档的 CSP 禁止一切网络请求（connect-src / img-src / font-src 均不含远程来源），该资源不会加载；请把脚本、字体和图片内联进页面。',
  },
];

/** UTF-8 byte length without relying on `TextEncoder`, so the guard is identical everywhere. */
export function utf8ByteLength(text: string): number {
  let bytes = 0;
  for (let index = 0; index < text.length; index += 1) {
    const code = text.charCodeAt(index);
    if (code < 0x80) bytes += 1;
    else if (code < 0x800) bytes += 2;
    else if (code >= 0xd800 && code <= 0xdbff) {
      // A surrogate pair is one four-byte code point. A lone high surrogate becomes U+FFFD (three
      // bytes) and must not swallow the character after it.
      const next = index + 1 < text.length ? text.charCodeAt(index + 1) : 0;
      if (next >= 0xdc00 && next <= 0xdfff) {
        bytes += 4;
        index += 1;
      } else bytes += 3;
    } else bytes += 3;
  }
  return bytes;
}

function snippet(text: string, start: number, length = 64): string {
  return text
    .slice(start, start + length)
    .replace(/\s+/gu, ' ')
    .trim();
}

function* styleSources(html: string): Generator<string> {
  for (const match of html.matchAll(CSS_SOURCE)) {
    const css = match[1] ?? match[2] ?? match[3] ?? match[4] ?? '';
    if (css.length > 0) yield css;
  }
}

function stripCssComments(css: string): string {
  return css.replace(CSS_COMMENT, ' ');
}

/** Attribute value by name inside an open tag; `null` when the attribute is absent. */
function readAttribute(tagAttributes: string, name: string): string | null {
  for (const match of tagAttributes.matchAll(ATTRIBUTE)) {
    if ((match[1] ?? '').toLowerCase() !== name) continue;
    return match[2] ?? match[3] ?? match[4] ?? '';
  }
  return null;
}

/** Script bodies and inline `on…` handler values: the only places code runs in the document. */
function executableRanges(html: string): SourceRange[] {
  const ranges: SourceRange[] = [];

  for (const match of html.matchAll(SCRIPT_BLOCK)) {
    const type = readAttribute(match[1] ?? '', 'type');
    if (type !== null && !EXECUTABLE_SCRIPT_TYPES.has(type.trim().toLowerCase())) continue;
    const body = match[2] ?? '';
    if (body.length === 0) continue;
    const start = (match.index ?? 0) + match[0].length - body.length - (match[3]?.length ?? 0);
    ranges.push([start, start + body.length]);
  }

  for (const tag of html.matchAll(TAG)) {
    const tagStart = tag.index ?? 0;
    for (const attribute of tag[0].matchAll(ATTRIBUTE)) {
      if (!/^on[a-z]+$/i.test(attribute[1] ?? '')) continue;
      const quoted = attribute[2] !== undefined || attribute[3] !== undefined;
      const value = attribute[2] ?? attribute[3] ?? attribute[4] ?? '';
      if (value.length === 0) continue;
      // A quoted value keeps its closing quote in the match, so step back over it.
      const valueStart =
        tagStart + (attribute.index ?? 0) + attribute[0].length - value.length - (quoted ? 1 : 0);
      ranges.push([valueStart, valueStart + value.length]);
    }
  }

  return ranges;
}

/** `ranges` minus everything covered by `cuts`, so inert comment text never reaches a scan. */
function subtractRanges(
  ranges: readonly SourceRange[],
  cuts: readonly SourceRange[],
): SourceRange[] {
  const orderedCuts = [...cuts].sort((left, right) => left[0] - right[0]);
  const output: SourceRange[] = [];
  for (const [start, end] of ranges) {
    let cursor = start;
    for (const [cutStart, cutEnd] of orderedCuts) {
      if (cutEnd <= cursor) continue;
      if (cutStart >= end) break;
      if (cutStart > cursor) output.push([cursor, Math.min(cutStart, end)]);
      cursor = Math.max(cursor, Math.min(cutEnd, end));
      if (cursor >= end) break;
    }
    if (cursor < end) output.push([cursor, end]);
  }
  return output;
}

/**
 * Keep `ranges` and blank everything else with spaces, so a finding index still addresses the
 * original document and prose can never complete a pattern that only code should trigger.
 */
function maskOutside(html: string, ranges: readonly SourceRange[]): string {
  const ordered = [...ranges].sort((left, right) => left[0] - right[0]);
  const pieces: string[] = [];
  let cursor = 0;
  for (const [start, end] of ordered) {
    if (end <= cursor) continue;
    const from = Math.max(start, cursor);
    if (from > cursor) pieces.push(' '.repeat(from - cursor));
    pieces.push(html.slice(from, end));
    cursor = end;
  }
  if (cursor < html.length) pieces.push(' '.repeat(html.length - cursor));
  return pieces.join('');
}

/** True when the rightmost compound of any selector in the list is `html`, `body` or `:root`. */
function selectorTargetsRoot(selectorList: string): boolean {
  return selectorList.split(',').some((part) => {
    const compounds = part.trim().split(/[\s>+~]+/u);
    const subject = (compounds[compounds.length - 1] ?? '').toLowerCase();
    if (subject.startsWith(':root')) return true;
    // Only the type selector counts: `body.page` is the body box, `.body` is some other element.
    const bare = subject.replace(/\[[^\]]*\]/gu, '');
    const type = /^[a-z][a-z0-9-]*/u.exec(bare)?.[0] ?? '';
    return type === 'html' || type === 'body';
  });
}

function declaresFullHeight(declarations: string): boolean {
  return declarations.split(';').some((declaration) => {
    const trimmed = declaration.replace(/\/\*[\s\S]*?\*\//gu, '').trim();
    return trimmed.length > 0 && FULL_HEIGHT_DECLARATION.test(trimmed);
  });
}

/**
 * Reject the layout loop: the frame grows to the page, so a page that sizes itself to the frame
 * (`vh` units, or `height: 100%` on the root box) grows the frame again on every measurement.
 * Returns one finding per distinct problem.
 */
function layoutLoopFindings(html: string): HtmlGuardFinding[] {
  const findings: HtmlGuardFinding[] = [];
  const sheets = [...styleSources(html)].map(stripCssComments);

  const viewportUnits = new Set<string>();
  for (const css of sheets) {
    const match = VIEWPORT_HEIGHT_UNIT.exec(css);
    if (match !== null) viewportUnits.add(match[0]);
  }
  if (viewportUnits.size > 0) {
    findings.push({
      code: 'viewport-height-unit',
      severity: 'error',
      message: `页面用视口高度（${[...viewportUnits].join('、')}）定高。内联框跟着内容长高，这样会反复触发重新量高；请让内容自己决定高度，或用固定像素高度。`,
      evidence: [...viewportUnits].join(', '),
    });
  }

  const rootHeight = new Set<string>();
  for (const css of sheets) {
    for (const rule of css.matchAll(STYLE_RULE)) {
      const selector = rule[1] ?? '';
      const declarations = rule[2] ?? '';
      if (selectorTargetsRoot(selector) && declaresFullHeight(declarations)) {
        rootHeight.add(snippet(selector, 0, 48));
      }
    }
  }
  for (const match of html.matchAll(ROOT_TAG_STYLE)) {
    const declarations = match[2] ?? match[3] ?? match[4] ?? '';
    if (declaresFullHeight(declarations)) rootHeight.add(`<${match[1]?.toLowerCase()} style>`);
  }
  if (rootHeight.size > 0) {
    findings.push({
      code: 'full-height-root',
      severity: 'error',
      message: `html / body / :root 上写了 height: 100%（${[...rootHeight].join('、')}）。根盒子跟着框高，框又跟着内容长高；请删掉这条规则，让内容撑开页面。`,
      evidence: [...rootHeight].join(', '),
    });
  }

  return findings;
}

function escapeFindings(html: string): HtmlGuardFinding[] {
  // Comments are inert; scanning them would only produce noise about prose.
  const documentText = html.replace(HTML_COMMENT, ' ');
  // Escape checks only see code the browser executes: script bodies and inline handler values,
  // including a script or handler that a surrounding HTML comment already disabled.
  const commentRanges: SourceRange[] = [...html.matchAll(HTML_COMMENT)].map((match) => {
    const start = match.index ?? 0;
    return [start, start + match[0].length];
  });
  const executableText = maskOutside(
    html,
    subtractRanges(executableRanges(html), commentRanges),
  );
  const findings: HtmlGuardFinding[] = [];

  for (const { code, severity, scope, pattern, message } of FORBIDDEN_PATTERNS) {
    const text = scope === 'executable' ? executableText : documentText;
    const match = pattern.exec(text);
    if (match === null) continue;
    findings.push({
      code,
      severity,
      message,
      evidence: snippet(text, match.index),
    });
  }

  for (const meta of documentText.matchAll(META_TAG)) {
    if (!/http-equiv\s*=\s*["']?refresh/i.test(meta[0])) continue;
    findings.push({
      code: 'meta-refresh',
      severity: 'error',
      message:
        '页面用 <meta http-equiv="refresh"> 自动跳转。产物页面停留在原文档里，跳转会把它悄悄换成另一个页面；请在页内做导航。',
      evidence: snippet(documentText, meta.index ?? 0),
    });
    break;
  }

  return findings;
}

/**
 * Pre-flight check for a self-contained HTML page destined for the sandboxed frame.
 *
 * The byte limit is checked first and short-circuits: an oversized page is never scanned, so a
 * hostile multi-megabyte payload costs one length check.
 */
export function validateSandboxedHtml(
  html: string,
  options: SandboxedHtmlOptions = {},
): HtmlGuardReport {
  const maxBytes = normalizeMaxBytes(options.maxBytes);
  const byteLength = utf8ByteLength(html);
  if (byteLength > maxBytes) {
    return {
      ok: false,
      byteLength,
      findings: [
        {
          code: 'size-limit',
          severity: 'error',
          message: `页面 ${formatKiB(byteLength)}，超过 ${formatKiB(maxBytes)} 上限。请压缩内联资源；把图片换成更小的尺寸或矢量图。`,
        },
      ],
    };
  }

  const findings: HtmlGuardFinding[] = [];
  if (options.requireDocumentStart !== false && !DOCUMENT_START.test(html)) {
    findings.push({
      code: 'not-a-document',
      severity: 'error',
      message:
        '内容不像一个 HTML 文档：它需要以 <!doctype html> 或 <html> 开头。工作台只把 HTML 文档当作页面提供，其他内容按文件读取。',
      evidence: snippet(html, 0, 48),
    });
  }

  findings.push(...layoutLoopFindings(html), ...escapeFindings(html));

  return {
    ok: findings.every((finding) => finding.severity !== 'error'),
    byteLength,
    findings,
  };
}

/** A frame may only shrink this far, relative to its current step, before re-snapping. */
const SHRINK_RATIO = 0.75;

/**
 * Quantize a measured content height into a discrete frame step, so the frame is sized by
 * `data-height-step` and the app keeps zero inline `style` attributes.
 *
 * Growth is immediate — the frame never clips content. Shrinking waits until the page is at most
 * three quarters of the current step, so a scrollbar appearing or a font settling does not make
 * the frame flicker on every measurement. Pass the step currently in use to get that hysteresis;
 * omit it to snap a fresh frame.
 */
export function snapHtmlFrameHeight(measuredPx: number, currentStepPx?: number): HtmlFrameHeight {
  const measured = clampHeight(measuredPx);
  const current = normalizeCurrentStep(currentStepPx);
  let step: number;
  if (current === undefined || measured > current) step = ceilingStep(measured);
  else if (measured <= current * SHRINK_RATIO) step = ceilingStep(measured);
  else step = current;
  return { step, px: step, token: String(step) };
}

function clampHeight(value: number): number {
  if (!Number.isFinite(value)) return MIN_FRAME_HEIGHT_PX;
  return Math.min(MAX_FRAME_HEIGHT_PX, Math.max(MIN_FRAME_HEIGHT_PX, Math.round(value)));
}

/** Ignore a step that is not one of ours: it could not be rendered by the stylesheet anyway. */
function normalizeCurrentStep(value: number | undefined): number | undefined {
  if (value === undefined || !Number.isFinite(value)) return undefined;
  const rounded = Math.round(value);
  return HTML_FRAME_HEIGHT_STEPS.includes(rounded) ? rounded : undefined;
}

function ceilingStep(value: number): number {
  return HTML_FRAME_HEIGHT_STEPS.find((step) => step >= value) ?? MAX_FRAME_HEIGHT_PX;
}

function normalizeMaxBytes(value: number | undefined): number {
  if (value === undefined || !Number.isFinite(value) || value <= 0) return DEFAULT_MAX_HTML_BYTES;
  return Math.floor(value);
}

function formatKiB(bytes: number): string {
  const kib = bytes / 1024;
  const rounded = kib >= 100 ? Math.round(kib) : Math.round(kib * 10) / 10;
  return `${rounded} KiB`;
}

const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;
const TOKEN_FRAGMENT_RE = /(?:^#|&|;|\?)token=/i;

function hasTokenFragment(hash: string): boolean {
  if (!hash) return false;
  if (TOKEN_FRAGMENT_RE.test(hash)) return true;
  try {
    const params = new URLSearchParams(hash.slice(1));
    for (const key of params.keys()) {
      if (key.toLowerCase() === 'token') return true;
    }
  } catch {
    // Malformed fragment params fall back to the raw pattern check above.
  }
  try {
    const decoded = decodeURIComponent(hash);
    if (TOKEN_FRAGMENT_RE.test(decoded)) return true;
  } catch {
    // Malformed percent-encoding in hash; raw check already ran.
  }
  return false;
}

function normalizeHttpOrigin(origin: string): string | null {
  if (!origin || CONTROL_CHAR_RE.test(origin)) return null;
  try {
    const parsed = new URL(origin.trim());
    if ((parsed.protocol !== 'http:' && parsed.protocol !== 'https:') || parsed.origin === 'null') {
      return null;
    }
    return parsed.origin;
  } catch {
    return null;
  }
}

/**
 * Validate an external link destination before exposing it to navigation or `window.open`:
 * - Allows only `http:` and `https:` URLs
 * - Rejects embedded `username`/`password` credentials
 * - Rejects ASCII control characters before URL normalization strips them
 * - Rejects `#token=` / `&token=` fragments
 * - Optionally rejects specific origins (e.g. PrismLab's own `apiOrigin` and `window.location.origin`)
 */
export function sanitizeExternalHttpUrl(
  value: string | null | undefined,
  options?: { forbiddenOrigins?: readonly (string | null | undefined)[] },
): string | null {
  if (typeof value !== 'string') return null;
  if (CONTROL_CHAR_RE.test(value)) return null;
  const trimmed = value.trim();
  if (!trimmed) return null;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return null;
    if (!parsed.hostname) return null;
    if (parsed.username || parsed.password) return null;
    if (CONTROL_CHAR_RE.test(parsed.href)) return null;
    if (hasTokenFragment(parsed.hash)) return null;
    if (options?.forbiddenOrigins) {
      for (const rawOrigin of options.forbiddenOrigins) {
        if (!rawOrigin) continue;
        const forbidden = normalizeHttpOrigin(rawOrigin);
        if (forbidden !== null && parsed.origin === forbidden) return null;
      }
    }
    return parsed.href;
  } catch {
    return null;
  }
}

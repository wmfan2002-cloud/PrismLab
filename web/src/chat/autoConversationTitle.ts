/**
 * Conversation naming helpers.
 *
 * Every quick-new (and standalone scratch) conversation starts with a placeholder name (`新对话`), so
 * people running several conversations in parallel see a stack of identical sidebar rows. These pure
 * helpers derive a concise, human-readable title from the first user message. The rename itself stays
 * best-effort: it must never block, delay or fail the chat turn, and it must never overwrite a name
 * the user explicitly chose.
 */

/** Placeholder names a conversation keeps until the user (or this helper) gives it a real name. */
export const DEFAULT_CONVERSATION_TITLES: ReadonlySet<string> = new Set([
  '新对话',
  'New conversation',
  'New chat',
  '主要对话',
  'Primary conversation',
]);

/** Matches default placeholder titles including numbered variants such as `新对话 2` or `New chat 3`. */
const DEFAULT_CONVERSATION_TITLE_RE =
  /^(?:新对话|主要对话|(?:New conversation|New chat|Primary conversation))(?:\s+\d+)?$/iu;

/** True when `name` is one of the built-in placeholder conversation titles (optionally numbered). */
export function isDefaultConversationTitle(name: string | null | undefined): boolean {
  const trimmed = (name ?? '').trim();
  if (!trimmed) return false;
  return DEFAULT_CONVERSATION_TITLE_RE.test(trimmed);
}

/** Options controlling whether a default/primary or standalone scratch conversation may be auto-titled. */
export interface AutoTitleOptions {
  /** Allow auto-titling a primary/default conversation while its name is still a default placeholder. Defaults to `true`. */
  allowPrimary?: boolean;
  /** True when the conversation belongs to the built-in standalone (no-project / scratch) workspace. */
  isScratch?: boolean;
}

/** Default target length for derived titles — concise 18–26 char intent window. */
const DEFAULT_MAX_TITLE_CHARS = 24;

/** Markdown markers that carry no meaning in a one-line title (heading, quote, task box, list). */
const LINE_PREFIX = /^\s*(?:#{1,6}\s+|>\s*|[-*+]\s+\[[ xX]\]\s+|[-*+]\s+|\d+[.)]\s+)+/u;
/** Markdown thematic break / horizontal rule lines (`---`, `***`, `___`). */
const HORIZONTAL_RULE = /^\s*([-*_])(?:\s*\1){2,}\s*$/u;
/** Punctuation that reads as "unfinished" when it ends a title. */
const WEAK_TAIL = /[\s。？?！!，,、：:；;.…~～·—–-]+$/u;
/** Leading stray punctuation after stripping prefixes/fillers. */
const WEAK_HEAD = /^[\s，,、：:；;.…~～·—–-]+/u;
/** Sentence ends that let us keep only the first meaningful clause of a one-line prompt. */
const CLAUSE_END = /[。！？!?；;]|\.(?=\s|$)/u;
/** Leading @mentions, e.g. `@Codex`, `@张三`, optionally separated by spaces or separators. */
const LEADING_MENTIONS = /^(?:@[^\s@]+)(?:\s+@[^\s@]+)*[\s,，:：]*/u;

/** Chinese greeting openings — require a following separator so phrases like `你好世界` stay intact. */
const ZH_GREETING_PREFIX =
  /^(?:你好|您好|嗨|哈喽|早上好|下午好|晚上好)(?:啊|呀|呢|啦)?[\s,，!！。:：~～]+/u;
/** Chinese conversational filler openings stripped when real intent follows. */
const ZH_FILLER_PREFIX =
  /^(?:请问一下|请问|请帮我|请帮忙|请你帮我|请你|麻烦帮我|麻烦你帮我|麻烦你|麻烦一下|麻烦|劳驾|能不能帮我|能否帮我|可以帮我|可不可以帮我|能不能|能否|可不可以|我想让你帮我|我想让你|我想请教一下|我想请教|我想问一下|我想问|帮我一下|帮我看一下|帮我看下|帮我|帮忙)(?:一下|看下|看一下)?[\s,，:：]*/u;

/** English greeting openings, requiring whitespace or punctuation after the greeting. */
const EN_GREETING_PREFIX =
  /^(?:hi|hello|hey|good\s+(?:morning|afternoon|evening))(?:\s+there)?(?:\s*[,!.:;，！。：；-]+\s*|\s+)/iu;
/** English polite/request filler openings, requiring whitespace after the phrase. */
const EN_FILLER_PREFIX =
  /^(?:(?:could|can|would)\s+you\s+(?:please\s+)?(?:help\s+me\s+(?:to\s+)?)?|please\s+(?:help\s+me\s+(?:to\s+)?)?|help\s+me\s+(?:to\s+)?|i\s+need\s+(?:you\s+to\s+|help\s+(?:with\s+|to\s+)?))/iu;

/**
 * True when the conversation still carries a placeholder name and is eligible for auto-titling.
 *
 * - Both default/primary conversations and newly created conversations (including numbered placeholders
 *   such as `新对话 2` or `New chat 3`) are eligible while their name matches `isDefaultConversationTitle`.
 * - Passing `{ allowPrimary: false }` opts a default/primary conversation out unless `{ isScratch: true }` is set.
 * - A custom name chosen by the user is never eligible, so auto-titling never overwrites it.
 */
export function shouldAutoTitleConversation(
  conversationName: string | null | undefined,
  isDefaultConversation = false,
  options?: AutoTitleOptions,
): boolean {
  const allowPrimary = options?.allowPrimary !== false || Boolean(options?.isScratch);
  if (isDefaultConversation && !allowPrimary) return false;
  return isDefaultConversationTitle(conversationName);
}

/** Drop markdown decoration that would look like noise inside a one-line title. */
function cleanLine(line: string): string {
  if (HORIZONTAL_RULE.test(line)) return '';
  return line
    .replace(/<!--[\s\S]*?-->/gu, ' ')
    .replace(/!\[([^\]]*)\]\([^)]*\)/gu, '$1')
    .replace(/\[([^\]]+)\]\([^)]*\)/gu, '$1')
    .replace(LINE_PREFIX, '')
    .replace(/~~([^~]+)~~/gu, '$1')
    .replace(/`([^`]+)`/gu, '$1')
    .replace(/[*`~]/gu, '')
    .replace(/(^|[\s(（[【])__+|__+($|[\s)）\]】.,!?;:。，！？；：])/gu, '$1$2')
    .replace(/\s+/gu, ' ')
    .trim();
}

/**
 * Strip leading @mentions when real content follows. If the line is nothing but mentions, keep the names
 * without the `@` markers so a short message still produces a stable title instead of being dropped.
 */
function stripLeadingMentions(line: string): string {
  const stripped = line.replace(LEADING_MENTIONS, '').trim();
  return stripped.length > 0 ? stripped : line.replace(/@/gu, '').trim();
}

/**
 * Strip conversational filler openings (`帮我`, `请帮我`, `能不能`, `请问`, `Hi,`, `Hello,`, etc.)
 * only when meaningful intent (>= 2 chars after trimming punctuation) remains.
 */
function stripFillerOpenings(line: string): string {
  let current = line.trim();
  let strippedEnglish = false;

  for (let pass = 0; pass < 3; pass += 1) {
    let next = current;
    if (ZH_GREETING_PREFIX.test(next)) {
      next = next.replace(ZH_GREETING_PREFIX, '');
    } else if (ZH_FILLER_PREFIX.test(next)) {
      next = next.replace(ZH_FILLER_PREFIX, '');
    } else if (EN_GREETING_PREFIX.test(next)) {
      next = next.replace(EN_GREETING_PREFIX, '');
      strippedEnglish = true;
    } else if (EN_FILLER_PREFIX.test(next)) {
      next = next.replace(EN_FILLER_PREFIX, '');
      strippedEnglish = true;
    } else {
      break;
    }

    const cleaned = next.replace(WEAK_HEAD, '').trim();
    const meaningful = cleaned.replace(WEAK_TAIL, '').trim();
    if (Array.from(meaningful).length < 2) {
      break;
    }
    current = cleaned;
  }

  // Capitalize the leading ASCII word after stripping an English filler ("Hi, refactor..." -> "Refactor..."),
  // while leaving code identifiers and file paths (`useEffect`, `api.ts`, `src/app`) untouched.
  if (strippedEnglish && /^[a-z](?:\s|[a-z]+(?:\s|$))/u.test(current)) {
    current = current[0].toUpperCase() + current.slice(1);
  }

  return current;
}

/** Cut to `maxChars` Unicode code points, dropping punctuation stranded by the cut and marking the ellipsis. */
function truncateTitle(title: string, maxChars: number): string {
  const limit = Math.max(1, Math.floor(maxChars));
  const codePoints = Array.from(title);
  if (codePoints.length <= limit) return title;
  let head = codePoints.slice(0, limit).join('');
  // Avoid ending a Latin title mid-word: cut at the last word boundary when that keeps most of the text.
  if (/[A-Za-z0-9]$/u.test(head) && /[A-Za-z0-9]/u.test(codePoints[limit] ?? '')) {
    const boundary = head.replace(/[A-Za-z0-9'’-]+$/u, '').trim();
    if (Array.from(boundary).length >= Math.max(1, Math.floor(limit / 2))) head = boundary;
  }
  head = head.replace(WEAK_TAIL, '').trim();
  return `${head}…`;
}

/**
 * Derive a short conversation title from the first user message.
 *
 * Fenced code blocks and horizontal rules are ignored, the first line with real content wins,
 * markdown syntax, leading `@mentions` and conversational fillers (`请帮我`, `帮我`, `能不能`, `请问`,
 * `Hi,`, `Hello,`, etc.) are stripped when real content remains, the first meaningful clause is kept,
 * trailing weak punctuation is trimmed and long titles are truncated by Unicode code points.
 * Returns `null` when nothing meaningful remains (empty, punctuation-only, attachment-only or bare code).
 */
export function deriveConversationTitle(
  message: string,
  maxChars = DEFAULT_MAX_TITLE_CHARS,
): string | null {
  if (!message) return null;
  // Fenced blocks are usually pasted payloads, not the intent of the turn.
  const body = message
    .replace(/```[\s\S]*?```/gu, '\n')
    .replace(/~~~[\s\S]*?~~~/gu, '\n');

  let candidate = '';
  for (const raw of body.split(/\r?\n/u)) {
    const line = stripLeadingMentions(cleanLine(raw));
    if (line.length > 0) {
      candidate = line;
      break;
    }
  }
  if (!candidate) return null;

  const withoutFiller = stripFillerOpenings(candidate);
  const clause = (withoutFiller.split(CLAUSE_END)[0] ?? '').trim();
  let title = (clause.length > 0 ? clause : withoutFiller)
    .replace(WEAK_HEAD, '')
    .replace(WEAK_TAIL, '')
    .trim();

  // If the first sentence is still longer than `maxChars`, prefer a natural comma clause when it
  // preserves a substantial complete intent rather than cutting mid-phrase.
  const limit = Math.max(1, Math.floor(maxChars));
  if (Array.from(title).length > limit) {
    const commaHead = (title.split(/[，,]/u)[0] ?? '').replace(WEAK_TAIL, '').trim();
    const commaLen = Array.from(commaHead).length;
    const minClauseLen = Math.min(10, Math.max(4, Math.floor(limit * 0.45)));
    if (commaLen >= minClauseLen && commaLen <= limit) {
      title = commaHead;
    }
  }

  if (Array.from(title).length < 2) return null;
  return truncateTitle(title, limit);
}

import type { ConversationSummary, ResolvedConversationRef } from './types';

/** Custom clipboard / drag-and-drop MIME for structured PrismLab conversation references. */
export const PRISMLAB_CONVERSATION_REF_MIME = 'application/x-prismlab-conversation-ref+json';

const BARE_ID_BODY = '(?:pl-c-[a-z0-9]{12}|conversation-[0-9a-f]{32})';

/**
 * Word/delimiter-bounded pattern recognizing PrismLab short IDs (`pl-c-<12 alnum>`),
 * legacy IDs (`conversation-<32 hex>`), and `prismlab://conversation/<id>` URIs
 * while avoiding matches inside longer identifiers or file paths.
 */
export const CONVERSATION_ID_PATTERN = new RegExp(
  `(?<![A-Za-z0-9_./\\\\-])(?:(?<![A-Za-z0-9]:)prismlab:\\/\\/conversation\\/(${BARE_ID_BODY})|(${BARE_ID_BODY}))(?![A-Za-z0-9_-]|\\/[A-Za-z0-9_-]|\\.[A-Za-z0-9_-])`,
  'gi',
);

const EXACT_BARE_ID_PATTERN = new RegExp(`^${BARE_ID_BODY}$`, 'i');
const EXACT_URI_PATTERN = new RegExp(`^prismlab:\\/\\/conversation\\/(${BARE_ID_BODY})$`, 'i');
const EXTERNAL_URL_PATTERN = /\b(?:https?|ftp|file|ssh|ws|wss):\/\/[^\s<>()"'\]）】》」』]+/gi;

export type ConversationRefCandidate = {
  conversationId: string;
  projectId?: string;
  projectName?: string;
  name?: string;
  status?: string;
  coordinatorRuntime?: string | null;
  coordinatorLabel?: string | null;
  updatedAtMs?: number | null;
};

export type ConversationIdTextSegment =
  | { kind: 'text'; value: string }
  | { kind: 'conversation_id'; id: string; raw: string };

type MatchSpan = {
  start: number;
  end: number;
  id: string;
  raw: string;
};

/** Returns true when `value` is a standalone valid PrismLab conversation ID (`pl-c-...` or `conversation-...`). */
export function isValidConversationId(value: string): boolean {
  return EXACT_BARE_ID_PATTERN.test(value.trim());
}

/** Parses a `prismlab://conversation/<id>` URI and returns the canonical lowercase ID, or `null`. */
export function parseConversationUri(href: string): string | null {
  const match = EXACT_URI_PATTERN.exec(href.trim());
  return match ? match[1].toLowerCase() : null;
}

/** Normalizes a standalone conversation ID or `prismlab://conversation/<id>` URI to canonical lowercase ID. */
export function normalizeConversationId(value: string): string | null {
  const trimmed = value.trim();
  if (!trimmed) return null;
  const fromUri = parseConversationUri(trimmed);
  if (fromUri) return fromUri;
  if (EXACT_BARE_ID_PATTERN.test(trimmed)) return trimmed.toLowerCase();
  return null;
}

/** Compact monospace badge label for a PrismLab conversation ID (full ID stays in tooltips). */
export function formatShortConversationId(conversationId: string): string {
  const normalized = conversationId.trim().toLowerCase();
  if (normalized.startsWith('pl-c-') && normalized.length > 9) {
    return `${normalized.slice(0, 9)}…`;
  }
  if (normalized.startsWith('conversation-') && normalized.length > 17) {
    return `conv-${normalized.slice(13, 19)}…`;
  }
  return normalized.length > 18 ? `${normalized.slice(0, 14)}…` : normalized;
}

/** Converts an API `ResolvedConversationRef` (when found) into a `ConversationRefCandidate`. */
export function conversationRefFromResolved(
  resolved: ResolvedConversationRef | null | undefined,
): ConversationRefCandidate | null {
  if (!resolved?.found) return null;
  const id = normalizeConversationId(resolved.conversation_id) ?? resolved.conversation_id.trim().toLowerCase();
  if (!id) return null;
  return {
    conversationId: id,
    ...(resolved.project_id ? { projectId: resolved.project_id } : {}),
    ...(resolved.project_name ? { projectName: resolved.project_name } : {}),
    ...(resolved.name ? { name: resolved.name } : {}),
    ...(resolved.status ? { status: resolved.status } : {}),
    ...(resolved.coordinator_runtime !== undefined ? { coordinatorRuntime: resolved.coordinator_runtime } : {}),
    ...(resolved.coordinator_label !== undefined ? { coordinatorLabel: resolved.coordinator_label } : {}),
    ...(resolved.updated_at_ms !== undefined ? { updatedAtMs: resolved.updated_at_ms } : {}),
  };
}

/** Converts a local `ConversationSummary` into a `ConversationRefCandidate`. */
export function conversationRefFromSummary(
  summary: ConversationSummary,
  projectName?: string,
): ConversationRefCandidate {
  const id = normalizeConversationId(summary.conversation_id) ?? summary.conversation_id.trim().toLowerCase();
  return {
    conversationId: id,
    projectId: summary.project_id,
    ...(projectName ? { projectName } : {}),
    name: summary.name,
    status: summary.status,
    coordinatorRuntime: summary.coordinator_runtime ?? null,
    coordinatorLabel: summary.coordinator_label ?? null,
    updatedAtMs: summary.updated_at_ms ?? null,
  };
}

function maskFencedCodeBlocks(text: string): string {
  if (!text.includes('```') && !text.includes('~~~')) return text;
  const lines = text.split('\n');
  let fenceChar: '`' | '~' | null = null;
  let fenceLen = 0;
  const masked = lines.map(line => {
    const clean = line.endsWith('\r') ? line.slice(0, -1) : line;
    const trimmed = clean.replace(/^[ \t]{0,3}/, '');
    if (fenceChar === null) {
      const open = /^(`{3,}|~{3,})/.exec(trimmed);
      if (open) {
        const marker = open[1];
        // CommonMark: backtick info strings cannot contain backticks.
        if (marker[0] === '~' || !trimmed.slice(marker.length).includes('`')) {
          fenceChar = marker[0] as '`' | '~';
          fenceLen = marker.length;
          return ' '.repeat(line.length);
        }
      }
      return line;
    }
    const closePattern = fenceChar === '`'
      ? new RegExp(`^\`{${fenceLen},}[ \\t]*$`)
      : new RegExp(`^~{${fenceLen},}[ \\t]*$`);
    if (closePattern.test(trimmed)) {
      fenceChar = null;
      fenceLen = 0;
    }
    return ' '.repeat(line.length);
  });
  return masked.join('\n');
}

function findExternalUrlRanges(text: string): Array<[number, number]> {
  if (!text.includes('://')) return [];
  const ranges: Array<[number, number]> = [];
  const pattern = new RegExp(EXTERNAL_URL_PATTERN.source, EXTERNAL_URL_PATTERN.flags);
  for (const match of text.matchAll(pattern)) {
    const start = match.index ?? 0;
    ranges.push([start, start + match[0].length]);
  }
  return ranges;
}

function scanConversationIdMatches(text: string, skipCodeBlocks = false): MatchSpan[] {
  if (!text) return [];
  const lower = text.toLowerCase();
  if (!lower.includes('pl-c-') && !lower.includes('conversation-')) return [];

  const source = skipCodeBlocks ? maskFencedCodeBlocks(text) : text;
  const externalUrls = findExternalUrlRanges(source);
  const pattern = new RegExp(CONVERSATION_ID_PATTERN.source, CONVERSATION_ID_PATTERN.flags);
  const spans: MatchSpan[] = [];

  for (const match of source.matchAll(pattern)) {
    const raw = match[0];
    const start = match.index ?? 0;
    const end = start + raw.length;
    if (externalUrls.some(([uStart, uEnd]) => start >= uStart && end <= uEnd)) {
      continue;
    }
    const id = (match[1] ?? match[2] ?? '').toLowerCase();
    if (!id) continue;
    spans.push({ start, end, id, raw: text.slice(start, end) });
  }
  return spans;
}

/**
 * Extracts unique recognized PrismLab conversation IDs in order of appearance.
 * By default scans the entire text (suitable for composer drafts and user messages);
 * pass `{ skipCodeBlocks: true }` to ignore fenced code blocks in assistant markdown.
 */
export function extractConversationIds(
  text: string,
  options?: { skipCodeBlocks?: boolean },
): string[] {
  const spans = scanConversationIdMatches(text, options?.skipCodeBlocks ?? false);
  const seen = new Set<string>();
  const ordered: string[] = [];
  for (const span of spans) {
    if (!seen.has(span.id)) {
      seen.add(span.id);
      ordered.push(span.id);
    }
  }
  return ordered;
}

/** Splits plain text into alternating text and recognized conversation ID segments. */
export function splitTextWithConversationIds(text: string): ConversationIdTextSegment[] {
  if (!text) return [];
  const spans = scanConversationIdMatches(text, false);
  if (!spans.length) return [{ kind: 'text', value: text }];

  const segments: ConversationIdTextSegment[] = [];
  let cursor = 0;
  for (const span of spans) {
    if (span.start > cursor) {
      segments.push({ kind: 'text', value: text.slice(cursor, span.start) });
    }
    segments.push({ kind: 'conversation_id', id: span.id, raw: span.raw });
    cursor = span.end;
  }
  if (cursor < text.length) {
    segments.push({ kind: 'text', value: text.slice(cursor) });
  }
  return segments;
}

/** Removes every occurrence of `conversationId` (bare ID or `prismlab://conversation/<id>`) from draft text cleanly. */
export function removeConversationIdFromText(text: string, conversationId: string): string {
  const target = normalizeConversationId(conversationId) ?? conversationId.trim().toLowerCase();
  if (!target || !text) return text;
  const segments = splitTextWithConversationIds(text);
  let out = '';
  let removedAny = false;
  for (const seg of segments) {
    if (seg.kind === 'conversation_id' && seg.id === target) {
      removedAny = true;
      continue;
    }
    const piece = seg.kind === 'text' ? seg.value : seg.raw;
    if (removedAny && out.endsWith(' ') && piece.startsWith(' ')) {
      out += piece.slice(1);
    } else {
      out += piece;
    }
    removedAny = false;
  }
  return out.replace(/[ \t]+(\r?\n)/g, '$1').replace(/^[ \t]+|[ \t]+$/g, '');
}

/** Serializes a `ConversationRefCandidate` for `PRISMLAB_CONVERSATION_REF_MIME` clipboard/drop transfer. */
export function serializeConversationClipboardRef(ref: ConversationRefCandidate): string {
  const normalizedId = normalizeConversationId(ref.conversationId) ?? ref.conversationId.trim().toLowerCase();
  const payload: ConversationRefCandidate = {
    conversationId: normalizedId,
    ...(ref.projectId !== undefined ? { projectId: ref.projectId } : {}),
    ...(ref.projectName !== undefined ? { projectName: ref.projectName } : {}),
    ...(ref.name !== undefined ? { name: ref.name } : {}),
    ...(ref.status !== undefined ? { status: ref.status } : {}),
    ...(ref.coordinatorRuntime !== undefined ? { coordinatorRuntime: ref.coordinatorRuntime } : {}),
    ...(ref.coordinatorLabel !== undefined ? { coordinatorLabel: ref.coordinatorLabel } : {}),
    ...(ref.updatedAtMs !== undefined ? { updatedAtMs: ref.updatedAtMs } : {}),
  };
  return JSON.stringify(payload);
}

/** Parses a `PRISMLAB_CONVERSATION_REF_MIME` JSON payload safely, returning `null` on invalid data. */
export function parseConversationClipboardRef(raw: string): ConversationRefCandidate | null {
  if (!raw || !raw.trim()) return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return null;
    const record = parsed as Record<string, unknown>;
    const rawId = typeof record.conversationId === 'string'
      ? record.conversationId
      : typeof record.conversation_id === 'string'
        ? record.conversation_id
        : '';
    const conversationId = normalizeConversationId(rawId);
    if (!conversationId) return null;

    const projectId = typeof record.projectId === 'string'
      ? record.projectId.trim()
      : typeof record.project_id === 'string'
        ? record.project_id.trim()
        : undefined;
    const projectName = typeof record.projectName === 'string'
      ? record.projectName.trim()
      : typeof record.project_name === 'string'
        ? record.project_name.trim()
        : undefined;
    const name = typeof record.name === 'string' ? record.name.trim() : undefined;
    const status = typeof record.status === 'string' ? record.status.trim() : undefined;
    const rawRuntime = record.coordinatorRuntime !== undefined ? record.coordinatorRuntime : record.coordinator_runtime;
    const coordinatorRuntime = typeof rawRuntime === 'string'
      ? rawRuntime.trim() || null
      : rawRuntime === null
        ? null
        : undefined;
    const rawLabel = record.coordinatorLabel !== undefined ? record.coordinatorLabel : record.coordinator_label;
    const coordinatorLabel = typeof rawLabel === 'string'
      ? rawLabel.trim() || null
      : rawLabel === null
        ? null
        : undefined;
    const rawUpdated = record.updatedAtMs !== undefined ? record.updatedAtMs : record.updated_at_ms;
    const updatedAtMs = typeof rawUpdated === 'number' && Number.isFinite(rawUpdated)
      ? rawUpdated
      : rawUpdated === null
        ? null
        : undefined;

    return {
      conversationId,
      ...(projectId ? { projectId } : {}),
      ...(projectName ? { projectName } : {}),
      ...(name ? { name } : {}),
      ...(status ? { status } : {}),
      ...(coordinatorRuntime !== undefined ? { coordinatorRuntime } : {}),
      ...(coordinatorLabel !== undefined ? { coordinatorLabel } : {}),
      ...(updatedAtMs !== undefined ? { updatedAtMs } : {}),
    };
  } catch {
    return null;
  }
}

const MAX_FORMATTED_CONVERSATIONS = 6;
const MAX_EXCERPT_ITEMS_PER_CONVERSATION = 4;
const MAX_EXCERPT_CHARS_PER_LINE = 240;
const MAX_TOTAL_BLOCK_CHARS = 3600;

function sanitizeInlineField(value: string, maxChars: number): string {
  const singleLine = stripReferencedConversationsBlock(value)
    .replace(/<\/?referenced_conversations>/gi, '')
    .replace(/\s+/g, ' ')
    .trim();
  if (singleLine.length <= maxChars) return singleLine;
  return `${singleLine.slice(0, maxChars).trimEnd()}…`;
}

/**
 * Strips any `<referenced_conversations>...</referenced_conversations>` context envelope
 * appended for the agent so the chat UI displays only the user's clean text.
 */
export function stripReferencedConversationsBlock(text: string): string {
  if (!text || !/<referenced_conversations>/i.test(text)) return text;
  let remaining = text;
  const openTag = /<referenced_conversations>/i;
  const closeTag = /<\/referenced_conversations>/i;

  while (true) {
    const openMatch = openTag.exec(remaining);
    if (!openMatch) break;
    const start = openMatch.index;
    const afterOpenOffset = start + openMatch[0].length;
    const closeMatch = closeTag.exec(remaining.slice(afterOpenOffset));
    if (!closeMatch) break;
    const end = afterOpenOffset + closeMatch.index + closeMatch[0].length;

    const before = remaining.slice(0, start);
    const after = remaining.slice(end);
    const beforeTrimmed = before.replace(/[ \t]*(\r?\n)*[ \t]*$/, '');
    const afterTrimmed = after.replace(/^[ \t]*(\r?\n)*[ \t]*/, '');
    if (beforeTrimmed && afterTrimmed) {
      remaining = `${beforeTrimmed}\n\n${afterTrimmed}`;
    } else if (beforeTrimmed) {
      remaining = beforeTrimmed;
    } else {
      remaining = afterTrimmed;
    }
  }
  return remaining;
}

/**
 * Formats resolved conversation references into a compact, bounded `<referenced_conversations>`
 * context block (matching the backend's strip tag) to append to outbound agent prompts.
 */
export function formatReferencedConversationsBlock(refs: readonly ResolvedConversationRef[]): string {
  const unique: ResolvedConversationRef[] = [];
  const seen = new Set<string>();
  for (const ref of refs) {
    if (!ref?.found || !ref.conversation_id) continue;
    const id = normalizeConversationId(ref.conversation_id) ?? ref.conversation_id.trim().toLowerCase();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    unique.push({ ...ref, conversation_id: id });
    if (unique.length >= MAX_FORMATTED_CONVERSATIONS) break;
  }
  if (!unique.length) return '';

  const openTag = '<referenced_conversations>';
  const closeTag = '</referenced_conversations>';
  const sections: string[] = [];
  let usedChars = openTag.length + closeTag.length + 2;

  for (const ref of unique) {
    const lines: string[] = [`- id: ${ref.conversation_id}`];
    if (ref.name?.trim()) {
      lines.push(`  title: ${sanitizeInlineField(ref.name, 120)}`);
    }
    if (ref.project_name?.trim()) {
      lines.push(`  project: ${sanitizeInlineField(ref.project_name, 120)}`);
    }
    const coordinator = ref.coordinator_label?.trim() || ref.coordinator_runtime?.trim();
    if (coordinator) {
      lines.push(`  coordinator: ${sanitizeInlineField(coordinator, 80)}`);
    }
    const excerptItems = (ref.excerpt ?? [])
      .map(item => ({
        author: sanitizeInlineField(item.author || 'message', 24),
        text: sanitizeInlineField(item.text || '', MAX_EXCERPT_CHARS_PER_LINE),
      }))
      .filter(item => item.text.length > 0)
      .slice(-MAX_EXCERPT_ITEMS_PER_CONVERSATION);

    if (excerptItems.length > 0) {
      const baseText = lines.join('\n');
      const excerptHeader = '\n  excerpt:';
      const excerptLines: string[] = [];
      let sectionLength = baseText.length + excerptHeader.length;
      for (const item of excerptItems) {
        const formatted = `\n    - ${item.author}: ${item.text}`;
        if (usedChars + sectionLength + formatted.length + 1 > MAX_TOTAL_BLOCK_CHARS) {
          break;
        }
        excerptLines.push(formatted);
        sectionLength += formatted.length;
      }
      if (excerptLines.length > 0) {
        lines.push(`  excerpt:${excerptLines.join('')}`);
      }
    }

    const section = lines.join('\n');
    if (sections.length > 0 && usedChars + section.length + 1 > MAX_TOTAL_BLOCK_CHARS) {
      break;
    }
    sections.push(section);
    usedChars += section.length + 1;
  }

  if (!sections.length) return '';
  return `${openTag}\n${sections.join('\n')}\n${closeTag}`;
}

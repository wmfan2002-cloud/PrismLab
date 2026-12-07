import type { LineageNodeRef } from './LineageNavStrip';
import type { ConversationSummary } from './types';

export type ConversationForkRequest = {
  sourceMessageId?: string;
  sourceLabel?: string;
  excerpt?: string;
};

const CONTROL_CHARS_RE = /[\u0000-\u001f\u007f-\u009f]+/g;
const CONTROL_AND_SPACE_RE = /[\u0000-\u001f\u007f-\u009f\s]+/g;
const MAX_SOURCE_MESSAGE_ID_CHARS = 128;
const MAX_SOURCE_LABEL_CHARS = 48;
const MAX_FORK_QUOTE_CHARS = 320;

/** Matches backend `normalize_source_message_id`: no control chars, non-empty, <= 128 chars. */
export function sanitizeForkSourceMessageId(value?: string | null): string | undefined {
  if (!value) return undefined;
  const cleaned = value.replace(CONTROL_CHARS_RE, '').trim();
  if (!cleaned) return undefined;
  const chars = Array.from(cleaned);
  if (chars.length > MAX_SOURCE_MESSAGE_ID_CHARS) return undefined;
  return cleaned;
}

/** Matches backend `normalize_source_label`: single-line, no control chars, <= 160 chars (compact 48-char badge). */
export function formatForkSourceLabel(excerpt?: string | null, maxChars = MAX_SOURCE_LABEL_CHARS): string | undefined {
  if (!excerpt) return undefined;
  const normalized = excerpt.replace(CONTROL_AND_SPACE_RE, ' ').trim();
  if (!normalized) return undefined;
  const limit = Math.max(8, Math.min(160, Math.floor(maxChars)));
  const chars = Array.from(normalized);
  if (chars.length <= limit) return normalized;
  return `${chars.slice(0, limit - 1).join('').trimEnd()}…`;
}

/** Concise blockquote seeded into a brand-new fork's draft so its independent native session has immediate context. */
export function buildForkDraftQuote(parentTitle: string, excerpt?: string | null): string | null {
  if (!excerpt) return null;
  const trimmed = excerpt.replace(/\r\n?/g, '\n').trim();
  if (!trimmed) return null;
  const chars = Array.from(trimmed);
  const clipped = chars.length > MAX_FORK_QUOTE_CHARS
    ? `${chars.slice(0, MAX_FORK_QUOTE_CHARS - 1).join('').trimEnd()}…`
    : trimmed;
  const quotedLines = clipped
    .split('\n')
    .map(line => (line.trim() ? `> ${line}` : '>'))
    .join('\n');
  const title = parentTitle.trim() || '原对话';
  return `> 分叉自「${title}」：\n${quotedLines}\n\n`;
}

function toLineageStatus(summary: ConversationSummary): LineageNodeRef['status'] {
  if (summary.status === 'running') return 'running';
  if (summary.status === 'needs_attention') return 'needs_user';
  if (summary.archived) return 'settled';
  return 'idle';
}

function toLineageNode(summary: ConversationSummary): LineageNodeRef {
  return {
    conversationId: summary.conversation_id,
    title: summary.name,
    forkSourceLabel: summary.fork_source_label ?? null,
    status: toLineageStatus(summary),
  };
}

export function buildConversationLineage(
  currentConversationId: string,
  currentTitle: string,
  conversations: readonly ConversationSummary[],
): {
  current: LineageNodeRef;
  ancestors: LineageNodeRef[];
  childrenForks: LineageNodeRef[];
} {
  const byId = new Map<string, ConversationSummary>();
  for (const item of conversations) {
    byId.set(item.conversation_id, item);
  }

  const currentSummary = byId.get(currentConversationId);
  const current: LineageNodeRef = currentSummary
    ? {
        ...toLineageNode(currentSummary),
        title: currentTitle.trim() || currentSummary.name,
      }
    : {
        conversationId: currentConversationId,
        title: currentTitle,
        forkSourceLabel: null,
      };

  const ancestors: LineageNodeRef[] = [];
  const visited = new Set<string>([currentConversationId]);
  let parentId = currentSummary?.parent_conversation_id ?? null;
  while (parentId && !visited.has(parentId)) {
    visited.add(parentId);
    const parent = byId.get(parentId);
    if (!parent) break;
    ancestors.unshift(toLineageNode(parent));
    parentId = parent.parent_conversation_id ?? null;
  }

  const childrenForks: LineageNodeRef[] = [];
  for (const item of conversations) {
    if (item.conversation_id === currentConversationId) continue;
    if (item.parent_conversation_id === currentConversationId) {
      childrenForks.push(toLineageNode(item));
    }
  }

  return { current, ancestors, childrenForks };
}

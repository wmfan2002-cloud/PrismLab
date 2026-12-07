/**
 * `Mod+Alt+Enter` sends the current draft and opens a new, independent conversation.
 * Keyboard detection and draft handoff stay pure so both the composer and tests use the same rule.
 */

export type SendAndNewConversationEvent = {
  key: string;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  isComposing?: boolean;
  keyCode?: number;
};

export const HANDOFF_SNIPPET_LIMIT = 120;

/** IME candidates must never send; Safari reports 229 on the composition Enter. */
export function isSendAndNewConversationShortcut(event: SendAndNewConversationEvent): boolean {
  return (
    event.key === 'Enter'
    && event.altKey
    && (event.metaKey || event.ctrlKey)
    && !event.shiftKey
    && !event.isComposing
    && event.keyCode !== 229
  );
}

export type NewConversationHandoffPayload = {
  /** Trimmed user draft, verbatim: the only user-authored content the new conversation receives. */
  text: string;
  /** One visible line naming the source conversation; safe to render as-is. */
  sourceReference: string;
  /** Exact first message for the new conversation: source line, blank line, draft. */
  prompt: string;
  /** Structured origin for the UI; Lab conversation identity only, never a native runtime session. */
  source: { conversationId: string; conversationTitle: string; messageSnippet: string | null };
};

function compact(value: string, limit: number): string {
  const text = value.replace(/\s+/gu, ' ').trim();
  return text.length <= limit ? text : `${text.slice(0, limit - 1).trimEnd()}…`;
}

/**
 * An empty draft has nothing to carry, so the shortcut leaves the composer untouched.
 * The visible reference is title-anchored: the new conversation starts fresh and inherits
 * no native session, only the words the user sees here.
 */
export function buildNewConversationHandoffPayload({
  draftText,
  sourceConversationId,
  sourceConversationTitle,
  sourceMessageSnippet,
}: {
  draftText: string;
  sourceConversationId: string;
  sourceConversationTitle: string;
  sourceMessageSnippet?: string;
}): NewConversationHandoffPayload | null {
  const text = draftText.trim();
  if (!text) return null;

  const conversationTitle = sourceConversationTitle.trim() || '未命名对话';
  const snippet = sourceMessageSnippet ? compact(sourceMessageSnippet, HANDOFF_SNIPPET_LIMIT) : '';
  const sourceReference = snippet
    ? `来源对话：${conversationTitle} · 「${snippet}」`
    : `来源对话：${conversationTitle}`;

  return {
    text,
    sourceReference,
    prompt: `${sourceReference}\n\n${text}`,
    source: { conversationId: sourceConversationId, conversationTitle, messageSnippet: snippet || null },
  };
}

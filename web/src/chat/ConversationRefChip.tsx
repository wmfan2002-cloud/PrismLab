import { Fragment, useEffect, useMemo, useState } from 'react';
import { LoaderCircle, MessageSquare, X } from 'lucide-react';
import AgentAvatar from './AgentAvatar';
import { useTranscript } from './transcript/context';
import type { ResolvedConversationRef } from './types';
import {
  conversationRefFromResolved,
  formatShortConversationId,
  normalizeConversationId,
  splitTextWithConversationIds,
  type ConversationRefCandidate,
} from './conversationRefs';

export type ConversationRefChipState = 'resolved' | 'loading' | 'missing';

type AsyncResolver = (conversationId: string) => Promise<ResolvedConversationRef | null>;

type CacheEntry =
  | { status: 'loading'; promise: Promise<void> }
  | { status: 'resolved'; value: ConversationRefCandidate }
  | { status: 'missing' };

const resolverCaches = new WeakMap<AsyncResolver, Map<string, CacheEntry>>();

function getResolverCache(resolver: AsyncResolver): Map<string, CacheEntry> {
  let map = resolverCaches.get(resolver);
  if (!map) {
    map = new Map<string, CacheEntry>();
    resolverCaches.set(resolver, map);
  }
  return map;
}

function startSharedResolve(resolver: AsyncResolver, conversationId: string): CacheEntry {
  const cache = getResolverCache(resolver);
  const existing = cache.get(conversationId);
  if (existing) return existing;

  const promise = Promise.resolve()
    .then(() => resolver(conversationId))
    .then(result => {
      const candidate = conversationRefFromResolved(result);
      cache.set(
        conversationId,
        candidate ? { status: 'resolved', value: candidate } : { status: 'missing' },
      );
    })
    .catch(() => {
      cache.set(conversationId, { status: 'missing' });
    });

  const entry: CacheEntry = { status: 'loading', promise };
  cache.set(conversationId, entry);
  return entry;
}

export type ConversationRefChipProps = {
  conversationId: string;
  info?: ConversationRefCandidate | null;
  state?: ConversationRefChipState;
  currentProjectId?: string;
  onOpenConversation?: (projectId: string, conversationId: string) => void;
  onRemove?: () => void;
  removeDisabled?: boolean;
  inline?: boolean;
  lookup?: (conversationId: string) => ConversationRefCandidate | null;
  resolve?: AsyncResolver;
};

/**
 * Interactive macOS-style pill representing a cross-conversation PrismLab reference.
 * Resolves synchronously via `info` / `lookup` (TranscriptContext) and lazily falls back to `resolve`.
 */
export default function ConversationRefChip({
  conversationId,
  info,
  state,
  currentProjectId,
  onOpenConversation,
  onRemove,
  removeDisabled = false,
  inline = false,
  lookup,
  resolve,
}: ConversationRefChipProps) {
  const transcript = useTranscript();
  const normalizedId = normalizeConversationId(conversationId) ?? conversationId.trim().toLowerCase();
  const effectiveLookup = lookup ?? transcript.conversationLookup;
  const effectiveResolve = resolve ?? transcript.resolveConversationRef;
  const effectiveOpen = onOpenConversation ?? transcript.onOpenConversationRef;
  const effectiveCurrentProjectId = currentProjectId ?? transcript.currentProjectId;

  const [, setTick] = useState(0);

  const localInfo = info ?? effectiveLookup?.(normalizedId) ?? null;
  const cachedEntry = !localInfo && effectiveResolve
    ? getResolverCache(effectiveResolve).get(normalizedId)
    : undefined;

  useEffect(() => {
    if (state !== undefined || localInfo || !effectiveResolve || !normalizedId) return;
    const entry = startSharedResolve(effectiveResolve, normalizedId);
    if (entry.status !== 'loading') return;
    let active = true;
    void entry.promise.then(() => {
      if (active) setTick(v => v + 1);
    });
    return () => {
      active = false;
    };
  }, [state, localInfo, effectiveResolve, normalizedId]);

  const resolvedInfo = localInfo
    ?? (cachedEntry?.status === 'resolved' ? cachedEntry.value : null);

  const resolvedState: ConversationRefChipState = state !== undefined
    ? state
    : resolvedInfo
      ? 'resolved'
      : effectiveResolve && (!cachedEntry || cachedEntry.status === 'loading')
        ? 'loading'
        : 'missing';

  const shortId = formatShortConversationId(normalizedId);
  const displayMissingId = normalizedId.length <= 20 ? normalizedId : shortId;
  const resolvedTitle = resolvedInfo?.name?.trim() || '未命名对话';
  const showProjectTag = Boolean(
    resolvedState === 'resolved'
      && resolvedInfo?.projectName
      && (!effectiveCurrentProjectId || (resolvedInfo.projectId && resolvedInfo.projectId !== effectiveCurrentProjectId)),
  );
  const clickable = resolvedState === 'resolved' && Boolean(resolvedInfo?.projectId && effectiveOpen);

  const tooltip = resolvedState === 'loading'
    ? `正在识别对话 · ${normalizedId}`
    : resolvedState === 'missing'
      ? `未找到对应对话 · ${normalizedId}`
      : [
          resolvedTitle,
          resolvedInfo?.projectName,
          resolvedInfo?.coordinatorLabel,
          normalizedId,
        ].filter(Boolean).join(' · ') + (clickable ? '（点击打开）' : '');

  const handleOpen = () => {
    if (!clickable || !resolvedInfo?.projectId || !effectiveOpen) return;
    effectiveOpen(resolvedInfo.projectId, normalizedId);
  };

  const chipClassName = [
    'conversation-ref-chip',
    `is-${resolvedState}`,
    inline ? 'is-inline' : '',
    clickable ? 'is-interactive' : 'is-static',
    onRemove ? 'is-removable' : '',
  ].filter(Boolean).join(' ');

  const content = resolvedState === 'loading' ? (
    <>
      <LoaderCircle size={12} strokeWidth={1.75} className="conversation-ref-icon spin" aria-hidden="true" />
      <span className="conversation-ref-title">正在识别对话…</span>
      <span className="conversation-ref-id">{shortId}</span>
    </>
  ) : resolvedState === 'missing' ? (
    <>
      <MessageSquare size={12} strokeWidth={1.75} className="conversation-ref-icon" aria-hidden="true" />
      <span className="conversation-ref-id">{displayMissingId}</span>
    </>
  ) : (
    <>
      {resolvedInfo?.coordinatorRuntime ? (
        <AgentAvatar runtime={resolvedInfo.coordinatorRuntime} className="conversation-ref-avatar" />
      ) : (
        <MessageSquare size={12} strokeWidth={1.75} className="conversation-ref-icon" aria-hidden="true" />
      )}
      <span className="conversation-ref-title">{resolvedTitle}</span>
      {showProjectTag && (
        <span className="conversation-ref-project">{resolvedInfo!.projectName}</span>
      )}
      <span className="conversation-ref-id">{shortId}</span>
    </>
  );

  if (onRemove) {
    return (
      <span
        className={chipClassName}
        data-conversation-id={normalizedId}
        data-state={resolvedState}
      >
        {clickable ? (
          <button
            type="button"
            className="conversation-ref-chip-main"
            title={tooltip}
            onClick={handleOpen}
          >
            {content}
          </button>
        ) : (
          <span className="conversation-ref-chip-main" title={tooltip}>
            {content}
          </span>
        )}
        <button
          type="button"
          className="conversation-ref-chip-remove"
          aria-label={`移除对话引用 ${resolvedState === 'resolved' ? resolvedTitle : normalizedId}`}
          title="从草稿中移除此对话引用"
          disabled={removeDisabled}
          onClick={onRemove}
        >
          <X size={12} strokeWidth={1.75} aria-hidden="true" />
        </button>
      </span>
    );
  }

  if (clickable) {
    return (
      <button
        type="button"
        className={chipClassName}
        data-conversation-id={normalizedId}
        data-state="resolved"
        title={tooltip}
        onClick={handleOpen}
      >
        {content}
      </button>
    );
  }

  return (
    <span
      className={chipClassName}
      data-conversation-id={normalizedId}
      data-state={resolvedState}
      title={tooltip}
    >
      {content}
    </span>
  );
}

/** Renders plain message prose with recognized PrismLab conversation IDs upgraded to inline chips. */
export function ConversationRefInlineText({ text }: { text: string }) {
  const segments = useMemo(() => splitTextWithConversationIds(text), [text]);
  return (
    <p className="message-conversation-ref-text">
      {segments.map((segment, index) => (
        segment.kind === 'text' ? (
          <Fragment key={`text-${index}`}>{segment.value}</Fragment>
        ) : (
          <ConversationRefChip
            key={`conv-${segment.id}-${index}`}
            conversationId={segment.id}
            inline
          />
        )
      ))}
    </p>
  );
}

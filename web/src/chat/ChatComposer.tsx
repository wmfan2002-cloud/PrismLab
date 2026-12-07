import { useCallback, useEffect, useId, useMemo, useRef, useState, type FormEvent, type KeyboardEvent, type ReactNode, type RefObject } from 'react';
import { ArrowUp, BookMarked, History, ListPlus, LoaderCircle, MessageCircle, Paperclip, Puzzle, Square, X } from 'lucide-react';
import { ErrorDetail, Hint, publishToast } from '../ui';
import { useEvidenceContext } from '../evidence/context';
import { useAppPreferences } from '../settings/preferences';
import { motionReduced } from '../shell/motion';
import {
  COMPOSER_SHORTCUT_EVENT,
  isPrimaryModifier,
  matchShortcut,
  type ComposerShortcutAction,
  type ComposerShortcutDetail,
} from '../search/commands';
import MentionMenu, { type MentionMenuKind } from './MentionMenu';
import { insertMention, mentionMatches, mentionQuery, type ComposerTextEdit, type MentionTeamStatus } from './mentions';
import ConversationRefChip from './ConversationRefChip';
import {
  PRISMLAB_CONVERSATION_REF_MIME,
  conversationRefFromResolved,
  extractConversationIds,
  normalizeConversationId,
  parseConversationClipboardRef,
  removeConversationIdFromText,
  type ConversationRefCandidate,
} from './conversationRefs';
import { CONVERSATION_PAGE_SCROLL_EVENT, createPageScrollController, getTimelinePageScrollKey, type ConversationPageScrollDetail } from './pageScrollController';
import PromptHistoryPopover, { type PromptHistoryScope } from './PromptHistoryPopover';
import PromptSnippetsPopover from './PromptSnippetsPopover';
import {
  buildSnippetInsertion,
  clearPromptHistory,
  deletePromptHistoryEntry,
  loadProjectPromptHistoryEntries,
  loadPromptHistory,
  loadPromptHistoryEntries,
  recordPromptHistory,
  type PromptSnippet,
} from './promptSnippets';
import { extractRichPaste } from './richPaste';
import type { MessageTiming, ResolvedConversationRef, TeamMember } from './types';
import MessageTimingPicker from './MessageTimingPicker';
import { ComposerContextIndicator } from './ComposerSelectors';
import ProgressOrb, { type ProgressOrbPhase } from './ProgressOrb';
import type { ContextReading, TurnUsage } from './feed/types';
import SlashCommandMenu, {
  buildSlashItems,
  insertSlashCommand,
  slashQuery,
  stripSlashToken,
  type ComposerSlashCommands,
  type SlashCommandItem,
} from './SlashCommandMenu';
import { isBareBtwCommand, parseBtwCommand } from './BtwSideQuestionCard';
import type { WorkspaceFileMatch } from '../files/types';

/** The @ menu's team and actions. `onPick` writes the new text and records the pick; false keeps the draft as it was. */
export type ComposerMentions = { members: TeamMember[] | null; status: MentionTeamStatus; onOpen: () => void; onPick: (member: TeamMember, text: string, source: { start: number; end: number }) => boolean };
export type ComposerFileMentions = { items: WorkspaceFileMatch[]; status: 'loading' | 'ready' | 'error'; error?: string; errorDetail?: string; truncated?: boolean; onOpen: (query: string, refresh?: boolean) => void; onPick: (file: WorkspaceFileMatch, text: string) => boolean };

/** Imperative composer actions exposed to a custom `+` toolbox slot without creating circular imports. */
export type ComposerToolboxActions = {
  triggerAttach: () => void;
  attaching: boolean;
  locked: boolean;
  insertMember: (member: TeamMember) => void;
  insertSnippet: (snippet: PromptSnippet) => void;
  insertBtw: () => void;
  openSnippetsManager: () => void;
  openHistory: () => void;
};

export const LONG_PASTE_ATTACH_THRESHOLD = 8000;
const LONG_PASTE_COMBINED_MIN_LENGTH = 2000;
const LONG_PASTE_COMBINED_LIMIT = 14000;
export const PRISMLAB_WORKSPACE_FILE_MIME = 'application/x-prismlab-workspace-file';

function shouldAttachLongPaste(text: string, draftLength: number): boolean {
  return (
    text.length >= LONG_PASTE_ATTACH_THRESHOLD
    || (text.length >= LONG_PASTE_COMBINED_MIN_LENGTH && draftLength + text.length > LONG_PASTE_COMBINED_LIMIT)
  );
}

function createPastedTextFile(text: string): File {
  const now = new Date();
  const hh = String(now.getHours()).padStart(2, '0');
  const mm = String(now.getMinutes()).padStart(2, '0');
  const ss = String(now.getSeconds()).padStart(2, '0');
  return new File([text], `pasted-text-${hh}${mm}${ss}.txt`, { type: 'text/plain;charset=utf-8' });
}

function hasTransferType(transfer: DataTransfer | null | undefined, type: string): boolean {
  if (!transfer) return false;
  return Array.from(transfer.types ?? []).includes(type);
}

function parseDroppedWorkspaceFile(raw: string): WorkspaceFileMatch | null {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object') return null;
    const candidate = parsed as { path?: unknown; line?: unknown; end_line?: unknown };
    if (typeof candidate.path !== 'string') return null;
    const trimmed = candidate.path.trim();
    if (!trimmed) return null;
    return {
      path: trimmed,
      ...(typeof candidate.line === 'number' && Number.isFinite(candidate.line) ? { line: candidate.line } : {}),
      ...(typeof candidate.end_line === 'number' && Number.isFinite(candidate.end_line) ? { end_line: candidate.end_line } : {}),
    };
  } catch {
    return null;
  }
}

function isComposerInteractive(form: HTMLFormElement | null, locked: boolean): boolean {
  if (locked || !form || !form.isConnected) return false;
  if (form.closest('[hidden], [inert]')) return false;
  const style = typeof window !== 'undefined' && typeof window.getComputedStyle === 'function'
    ? window.getComputedStyle(form)
    : null;
  if (style && (style.display === 'none' || style.visibility === 'hidden')) return false;
  return true;
}

function stepOpenEffortPopover(): boolean {
  const popover = document.querySelector<HTMLElement>('.effort-popover');
  if (!popover || popover.closest('[hidden], [inert]')) return false;
  const ticks = [...popover.querySelectorAll<HTMLButtonElement>('.effort-slider-tick-btn')];
  if (ticks.length < 2) return false;
  const activeIdx = ticks.findIndex(btn => btn.classList.contains('is-active'));
  const start = activeIdx >= 0 ? activeIdx : 0;
  for (let offset = 1; offset < ticks.length; offset++) {
    const candidate = ticks[(start + offset) % ticks.length];
    if (candidate && !candidate.disabled) {
      candidate.click();
      popover.querySelector<HTMLElement>('[data-effort-slider="true"]')?.focus({ preventScroll: true });
      return true;
    }
  }
  return false;
}

/**
 * Message input for the coordinator. The textarea grows with its content (CSS `field-sizing`) between one line and
 * a viewport-relative maximum, so it stays small on short screens. Enter sends, Shift+Enter breaks lines, and IME
 * composition never sends. While the @ or / menu is open, Enter/Tab picks the active row without stealing focus.
 */
export type ComposerIntent = 'supplement' | 'queue';
export default function ChatComposer({ value, onChange, onSend, onStop, canSend, canStop, sending = false, stopping = false, stopStatus, locked = false, disabledReason, coordinatorLabel, error, errorDetail, retryLabel, onRetry, hideHelp = false, initializing = false, stopLabel, selectors, workspaceControl, modeControl, wakeupControl, teamControl, toolboxControl, renderToolbox, contextIndicator, context, usage, running = false, progressOrbPhase, intent = 'supplement', onIntent, editing, onCancelEdit, onOpenResources, resourceMode: _resourceMode, inputRef, viewportRef, attachments, hasAttachments = false, onAttachFiles, attaching = false, mentions, fileMentions, slashCommands, timing = 'next', onTiming, currentAvailable = false, historyScopeKey, onOpenModelPicker, onCycleEffort, onToggleMode, conversationRefLookup, onResolveConversationRef, onOpenConversationRef, availableConversations, currentProjectId, currentConversationId }: {
  value: string; onChange: (value: string, edit?: ComposerTextEdit) => void; onSend: () => void; onStop: () => void;
  canSend: boolean; canStop: boolean; sending?: boolean; stopping?: boolean; locked?: boolean;
  stopStatus?: 'submitting' | 'stopping' | 'uncertain';
  disabledReason?: string; coordinatorLabel?: string; error?: string; retryLabel?: string; onRetry?: () => void; hideHelp?: boolean; initializing?: boolean; stopLabel?: string;
  /** Raw text behind `error` (pass `errorDetail(failure)`), shown under the one-sentence `error` as a collapsed 「详情」. */
  errorDetail?: string;
  selectors?: ReactNode;
  /** Optional workspace quick-switch control, rendered as a quiet pill in the single studio bar. */
  workspaceControl?: ReactNode;
  modeControl?: ReactNode;
  /** Optional dual-icon coordinator auto-wakeup mode toggle placed beside `modeControl`. */
  wakeupControl?: ReactNode;
  teamControl?: ReactNode;
  /** Optional static toolbox control rendered bottom-left of the input card bar. */
  toolboxControl?: ReactNode;
  /** Render-prop for the bottom-left `+` cascading toolbox with direct access to composer insertion/picker actions. */
  renderToolbox?: (actions: ComposerToolboxActions) => ReactNode;
  /** Quiet mono/ring context reading placed at the right of the studio bar (before Send), or raw `ContextReading` via `context`. */
  contextIndicator?: ReactNode;
  context?: ContextReading | null;
  /** Optional latest turn usage for detailed token breakdown in the context popover. */
  usage?: TurnUsage | null;
  running?: boolean; progressOrbPhase?: ProgressOrbPhase; intent?: ComposerIntent; onIntent?: (intent: ComposerIntent) => void;
  timing?: MessageTiming; onTiming?: (timing: MessageTiming) => void; currentAvailable?: boolean;
  editing?: number; onCancelEdit?: () => void;
  onOpenResources?: (range?: { start: number; end: number }) => void;
  /** Shown as a small mark on the resource button while MCP servers load on demand. */
  resourceMode?: 'on_demand';
  inputRef?: RefObject<HTMLTextAreaElement | null>;
  viewportRef?: RefObject<HTMLDivElement | null>;
  attachments?: ReactNode; hasAttachments?: boolean;
  /** Files pasted, dropped or picked. The host saves them and names them in the draft. */
  onAttachFiles?: (files: File[]) => void; attaching?: boolean;
  /** Typing @ opens a menu of the conversation's team; without this the composer has no @ menu. */
  mentions?: ComposerMentions;
  fileMentions?: ComposerFileMentions;
  /** Typing / at start of composer or after whitespace opens the non-modal command & resource menu. */
  slashCommands?: ComposerSlashCommands;
  /** Optional explicit key for per-conversation sent prompt history (defaults to active conversation from EvidenceContext). */
  historyScopeKey?: string;
  /** Optional direct handlers for composer keyboard shortcuts (fall back to rendered selector/mode triggers). */
  onOpenModelPicker?: () => void;
  onCycleEffort?: () => void;
  onToggleMode?: () => void;
  /** Instant local lookup for internal PrismLab conversation IDs typed/pasted into the draft. */
  conversationRefLookup?: (conversationId: string) => ConversationRefCandidate | null;
  /** Async backend resolver fallback for internal conversation IDs not yet in local state. */
  onResolveConversationRef?: (conversationId: string) => Promise<ResolvedConversationRef | null>;
  /** Opens a referenced internal conversation when clicking its recognized chip. */
  onOpenConversationRef?: (projectId: string, conversationId: string) => void;
  /** Optional conversation candidates exposed in the `@` mention menu's「对话」tab. */
  availableConversations?: readonly ConversationRefCandidate[];
  /** Active project ID used for cross-project badge visibility & conversation mention sorting. */
  currentProjectId?: string;
  /** Active conversation ID excluded from `@` conversation suggestions. */
  currentConversationId?: string;
}) {
  const id = useId();
  const evidence = useEvidenceContext();
  const { preferences: appPrefs } = useAppPreferences();
  const resolvedHistoryScope = historyScopeKey
    ?? (evidence ? `${evidence.owner.project_id}:${evidence.owner.conversation_id}` : 'default');
  const historyProjectId = evidence?.owner.project_id
    ?? (resolvedHistoryScope.includes(':') ? resolvedHistoryScope.slice(0, resolvedHistoryScope.indexOf(':')) : undefined);
  const formRef = useRef<HTMLFormElement | null>(null);
  const shortcutFrameRef = useRef<number | null>(null);
  const textareaElement = useRef<HTMLTextAreaElement | null>(null);
  const lastSelectionRef = useRef<{ start: number; end: number } | null>(null);
  const toolboxAnchorRef = useRef<HTMLDivElement | null>(null);
  const snippetsTriggerRef = useRef<HTMLButtonElement | null>(null);
  const historyTriggerRef = useRef<HTMLButtonElement | null>(null);
  const effectiveSnippetsTriggerRef = useMemo<RefObject<HTMLButtonElement | null>>(
    () => ({
      get current() {
        return snippetsTriggerRef.current
          ?? (toolboxAnchorRef.current?.querySelector<HTMLButtonElement>('button') ?? null);
      },
    }),
    [],
  );
  const effectiveHistoryTriggerRef = useMemo<RefObject<HTMLButtonElement | null>>(
    () => ({
      get current() {
        return historyTriggerRef.current
          ?? (toolboxAnchorRef.current?.querySelector<HTMLButtonElement>('button') ?? null);
      },
    }),
    [],
  );
  const [snippetsOpen, setSnippetsOpen] = useState(false);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [historyScope, setHistoryScope] = useState<PromptHistoryScope>('conversation');
  const [historyRevision, setHistoryRevision] = useState(0);
  const historyIndexRef = useRef(-1);
  const historyEntriesRef = useRef<string[]>([]);
  const draftBeforeHistoryRef = useRef('');
  const draftCaretBeforeHistoryRef = useRef(0);
  const lastHistoryAppliedRef = useRef<string | null>(null);
  const historyRecallAnchorRef = useRef<'start' | 'end' | null>(null);
  const setTextareaRef = useCallback((node: HTMLTextAreaElement | null) => {
    textareaElement.current = node;
    if (inputRef) (inputRef as { current: HTMLTextAreaElement | null }).current = node;
  }, [inputRef]);
  const resetHistoryNavigation = useCallback(() => {
    historyIndexRef.current = -1;
    draftBeforeHistoryRef.current = '';
    draftCaretBeforeHistoryRef.current = 0;
    lastHistoryAppliedRef.current = null;
    historyRecallAnchorRef.current = null;
  }, []);
  const restoreComposerFocus = useCallback(() => {
    window.requestAnimationFrame(() => {
      const input = textareaElement.current;
      if (input && !input.disabled && !document.querySelector('[role="dialog"][aria-modal="true"]')) {
        input.focus({ preventScroll: true });
      }
    });
  }, []);
  const closeSnippets = useCallback((restoreFocus: boolean) => {
    setSnippetsOpen(false);
    if (restoreFocus) restoreComposerFocus();
  }, [restoreComposerFocus]);
  const closeHistory = useCallback(() => {
    setHistoryOpen(false);
    restoreComposerFocus();
  }, [restoreComposerFocus]);
  useEffect(() => {
    historyEntriesRef.current = loadPromptHistory(resolvedHistoryScope);
    resetHistoryNavigation();
    setSnippetsOpen(false);
    setHistoryOpen(false);
    setHistoryScope('conversation');
  }, [resolvedHistoryScope, resetHistoryNavigation]);
  useEffect(() => {
    if (locked) {
      setSnippetsOpen(false);
      setHistoryOpen(false);
    }
  }, [locked]);
  const historyPopoverEntries = useMemo(
    () => {
      if (!historyOpen) return [];
      void historyRevision;
      return historyScope === 'project' && historyProjectId
        ? loadProjectPromptHistoryEntries(historyProjectId)
        : loadPromptHistoryEntries(resolvedHistoryScope);
    },
    [historyOpen, historyScope, historyProjectId, resolvedHistoryScope, historyRevision],
  );
  useEffect(() => {
    if (historyIndexRef.current >= 0 && value !== lastHistoryAppliedRef.current) {
      resetHistoryNavigation();
    }
    if (!value) {
      lastSelectionRef.current = null;
      setMention(null);
      setSlash(null);
      dismissed.current = null;
      slashDismissed.current = null;
    }
  }, [value, resetHistoryNavigation]);
  const viewportTargetRef = useRef(viewportRef);
  viewportTargetRef.current = viewportRef;
  const pageScrollRef = useRef<ReturnType<typeof createPageScrollController> | null>(null);
  useEffect(() => {
    const resolveViewport = () =>
      viewportTargetRef.current?.current
      ?? textareaElement.current?.closest('.chat-main')?.querySelector<HTMLDivElement>('.conversation-viewport')
      ?? null;
    const notifyViewport = (detail: ConversationPageScrollDetail) => {
      resolveViewport()?.dispatchEvent(new CustomEvent<ConversationPageScrollDetail>(CONVERSATION_PAGE_SCROLL_EVENT, { detail }));
    };
    const controller = createPageScrollController({
      getViewport: resolveViewport,
      isReducedMotion: motionReduced,
      onScrollStart: key => notifyViewport({ key, phase: 'start' }),
      onScrollBoundary: key => notifyViewport({ key, phase: 'boundary' }),
    });
    pageScrollRef.current = controller;
    const release = () => controller.releaseActiveKey();
    const visibility = () => { if (document.visibilityState === 'hidden') controller.dispose(); };
    window.addEventListener('blur', release);
    document.addEventListener('visibilitychange', visibility);
    return () => {
      window.removeEventListener('blur', release);
      document.removeEventListener('visibilitychange', visibility);
      controller.dispose();
      pageScrollRef.current = null;
    };
  }, []);

  const composing = useRef(false);
  const beforeEdit = useRef<ComposerTextEdit | undefined>(undefined);
  const [mention, setMention] = useState<{ start: number; query: string; active: number } | null>(null);
  const [mentionKind, setMentionKind] = useState<MentionMenuKind>('members');
  const [slash, setSlash] = useState<{ start: number; query: string; active: number } | null>(null);
  // Escape closes the menu for this @ or / token until the caret leaves it.
  const dismissed = useRef<number | null>(null);
  const slashDismissed = useRef<number | null>(null);

  // Cross-conversation internal ID detection, clipboard seeding, and cached async resolution.
  const detectedConversationIds = useMemo(() => extractConversationIds(value), [value]);
  const availableConversationMap = useMemo(() => {
    const map = new Map<string, ConversationRefCandidate>();
    for (const item of availableConversations ?? []) {
      const normalized = normalizeConversationId(item.conversationId);
      if (normalized) map.set(normalized, { ...item, conversationId: normalized });
    }
    return map;
  }, [availableConversations]);
  const pastedConversationCacheRef = useRef<Map<string, ConversationRefCandidate>>(new Map());
  const resolvedConversationCacheRef = useRef<Map<string, ConversationRefCandidate | null>>(new Map());
  const inFlightConversationIdsRef = useRef<Set<string>>(new Set());
  const lastConversationResolverRef = useRef(onResolveConversationRef);
  if (lastConversationResolverRef.current !== onResolveConversationRef) {
    lastConversationResolverRef.current = onResolveConversationRef;
    resolvedConversationCacheRef.current.clear();
    inFlightConversationIdsRef.current.clear();
  }
  const [conversationRefTick, setConversationRefTick] = useState(0);
  void conversationRefTick;

  useEffect(() => {
    if (!onResolveConversationRef || !detectedConversationIds.length) return;
    let active = true;
    const resolver = onResolveConversationRef;
    for (const conversationId of detectedConversationIds) {
      if (
        conversationRefLookup?.(conversationId)
        || availableConversationMap.has(conversationId)
        || pastedConversationCacheRef.current.has(conversationId)
        || resolvedConversationCacheRef.current.has(conversationId)
        || inFlightConversationIdsRef.current.has(conversationId)
      ) {
        continue;
      }
      inFlightConversationIdsRef.current.add(conversationId);
      void Promise.resolve()
        .then(() => resolver(conversationId))
        .then(result => {
          inFlightConversationIdsRef.current.delete(conversationId);
          if (lastConversationResolverRef.current !== resolver) return;
          resolvedConversationCacheRef.current.set(conversationId, conversationRefFromResolved(result));
          if (active) setConversationRefTick(tick => tick + 1);
        })
        .catch(() => {
          inFlightConversationIdsRef.current.delete(conversationId);
          if (lastConversationResolverRef.current !== resolver) return;
          resolvedConversationCacheRef.current.set(conversationId, null);
          if (active) setConversationRefTick(tick => tick + 1);
        });
    }
    return () => {
      active = false;
    };
  }, [detectedConversationIds, onResolveConversationRef, conversationRefLookup, availableConversationMap]);

  const hasConversationMentions = availableConversations !== undefined;
  const normalizedCurrentConversationId = currentConversationId
    ? (normalizeConversationId(currentConversationId) ?? currentConversationId.trim().toLowerCase())
    : null;
  const selectableConversations = useMemo(() => {
    if (!availableConversations) return [];
    const seen = new Set<string>();
    const items: ConversationRefCandidate[] = [];
    for (const item of availableConversations) {
      const normalized = normalizeConversationId(item.conversationId);
      if (!normalized || seen.has(normalized)) continue;
      if (normalizedCurrentConversationId && normalized === normalizedCurrentConversationId) continue;
      seen.add(normalized);
      items.push({ ...item, conversationId: normalized });
    }
    items.sort((left, right) => {
      const leftSame = currentProjectId && left.projectId === currentProjectId ? 1 : 0;
      const rightSame = currentProjectId && right.projectId === currentProjectId ? 1 : 0;
      if (leftSame !== rightSame) return rightSame - leftSame;
      return (right.updatedAtMs ?? 0) - (left.updatedAtMs ?? 0);
    });
    return items;
  }, [availableConversations, normalizedCurrentConversationId, currentProjectId]);

  const effectiveMentionKind: MentionMenuKind = mentionKind === 'conversations'
    ? (hasConversationMentions ? 'conversations' : mentions ? 'members' : fileMentions ? 'files' : 'members')
    : mentionKind === 'files'
      ? (fileMentions ? 'files' : mentions ? 'members' : hasConversationMentions ? 'conversations' : 'members')
      : (mentions ? 'members' : fileMentions ? 'files' : hasConversationMentions ? 'conversations' : 'members');

  const mentionOptions = mention && mentions?.status === 'ready' && mentions.members ? mentionMatches(mentions.members, mention.query) : [];
  const fileOptions = fileMentions?.status === 'ready' ? fileMentions.items : [];
  const conversationOptions = useMemo(() => {
    if (!mention || !hasConversationMentions) return [];
    const needle = mention.query.trim().toLowerCase();
    if (!needle) return selectableConversations.slice(0, 20);
    return selectableConversations
      .filter(item => [
        item.name ?? '',
        item.conversationId,
        item.projectName ?? '',
        item.coordinatorLabel ?? '',
      ].some(field => field.toLowerCase().includes(needle)))
      .slice(0, 20);
  }, [mention, hasConversationMentions, selectableConversations]);

  const mentionActive = mention
    ? effectiveMentionKind === 'files'
      ? Math.min(mention.active, fileOptions.length - 1)
      : effectiveMentionKind === 'conversations'
        ? Math.min(mention.active, conversationOptions.length - 1)
        : mentionOptions[mention.active]?.available
          ? mention.active
          : mentionOptions.findIndex(member => member.available)
    : -1;
  const mentionOpen = !!mention && (!!mentions || !!fileMentions || hasConversationMentions) && !locked;

  const slashItems = useMemo(
    () => slash && slashCommands
      ? buildSlashItems(
        slash.query,
        slashCommands.resources,
        slashCommands.disabledCommands,
        !!(slashCommands.onBrowseLibrary || onOpenResources),
        slashCommands.nativeCommands,
      )
      : [],
    [slash, slashCommands, onOpenResources],
  );
  const slashActive = slash && slashItems.length ? Math.max(0, Math.min(slash.active, slashItems.length - 1)) : -1;
  const slashOpen = !!slash && !!slashCommands && !mentionOpen && !locked;

  function trackTriggers(input: HTMLTextAreaElement) {
    if (composing.current) return;
    const collapsed = input.selectionStart === input.selectionEnd;
    const foundMention = collapsed && (mentions || fileMentions || hasConversationMentions) ? mentionQuery(input.value, input.selectionStart) : null;
    const foundSlash = collapsed && slashCommands ? slashQuery(input.value, input.selectionStart) : null;

    const preferSlash = !!foundSlash && (!foundMention || foundSlash.start > foundMention.start);
    const preferMention = !!foundMention && !preferSlash;

    if (!preferMention) {
      if (!foundMention) dismissed.current = null;
      setMention(null);
    } else if (foundMention.start === dismissed.current) {
      setMention(null);
    } else {
      const looksLikeConversationId = hasConversationMentions && /^(?:pl-c-|conversation-)/i.test(foundMention.query);
      if (looksLikeConversationId && effectiveMentionKind !== 'conversations') {
        setMentionKind('conversations');
      }
      const nextKind = looksLikeConversationId ? 'conversations' : effectiveMentionKind;
      setMention(current => current?.start === foundMention.start && current.query === foundMention.query ? current : { start: foundMention.start, query: foundMention.query, active: current?.start === foundMention.start ? current.active : 0 });
      if (nextKind === 'files') fileMentions?.onOpen(foundMention.query);
      else if (nextKind === 'members') mentions?.onOpen();
    }

    if (!preferSlash) {
      if (!foundSlash) slashDismissed.current = null;
      setSlash(null);
    } else if (foundSlash.start === slashDismissed.current) {
      setSlash(null);
    } else {
      setSlash(current => current?.start === foundSlash.start && current.query === foundSlash.query ? current : { start: foundSlash.start, query: foundSlash.query, active: 0 });
      slashCommands?.onOpen();
    }
  }

  function pickMention(member: TeamMember) {
    if (!mention || !mentions || !member.available) return;
    const next = insertMention(value, { start: mention.start, end: mention.start + 1 + mention.query.length }, member.label);
    setMention(null);
    if (!mentions.onPick(member, next.text, { start: mention.start, end: mention.start + member.label.length + 1 })) return;
    window.requestAnimationFrame(() => {
      const input = document.getElementById(id);
      if (input instanceof HTMLTextAreaElement && !input.disabled) { input.focus(); input.setSelectionRange(next.caret, next.caret); }
    });
  }
  function pickFile(file: WorkspaceFileMatch) {
    if (!mention || !fileMentions) return;
    const next = insertMention(value, { start: mention.start, end: mention.start + 1 + mention.query.length }, file.path);
    if (next.text.length > 16000 || !fileMentions.onPick(file, next.text)) return;
    setMention(null); window.requestAnimationFrame(() => { const input = document.getElementById(id); if (input instanceof HTMLTextAreaElement && !input.disabled) { input.focus(); input.setSelectionRange(next.caret, next.caret); } });
  }
  function pickConversation(conversation: ConversationRefCandidate) {
    if (!mention) return;
    const normalizedId = normalizeConversationId(conversation.conversationId) ?? conversation.conversationId.trim().toLowerCase();
    if (!normalizedId) return;
    const rangeEnd = mention.start + 1 + mention.query.length;
    const rest = value.slice(rangeEnd);
    const gap = /^\s/.test(rest) ? '' : ' ';
    const inserted = `${normalizedId}${gap}`;
    const nextText = `${value.slice(0, mention.start)}${inserted}${rest}`;
    if (nextText.length > 16000) return;
    const nextCaret = mention.start + inserted.length + (gap ? 0 : 1);
    pastedConversationCacheRef.current.set(normalizedId, { ...conversation, conversationId: normalizedId });
    setConversationRefTick(tick => tick + 1);
    resetHistoryNavigation();
    setMention(null);
    onChange(nextText, { start: mention.start, end: rangeEnd, inputType: 'insertReplacementText' });
    lastSelectionRef.current = { start: nextCaret, end: nextCaret };
    window.requestAnimationFrame(() => {
      const input = document.getElementById(id);
      if (input instanceof HTMLTextAreaElement && !input.disabled) {
        input.focus();
        input.setSelectionRange(nextCaret, nextCaret);
      }
    });
  }
  function insertConversationReferenceAtCaret(conversation: ConversationRefCandidate) {
    if (locked) return;
    const normalizedId = normalizeConversationId(conversation.conversationId);
    if (!normalizedId) return;
    pastedConversationCacheRef.current.set(normalizedId, { ...conversation, conversationId: normalizedId });
    setConversationRefTick(tick => tick + 1);
    const input = textareaElement.current;
    const focused = typeof document !== 'undefined' && document.activeElement === input;
    const saved = lastSelectionRef.current;
    const rawStart = focused && input
      ? (input.selectionStart ?? value.length)
      : saved
        ? saved.start
        : value.length;
    const rawEnd = focused && input
      ? (input.selectionEnd ?? rawStart)
      : saved
        ? saved.end
        : rawStart;
    const selStart = Math.max(0, Math.min(rawStart, value.length));
    const selEnd = Math.max(selStart, Math.min(rawEnd, value.length));
    const prefixGap = selStart > 0 && !/\s/.test(value[selStart - 1]) ? ' ' : '';
    const suffixGap = selEnd < value.length && !/\s/.test(value[selEnd]) ? ' ' : ' ';
    const inserted = `${prefixGap}${normalizedId}${suffixGap}`;
    const rawNext = `${value.slice(0, selStart)}${inserted}${value.slice(selEnd)}`;
    const nextText = rawNext.length > 16000 ? rawNext.slice(0, 16000) : rawNext;
    const nextCaret = Math.min(selStart + inserted.length, nextText.length);
    resetHistoryNavigation();
    setMention(null);
    setSlash(null);
    setSnippetsOpen(false);
    setHistoryOpen(false);
    lastSelectionRef.current = { start: nextCaret, end: nextCaret };
    onChange(nextText, { start: selStart, end: selEnd, inputType: 'insertText' });
    window.requestAnimationFrame(() => {
      const node = textareaElement.current;
      if (node && !node.disabled && !document.querySelector('[role="dialog"][aria-modal="true"]')) {
        node.focus({ preventScroll: true });
        node.setSelectionRange(nextCaret, nextCaret);
      }
    });
  }
  function removeConversationRefFromDraft(conversationId: string) {
    if (locked) return;
    const nextText = removeConversationIdFromText(value, conversationId);
    if (nextText === value) return;
    resetHistoryNavigation();
    onChange(nextText, { start: 0, end: value.length, inputType: 'deleteContentBackward' });
    lastSelectionRef.current = { start: nextText.length, end: nextText.length };
  }
  function pickSlash(item: SlashCommandItem) {
    if (!slash || !slashCommands) return;
    const range = { start: slash.start, end: slash.start + 1 + slash.query.length };
    setSlash(null);
    slashDismissed.current = null;
    if (item.kind === 'native') {
      const next = insertSlashCommand(value, range, item.command.name);
      onChange(next.text);
      window.requestAnimationFrame(() => {
        const input = textareaElement.current;
        if (input && !input.disabled) {
          input.focus({ preventScroll: true });
          input.setSelectionRange(next.caret, next.caret);
        }
      });
      return;
    }
    if (item.kind === 'browse') {
      (slashCommands.onBrowseLibrary ?? onOpenResources)?.(range);
      return;
    }
    if (item.kind === 'resource') {
      slashCommands.onPickResource(item.selection, range);
      window.requestAnimationFrame(() => {
        const input = textareaElement.current;
        if (input && !input.disabled && !document.querySelector('[role="dialog"][aria-modal="true"]')) {
          input.focus({ preventScroll: true });
        }
      });
      return;
    }
    if (item.id === 'clear') {
      slashCommands.onRunCommand('clear');
      window.requestAnimationFrame(() => {
        const input = textareaElement.current;
        if (input && !input.disabled) { input.focus({ preventScroll: true }); input.setSelectionRange(0, 0); }
      });
      return;
    }
    const stripped = stripSlashToken(value, range);
    onChange(stripped.text);
    slashCommands.onRunCommand(item.id);
    window.requestAnimationFrame(() => {
      const input = textareaElement.current;
      if (input && !input.disabled && document.activeElement === input) {
        input.setSelectionRange(stripped.caret, stripped.caret);
      }
    });
  }
  function changeMentionKind(kind: MentionMenuKind) {
    setMentionKind(kind);
    setMention(current => current && { ...current, active: 0 });
    if (kind === 'files') fileMentions?.onOpen(mention?.query ?? '');
    else if (kind === 'members') mentions?.onOpen();
  }
  function moveMention(step: 1 | -1) {
    const enabled = effectiveMentionKind === 'files'
      ? fileOptions.map((_, index) => index)
      : effectiveMentionKind === 'conversations'
        ? conversationOptions.map((_, index) => index)
        : mentionOptions.flatMap((member, index) => member.available ? [index] : []);
    if (!enabled.length) return false;
    const position = enabled.indexOf(mentionActive);
    const next = enabled[position < 0 ? step > 0 ? 0 : enabled.length - 1 : (position + step + enabled.length) % enabled.length];
    setMention(current => current && { ...current, active: next });
    return true;
  }
  function moveSlash(step: 1 | -1) {
    if (!slashItems.length) return false;
    const next = slashActive < 0 ? (step > 0 ? 0 : slashItems.length - 1) : (slashActive + step + slashItems.length) % slashItems.length;
    setSlash(current => current && { ...current, active: next });
    return true;
  }

  const picker = useRef<HTMLInputElement>(null); const [dragging, setDragging] = useState(false);
  const takeFiles = (list: FileList | null | undefined) => { const files = [...(list ?? [])]; if (files.length && onAttachFiles && !locked) { onAttachFiles(files); return true; } return false; };
  const hasDraftContent = Boolean(value.trim() || hasAttachments);
  const ready = canSend && !sending && !locked && hasDraftContent && (editing !== undefined || intent === 'queue' || timing !== 'current' || currentAvailable);
  const currentStop = stopStatus ?? (stopping ? 'stopping' : undefined);
  const showProgressOrb = appPrefs.progressOrb && running;
  const resolvedOrbPhase: ProgressOrbPhase = progressOrbPhase ?? (currentStop ? 'idle' : sending ? 'streaming' : 'working');
  const hasStopControl = Boolean(canStop || currentStop);
  const stopDescription = currentStop === 'stopping' ? '正在停止' : currentStop === 'submitting' ? '正在请求停止' : currentStop === 'uncertain' ? '停止结果待核对' : stopLabel ?? '停止本轮';
  // While running with an empty draft, keep only the calm Stop button; reveal follow-up timing/queue/send once user types or attaches.
  const runningIdleBar = running && !hasDraftContent && editing === undefined;
  const showTimingPicker = editing === undefined && intent !== 'queue' && !!onTiming && !runningIdleBar && (running || timing === 'current');
  const showQueueToggle = editing === undefined && running && !!onIntent && !runningIdleBar;
  const showSendButton = !(runningIdleBar && hasStopControl);
  const timingBlocked = showTimingPicker && timing === 'current' && !currentAvailable;
  const activeMenuControls = mentionOpen && (
    effectiveMentionKind === 'files'
      ? fileOptions.length
      : effectiveMentionKind === 'conversations'
        ? conversationOptions.length
        : mentionOptions.length
  )
    ? `${id}-mentions`
    : slashOpen && slashItems.length
      ? `${id}-slash-list`
      : undefined;
  const activeMenuDescendant = mentionOpen && mentionActive >= 0
    ? `${id}-mention-${mentionActive}`
    : slashOpen && slashActive >= 0
      ? `${id}-slash-${slashActive}`
      : undefined;

  function insertWorkspaceFileReference(file: WorkspaceFileMatch) {
    if (locked) return;
    const input = textareaElement.current;
    const focused = typeof document !== 'undefined' && document.activeElement === input;
    const saved = lastSelectionRef.current;
    const rawStart = focused && input
      ? (input.selectionStart ?? value.length)
      : saved
        ? saved.start
        : value.length;
    const rawEnd = focused && input
      ? (input.selectionEnd ?? rawStart)
      : saved
        ? saved.end
        : rawStart;
    const selStart = Math.max(0, Math.min(rawStart, value.length));
    const selEnd = Math.max(selStart, Math.min(rawEnd, value.length));
    const prefixGap = selStart > 0 && !/\s/.test(value[selStart - 1]) ? ' ' : '';
    const baseText = value.slice(0, selStart) + prefixGap + value.slice(selEnd);
    const mentionStart = selStart + prefixGap.length;
    const next = insertMention(baseText, { start: mentionStart, end: mentionStart }, file.path);
    const fitsDraft = next.text.length <= 16000;
    const targetText = fitsDraft ? next.text : value;
    const targetCaret = fitsDraft ? next.caret : selEnd;

    resetHistoryNavigation();
    setMention(null);
    setSlash(null);
    setSnippetsOpen(false);
    setHistoryOpen(false);

    if (fileMentions) {
      if (!fileMentions.onPick(file, targetText)) return;
    } else if (fitsDraft) {
      onChange(targetText, { start: selStart, end: selEnd, inputType: 'insertText' });
    } else {
      return;
    }
    lastSelectionRef.current = { start: targetCaret, end: targetCaret };
    window.requestAnimationFrame(() => {
      const node = textareaElement.current;
      if (node && !node.disabled && !document.querySelector('[role="dialog"][aria-modal="true"]')) {
        node.focus({ preventScroll: true });
        node.setSelectionRange(targetCaret, targetCaret);
      }
    });
  }

  const handleComposerShortcutRef = useRef<(action: ComposerShortcutAction) => void>(() => {});
  handleComposerShortcutRef.current = (action: ComposerShortcutAction) => {
    const form = formRef.current;
    if (!isComposerInteractive(form, locked)) return;
    setMention(null);
    setSlash(null);
    setSnippetsOpen(false);
    setHistoryOpen(false);
    if (shortcutFrameRef.current !== null) {
      window.cancelAnimationFrame(shortcutFrameRef.current);
      shortcutFrameRef.current = null;
    }

    if (action === 'modelPicker') {
      if (onOpenModelPicker) {
        onOpenModelPicker();
        return;
      }
      const trigger =
        form!.querySelector<HTMLButtonElement>('.composer-unified-model:not(:disabled)')
        ?? form!.querySelector<HTMLButtonElement>('.composer-unified-empty:not(:disabled)')
        ?? form!.querySelector<HTMLButtonElement>('.composer-unified-agent:not(:disabled)')
        ?? [...form!.querySelectorAll<HTMLButtonElement>('.composer-bar-end button:not(:disabled)')].find(
          btn =>
            !btn.closest('.composer-tools, .composer-controls, .composer-context-wrap')
            && !btn.classList.contains('composer-effort-pill')
            && !btn.classList.contains('composer-queue-toggle')
            && !btn.classList.contains('composer-stop')
            && !btn.classList.contains('composer-send')
            && !btn.classList.contains('composer-context'),
        )
        ?? null;
      if (trigger) {
        trigger.focus({ preventScroll: true });
        trigger.click();
      }
      return;
    }

    if (action === 'cycleEffort') {
      if (onCycleEffort) {
        onCycleEffort();
        return;
      }
      const effortTrigger = form!.querySelector<HTMLButtonElement>('.composer-effort-pill:not(:disabled)');
      if (!effortTrigger) return;
      if (effortTrigger.getAttribute('aria-expanded') === 'true' && stepOpenEffortPopover()) {
        return;
      }
      effortTrigger.click();
      shortcutFrameRef.current = window.requestAnimationFrame(() => {
        shortcutFrameRef.current = null;
        if (!formRef.current?.isConnected) return;
        stepOpenEffortPopover();
      });
      return;
    }

    if (action === 'toggleMode') {
      if (onToggleMode) {
        onToggleMode();
        return;
      }
      const modeTrigger = form!.querySelector<HTMLButtonElement>('.composer-mode:not(:disabled)');
      if (!modeTrigger) return;
      const alternateMode = modeTrigger.dataset.mode === 'fine' ? 'automatic' : 'fine';
      const clickAlternateOption = () => {
        const popover = document.querySelector<HTMLElement>('.mode-popover');
        if (!popover || popover.closest('[hidden], [inert]')) return false;
        const option = popover.querySelector<HTMLButtonElement>(
          `[role="menuitemradio"][data-mode="${alternateMode}"]`,
        );
        if (!option || option.disabled || option.getAttribute('aria-disabled') === 'true') return false;
        option.click();
        return true;
      };
      if (modeTrigger.getAttribute('aria-expanded') === 'true' && clickAlternateOption()) {
        return;
      }
      modeTrigger.click();
      shortcutFrameRef.current = window.requestAnimationFrame(() => {
        shortcutFrameRef.current = null;
        if (!formRef.current?.isConnected) return;
        clickAlternateOption();
      });
    }
  };

  useEffect(() => {
    const onComposerShortcut = (event: Event) => {
      const detail = (event as CustomEvent<ComposerShortcutDetail | ComposerShortcutAction | undefined>).detail;
      const action = typeof detail === 'string' ? detail : detail?.action;
      if (action === 'modelPicker' || action === 'cycleEffort' || action === 'toggleMode') {
        handleComposerShortcutRef.current(action);
      }
    };
    const onDocumentKeyDown = (event: globalThis.KeyboardEvent) => {
      if (matchShortcut(event) !== 'cycleEffort') return;
      const form = formRef.current;
      if (!isComposerInteractive(form, locked)) return;
      const expandedEffort = form?.querySelector<HTMLButtonElement>('.composer-effort-pill[aria-expanded="true"]:not(:disabled)');
      if (!expandedEffort) return;
      if (stepOpenEffortPopover()) {
        event.preventDefault();
        event.stopPropagation();
      }
    };
    window.addEventListener(COMPOSER_SHORTCUT_EVENT, onComposerShortcut);
    document.addEventListener('keydown', onDocumentKeyDown, true);
    return () => {
      window.removeEventListener(COMPOSER_SHORTCUT_EVENT, onComposerShortcut);
      document.removeEventListener('keydown', onDocumentKeyDown, true);
      if (shortcutFrameRef.current !== null) {
        window.cancelAnimationFrame(shortcutFrameRef.current);
        shortcutFrameRef.current = null;
      }
    };
  }, [locked]);

  function insertMemberFromToolbox(member: TeamMember) {
    if (locked || !member.available) return;
    const input = textareaElement.current;
    const focused = typeof document !== 'undefined' && document.activeElement === input;
    const saved = lastSelectionRef.current;
    const rawStart = focused && input
      ? (input.selectionStart ?? value.length)
      : saved
        ? saved.start
        : value.length;
    const rawEnd = focused && input
      ? (input.selectionEnd ?? rawStart)
      : saved
        ? saved.end
        : rawStart;
    const selStart = Math.max(0, Math.min(rawStart, value.length));
    const selEnd = Math.max(selStart, Math.min(rawEnd, value.length));
    const prefixGap = selStart > 0 && !/\s/.test(value[selStart - 1]) ? ' ' : '';
    const baseText = value.slice(0, selStart) + prefixGap + value.slice(selEnd);
    const mentionStart = selStart + prefixGap.length;
    const next = insertMention(baseText, { start: mentionStart, end: mentionStart }, member.label);
    if (next.text.length > 16000) return;

    resetHistoryNavigation();
    setMention(null);
    setSlash(null);
    setSnippetsOpen(false);
    setHistoryOpen(false);

    const span = { start: mentionStart, end: mentionStart + 1 + member.label.length };
    if (mentions) {
      if (!mentions.onPick(member, next.text, span)) return;
    } else {
      onChange(next.text, { start: selStart, end: selEnd, inputType: 'insertText' });
    }
    lastSelectionRef.current = { start: next.caret, end: next.caret };
    window.requestAnimationFrame(() => {
      const node = textareaElement.current;
      if (node && !node.disabled && !document.querySelector('[role="dialog"][aria-modal="true"]')) {
        node.focus({ preventScroll: true });
        node.setSelectionRange(next.caret, next.caret);
      }
    });
  }

  function insertSnippet(snippet: PromptSnippet) {
    if (locked) return;
    const hadDraft = value.trim().length > 0;
    const inserted = buildSnippetInsertion(value, snippet.body);
    resetHistoryNavigation();
    setSnippetsOpen(false);
    setHistoryOpen(false);
    setMention(null);
    setSlash(null);
    onChange(inserted.text);
    lastSelectionRef.current = { start: inserted.selectionStart, end: inserted.selectionEnd };
    window.requestAnimationFrame(() => {
      const input = textareaElement.current;
      if (input && !input.disabled) {
        input.focus({ preventScroll: true });
        input.setSelectionRange(inserted.selectionStart, inserted.selectionEnd);
        if (hadDraft && !inserted.hasPlaceholder) input.scrollTop = input.scrollHeight;
      }
    });
  }

  function insertHistoryEntry(text: string) {
    const hadDraft = value.trim().length > 0;
    const inserted = buildSnippetInsertion(value, text);
    resetHistoryNavigation();
    setHistoryOpen(false);
    setSnippetsOpen(false);
    setMention(null);
    setSlash(null);
    onChange(inserted.text);
    window.requestAnimationFrame(() => {
      const input = textareaElement.current;
      if (input && !input.disabled) {
        input.focus({ preventScroll: true });
        input.setSelectionRange(inserted.selectionStart, inserted.selectionEnd);
        if (hadDraft && !inserted.hasPlaceholder) input.scrollTop = input.scrollHeight;
      }
    });
  }

  function handleDeleteHistoryEntry(entryId: string) {
    deletePromptHistoryEntry(
      resolvedHistoryScope,
      entryId,
      historyScope === 'project' ? historyProjectId : undefined,
    );
    historyEntriesRef.current = loadPromptHistory(resolvedHistoryScope);
    setHistoryRevision(rev => rev + 1);
  }

  function handleClearHistory() {
    clearPromptHistory(
      resolvedHistoryScope,
      historyScope === 'project' ? historyProjectId : undefined,
    );
    historyEntriesRef.current = loadPromptHistory(resolvedHistoryScope);
    resetHistoryNavigation();
    setHistoryRevision(rev => rev + 1);
  }

  function applyHistoryText(nextText: string, caret: number, anchor: 'start' | 'end' | null) {
    lastHistoryAppliedRef.current = nextText;
    historyRecallAnchorRef.current = anchor;
    setMention(null);
    setSlash(null);
    onChange(nextText);
    window.requestAnimationFrame(() => {
      const input = textareaElement.current;
      if (input && !input.disabled && input.value === nextText) {
        input.setSelectionRange(caret, caret);
      }
    });
  }

  function handlePromptHistoryKey(event: KeyboardEvent<HTMLTextAreaElement>): boolean {
    if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return false;
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey || event.defaultPrevented) return false;
    if (locked || mentionOpen || slashOpen || snippetsOpen || historyOpen) return false;

    const input = event.currentTarget;
    const selStart = input.selectionStart ?? 0;
    const selEnd = input.selectionEnd ?? 0;
    if (selStart !== selEnd) return false;

    const isMultiline = value.includes('\n');
    const onFirstLine = !value.slice(0, selStart).includes('\n');
    const onLastLine = !value.slice(selEnd).includes('\n');
    const inHistory = historyIndexRef.current >= 0;

    if (event.key === 'ArrowUp') {
      if (!inHistory) {
        const isEmpty = value.trim() === '';
        if (!(selStart === 0 || (isEmpty && onFirstLine))) return false;
        const entries = loadPromptHistory(resolvedHistoryScope);
        historyEntriesRef.current = entries;
        if (!entries.length) return false;
        draftBeforeHistoryRef.current = value;
        draftCaretBeforeHistoryRef.current = selStart;
        historyIndexRef.current = 0;
        const nextText = entries[0];
        const nextMultiline = nextText.includes('\n');
        event.preventDefault();
        applyHistoryText(nextText, nextMultiline ? 0 : nextText.length, nextMultiline ? 'start' : 'end');
        return true;
      }

      if (isMultiline && !onFirstLine) return false;
      const entries = historyEntriesRef.current;
      if (!entries.length) return false;
      if (historyIndexRef.current < entries.length - 1) {
        historyIndexRef.current += 1;
        const nextText = entries[historyIndexRef.current];
        const nextMultiline = nextText.includes('\n');
        event.preventDefault();
        applyHistoryText(nextText, nextMultiline ? 0 : nextText.length, nextMultiline ? 'start' : 'end');
        return true;
      }
      if (selStart === 0 || !isMultiline) {
        event.preventDefault();
        return true;
      }
      return false;
    }

    if (!inHistory) return false;
    const atRecallStart = selStart === 0 && historyRecallAnchorRef.current === 'start';
    if (isMultiline && !onLastLine && !atRecallStart) return false;

    const entries = historyEntriesRef.current;
    event.preventDefault();
    if (historyIndexRef.current > 0) {
      historyIndexRef.current -= 1;
      const nextText = entries[historyIndexRef.current];
      const nextMultiline = nextText.includes('\n');
      applyHistoryText(nextText, nextMultiline ? 0 : nextText.length, nextMultiline ? 'start' : 'end');
      return true;
    }

    const restored = draftBeforeHistoryRef.current;
    const restoredCaret = Math.min(draftCaretBeforeHistoryRef.current, restored.length);
    resetHistoryNavigation();
    setMention(null);
    setSlash(null);
    onChange(restored);
    window.requestAnimationFrame(() => {
      const node = textareaElement.current;
      if (node && !node.disabled && node.value === restored) {
        node.setSelectionRange(restoredCaret, restoredCaret);
      }
    });
    return true;
  }

  function triggerSend() {
    if (!ready) return;
    const trimmed = value.trim();
    if (trimmed && !isBareBtwCommand(trimmed) && parseBtwCommand(trimmed) === null) {
      historyEntriesRef.current = recordPromptHistory(resolvedHistoryScope, trimmed, {
        conversationId: evidence?.owner.conversation_id,
      });
      setHistoryRevision(rev => rev + 1);
    }
    resetHistoryNavigation();
    setSnippetsOpen(false);
    setHistoryOpen(false);
    onSend();
  }

  function toggleSnippets() {
    if (snippetsOpen) {
      closeSnippets(true);
    } else {
      setMention(null);
      setSlash(null);
      setHistoryOpen(false);
      setSnippetsOpen(true);
    }
  }

  function toggleHistory() {
    if (historyOpen) {
      closeHistory();
    } else {
      setMention(null);
      setSlash(null);
      setSnippetsOpen(false);
      setHistoryRevision(rev => rev + 1);
      setHistoryOpen(true);
    }
  }

  function insertBtwPrefix() {
    if (locked) return;
    resetHistoryNavigation();
    setMention(null);
    setSlash(null);
    setSnippetsOpen(false);
    setHistoryOpen(false);

    let nextText = value;
    if (!/^\s*\/btw(?:\s|$)/i.test(value)) {
      const trimmedLead = value.trimStart();
      const rawNext = trimmedLead.length > 0 ? `/btw ${trimmedLead}` : '/btw ';
      nextText = rawNext.length > 16000 ? rawNext.slice(0, 16000) : rawNext;
      onChange(nextText, { start: 0, end: value.length, inputType: 'insertText' });
    }
    const caret = nextText.length;
    lastSelectionRef.current = { start: caret, end: caret };
    window.requestAnimationFrame(() => {
      const input = textareaElement.current;
      if (input && !input.disabled && !document.querySelector('[role="dialog"][aria-modal="true"]')) {
        input.focus({ preventScroll: true });
        input.setSelectionRange(caret, caret);
      }
    });
  }

  function clearBtwPrefix() {
    if (locked) return;
    const stripped = value.replace(/^\s*\/btw(?:\s+|$)/i, '');
    resetHistoryNavigation();
    setMention(null);
    setSlash(null);
    onChange(stripped, { start: 0, end: value.length, inputType: 'deleteContentBackward' });
    lastSelectionRef.current = { start: stripped.length, end: stripped.length };
    window.requestAnimationFrame(() => {
      const input = textareaElement.current;
      if (input && !input.disabled) {
        input.focus({ preventScroll: true });
        input.setSelectionRange(stripped.length, stripped.length);
      }
    });
  }

  const hasCustomToolbox = Boolean(renderToolbox || toolboxControl);
  const btwSupported = Boolean(slashCommands && !slashCommands.disabledCommands?.btw);
  const isBtwDraft = btwSupported && !locked && editing === undefined && (isBareBtwCommand(value) || parseBtwCommand(value) !== null);
  const showQuickBtwPill = btwSupported && !teamControl && !runningIdleBar && editing === undefined;
  const resolvedContextIndicator = contextIndicator !== undefined
    ? (typeof contextIndicator === 'string' || typeof contextIndicator === 'number'
      ? <span className="composer-context" role="note">{contextIndicator}</span>
      : contextIndicator)
    : context
      ? <ComposerContextIndicator context={context} usage={usage}/>
      : null;
  const hasStudioControls = Boolean(workspaceControl || modeControl || resolvedContextIndicator);
  const toolboxActions: ComposerToolboxActions = {
    triggerAttach: () => {
      if (!locked && !attaching) picker.current?.click();
    },
    attaching,
    locked,
    insertMember: insertMemberFromToolbox,
    insertSnippet,
    insertBtw: insertBtwPrefix,
    openSnippetsManager: () => {
      if (locked) return;
      setMention(null);
      setSlash(null);
      setHistoryOpen(false);
      setSnippetsOpen(true);
    },
    openHistory: () => {
      if (locked) return;
      setMention(null);
      setSlash(null);
      setSnippetsOpen(false);
      setHistoryRevision(rev => rev + 1);
      setHistoryOpen(true);
    },
  };

  function submit(event: FormEvent) { event.preventDefault(); triggerSend(); }
  return <form ref={formRef} className="chat-composer chat-composer-compact" onSubmit={submit}>
    {error && <div className="composer-error" role="alert"><span>{error}<ErrorDetail text={errorDetail} summary={error}/></span>{onRetry && <button type="button" className="text-button" onClick={onRetry} disabled={sending}>{retryLabel ?? '重试原请求'}</button>}</div>}
    <div
      className={`composer-nested-shell${locked ? ' locked' : ''}${dragging ? ' dragging' : ''}`}
      data-running={running || undefined}
      data-studio={hasStudioControls || undefined}
      onDragOver={event => {
        if (locked) return;
        if (
          hasTransferType(event.dataTransfer, PRISMLAB_WORKSPACE_FILE_MIME)
          || hasTransferType(event.dataTransfer, PRISMLAB_CONVERSATION_REF_MIME)
        ) {
          event.preventDefault();
          if (event.dataTransfer) event.dataTransfer.dropEffect = 'copy';
          setDragging(true);
          return;
        }
        if (onAttachFiles && hasTransferType(event.dataTransfer, 'Files')) {
          event.preventDefault();
          setDragging(true);
        }
      }}
      onDragLeave={event => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDragging(false); }}
      onDrop={event => {
        setDragging(false);
        if (locked) return;
        const rawConversationDrop = event.dataTransfer?.getData(PRISMLAB_CONVERSATION_REF_MIME);
        if (rawConversationDrop) {
          const droppedConversation = parseConversationClipboardRef(rawConversationDrop);
          if (droppedConversation) {
            event.preventDefault();
            event.stopPropagation();
            insertConversationReferenceAtCaret(droppedConversation);
            return;
          }
        }
        const rawWorkspaceFile = event.dataTransfer?.getData(PRISMLAB_WORKSPACE_FILE_MIME);
        if (rawWorkspaceFile) {
          event.preventDefault();
          event.stopPropagation();
          const dropped = parseDroppedWorkspaceFile(rawWorkspaceFile);
          if (dropped) insertWorkspaceFileReference(dropped);
          return;
        }
        if (takeFiles(event.dataTransfer?.files)) event.preventDefault();
      }}
    >
      <div
        className={`composer-input-wrap${locked ? ' locked' : ''}${dragging ? ' dragging' : ''}`}
        data-running={running || undefined}
        data-toolbox={hasCustomToolbox ? 'true' : undefined}
        data-btw-mode={isBtwDraft ? 'true' : undefined}
      >
        {mentionOpen && <MentionMenu id={id} status={mentions?.status ?? 'unstarted'} total={mentions?.members?.length ?? 0} options={mentionOptions} active={mentionActive} onPick={pickMention} onActive={index => setMention(current => current && { ...current, active: index })} kind={effectiveMentionKind} onKind={changeMentionKind} showMembers={Boolean(mentions || (!fileMentions && !hasConversationMentions))} files={fileMentions && { ...fileMentions, items: fileOptions, onRetry: () => fileMentions.onOpen(mention.query, true) }} onPickFile={pickFile} conversations={hasConversationMentions ? { items: conversationOptions, total: selectableConversations.length, currentProjectId } : undefined} onPickConversation={pickConversation}/>}
        {slashOpen && slash && slashCommands && <SlashCommandMenu id={id} query={slash.query} items={slashItems} active={slashActive} status={slashCommands.status} runtimeLabel={slashCommands.runtimeLabel} onPick={pickSlash} onActive={index => setSlash(current => current && { ...current, active: index })}/>}
        {snippetsOpen && !locked && <PromptSnippetsPopover id={`${id}-snippets-popover`} currentDraft={value} triggerRef={effectiveSnippetsTriggerRef} onInsert={insertSnippet} onClose={closeSnippets}/>}
        {historyOpen && !locked && <PromptHistoryPopover
          id={`${id}-history-popover`}
          open={historyOpen}
          onClose={closeHistory}
          entries={historyPopoverEntries}
          scope={historyScope}
          onScopeChange={historyProjectId ? setHistoryScope : undefined}
          onSelect={insertHistoryEntry}
          onDelete={handleDeleteHistoryEntry}
          onClear={handleClearHistory}
          triggerRef={effectiveHistoryTriggerRef}
        />}
        {editing !== undefined && <div className="composer-editing" role="status"><span>正在编辑第 {editing + 1} 条待发送草稿</span><button type="button" onClick={onCancelEdit} disabled={locked}>取消编辑</button></div>}
        {isBtwDraft && (
          <div className="composer-btw-mode-cue">
            <MessageCircle size={12} strokeWidth={1.75} aria-hidden="true"/>
            <span className="composer-btw-mode-tag">/btw</span>
            <span className="composer-btw-mode-text">旁路提问</span>
            <button
              type="button"
              className="composer-btw-mode-clear"
              aria-label="取消旁路提问"
              title="取消旁路提问"
              onClick={clearBtwPrefix}
            >
              <X size={12} strokeWidth={1.75} aria-hidden="true"/>
            </button>
          </div>
        )}
        {attachments ? <div className="composer-attachments-tray">{attachments}</div> : null}
        {detectedConversationIds.length > 0 && (
          <div className="composer-conversation-refs" role="group" aria-label="已识别站内对话">
            <span className="composer-conversation-refs-label">已识别站内对话</span>
            <div className="composer-conversation-refs-list">
              {detectedConversationIds.map(convId => {
                const info = conversationRefLookup?.(convId)
                  ?? availableConversationMap.get(convId)
                  ?? pastedConversationCacheRef.current.get(convId)
                  ?? resolvedConversationCacheRef.current.get(convId)
                  ?? null;
                const chipState = info
                  ? 'resolved'
                  : onResolveConversationRef && !resolvedConversationCacheRef.current.has(convId)
                    ? 'loading'
                    : 'missing';
                return (
                  <ConversationRefChip
                    key={convId}
                    conversationId={convId}
                    info={info}
                    state={chipState}
                    currentProjectId={currentProjectId}
                    onOpenConversation={onOpenConversationRef}
                    onRemove={() => removeConversationRefFromDraft(convId)}
                    removeDisabled={locked}
                  />
                );
              })}
            </div>
          </div>
        )}
        <label htmlFor={id} className="sr-only">发送给主控的消息</label>
        <textarea ref={setTextareaRef} id={id} rows={1} maxLength={16000} value={value} disabled={locked} aria-describedby={disabledReason ? `${id}-help` : undefined}
          aria-autocomplete={mentions || fileMentions || hasConversationMentions || slashCommands ? 'list' : undefined} aria-controls={activeMenuControls} aria-activedescendant={activeMenuDescendant}
          placeholder={initializing ? '输入你的目标或问题…' : editing !== undefined ? '修改待发送草稿…（Enter 保存）' : running && intent === 'queue' ? '执行中：输入后按 Enter 放入待发送区…' : coordinatorLabel ? '描述目标或继续讨论…' : '描述你的目标…'}
          onChange={event => {
            if (historyIndexRef.current >= 0) resetHistoryNavigation();
            if (snippetsOpen) setSnippetsOpen(false);
            if (historyOpen) setHistoryOpen(false);
            const next = event.target.value; const inputType = (event.nativeEvent as InputEvent).inputType ?? beforeEdit.current?.inputType;
            lastSelectionRef.current = { start: event.target.selectionStart ?? next.length, end: event.target.selectionEnd ?? next.length };
            onChange(next, { ...beforeEdit.current, inputType }); beforeEdit.current = undefined;
            const end = event.target.selectionStart;
            if (!slashCommands && !composing.current && next[end - 1] === '/' && (end === 1 || /\s/.test(next[end - 2])) && next.length === value.length + 1) onOpenResources?.({ start: end - 1, end });
            trackTriggers(event.target);
          }}
          onBeforeInput={event => { const input = event.currentTarget; beforeEdit.current = { start: input.selectionStart, end: input.selectionEnd, inputType: (event.nativeEvent as InputEvent).inputType ?? beforeEdit.current?.inputType }; }}
          onCompositionStart={() => { composing.current = true; }}
          onCompositionEnd={event => { composing.current = false; trackTriggers(event.currentTarget); }}
          onSelect={event => {
            lastSelectionRef.current = { start: event.currentTarget.selectionStart ?? value.length, end: event.currentTarget.selectionEnd ?? value.length };
            trackTriggers(event.currentTarget);
          }}
          onClick={event => {
            historyRecallAnchorRef.current = null;
            lastSelectionRef.current = { start: event.currentTarget.selectionStart ?? value.length, end: event.currentTarget.selectionEnd ?? value.length };
            trackTriggers(event.currentTarget);
          }}
          onBlur={event => {
            lastSelectionRef.current = { start: event.currentTarget.selectionStart ?? value.length, end: event.currentTarget.selectionEnd ?? value.length };
            setMention(null);
            setSlash(null);
            pageScrollRef.current?.releaseActiveKey();
          }}
          onPaste={event => {
            const clipboard = event.clipboardData;
            const rawConversationRef = clipboard?.getData(PRISMLAB_CONVERSATION_REF_MIME);
            if (rawConversationRef) {
              const parsedRef = parseConversationClipboardRef(rawConversationRef);
              if (parsedRef) {
                pastedConversationCacheRef.current.set(parsedRef.conversationId, parsedRef);
                setConversationRefTick(tick => tick + 1);
                const plainText = clipboard?.getData('text/plain') ?? '';
                if (!plainText && !locked) {
                  event.preventDefault();
                  insertConversationReferenceAtCaret(parsedRef);
                  return;
                }
              }
            }
            const directFiles = [...(clipboard?.files ?? [])];
            const rich = extractRichPaste(clipboard);
            const combinedFiles = [...directFiles, ...rich.imageFiles];
            if (directFiles.length > 0 && onAttachFiles && !locked) {
              onAttachFiles(combinedFiles);
            } else if (directFiles.length === 0 && onAttachFiles && !locked) {
              const plainText = clipboard?.getData('text/plain') ?? '';
              if (shouldAttachLongPaste(plainText, value.length)) {
                event.preventDefault();
                const textFile = createPastedTextFile(plainText);
                onAttachFiles(rich.imageFiles.length > 0 ? [...rich.imageFiles, textFile] : [textFile]);
                publishToast({
                  message: `粘贴内容较长（${plainText.length.toLocaleString()} 字），已转为文本附件`,
                  tone: 'info',
                  durationMs: 3200,
                });
                return;
              }
              if (rich.imageFiles.length > 0) {
                onAttachFiles(rich.imageFiles);
              }
            }
            if (rich.markdown && !locked) {
              event.preventDefault();
              const input = event.currentTarget;
              const start = input.selectionStart ?? value.length;
              const end = input.selectionEnd ?? value.length;
              const rawNext = `${value.slice(0, start)}${rich.markdown}${value.slice(end)}`;
              const nextText = rawNext.length > 16000 ? rawNext.slice(0, 16000) : rawNext;
              const nextCaret = Math.min(start + rich.markdown.length, nextText.length);
              if (historyIndexRef.current >= 0) resetHistoryNavigation();
              if (snippetsOpen) setSnippetsOpen(false);
              if (historyOpen) setHistoryOpen(false);
              lastSelectionRef.current = { start: nextCaret, end: nextCaret };
              onChange(nextText, { start, end, inputType: 'insertFromPaste' });
              window.requestAnimationFrame(() => {
                const node = textareaElement.current;
                if (node && !node.disabled) {
                  node.focus({ preventScroll: true });
                  node.setSelectionRange(nextCaret, nextCaret);
                  trackTriggers(node);
                }
              });
              return;
            }
            if (combinedFiles.length > 0 && onAttachFiles && !locked) {
              event.preventDefault();
            }
          }}
          onKeyUp={event => { pageScrollRef.current?.handleKeyUp(event.key); }}
          onKeyDown={event => {
            if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'z') beforeEdit.current = { inputType: event.shiftKey ? 'historyRedo' : 'historyUndo' };
            if (event.ctrlKey && event.key.toLowerCase() === 'y') beforeEdit.current = { inputType: 'historyRedo' };
            if (event.key === 'ArrowLeft' || event.key === 'ArrowRight' || event.key === 'Home' || event.key === 'End') {
              historyRecallAnchorRef.current = null;
            }
            const imeActive = event.nativeEvent.isComposing || composing.current || event.keyCode === 229;
            if (!locked && !imeActive && isPrimaryModifier(event) && !event.altKey && !event.shiftKey && event.key.toLowerCase() === 'r') {
              event.preventDefault();
              toggleHistory();
              return;
            }
            if (!locked && !imeActive) {
              const composerShortcut = matchShortcut(event.nativeEvent);
              if (composerShortcut === 'modelPicker' || composerShortcut === 'cycleEffort' || composerShortcut === 'toggleMode') {
                event.preventDefault();
                event.stopPropagation();
                handleComposerShortcutRef.current(composerShortcut);
                return;
              }
            }
            // While an IME composes, every key belongs to the IME, so popovers ignore it.
            if (mentionOpen && !imeActive) {
              if ((event.key === 'ArrowDown' || event.key === 'ArrowUp') && moveMention(event.key === 'ArrowDown' ? 1 : -1)) { event.preventDefault(); return; }
              const hasActiveMention = effectiveMentionKind === 'files'
                ? !!fileOptions[mentionActive]
                : effectiveMentionKind === 'conversations'
                  ? !!conversationOptions[mentionActive]
                  : Boolean(mentionOptions[mentionActive]?.available);
              if (((event.key === 'Enter' && !event.shiftKey) || event.key === 'Tab' && !event.shiftKey) && hasActiveMention) {
                event.preventDefault();
                if (effectiveMentionKind === 'files') pickFile(fileOptions[mentionActive]);
                else if (effectiveMentionKind === 'conversations') pickConversation(conversationOptions[mentionActive]);
                else pickMention(mentionOptions[mentionActive]);
                return;
              }
              if (event.key === 'Enter' && !event.shiftKey) { event.preventDefault(); dismissed.current = mention.start; setMention(null); return; }
              if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); dismissed.current = mention.start; setMention(null); return; }
            }
            if (slashOpen && !imeActive) {
              if ((event.key === 'ArrowDown' || event.key === 'ArrowUp') && moveSlash(event.key === 'ArrowDown' ? 1 : -1)) { event.preventDefault(); return; }
              if (((event.key === 'Enter' && !event.shiftKey) || (event.key === 'Tab' && !event.shiftKey)) && slashActive >= 0 && slashItems[slashActive]) {
                event.preventDefault();
                pickSlash(slashItems[slashActive]);
                return;
              }
              if (event.key === 'Enter' && !event.shiftKey) { event.preventDefault(); slashDismissed.current = slash.start; setSlash(null); return; }
              if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); slashDismissed.current = slash.start; setSlash(null); return; }
            }
            if (!mentionOpen && !slashOpen && !imeActive) {
              if (handlePromptHistoryKey(event)) return;
              const pageKey = getTimelinePageScrollKey({
                altKey: event.altKey,
                ctrlKey: event.ctrlKey,
                defaultPrevented: event.defaultPrevented,
                isComposing: event.nativeEvent.isComposing || composing.current,
                key: event.key,
                keyCode: event.keyCode,
                metaKey: event.metaKey,
                shiftKey: event.shiftKey,
              }, event.currentTarget);
              if (pageKey) {
                event.preventDefault();
                pageScrollRef.current?.handleKeyDown(pageKey);
                return;
              }
            }
            if (event.key === 'Enter' && !event.shiftKey && !imeActive) {
              event.preventDefault(); triggerSend();
            }
          }}/>
        {timingBlocked && <div className="composer-timing-warning" role="status">
          <span>当前轮暂不可插入，草稿已保留。</span>
          <button type="button" className="text-button" disabled={locked} onClick={() => onTiming?.('next')}>切回下轮</button>
        </div>}
        {onAttachFiles && <input ref={picker} type="file" multiple hidden onChange={event => { takeFiles(event.target.files); event.target.value = ''; }}/>}
        <div className={`composer-toolbar composer-card-bar${selectors ? ' has-selectors' : ''}${hasCustomToolbox ? ' has-toolbox' : ''}`} data-running-idle={runningIdleBar ? 'true' : undefined}>
          {hasCustomToolbox ? (
            <>
              {/* Calm utility controls on the left; Agent·Model·Effort + generation controls on the right. */}
              <div ref={toolboxAnchorRef} className="composer-bar-start">
                <span className="composer-toolbox-slot">
                  {renderToolbox ? renderToolbox(toolboxActions) : toolboxControl}
                </span>
                {modeControl}
                {wakeupControl}
                {workspaceControl}
                {teamControl}
                {showQuickBtwPill && (
                  <button
                    type="button"
                    className="composer-tray-btn composer-btw-quick-insert"
                    disabled={locked}
                    aria-label="插入旁路提问 /btw"
                    title="旁路提问（/btw）"
                    onClick={insertBtwPrefix}
                  >
                    <MessageCircle size={12} strokeWidth={1.75} aria-hidden="true"/>
                    <span>旁路 /btw</span>
                  </button>
                )}
              </div>
              <div className="composer-bar-end">
                {resolvedContextIndicator}
                {selectors}
                {showTimingPicker && <MessageTimingPicker compact value={timing} onChange={onTiming!} currentAvailable={currentAvailable} disabled={locked}/>}
                {showQueueToggle && <button type="button" className="composer-queue-toggle" aria-pressed={intent === 'queue'} disabled={locked} onClick={() => onIntent!(intent === 'queue' ? 'supplement' : 'queue')} title="暂存待发"><ListPlus size={12} strokeWidth={1.75} aria-hidden/><span>暂存待发</span></button>}
                <div className="composer-controls">
                  {showProgressOrb && <ProgressOrb active={running && !currentStop} phase={resolvedOrbPhase}/>}
                  {hasStopControl && <button type="button" className="button secondary small composer-stop" data-running={running && !currentStop ? 'true' : undefined} onClick={onStop} disabled={!canStop || !!currentStop} aria-label={stopDescription} title={stopDescription}>{currentStop && currentStop !== 'uncertain' ? <LoaderCircle size={15} strokeWidth={1.75} className="spin" aria-hidden="true"/> : <Square size={11} strokeWidth={2} fill="currentColor" aria-hidden="true"/>}<span className="sr-only">{currentStop === 'stopping' ? '停止中' : currentStop === 'submitting' ? '请求中' : currentStop === 'uncertain' ? '待核对' : stopLabel ?? '停止本轮'}</span></button>}
                  {showSendButton && <Hint label={editing !== undefined ? '保存编辑（Enter）' : intent === 'queue' && running ? '加入待发送（Enter）' : '发送（Enter）'}><button type="submit" className="composer-send" disabled={!ready} aria-label={sending ? '正在发送消息' : editing !== undefined ? '保存待发送草稿' : intent === 'queue' && running ? '加入待发送队列' : '发送消息'}>{sending ? <LoaderCircle size={16} strokeWidth={1.75} className="spin" aria-hidden/> : <ArrowUp size={16} strokeWidth={1.75} aria-hidden/>}</button></Hint>}
                </div>
              </div>
            </>
          ) : (
            <>
              <div ref={toolboxAnchorRef} className="composer-bar-start">
                {!selectors && <span className="composer-recipient" title={coordinatorLabel}><span/>{initializing ? '正在载入主控…' : coordinatorLabel ?? '尚未选择主控'}</span>}
                {modeControl}
                {wakeupControl}
                {workspaceControl}
                {teamControl}
                {showQuickBtwPill && (
                  <button
                    type="button"
                    className="composer-tray-btn composer-btw-quick-insert"
                    disabled={locked}
                    aria-label="插入旁路提问 /btw"
                    title="旁路提问（/btw）"
                    onClick={insertBtwPrefix}
                  >
                    <MessageCircle size={12} strokeWidth={1.75} aria-hidden="true"/>
                    <span>旁路 /btw</span>
                  </button>
                )}
              </div>
              <div className="composer-bar-end">
                {resolvedContextIndicator}
                {selectors}
                <div className="composer-tools">
                  {onAttachFiles && <button type="button" className="composer-resource composer-attach" aria-label="添加附件" title="添加附件" disabled={locked || attaching} onClick={() => picker.current?.click()}>{attaching ? <LoaderCircle size={16} strokeWidth={1.75} className="spin" aria-hidden/> : <Paperclip size={16} strokeWidth={1.75} aria-hidden/>}</button>}
                  {onOpenResources && <button type="button" className="composer-resource composer-resource-btn" aria-label="添加资源" onClick={() => onOpenResources()} disabled={locked} title="添加资源（/）"><Puzzle size={16} strokeWidth={1.75} aria-hidden/></button>}
                  <button ref={snippetsTriggerRef} type="button" className="composer-resource composer-snippets-trigger" aria-label="提示词模板" aria-haspopup="dialog" aria-expanded={snippetsOpen} aria-controls={snippetsOpen ? `${id}-snippets-popover` : undefined} disabled={locked} title="提示词模板" onClick={toggleSnippets}><BookMarked size={16} strokeWidth={1.75} aria-hidden="true"/></button>
                  <button ref={historyTriggerRef} type="button" className="composer-resource composer-history-trigger" aria-label="输入历史" aria-haspopup="dialog" aria-expanded={historyOpen} aria-controls={historyOpen ? `${id}-history-popover` : undefined} disabled={locked} title="输入历史（Ctrl+R）" onClick={toggleHistory}><History size={16} strokeWidth={1.75} aria-hidden="true"/></button>
                </div>
                <div className="composer-controls">
                  {showTimingPicker && <MessageTimingPicker compact value={timing} onChange={onTiming!} currentAvailable={currentAvailable} disabled={locked}/>}
                  {showQueueToggle && <button type="button" className="composer-queue-toggle" aria-pressed={intent === 'queue'} disabled={locked} onClick={() => onIntent!(intent === 'queue' ? 'supplement' : 'queue')} title="暂存待发"><ListPlus size={12} strokeWidth={1.75} aria-hidden/><span>暂存待发</span></button>}
                  {showProgressOrb && <ProgressOrb active={running && !currentStop} phase={resolvedOrbPhase}/>}
                  {hasStopControl && <button type="button" className="button secondary small composer-stop" data-running={running && !currentStop ? 'true' : undefined} onClick={onStop} disabled={!canStop || !!currentStop} aria-label={stopDescription} title={stopDescription}>{currentStop && currentStop !== 'uncertain' ? <LoaderCircle size={15} strokeWidth={1.75} className="spin" aria-hidden="true"/> : <Square size={11} strokeWidth={2} fill="currentColor" aria-hidden="true"/>}<span className="sr-only">{currentStop === 'stopping' ? '停止中' : currentStop === 'submitting' ? '请求中' : currentStop === 'uncertain' ? '待核对' : stopLabel ?? '停止本轮'}</span></button>}
                  {showSendButton && <Hint label={editing !== undefined ? '保存编辑（Enter）' : intent === 'queue' && running ? '加入待发送（Enter）' : '发送（Enter）'}><button type="submit" className="composer-send" disabled={!ready} aria-label={sending ? '正在发送消息' : editing !== undefined ? '保存待发送草稿' : intent === 'queue' && running ? '加入待发送队列' : '发送消息'}>{sending ? <LoaderCircle size={16} strokeWidth={1.75} className="spin" aria-hidden/> : <ArrowUp size={16} strokeWidth={1.75} aria-hidden/>}</button></Hint>}
                </div>
              </div>
            </>
          )}
        </div>
      </div>
    </div>
    {disabledReason && <p id={`${id}-help`} className={hideHelp ? 'sr-only' : 'composer-footnote'}>{disabledReason}</p>}
  </form>;
}

import {
  memo,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent,
} from 'react';
import {
  Archive,
  ArchiveRestore,
  Bot,
  CalendarClock,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  CircleAlert,
  CircleCheck,
  CirclePause,
  ClipboardCopy,
  ClipboardList,
  Copy,
  Download,
  Ellipsis,
  Folder,
  FolderOpen,
  FolderPlus,
  GitFork,
  Library,
  LoaderCircle,
  MessageSquarePlus,
  PanelLeftClose,
  PanelLeftOpen,
  PencilLine,
  Pin,
  PinOff,
  Plus,
  RefreshCw,
  Search,
  Settings,
  SquarePen,
  Star,
  Trash2,
  Users,
  X,
} from 'lucide-react';
import {
  useDesktopDragRegion,
  useNativeDesktopControls,
} from './IntegratedTitlebar';
import { asApiError, newId, type ApiClient } from '../api';
import AgentAvatar from '../chat/AgentAvatar';
import { composingKey } from '../chat/ComposerSelectors';
import { displayPath } from '../chat/labels';
import { projectHue, projectMonogram } from '../chat/projectMonogram';
import type { ConversationSummary, Project } from '../chat/types';
import { CONVERSATION_STATUS } from '../conversations/presentation';
import { shortcutLabel } from '../search/commands';
import { Button, Hint, IconButton, Modal, ModalFooter, Prism, TextButton, publishToast } from '../ui';
import AppUpdateControl from './AppUpdateControl';
import NativeQuotaRing, { type NativeQuotaRingApi } from '../processes/NativeQuotaRing';
import { ConnectionState, type Connection } from './Connection';
import type { Appearance } from './useAppearance';
import {
  extractProblemMessage,
  formatCompactRelativeTime,
  normalizeConversationStatus,
  readLastActiveTarget,
  saveLastActiveTarget,
  useMultiProjectTree,
  type LastActiveTarget,
  type MultiProjectTreeApi,
  type TreeProjectNode,
} from './useMultiProjectTree';

export {
  formatCompactRelativeTime,
  readLastActiveTarget,
  saveLastActiveTarget,
  type LastActiveTarget,
};

export type SidebarUtilityRoute =
  | 'automations'
  | 'teams'
  | 'task-center'
  | 'monitor'
  | 'usage'
  | 'tasks'
  | 'templates'
  | 'sessions'
  | 'workspace'
  | 'materials'
  | 'resources'
  | 'settings';

const TASK_CENTER_ROUTES: ReadonlySet<SidebarRoute> = new Set([
  'task-center',
  'tasks',
  'monitor',
  'usage',
  'templates',
  'sessions',
  'workspace',
  'materials',
]);

export type SidebarRoute = 'chat' | 'entry' | SidebarUtilityRoute;

export type ConversationFlagsPatch = {
  pinned?: boolean;
  archived?: boolean;
};

export type WorkspaceTreeSidebarApi = MultiProjectTreeApi &
  Partial<
    Pick<
      ApiClient,
      | 'appUpdate'
      | 'checkAppUpdate'
      | 'openAppUpdateDownload'
      | 'openScratchProject'
      | 'coordinatorNativeQuota'
    >
  > & {
    conversationId?: string;
    forConversation?: (
      projectId: string,
      conversationId: string,
    ) => ApiClient | NativeQuotaRingApi;
  };

export interface WorkspaceTreeSidebarProps {
  /** Optional API client for lazy-fetching project conversations and background update checks. */
  api?: WorkspaceTreeSidebarApi | null;

  // Brand / collapse / search / add-folder actions
  onHome: () => void;
  onToggleCollapse: () => void;
  collapsed: boolean;
  onOpenCommandPalette?: () => void;
  onOpenDirectoryPicker?: () => void;
  directoryPickerSupported?: boolean | null;
  directoryPickerPending?: boolean;
  onOpenCreateProject?: () => void;
  onManageProjects?: () => void;
  /** Optional mobile drawer state so narrow viewports always render the full tree inside the drawer. */
  mobileOpen?: boolean;
  onCloseMobile?: () => void;

  // Multi-project tree state & callbacks
  projects: readonly Project[];
  activeProjectId?: string | null;
  activeConversationId?: string | null;
  preloadedConversations?: Record<string, ConversationSummary[]>;
  /** Optional controlled pinned project IDs; when omitted, synced via `prismlab:pinned-projects`. */
  pinnedProjectIds?: readonly string[];
  onTogglePinProject?: (projectId: string) => void;
  switchLocked?: boolean;
  conversationTransitionLocked?: boolean;
  navigationLocked?: boolean;
  onSelectConversation: (projectId: string, conversationId: string) => void | Promise<void>;
  onSelectProject: (projectId: string) => void | Promise<void>;
  onQuickNewConversation: (projectId: string) => void | Promise<void>;
  /** Optional smart new-conversation handler for the top `新对话` row (uses last-clicked project this session, else standalone). */
  onSmartNewConversation?: () => void | Promise<void>;
  /** Optional handler to create a standalone (no-project / scratch) conversation from the sidebar CTA or `对话` header. */
  onQuickNewScratchConversation?: () => void | Promise<void>;
  /** Optional unread completed/triggered automation count shown on the top `自动化` nav row. */
  unreadAutomationsCount?: number;
  onRenameConversation: (
    projectId: string,
    conversationId: string,
    name: string,
  ) => void | Promise<void>;
  onSetConversationFlags: (
    projectId: string,
    conversationId: string,
    flags: ConversationFlagsPatch,
  ) => void | Promise<void>;
  /** Optional permanent conversation deletion handler; shown alongside archive in the row menu. */
  onDeleteConversation?: (
    projectId: string,
    conversationId: string,
    name: string,
  ) => void | Promise<void>;
  /** Optional handler to fork a conversation into an independent branch from the row menu. */
  onForkConversation?: (projectId: string, conversationId: string) => void | Promise<void>;
  /** Optional native file manager reveal handler for a project row (falls back to `api.revealWorkspacePath`). */
  onRevealProject?: (projectId: string) => void | Promise<void>;
  /** Optional alias for revealing a project's workspace directory from project or conversation menus. */
  onRevealProjectDirectory?: (projectId: string) => void | Promise<void>;
  /** Optional custom handler for copying a conversation ID from the row menu. */
  onCopyConversationId?: (
    projectId: string,
    conversationId: string,
    title?: string,
  ) => void | Promise<void>;
  /** Optional export handler for a conversation row context menu. */
  onExportConversation?: (projectId: string, conversationId: string) => void | Promise<void>;
  /** Optional version counter bumped by the parent to re-read the active project's conversation list. */
  treeVersion?: number;

  // Compact bottom utility bar props
  route: SidebarRoute;
  hasActiveProject: boolean;
  supportsMultiConversation: boolean;
  onNavigate: (route: SidebarUtilityRoute) => void;
  theme: Appearance;
  onToggleTheme: () => void;
  onRefresh: () => void;
  refreshing?: boolean;
  onQuit?: () => void;
  connectionStatus: Connection;
  active?: boolean;
  pendingAttentionCount?: number;
  /** Number of installed Agents with a newer version available; hidden when 0. */
  agentUpdateCount?: number;
  /** Display names of Agents with available updates, shown in the indicator tooltip. */
  agentUpdateNames?: readonly string[];
  /** Opens Settings → Agent 管理 when the user clicks the Agent update indicator. */
  onOpenAgentUpdates?: () => void;
}

type OpenMenuState =
  | { kind: 'project'; projectId: string; placement: 'top' | 'bottom' }
  | { kind: 'conversation'; projectId: string; conversationId: string; placement: 'top' | 'bottom' }
  | null;

type RenameState = {
  projectId: string;
  conversationId: string;
  originalName: string;
};

type DeleteTarget = {
  projectId: string;
  conversationId: string;
  name: string;
};

const PROJECT_STATUS_LABEL: Record<Project['status'], string> = {
  closed: '未打开',
  idle: '就绪',
  running: '进行中',
  paused: '已暂停',
  needs_attention: '待处理',
};

type IndicatorKind = 'needs_attention' | 'running' | 'paused' | 'pinned' | 'idle';

export type ConversationStratum = 'working' | 'waiting' | 'settled';

/** Minimum settled items alongside active/waiting items before showing the unobtrusive collapsible shelf. */
export const SETTLED_GROUP_MIN_ITEMS = 2;
/** Settled items default expanded below this count so short lists stay effortless, and fold calmly at or above it. */
export const SETTLED_AUTO_COLLAPSE_THRESHOLD = 4;

export function resolveConversationStratum(item: ConversationSummary): ConversationStratum {
  const status = normalizeConversationStatus((item as { status: unknown }).status);
  if (status === 'running') return 'working';
  if (status === 'needs_attention' || status === 'paused') return 'waiting';
  return 'settled';
}

export function partitionConversationsForStrata(items: readonly ConversationSummary[]): {
  foreground: ConversationSummary[];
  settled: ConversationSummary[];
  shouldStratify: boolean;
} {
  const foreground: ConversationSummary[] = [];
  const settled: ConversationSummary[] = [];

  for (const item of items) {
    const stratum = resolveConversationStratum(item);
    if (stratum !== 'settled' || item.pinned) {
      foreground.push(item);
    } else {
      settled.push(item);
    }
  }

  return {
    foreground,
    settled,
    shouldStratify: foreground.length > 0 && settled.length >= SETTLED_GROUP_MIN_ITEMS,
  };
}

function resolveConversationIndicator(item: ConversationSummary): IndicatorKind {
  const status = normalizeConversationStatus((item as { status: unknown }).status);
  if (status === 'needs_attention') return 'needs_attention';
  if (status === 'running') return 'running';
  if (status === 'paused') return 'paused';
  if (item.pinned) return 'pinned';
  return 'idle';
}

function renderConversationIndicatorGlyph(indicator: IndicatorKind) {
  switch (indicator) {
    case 'running':
      return <LoaderCircle size={14} strokeWidth={1.75} className="wts-conv-spinner" aria-hidden="true" />;
    case 'needs_attention':
      return <CircleAlert size={14} strokeWidth={1.75} className="wts-conv-alert" aria-hidden="true" />;
    case 'paused':
      return <CirclePause size={14} strokeWidth={1.75} className="wts-conv-pause" aria-hidden="true" />;
    case 'pinned':
      return <Star size={14} strokeWidth={1.75} className="wts-conv-star" aria-hidden="true" />;
    case 'idle':
      return <CircleCheck size={14} strokeWidth={1.75} className="wts-conv-settled" aria-hidden="true" />;
  }
}

function renderProjectStatusGlyph(status: Project['status']) {
  switch (status) {
    case 'running':
      return <LoaderCircle size={12} strokeWidth={1.75} className="wts-status-spinner" aria-hidden="true" />;
    case 'needs_attention':
      return <CircleAlert size={12} strokeWidth={1.75} className="wts-status-alert" aria-hidden="true" />;
    case 'paused':
      return <CirclePause size={12} strokeWidth={1.75} className="wts-status-pause" aria-hidden="true" />;
    default:
      return null;
  }
}

const STRONG_BREAK_RE = /[\s/\\]/;
const WORD_BREAK_RE = /[\s/\\\-_.]/;
const MIDDLE_TRUNCATE_MIN_UNITS = 24;
const MIDDLE_TRUNCATE_MIN_CHARS = 14;
const MIDDLE_TRUNCATE_TARGET_TAIL_UNITS = 8;
const MIDDLE_TRUNCATE_MIN_TAIL_UNITS = 4;
const MIDDLE_TRUNCATE_MAX_TAIL_UNITS = 12;
const MIDDLE_TRUNCATE_MIN_HEAD_UNITS = 10;

/** Double-width code points: CJK (incl. Ext-B…Ext-H) and friends, Hangul, fullwidth forms, emoji. */
const WIDE_CODEPOINT_RANGES: ReadonlyArray<readonly [number, number]> = [
  [0x1100, 0x115f],
  [0x2e80, 0x303e],
  [0x3041, 0x33ff],
  [0x3400, 0x4dbf],
  [0x4e00, 0x9fff],
  [0xa000, 0xa4cf],
  [0xac00, 0xd7a3],
  [0xf900, 0xfaff],
  [0xfe30, 0xfe6f],
  [0xff00, 0xff60],
  [0xffe0, 0xffe6],
  [0x1f1e6, 0x1f1ff],
  [0x1f300, 0x1faff],
  [0x20000, 0x2fffd],
  [0x30000, 0x3fffd],
];
const EMOJI_CLUSTER_RE = /[\p{Extended_Pictographic}\u{1F1E6}-\u{1F1FF}]/u;
const MARK_RE = /\p{M}/u;

function isWideCodePoint(codePoint: number): boolean {
  for (const [start, end] of WIDE_CODEPOINT_RANGES) {
    if (codePoint >= start && codePoint <= end) return true;
  }
  return false;
}

/**
 * Visual columns of one grapheme cluster: emoji (ZWJ sequences, flags) and CJK count two, combining
 * marks and joiners count zero. Measuring per cluster keeps the width budget correct once the cut
 * boundaries are graphemes instead of code points.
 */
function clusterVisualUnits(cluster: string): number {
  if (EMOJI_CLUSTER_RE.test(cluster)) return 2;
  let units = 0;
  for (const char of cluster) {
    const codePoint = char.codePointAt(0) ?? 0;
    if (codePoint === 0x200d || MARK_RE.test(char)) continue;
    units += isWideCodePoint(codePoint) ? 2 : 1;
  }
  return Math.max(units, 1);
}

let cachedSegmenterCtor: unknown;
let cachedSegmenter: Intl.Segmenter | null = null;

function getGraphemeSegmenter(): Intl.Segmenter | null {
  const ctor = (Intl as { Segmenter?: typeof Intl.Segmenter }).Segmenter;
  if (typeof ctor !== 'function') return null;
  if (ctor === cachedSegmenterCtor && cachedSegmenter) return cachedSegmenter;
  try {
    cachedSegmenter = new ctor(undefined, { granularity: 'grapheme' });
    cachedSegmenterCtor = ctor;
    return cachedSegmenter;
  } catch {
    return null;
  }
}

/**
 * Grapheme clusters via `Intl.Segmenter`, so ZWJ emoji, flags and combining marks are never cut
 * in half. Returns `null` when `Intl.Segmenter` is unavailable so callers fall back safely to
 * native single-span CSS ellipsis (`text-overflow: ellipsis`) rather than `Array.from(...)`.
 */
function splitGraphemes(text: string): string[] | null {
  const segmenter = getGraphemeSegmenter();
  if (!segmenter) return null;
  const clusters: string[] = [];
  for (const part of segmenter.segment(text)) clusters.push(part.segment);
  return clusters;
}

let middleEllipsisMeasureCtx: CanvasRenderingContext2D | null | undefined;

function measureEllipsisGlyphWidth(el: HTMLElement): number {
  if (typeof document === 'undefined' || typeof getComputedStyle !== 'function') return 11;
  const style = getComputedStyle(el);
  const fontSize = Number.parseFloat(style.fontSize) || 13;
  if (typeof navigator === 'object' && /jsdom/i.test(navigator.userAgent)) {
    return fontSize * 0.85;
  }
  if (middleEllipsisMeasureCtx === undefined) {
    try {
      middleEllipsisMeasureCtx = document.createElement('canvas').getContext('2d');
    } catch {
      middleEllipsisMeasureCtx = null;
    }
  }
  if (!middleEllipsisMeasureCtx) return fontSize * 0.85;
  middleEllipsisMeasureCtx.font = `${style.fontStyle || 'normal'} ${style.fontWeight || '400'} ${fontSize}px ${style.fontFamily || 'sans-serif'}`;
  const measured = middleEllipsisMeasureCtx.measureText('…').width;
  return Number.isFinite(measured) && measured > 0 ? measured : fontSize * 0.85;
}

/**
 * Middle-truncated conversation title that trims `head` on the exact live glyph boundary
 * so `tail` (e.g. `final.py` or `exp-042`) sits immediately after `…` with zero slack gap.
 * Head and tail segments are wrapped in `<bdi>` for RTL/LTR mixed bidi isolation, and when
 * `Intl.Segmenter` is unavailable it falls back cleanly to single-span CSS `text-overflow: ellipsis`.
 */
function MiddleTruncatedTitle({ head, tail }: { head: string; tail: string }) {
  const wrapRef = useRef<HTMLSpanElement | null>(null);
  const headRef = useRef<HTMLElement | null>(null);
  const titleKey = `${head}\0${tail}`;
  const segmenterAvailable = getGraphemeSegmenter() !== null;
  const [truncation, setTruncation] = useState<{
    key: string;
    width: number;
    measured: boolean;
    slicedHead: string | null;
  }>({ key: titleKey, width: 0, measured: false, slicedHead: null });

  const activeSlicedHead = truncation.key === titleKey ? truncation.slicedHead : null;

  useLayoutEffect(() => {
    if (!segmenterAvailable) return;
    const wrapEl = wrapRef.current;
    const headEl = headRef.current;
    if (!wrapEl || !headEl) return;

    const currentWidth = Math.round(wrapEl.clientWidth);
    if (currentWidth <= 0) return;

    const needsMeasure =
      truncation.key !== titleKey || truncation.width !== currentWidth || !truncation.measured;
    if (!needsMeasure) return;

    if (activeSlicedHead !== null) {
      setTruncation({ key: titleKey, width: currentWidth, measured: false, slicedHead: null });
      return;
    }

    const availableWidth = headEl.clientWidth;
    const textNode = headEl.firstChild;
    if (availableWidth <= 0 || headEl.scrollWidth <= availableWidth + 0.5 || !(textNode instanceof Text)) {
      setTruncation({ key: titleKey, width: currentWidth, measured: true, slicedHead: null });
      return;
    }

    const clusters = splitGraphemes(head);
    if (!clusters || clusters.length <= 1) {
      setTruncation({ key: titleKey, width: currentWidth, measured: true, slicedHead: null });
      return;
    }

    const prefixEnd = new Array<number>(clusters.length + 1);
    prefixEnd[0] = 0;
    for (let i = 0; i < clusters.length; i += 1) {
      prefixEnd[i + 1] = prefixEnd[i]! + clusters[i]!.length;
    }

    const ellipsisWidth = measureEllipsisGlyphWidth(headEl);
    const targetWidth = availableWidth - ellipsisWidth - 0.5;
    let best = 1;
    if (targetWidth > 0 && typeof document.createRange === 'function') {
      const range = document.createRange();
      let lo = 1;
      let hi = clusters.length - 1;
      while (lo <= hi) {
        const mid = (lo + hi) >> 1;
        range.setStart(textNode, 0);
        range.setEnd(textNode, prefixEnd[mid]!);
        if (range.getBoundingClientRect().width <= targetWidth) {
          best = mid;
          lo = mid + 1;
        } else {
          hi = mid - 1;
        }
      }
    }

    const trimmedPrefix = clusters.slice(0, best).join('').replace(/\s+$/u, '');
    const nextSliced = trimmedPrefix ? `${trimmedPrefix}…` : '…';
    setTruncation({ key: titleKey, width: currentWidth, measured: true, slicedHead: nextSliced });
  }, [
    head,
    tail,
    titleKey,
    segmenterAvailable,
    activeSlicedHead,
    truncation.key,
    truncation.width,
    truncation.measured,
  ]);

  useEffect(() => {
    if (!segmenterAvailable) return;
    const wrapEl = wrapRef.current;
    if (!wrapEl || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(() => {
      const nextWidth = Math.round(wrapEl.clientWidth);
      if (nextWidth <= 0) return;
      setTruncation((prev) => {
        if (prev.key === titleKey && prev.width === nextWidth) return prev;
        return { key: titleKey, width: nextWidth, measured: false, slicedHead: null };
      });
    });
    observer.observe(wrapEl);
    return () => observer.disconnect();
  }, [titleKey, segmenterAvailable]);

  if (!segmenterAvailable) {
    return (
      <span className="wts-conv-title wts-convo-title">
        <bdi>{`${head}${tail}`}</bdi>
      </span>
    );
  }

  return (
    <span ref={wrapRef} className="wts-conv-title wts-convo-title has-middle-truncate">
      <bdi ref={headRef} className="wts-conv-title-head">
        {activeSlicedHead ?? head}
      </bdi>
      <bdi className="wts-conv-title-tail">{tail}</bdi>
    </span>
  );
}

/**
 * Splits long conversation titles into a shrinking head and fixed tail so trailing identifiers
 * (e.g. `exp-042`, `v0.1.33`, `seed42`) stay legible when the sidebar is narrow.
 * Returns `null` for short/normal titles or when `Intl.Segmenter` is unavailable so they remain a single plain text span.
 */
export function splitConversationTitle(title: string): { head: string; tail: string } | null {
  const normalized = title.replace(/\s+/g, ' ').trim();
  const clusters = splitGraphemes(normalized);
  if (!clusters || clusters.length < MIDDLE_TRUNCATE_MIN_CHARS) return null;

  const prefixUnits: number[] = new Array(clusters.length + 1);
  prefixUnits[0] = 0;
  for (let i = 0; i < clusters.length; i += 1) {
    prefixUnits[i + 1] = prefixUnits[i]! + clusterVisualUnits(clusters[i]!);
  }
  const totalUnits = prefixUnits[clusters.length]!;
  if (totalUnits < MIDDLE_TRUNCATE_MIN_UNITS) return null;

  let defaultCut = clusters.length;
  while (
    defaultCut > 1 &&
    totalUnits - prefixUnits[defaultCut]! < MIDDLE_TRUNCATE_TARGET_TAIL_UNITS
  ) {
    defaultCut -= 1;
  }
  if (prefixUnits[defaultCut]! < MIDDLE_TRUNCATE_MIN_HEAD_UNITS) return null;

  const isValidCut = (index: number) => {
    if (index <= 0 || index >= clusters.length) return false;
    const headUnits = prefixUnits[index]!;
    const tailUnits = totalUnits - headUnits;
    return (
      headUnits >= MIDDLE_TRUNCATE_MIN_HEAD_UNITS &&
      tailUnits >= MIDDLE_TRUNCATE_MIN_TAIL_UNITS &&
      tailUnits <= MIDDLE_TRUNCATE_MAX_TAIL_UNITS
    );
  };

  const lastCodePoint = (cluster: string) => Array.from(cluster).pop() ?? '';

  const pickBoundaryCut = (pattern: RegExp): number => {
    let best = -1;
    let bestDist = Number.POSITIVE_INFINITY;
    for (let i = 1; i < clusters.length; i += 1) {
      if (!isValidCut(i)) continue;
      if (!pattern.test(lastCodePoint(clusters[i - 1]!))) continue;
      const tailUnits = totalUnits - prefixUnits[i]!;
      const dist = Math.abs(tailUnits - MIDDLE_TRUNCATE_TARGET_TAIL_UNITS);
      if (dist < bestDist) {
        bestDist = dist;
        best = i;
      }
    }
    return best;
  };

  let cut = pickBoundaryCut(STRONG_BREAK_RE);
  if (cut < 0) {
    cut = pickBoundaryCut(WORD_BREAK_RE);
  }
  if (cut < 0) {
    cut = defaultCut;
  }

  const head = clusters.slice(0, cut).join('');
  const tail = clusters.slice(cut).join('');
  if (!head || !tail) return null;
  return { head, tail };
}

const PROJECTS_SECTION_STORAGE_KEY = 'prismlab:sidebar-section-projects';
const CHATS_SECTION_STORAGE_KEY = 'prismlab:sidebar-section-chats';

function readSectionExpanded(storageKey: string): boolean {
  try {
    const raw = window.localStorage.getItem(storageKey);
    if (raw === '0' || raw === 'false') return false;
  } catch {
    // Ignore restricted storage environments.
  }
  return true;
}

function writeSectionExpanded(storageKey: string, expanded: boolean): void {
  try {
    window.localStorage.setItem(storageKey, expanded ? '1' : '0');
  } catch {
    // Ignore storage quota or privacy-mode failures.
  }
}

const WorkspaceTreeSidebar = memo(function WorkspaceTreeSidebar({
  api = null,
  onHome,
  onToggleCollapse,
  collapsed,
  onOpenCommandPalette,
  onOpenDirectoryPicker,
  directoryPickerSupported = null,
  directoryPickerPending = false,
  onOpenCreateProject,
  onManageProjects,
  mobileOpen = false,
  onCloseMobile,
  projects,
  activeProjectId = null,
  activeConversationId = null,
  preloadedConversations,
  pinnedProjectIds,
  onTogglePinProject,
  switchLocked = false,
  conversationTransitionLocked = false,
  navigationLocked = false,
  onSelectConversation,
  onSelectProject,
  onQuickNewConversation,
  onSmartNewConversation,
  onQuickNewScratchConversation,
  unreadAutomationsCount = 0,
  onRenameConversation,
  onSetConversationFlags,
  onDeleteConversation,
  onForkConversation,
  onRevealProject,
  onRevealProjectDirectory,
  onCopyConversationId,
  onExportConversation,
  treeVersion = 0,
  route,
  hasActiveProject: _hasActiveProject,
  supportsMultiConversation,
  onNavigate,
  theme: _theme,
  onToggleTheme: _onToggleTheme,
  onRefresh: _onRefresh,
  refreshing: _refreshing = false,
  onQuit: _onQuit,
  connectionStatus,
  active = true,
  pendingAttentionCount = 0,
  agentUpdateCount = 0,
  agentUpdateNames,
  onOpenAgentUpdates,
}: WorkspaceTreeSidebarProps) {
  const filterBarId = useId();
  const settledBaseId = useId();
  const connected = active && connectionStatus === 'connected';
  const effectiveCollapsed = collapsed && !mobileOpen;
  const desktopControls = useNativeDesktopControls();
  const { createDragHandlers } = useDesktopDragRegion(desktopControls);
  const headerDragHandlers = createDragHandlers();

  const tree = useMultiProjectTree({
    api,
    projects,
    activeProjectId,
    activeConversationId,
    preloadedConversations,
    connected,
    pinnedProjectIds,
    onTogglePinProject,
  });

  const [searchOpen, setSearchOpen] = useState(false);
  const [projectsSectionExpanded, setProjectsSectionExpanded] = useState<boolean>(() =>
    readSectionExpanded(PROJECTS_SECTION_STORAGE_KEY),
  );
  const [chatsSectionExpanded, setChatsSectionExpanded] = useState<boolean>(() =>
    readSectionExpanded(CHATS_SECTION_STORAGE_KEY),
  );
  const [settledExpandedByScope, setSettledExpandedByScope] = useState<Record<string, boolean>>(
    () => ({}),
  );
  const [openMenu, setOpenMenu] = useState<OpenMenuState>(null);
  const [creatingProjectId, setCreatingProjectId] = useState<string | null>(null);
  const [creatingScratch, setCreatingScratch] = useState(false);
  const [renaming, setRenaming] = useState<RenameState | null>(null);
  const [renameDraft, setRenameDraft] = useState('');
  const [renameSubmitting, setRenameSubmitting] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<DeleteTarget | null>(null);
  const [deleting, setDeleting] = useState(false);

  const hasTimestampedConversation = useMemo(() => {
    for (const list of Object.values(tree.conversationsByProject)) {
      if (
        list.some(
          item => typeof item.updated_at_ms === 'number' && Number.isFinite(item.updated_at_ms),
        )
      ) {
        return true;
      }
    }
    return false;
  }, [tree.conversationsByProject]);

  const [nowMs, setNowMs] = useState(() => Date.now());
  useEffect(() => {
    if (!hasTimestampedConversation) return;
    let timer: number | undefined;
    const clear = () => {
      if (timer !== undefined) {
        window.clearInterval(timer);
        timer = undefined;
      }
    };
    const start = () => {
      clear();
      if (document.visibilityState === 'hidden' || document.hidden) return;
      setNowMs(Date.now());
      timer = window.setInterval(() => {
        if (document.visibilityState !== 'hidden' && !document.hidden) {
          setNowMs(Date.now());
        }
      }, 60_000);
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === 'hidden' || document.hidden) clear();
      else start();
    };
    start();
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      clear();
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [hasTimestampedConversation]);

  const rootRef = useRef<HTMLDivElement>(null);
  const treeScrollRef = useRef<HTMLDivElement>(null);
  const treeRootRef = useRef<HTMLDivElement>(null);
  const filterInputRef = useRef<HTMLInputElement>(null);
  const searchToggleRef = useRef<HTMLButtonElement>(null);
  const renameInputRef = useRef<HTMLInputElement>(null);
  const menuTriggerRef = useRef<HTMLElement | null>(null);
  const filterComposingRef = useRef(false);
  const renameComposingRef = useRef(false);
  const renameCancelledRef = useRef(false);
  const lastTreeVersionRef = useRef(treeVersion);

  const treeLocked = Boolean(
    switchLocked || conversationTransitionLocked || directoryPickerPending,
  );
  const mutationDisabled =
    treeLocked || !connected || Boolean(creatingProjectId) || creatingScratch || renameSubmitting;
  const navDisabled = Boolean(navigationLocked || treeLocked);
  const homeDisabled = Boolean(switchLocked || directoryPickerPending);

  const toggleProjectsSection = useCallback(() => {
    setProjectsSectionExpanded(previous => {
      const next = !previous;
      writeSectionExpanded(PROJECTS_SECTION_STORAGE_KEY, next);
      return next;
    });
  }, []);

  const toggleChatsSection = useCallback(() => {
    setChatsSectionExpanded(previous => {
      const next = !previous;
      writeSectionExpanded(CHATS_SECTION_STORAGE_KEY, next);
      return next;
    });
  }, []);

  const toggleSettledExpanded = useCallback((scopeKey: string, currentExpanded: boolean) => {
    setSettledExpandedByScope(previous => ({
      ...previous,
      [scopeKey]: !currentExpanded,
    }));
  }, []);

  const handleToggleWatermark = useCallback(
    (projectId: string, standalone: boolean, currentlyExpanded: boolean) => {
      if (!currentlyExpanded) {
        const scopeKey = `${standalone ? 'scratch' : 'project'}:${projectId}`;
        setSettledExpandedByScope(previous => {
          if (!(scopeKey in previous) || previous[scopeKey] === true) return previous;
          const next = { ...previous };
          delete next[scopeKey];
          return next;
        });
      }
      tree.toggleWatermark(projectId);
    },
    [tree],
  );

  // Allow parent to trigger a targeted refresh of the active project after external mutations.
  useEffect(() => {
    if (treeVersion === lastTreeVersionRef.current) return;
    lastTreeVersionRef.current = treeVersion;
    if (activeProjectId && connected) {
      void tree.refreshProject(activeProjectId);
    }
  }, [treeVersion, activeProjectId, connected, tree.refreshProject]);

  // Close open row popovers when a shell lock engages or the sidebar collapses.
  useEffect(() => {
    if ((treeLocked || effectiveCollapsed) && openMenu) {
      setOpenMenu(null);
    }
  }, [treeLocked, effectiveCollapsed, openMenu]);

  // Auto-focus inline filter input when opened.
  useEffect(() => {
    if (searchOpen && !effectiveCollapsed) {
      const frame = window.requestAnimationFrame(() => {
        filterInputRef.current?.focus();
      });
      return () => window.cancelAnimationFrame(frame);
    }
  }, [searchOpen, effectiveCollapsed]);

  // Auto-focus & select inline rename input when opened.
  useEffect(() => {
    if (!renaming) return;
    const frame = window.requestAnimationFrame(() => {
      const input = renameInputRef.current;
      if (input) {
        input.focus();
        input.select();
      }
    });
    return () => window.cancelAnimationFrame(frame);
  }, [renaming]);

  const closeMenu = useCallback((restoreFocus = false) => {
    setOpenMenu(null);
    if (restoreFocus) {
      const trigger = menuTriggerRef.current;
      window.requestAnimationFrame(() => {
        if (trigger && trigger.isConnected && !trigger.matches(':disabled')) {
          trigger.focus();
        }
      });
    }
  }, []);

  // Dismiss any open popover on outside pointerdown or Escape.
  useEffect(() => {
    if (!openMenu) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      const popover = rootRef.current?.querySelector('.wts-popover');
      if (popover?.contains(target)) return;
      if (menuTriggerRef.current?.contains(target)) return;
      setOpenMenu(null);
    };
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        closeMenu(true);
        return;
      }
      if (
        event.key === 'ArrowDown' ||
        event.key === 'ArrowUp' ||
        event.key === 'Home' ||
        event.key === 'End'
      ) {
        const popover = rootRef.current?.querySelector<HTMLElement>('.wts-popover');
        if (!popover) return;
        const items = [...popover.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')];
        if (items.length === 0) return;
        event.preventDefault();
        event.stopPropagation();
        const currentIndex = items.indexOf(document.activeElement as HTMLButtonElement);
        let nextIndex = 0;
        if (event.key === 'ArrowDown') {
          nextIndex = currentIndex < 0 ? 0 : (currentIndex + 1) % items.length;
        } else if (event.key === 'ArrowUp') {
          nextIndex = currentIndex < 0 ? items.length - 1 : (currentIndex - 1 + items.length) % items.length;
        } else if (event.key === 'End') {
          nextIndex = items.length - 1;
        }
        items[nextIndex]?.focus({ preventScroll: true });
      }
    };
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [openMenu, closeMenu]);

  // Focus first enabled item when a popover opens.
  useEffect(() => {
    if (!openMenu) return;
    const frame = window.requestAnimationFrame(() => {
      const popover = rootRef.current?.querySelector<HTMLElement>('.wts-popover');
      if (!popover) return;
      const firstItem = popover.querySelector<HTMLElement>('button:not(:disabled)');
      firstItem?.focus({ preventScroll: true });
      popover.scrollIntoView({ block: 'nearest' });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [openMenu]);

  const computeRowPlacement = useCallback((trigger: HTMLElement): 'top' | 'bottom' => {
    const container = treeScrollRef.current;
    if (!container) return 'bottom';
    const triggerRect = trigger.getBoundingClientRect();
    const containerRect = container.getBoundingClientRect();
    const spaceBelow = containerRect.bottom - triggerRect.bottom;
    const spaceAbove = triggerRect.top - containerRect.top;
    if (spaceBelow < 320 && spaceAbove > spaceBelow) return 'top';
    return 'bottom';
  }, []);

  const toggleProjectMenu = useCallback(
    (projectId: string, trigger: HTMLElement) => {
      menuTriggerRef.current = trigger;
      setOpenMenu(previous => {
        if (previous?.kind === 'project' && previous.projectId === projectId) return null;
        return { kind: 'project', projectId, placement: computeRowPlacement(trigger) };
      });
    },
    [computeRowPlacement],
  );

  const openProjectContextMenu = useCallback(
    (projectId: string, anchor: HTMLElement) => {
      if (treeLocked) return;
      menuTriggerRef.current = anchor.querySelector<HTMLElement>('.wts-project-trigger') ?? anchor;
      setOpenMenu({ kind: 'project', projectId, placement: computeRowPlacement(anchor) });
    },
    [computeRowPlacement, treeLocked],
  );

  const toggleConversationMenu = useCallback(
    (projectId: string, conversationId: string, trigger: HTMLElement) => {
      menuTriggerRef.current = trigger;
      setOpenMenu(previous => {
        if (
          previous?.kind === 'conversation' &&
          previous.projectId === projectId &&
          previous.conversationId === conversationId
        ) {
          return null;
        }
        return {
          kind: 'conversation',
          projectId,
          conversationId,
          placement: computeRowPlacement(trigger),
        };
      });
    },
    [computeRowPlacement],
  );

  const openConversationContextMenu = useCallback(
    (projectId: string, conversationId: string, anchor: HTMLElement) => {
      if (mutationDisabled) return;
      menuTriggerRef.current = anchor.querySelector<HTMLElement>('.wts-conv-trigger') ?? anchor;
      setOpenMenu({
        kind: 'conversation',
        projectId,
        conversationId,
        placement: computeRowPlacement(anchor),
      });
    },
    [computeRowPlacement, mutationDisabled],
  );

  const revealProjectHandler = onRevealProject ?? onRevealProjectDirectory;

  const handleRevealProject = useCallback(
    async (projectId: string) => {
      if (!connected) return;
      if (revealProjectHandler) {
        await Promise.resolve(revealProjectHandler(projectId));
        return;
      }
      if (!api?.revealWorkspacePath) return;
      try {
        const result = await api.revealWorkspacePath(projectId);
        if (!result.opened) {
          publishToast({ message: '无法打开目录，请重试', tone: 'error', durationMs: 3200 });
          return;
        }
        publishToast({ message: '已打开目录', tone: 'success', durationMs: 2200 });
      } catch (failed) {
        publishToast({ message: asApiError(failed).message, tone: 'error', durationMs: 3400 });
      }
    },
    [api, connected, revealProjectHandler],
  );

  const handleAddFolder = useCallback(() => {
    if (treeLocked || !connected) return;
    if (directoryPickerSupported !== false && onOpenDirectoryPicker) {
      onOpenDirectoryPicker();
    } else if (onOpenCreateProject) {
      onOpenCreateProject();
    } else if (onManageProjects) {
      onManageProjects();
    } else {
      onHome();
    }
  }, [
    treeLocked,
    connected,
    directoryPickerSupported,
    onOpenDirectoryPicker,
    onOpenCreateProject,
    onManageProjects,
    onHome,
  ]);

  const handleSelectProject = useCallback(
    async (projectId: string) => {
      if (treeLocked) return;
      if (projectId !== activeProjectId && !connected) return;
      tree.expandProject(projectId);
      await Promise.resolve(onSelectProject(projectId));
      if (connected) {
        void tree.refreshProject(projectId);
      }
    },
    [treeLocked, activeProjectId, connected, tree, onSelectProject],
  );

  const handleSelectConversation = useCallback(
    async (projectId: string, conversationId: string) => {
      if (treeLocked) return;
      const isSameTarget =
        projectId === activeProjectId &&
        conversationId === (activeConversationId ?? 'default');
      if (!isSameTarget && !connected) return;
      await Promise.resolve(onSelectConversation(projectId, conversationId));
    },
    [treeLocked, activeProjectId, activeConversationId, connected, onSelectConversation],
  );

  const handleProjectRowClick = useCallback(
    (node: TreeProjectNode) => {
      const projectId = node.project.project_id;
      const projectSupportsMulti =
        supportsMultiConversation || Boolean(node.project.default_conversation_id);
      if (!projectSupportsMulti) {
        void handleSelectProject(projectId);
        return;
      }
      // 1-click project switching: clicking a non-active project row expands it and switches directly.
      // Clicking the already active project row keeps toggling expand/collapse.
      if (!node.isActive && connected) {
        void handleSelectProject(projectId);
        return;
      }
      tree.toggleProjectExpanded(projectId);
    },
    [supportsMultiConversation, connected, handleSelectProject, tree],
  );

  const handleQuickNewConversation = useCallback(
    async (projectId: string) => {
      if (mutationDisabled) return;
      setCreatingProjectId(projectId);
      tree.expandProject(projectId);
      try {
        await Promise.resolve(onQuickNewConversation(projectId));
        if (connected) {
          await tree.refreshProject(projectId);
        }
      } finally {
        setCreatingProjectId(current => (current === projectId ? null : current));
      }
    },
    [mutationDisabled, tree, onQuickNewConversation, connected],
  );

  const handleQuickNewScratchConversation = useCallback(async () => {
    if (mutationDisabled) return;
    setCreatingScratch(true);
    setChatsSectionExpanded(true);
    writeSectionExpanded(CHATS_SECTION_STORAGE_KEY, true);
    try {
      if (onQuickNewScratchConversation) {
        await Promise.resolve(onQuickNewScratchConversation());
        const existingScratch = tree.scratchProjects[0];
        if (connected && existingScratch) {
          void tree.refreshProject(existingScratch.project_id);
        }
        return;
      }
      const existingScratch = tree.scratchProjects[0];
      if (existingScratch) {
        await Promise.resolve(onQuickNewConversation(existingScratch.project_id));
        if (connected) {
          await tree.refreshProject(existingScratch.project_id);
        }
        return;
      }
      if (api?.openScratchProject) {
        const result = await api.openScratchProject({
          command_id: newId('command'),
          create_conversation: true,
          name: '新对话',
        });
        const scratchProjectId = result.project.project_id;
        const createdConvId =
          result.conversation?.conversation_id ?? result.project.default_conversation_id;
        if (createdConvId) {
          await Promise.resolve(onSelectConversation(scratchProjectId, createdConvId));
        } else {
          await Promise.resolve(onSelectProject(scratchProjectId));
        }
        if (connected) {
          await tree.refreshProject(scratchProjectId);
        }
        return;
      }
      const fallbackProjectId = activeProjectId ?? tree.regularProjects[0]?.project_id ?? null;
      if (fallbackProjectId) {
        tree.expandProject(fallbackProjectId);
        await Promise.resolve(onQuickNewConversation(fallbackProjectId));
        if (connected) {
          await tree.refreshProject(fallbackProjectId);
        }
        return;
      }
      handleAddFolder();
    } catch (failed) {
      publishToast({ message: asApiError(failed).message, tone: 'error', durationMs: 3400 });
    } finally {
      setCreatingScratch(false);
    }
  }, [
    mutationDisabled,
    onQuickNewScratchConversation,
    tree,
    connected,
    onQuickNewConversation,
    api,
    onSelectConversation,
    onSelectProject,
    activeProjectId,
    handleAddFolder,
  ]);

  const handleSmartNewConversation = useCallback(async () => {
    if (mutationDisabled) return;
    if (!onSmartNewConversation) {
      await handleQuickNewScratchConversation();
      return;
    }
    setCreatingScratch(true);
    try {
      await Promise.resolve(onSmartNewConversation());
    } catch (failed) {
      publishToast({ message: asApiError(failed).message, tone: 'error', durationMs: 3400 });
    } finally {
      setCreatingScratch(false);
    }
  }, [mutationDisabled, onSmartNewConversation, handleQuickNewScratchConversation]);

  const handleCopyPlainText = useCallback(
    async (text: string, toastId: string, successMessage: string) => {
      try {
        if (!navigator.clipboard?.writeText) {
          throw new Error('当前环境不支持复制');
        }
        await navigator.clipboard.writeText(text);
        publishToast({
          id: toastId,
          message: successMessage,
          tone: 'success',
          durationMs: 2000,
        });
      } catch {
        publishToast({
          id: `${toastId}-error`,
          message: '复制失败，请重试',
          tone: 'error',
          durationMs: 2600,
        });
      }
    },
    [],
  );

  const handleCopyConversationId = useCallback(
    async (
      projectId: string,
      conversationId: string,
      title?: string,
      meta?: {
        projectName?: string;
        status?: string;
        coordinatorRuntime?: string | null;
        coordinatorLabel?: string | null;
        updatedAtMs?: number | null;
      },
    ) => {
      if (onCopyConversationId) {
        await Promise.resolve(onCopyConversationId(projectId, conversationId, title));
        return;
      }
      try {
        const copiedId =
          conversationId === 'default' ? `${projectId}:${conversationId}` : conversationId;
        let wroteRich = false;
        if (
          typeof ClipboardItem !== 'undefined' &&
          typeof Blob !== 'undefined' &&
          typeof navigator.clipboard?.write === 'function'
        ) {
          try {
            const richPayload = JSON.stringify({
              conversationId: copiedId,
              projectId,
              ...(meta?.projectName ? { projectName: meta.projectName } : {}),
              ...(title ? { name: title } : {}),
              ...(meta?.status ? { status: meta.status } : {}),
              ...(meta?.coordinatorRuntime !== undefined
                ? { coordinatorRuntime: meta.coordinatorRuntime }
                : {}),
              ...(meta?.coordinatorLabel !== undefined
                ? { coordinatorLabel: meta.coordinatorLabel }
                : {}),
              ...(meta?.updatedAtMs !== undefined ? { updatedAtMs: meta.updatedAtMs } : {}),
            });
            const clipboardItem = new ClipboardItem({
              'text/plain': new Blob([copiedId], { type: 'text/plain' }),
              'web application/x-prismlab-conversation-ref+json': new Blob([richPayload], {
                type: 'web application/x-prismlab-conversation-ref+json',
              }),
            });
            await navigator.clipboard.write([clipboardItem]);
            wroteRich = true;
          } catch {
            // Fall back cleanly to plain writeText when rich custom MIME is unsupported.
          }
        }
        if (!wroteRich) {
          if (!navigator.clipboard?.writeText) {
            throw new Error('当前环境不支持复制');
          }
          await navigator.clipboard.writeText(copiedId);
        }
        const shortId = copiedId.length > 16 ? `${copiedId.slice(0, 12)}…` : copiedId;
        publishToast({
          id: 'copy-conversation-id',
          message: `已复制对话 ID ${shortId}（可粘贴到其他对话中引用）`,
          tone: 'success',
          durationMs: 2400,
        });
      } catch {
        publishToast({
          id: 'copy-conversation-id-error',
          message: '复制失败，请重试',
          tone: 'error',
          durationMs: 2600,
        });
      }
    },
    [onCopyConversationId],
  );

  const handleForkConversation = useCallback(
    async (projectId: string, conversationId: string) => {
      if (!onForkConversation || mutationDisabled) return;
      try {
        await Promise.resolve(onForkConversation(projectId, conversationId));
        if (connected) {
          await tree.refreshProject(projectId);
        }
      } catch (failed) {
        publishToast({
          id: 'fork-conversation-error',
          message: asApiError(failed).message,
          tone: 'error',
          durationMs: 3400,
        });
      }
    },
    [onForkConversation, mutationDisabled, connected, tree],
  );

  const beginRename = useCallback(
    (projectId: string, item: ConversationSummary) => {
      if (mutationDisabled) return;
      renameCancelledRef.current = false;
      renameComposingRef.current = false;
      setOpenMenu(null);
      setRenameDraft(item.name);
      setRenaming({
        projectId,
        conversationId: item.conversation_id,
        originalName: item.name,
      });
    },
    [mutationDisabled],
  );

  const cancelRename = useCallback(() => {
    if (renameSubmitting) return;
    renameCancelledRef.current = true;
    const target = renaming;
    setRenaming(null);
    setRenameDraft('');
    if (target) {
      window.requestAnimationFrame(() => {
        const buttons = treeRootRef.current?.querySelectorAll<HTMLButtonElement>(
          'button[data-tree-kind="conversation"]',
        );
        const match = buttons
          ? [...buttons].find(
              button =>
                button.dataset.projectId === target.projectId &&
                button.dataset.conversationId === target.conversationId,
            )
          : undefined;
        match?.focus();
      });
    }
  }, [renameSubmitting, renaming]);

  const commitRename = useCallback(async () => {
    if (!renaming || renameSubmitting || renameComposingRef.current) return;
    const trimmed = renameDraft.trim();
    const { projectId, conversationId, originalName } = renaming;
    if (!trimmed || trimmed === originalName) {
      setRenaming(null);
      setRenameDraft('');
      return;
    }
    setRenameSubmitting(true);
    tree.optimisticPatchConversation(projectId, conversationId, { name: trimmed });
    try {
      await Promise.resolve(onRenameConversation(projectId, conversationId, trimmed));
      if (connected) {
        await tree.refreshProject(projectId);
      }
    } catch {
      tree.optimisticPatchConversation(projectId, conversationId, { name: originalName });
    } finally {
      setRenameSubmitting(false);
      setRenaming(null);
      setRenameDraft('');
    }
  }, [renaming, renameSubmitting, renameDraft, tree, onRenameConversation, connected]);

  const handleRenameSubmit = useCallback(
    (event: FormEvent) => {
      event.preventDefault();
      void commitRename();
    },
    [commitRename],
  );

  const handleSetConversationFlags = useCallback(
    async (
      projectId: string,
      item: ConversationSummary,
      flags: ConversationFlagsPatch,
    ) => {
      if (mutationDisabled) return;
      const previous = { pinned: item.pinned, archived: item.archived };
      tree.optimisticPatchConversation(projectId, item.conversation_id, flags);
      try {
        await Promise.resolve(onSetConversationFlags(projectId, item.conversation_id, flags));
        if (connected) {
          await tree.refreshProject(projectId);
        }
      } catch {
        tree.optimisticPatchConversation(projectId, item.conversation_id, previous);
      }
    },
    [mutationDisabled, tree, onSetConversationFlags, connected],
  );

  const confirmDelete = useCallback(async () => {
    if (!deleteTarget || !onDeleteConversation || deleting) return;
    const target = deleteTarget;
    setDeleting(true);
    try {
      await Promise.resolve(
        onDeleteConversation(target.projectId, target.conversationId, target.name),
      );
      tree.optimisticRemoveConversation(target.projectId, target.conversationId);
      if (connected) {
        await tree.refreshProject(target.projectId);
      }
      setDeleteTarget(null);
    } catch (failed) {
      publishToast({
        id: 'delete-conversation-error',
        message: asApiError(failed).message,
        tone: 'error',
        durationMs: 3400,
      });
    } finally {
      setDeleting(false);
    }
  }, [deleteTarget, onDeleteConversation, deleting, tree, connected]);

  const handleSearchToggle = useCallback(() => {
    setSearchOpen(previous => {
      if (previous) {
        tree.setFilterQuery('');
        return false;
      }
      return true;
    });
  }, [tree]);

  const handleFilterKeyDown = useCallback(
    (event: KeyboardEvent<HTMLInputElement>) => {
      if (composingKey(event, filterComposingRef.current)) return;
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        if (tree.filterQuery) {
          tree.setFilterQuery('');
        } else {
          setSearchOpen(false);
          searchToggleRef.current?.focus();
        }
      } else if (event.key === 'ArrowDown') {
        const firstNode = treeRootRef.current?.querySelector<HTMLElement>('.wts-tree-focusable');
        if (firstNode) {
          event.preventDefault();
          firstNode.focus();
        }
      }
    },
    [tree],
  );

  // ARIA TreeView keyboard navigation (Up/Down/Left/Right/Home/End).
  const handleTreeKeyDown = useCallback(
    (event: KeyboardEvent<HTMLDivElement>) => {
      if (renaming) return;
      const target = event.target as HTMLElement | null;
      if (!target || !target.classList.contains('wts-tree-focusable')) return;

      const focusables = [
        ...(treeRootRef.current?.querySelectorAll<HTMLElement>('.wts-tree-focusable') ?? []),
      ].filter(
        element =>
          !element.closest(
            '.wts-group-collapse[data-expanded="false"], .wts-section-collapse[data-expanded="false"], .wts-settled-collapse[data-expanded="false"], [inert]',
          ),
      );
      if (focusables.length === 0) return;

      const currentIndex = focusables.indexOf(target);
      if (currentIndex < 0) return;

      if (event.key === 'ArrowDown') {
        event.preventDefault();
        focusables[(currentIndex + 1) % focusables.length]?.focus();
        return;
      }
      if (event.key === 'ArrowUp') {
        event.preventDefault();
        focusables[(currentIndex - 1 + focusables.length) % focusables.length]?.focus();
        return;
      }
      if (event.key === 'Home') {
        event.preventDefault();
        focusables[0]?.focus();
        return;
      }
      if (event.key === 'End') {
        event.preventDefault();
        focusables[focusables.length - 1]?.focus();
        return;
      }

      const kind = target.dataset.treeKind;
      const projectId = target.dataset.projectId;
      if (!projectId) return;

      if (event.key === 'F2' && kind === 'conversation' && Boolean(onRenameConversation) && !mutationDisabled) {
        const conversationId = target.dataset.conversationId;
        if (!conversationId) return;
        const matched = tree.conversationsByProject[projectId]?.find(
          item => item.conversation_id === conversationId,
        );
        if (matched) {
          event.preventDefault();
          beginRename(projectId, matched);
        }
        return;
      }

      if (event.key === 'ArrowRight' && kind === 'project') {
        event.preventDefault();
        if (!tree.expandedProjects.has(projectId)) {
          tree.expandProject(projectId);
        } else {
          const next = focusables[currentIndex + 1];
          if (next && next.dataset.projectId === projectId && next.dataset.treeKind === 'conversation') {
            next.focus();
          }
        }
        return;
      }
      if (event.key === 'ArrowLeft') {
        if (kind === 'project' && tree.expandedProjects.has(projectId)) {
          event.preventDefault();
          tree.collapseProject(projectId);
        } else if (kind === 'conversation') {
          event.preventDefault();
          const parentBtn = focusables.find(
            item => item.dataset.treeKind === 'project' && item.dataset.projectId === projectId,
          );
          parentBtn?.focus();
        }
      }
    },
    [renaming, tree, onRenameConversation, mutationDisabled, beginRename],
  );

  const nodeByProjectId = useMemo(() => {
    const map = new Map<string, TreeProjectNode>();
    for (const node of tree.nodes) map.set(node.project.project_id, node);
    return map;
  }, [tree.nodes]);

  const filterBarVisible = searchOpen || tree.filterQuery.length > 0;
  const sidebarShortcut = shortcutLabel('sidebar');
  const searchShortcut = shortcutLabel('search');
  const settingsShortcut = shortcutLabel('settings');
  const addFolderTitle = directoryPickerPending
    ? '正在等待选择文件夹…'
    : directoryPickerSupported === false
      ? '打开或新建项目'
      : '打开文件夹';
  const connectionWarningTitle = !active
    ? '已保留页面'
    : connectionStatus === 'connecting'
      ? '连接中'
      : connectionStatus === 'authentication'
        ? '需重连'
        : connectionStatus === 'disconnected'
          ? '连接中断'
          : undefined;

  const renderConversationRow = (
    node: TreeProjectNode,
    item: ConversationSummary,
    archivedRow = false,
    standalone = false,
  ) => {
    const projectId = node.project.project_id;
    const resolvedActiveConv = activeConversationId ?? node.project.default_conversation_id ?? 'default';
    const isConvActive = node.isActive && item.conversation_id === resolvedActiveConv;
    const isRenaming =
      renaming?.projectId === projectId && renaming.conversationId === item.conversation_id;
    const menuOpen =
      openMenu?.kind === 'conversation' &&
      openMenu.projectId === projectId &&
      openMenu.conversationId === item.conversation_id;
    const normalizedStatus = normalizeConversationStatus((item as { status: unknown }).status);
    const problemMessage = extractProblemMessage(item);
    const statusLabel = CONVERSATION_STATUS[normalizedStatus] ?? '就绪';
    const indicator = resolveConversationIndicator(item);
    const stratum = resolveConversationStratum(item);
    const isWorking = normalizedStatus === 'running' || normalizedStatus === 'needs_attention';
    const statusTier: 'working' | 'settled' = isWorking ? 'working' : 'settled';
    const titleSplit = splitConversationTitle(item.name);
    const selectDisabled = treeLocked || (!isConvActive && !connected);
    const canRename = Boolean(onRenameConversation);
    const isArchived = archivedRow || Boolean(item.archived);
    const relativeTime = formatCompactRelativeTime(item.updated_at_ms, nowMs);
    const coordinatorRuntime = item.coordinator_runtime?.trim() || null;
    const coordinatorLabel = item.coordinator_label?.trim() || null;
    const workspacePath = item.workspace?.trim() || node.project.workspace?.trim() || '';
    const canRevealWorkspace = Boolean(revealProjectHandler || api?.revealWorkspacePath);
    const tooltipMeta = [
      item.name,
      coordinatorLabel || coordinatorRuntime,
      statusLabel,
    ]
      .filter(Boolean)
      .join(' · ');
    const convTooltip = problemMessage ? `${tooltipMeta}\n${problemMessage}` : tooltipMeta;

    return (
      <div
        key={item.conversation_id}
        className={`tree-conversation-row${isConvActive ? ' is-active' : ''}${isArchived ? ' is-archived' : ''}${item.pinned ? ' is-pinned' : ''}${standalone ? ' is-standalone' : ''}`}
        role="treeitem"
        aria-level={standalone ? 1 : 2}
        aria-selected={isConvActive}
        data-indicator={indicator}
        data-status-tier={statusTier}
        data-strata={stratum}
        data-has-time={relativeTime ? 'true' : undefined}
        data-has-right-meta={relativeTime || coordinatorRuntime ? 'true' : undefined}
        data-menu-open={menuOpen ? 'true' : undefined}
        onContextMenu={event => {
          if (isRenaming || mutationDisabled) return;
          event.preventDefault();
          event.stopPropagation();
          openConversationContextMenu(projectId, item.conversation_id, event.currentTarget);
        }}
      >
        {isRenaming ? (
          <form className="wts-inline-rename-form" onSubmit={handleRenameSubmit}>
            <span className="wts-conv-indicator" data-indicator={indicator} aria-hidden="true">
              {renderConversationIndicatorGlyph(indicator)}
            </span>
            <input
              ref={renameInputRef}
              type="text"
              className="wts-inline-rename-input"
              aria-label="重命名对话"
              value={renameDraft}
              maxLength={200}
              disabled={renameSubmitting}
              onChange={event => setRenameDraft(event.target.value)}
              onCompositionStart={() => {
                renameComposingRef.current = true;
              }}
              onCompositionEnd={() => {
                renameComposingRef.current = false;
              }}
              onKeyDown={event => {
                if (composingKey(event, renameComposingRef.current)) return;
                if (event.key === 'Escape') {
                  event.preventDefault();
                  event.stopPropagation();
                  cancelRename();
                }
              }}
              onBlur={() => {
                if (renameCancelledRef.current) {
                  renameCancelledRef.current = false;
                  return;
                }
                void commitRename();
              }}
            />
          </form>
        ) : (
          <>
            <button
              type="button"
              className="wts-conv-trigger wts-tree-focusable"
              data-tree-kind="conversation"
              data-project-id={projectId}
              data-conversation-id={item.conversation_id}
              aria-current={isConvActive && route === 'chat' ? 'page' : undefined}
              disabled={selectDisabled}
              title={convTooltip}
              onClick={() => void handleSelectConversation(projectId, item.conversation_id)}
              onDoubleClick={() => {
                if (isConvActive && canRename && !mutationDisabled) {
                  beginRename(projectId, item);
                }
              }}
            >
              <span
                className="wts-conv-indicator"
                data-indicator={indicator}
                role={
                  indicator === 'needs_attention' ||
                  indicator === 'running' ||
                  indicator === 'paused' ||
                  indicator === 'pinned'
                    ? 'img'
                    : undefined
                }
                aria-label={
                  indicator === 'pinned'
                    ? '已置顶'
                    : indicator === 'idle'
                      ? undefined
                      : problemMessage
                        ? `${statusLabel}：${problemMessage}`
                        : statusLabel
                }
                aria-hidden={indicator === 'idle' ? true : undefined}
              >
                {renderConversationIndicatorGlyph(indicator)}
              </span>
              {titleSplit ? (
                <MiddleTruncatedTitle head={titleSplit.head} tail={titleSplit.tail} />
              ) : (
                <span className="wts-conv-title wts-convo-title">{item.name}</span>
              )}
              {isArchived && <span className="wts-conv-archived-tag">已归档</span>}
            </button>
            <div className="wts-conv-right">
              {coordinatorRuntime && (
                <span
                  className="wts-conv-coordinator"
                  aria-hidden="true"
                  title={coordinatorLabel ?? coordinatorRuntime}
                >
                  <AgentAvatar runtime={coordinatorRuntime} className="wts-conv-agent-avatar" />
                </span>
              )}
              {relativeTime && (
                <span className="wts-conv-time tabular-nums" aria-hidden="true">
                  {relativeTime}
                </span>
              )}
              <div className="wts-conv-menu-slot">
                <button
                  type="button"
                  className="wts-row-action wts-conv-menu-trigger"
                  aria-label={`${item.name}：更多操作`}
                  title="更多操作"
                  aria-haspopup="menu"
                  aria-expanded={menuOpen}
                  disabled={mutationDisabled}
                  onClick={event => {
                    event.stopPropagation();
                    toggleConversationMenu(projectId, item.conversation_id, event.currentTarget);
                  }}
                >
                  <Ellipsis size={16} strokeWidth={1.75} aria-hidden="true" />
                </button>
              </div>
            </div>
          </>
        )}

        {menuOpen && (
          <div
            className="menu wts-popover wts-row-popover wts-conv-popover"
            role="menu"
            aria-label={`${item.name} 对话操作`}
            data-placement={openMenu.placement}
          >
            <button
              type="button"
              role="menuitem"
              className="menu-item"
              disabled={mutationDisabled}
              onClick={() => {
                closeMenu(true);
                void handleSetConversationFlags(projectId, item, { pinned: !item.pinned });
              }}
            >
              {item.pinned ? (
                <PinOff size={14} strokeWidth={1.75} aria-hidden="true" />
              ) : (
                <Pin size={14} strokeWidth={1.75} aria-hidden="true" />
              )}
              <span>{item.pinned ? '取消置顶' : '置顶'}</span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="menu-item"
              disabled={!canRename || mutationDisabled}
              onClick={() => beginRename(projectId, item)}
            >
              <PencilLine size={14} strokeWidth={1.75} aria-hidden="true" />
              <span>重命名</span>
            </button>
            {onForkConversation && !isArchived && (
              <button
                type="button"
                role="menuitem"
                className="menu-item"
                disabled={mutationDisabled}
                onClick={() => {
                  closeMenu(true);
                  void handleForkConversation(projectId, item.conversation_id);
                }}
              >
                <GitFork size={14} strokeWidth={1.75} aria-hidden="true" />
                <span>新建分支对话</span>
              </button>
            )}
            {!standalone && (
              <button
                type="button"
                role="menuitem"
                className="menu-item"
                disabled={mutationDisabled}
                onClick={() => {
                  closeMenu(true);
                  void handleQuickNewConversation(projectId);
                }}
              >
                <MessageSquarePlus size={14} strokeWidth={1.75} aria-hidden="true" />
                <span>同项目新建对话</span>
              </button>
            )}
            <hr className="menu-separator" />
            <button
              type="button"
              role="menuitem"
              className="menu-item"
              onClick={() => {
                closeMenu(true);
                void handleCopyConversationId(projectId, item.conversation_id, item.name, {
                  projectName: standalone ? undefined : node.project.name,
                  status: item.status,
                  coordinatorRuntime,
                  coordinatorLabel,
                  updatedAtMs: item.updated_at_ms ?? null,
                });
              }}
            >
              <Copy size={14} strokeWidth={1.75} aria-hidden="true" />
              <span>复制对话 ID</span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="menu-item"
              onClick={() => {
                closeMenu(true);
                void handleCopyPlainText(item.name, 'copy-conversation-title', '已复制对话标题');
              }}
            >
              <ClipboardCopy size={14} strokeWidth={1.75} aria-hidden="true" />
              <span>复制对话标题</span>
            </button>
            {!standalone && workspacePath && (
              <button
                type="button"
                role="menuitem"
                className="menu-item"
                onClick={() => {
                  closeMenu(true);
                  void handleCopyPlainText(workspacePath, 'copy-workspace-path', '已复制工作区路径');
                }}
              >
                <Folder size={14} strokeWidth={1.75} aria-hidden="true" />
                <span>复制工作区路径</span>
              </button>
            )}
            {!standalone && canRevealWorkspace && (
              <button
                type="button"
                role="menuitem"
                className="menu-item"
                disabled={!connected}
                onClick={() => {
                  closeMenu(true);
                  void handleRevealProject(projectId);
                }}
              >
                <FolderOpen size={14} strokeWidth={1.75} aria-hidden="true" />
                <span>打开工作区目录</span>
              </button>
            )}
            <hr className="menu-separator" />
            {onExportConversation && (
              <button
                type="button"
                role="menuitem"
                className="menu-item"
                disabled={mutationDisabled}
                onClick={() => {
                  closeMenu(true);
                  void onExportConversation(projectId, item.conversation_id);
                }}
              >
                <Download size={14} strokeWidth={1.75} aria-hidden="true" />
                <span>导出对话</span>
              </button>
            )}
            <button
              type="button"
              role="menuitem"
              className="menu-item"
              disabled={mutationDisabled}
              onClick={() => {
                closeMenu(true);
                void handleSetConversationFlags(projectId, item, { archived: !isArchived });
              }}
            >
              {isArchived ? (
                <ArchiveRestore size={14} strokeWidth={1.75} aria-hidden="true" />
              ) : (
                <Archive size={14} strokeWidth={1.75} aria-hidden="true" />
              )}
              <span>{isArchived ? '恢复' : '归档'}</span>
            </button>
            {onDeleteConversation && (
              <>
                <hr className="menu-separator" />
                <button
                  type="button"
                  role="menuitem"
                  className="menu-item wts-menu-item-danger"
                  disabled={mutationDisabled || deleting}
                  onClick={() => {
                    closeMenu(false);
                    setDeleteTarget({
                      projectId,
                      conversationId: item.conversation_id,
                      name: item.name,
                    });
                  }}
                >
                  <Trash2 size={14} strokeWidth={1.75} aria-hidden="true" />
                  <span>删除对话</span>
                </button>
              </>
            )}
          </div>
        )}
      </div>
    );
  };

  const renderStratifiedConversations = (node: TreeProjectNode, standalone = false) => {
    const projectId = node.project.project_id;
    const scopeKey = `${standalone ? 'scratch' : 'project'}:${projectId}`;
    const resolvedActiveConv =
      activeConversationId ?? node.project.default_conversation_id ?? 'default';

    if (tree.filterQuery.trim()) {
      return node.visibleConversations.map(item =>
        renderConversationRow(node, item, false, standalone),
      );
    }

    const { foreground, settled, shouldStratify } = partitionConversationsForStrata(
      node.visibleConversations,
    );

    if (!shouldStratify) {
      return [...foreground, ...settled].map(item =>
        renderConversationRow(node, item, false, standalone),
      );
    }

    const hasActiveSettled =
      node.isActive && settled.some(item => item.conversation_id === resolvedActiveConv);
    const defaultExpanded =
      settled.length < SETTLED_AUTO_COLLAPSE_THRESHOLD ||
      hasActiveSettled ||
      node.isWatermarkExpanded;
    const isSettledExpanded = settledExpandedByScope[scopeKey] ?? defaultExpanded;
    const safeScopeId = projectId.replace(/[^A-Za-z0-9_-]/g, '_');
    const settledGroupId = `${settledBaseId}-${standalone ? 's' : 'p'}-${safeScopeId}`;

    return (
      <>
        {foreground.map(item => renderConversationRow(node, item, false, standalone))}
        <div
          className={`wts-settled-shelf${standalone ? ' is-standalone' : ''}`}
          data-expanded={isSettledExpanded ? 'true' : 'false'}
        >
          <button
            type="button"
            className={`wts-settled-toggle${standalone ? ' is-standalone' : ''}`}
            aria-expanded={isSettledExpanded}
            aria-controls={settledGroupId}
            onClick={() => toggleSettledExpanded(scopeKey, isSettledExpanded)}
          >
            <span className="wts-settled-toggle-label">已完成 / 静默</span>
            <span className="wts-settled-toggle-rule" aria-hidden="true" />
            <span className="wts-settled-toggle-count tabular-nums">{settled.length}</span>
            <ChevronDown
              size={12}
              strokeWidth={1.75}
              className="wts-settled-toggle-chevron"
              aria-hidden="true"
            />
          </button>
          <div
            id={settledGroupId}
            className="wts-settled-collapse"
            data-expanded={isSettledExpanded ? 'true' : 'false'}
            aria-hidden={!isSettledExpanded || undefined}
            inert={!isSettledExpanded}
          >
            <div className="wts-settled-collapse-inner">
              <div className="wts-settled-group" role="group" aria-label="已完成或静默对话">
                {settled.map(item => renderConversationRow(node, item, false, standalone))}
              </div>
            </div>
          </div>
        </div>
      </>
    );
  };

  const renderBottomBar = (collapsedMode: boolean) => {
    const hintSide = collapsedMode ? 'right' : 'top';
    const taskCenterActive = TASK_CENTER_ROUTES.has(route);
    const taskCenterAriaLabel =
      pendingAttentionCount > 0
        ? `任务中心（${pendingAttentionCount} 项待处理）`
        : '任务中心';
    const taskCenterHintLabel = taskCenterAriaLabel;
    const settingsOffline = !connected || !active;
    const settingsHintLabel =
      settingsOffline && connectionWarningTitle
        ? `设置（${settingsShortcut}）· ${connectionWarningTitle}`
        : `设置（${settingsShortcut}）`;
    const attentionBadgeText =
      pendingAttentionCount > 99 ? '99+' : String(pendingAttentionCount);
    const agentUpdateCountSafe = Math.max(0, Math.floor(agentUpdateCount ?? 0));
    const agentUpdateBadgeText =
      agentUpdateCountSafe > 9 ? '9+' : String(agentUpdateCountSafe);
    const agentUpdateNamesList = (agentUpdateNames ?? []).filter(Boolean);
    const agentUpdateHintLabel =
      agentUpdateNamesList.length > 0
        ? `${agentUpdateCountSafe} 个 Agent 有新版可更新（${agentUpdateNamesList.slice(0, 3).join('、')}${agentUpdateNamesList.length > 3 ? ' 等' : ''}）· 点击前往更新`
        : `${agentUpdateCountSafe} 个 Agent 有新版可更新 · 点击前往更新`;

    const agentUpdateButton =
      agentUpdateCountSafe > 0 ? (
        <button
          type="button"
          className={`wts-agent-update-btn${collapsedMode ? ' is-collapsed' : ''}`}
          aria-label={agentUpdateHintLabel}
          disabled={navDisabled}
          onClick={() => onOpenAgentUpdates?.()}
        >
          <Bot size={14} strokeWidth={1.75} aria-hidden="true" />
          <span className="wts-agent-update-badge tabular-nums" aria-hidden="true">
            {agentUpdateBadgeText}
          </span>
        </button>
      ) : null;

    const taskCenterButton = (
      <button
        type="button"
        className={
          collapsedMode
            ? `wts-bottom-icon-btn wts-utility-btn${taskCenterActive ? ' is-active' : ''}`
            : `wts-bottom-nav-btn wts-bottom-task-center wts-utility-btn${taskCenterActive ? ' is-active' : ''}`
        }
        aria-label={taskCenterAriaLabel}
        aria-current={taskCenterActive ? 'page' : undefined}
        disabled={navDisabled}
        onClick={() => onNavigate('task-center')}
      >
        <ClipboardList size={14} strokeWidth={1.75} aria-hidden="true" />
        {!collapsedMode && <span className="wts-bottom-label">任务中心</span>}
        {pendingAttentionCount > 0 &&
          (collapsedMode ? (
            <span className="wts-bottom-dot is-attention" aria-hidden="true" />
          ) : (
            <span className="wts-nav-badge is-attention tabular-nums" aria-hidden="true">
              {attentionBadgeText}
            </span>
          ))}
      </button>
    );

    const settingsButton = (
      <button
        type="button"
        className={
          collapsedMode
            ? `wts-bottom-icon-btn wts-utility-btn${route === 'settings' ? ' is-active' : ''}`
            : `wts-bottom-nav-btn wts-bottom-settings wts-utility-btn${route === 'settings' ? ' is-active' : ''}`
        }
        aria-label="设置"
        aria-current={route === 'settings' ? 'page' : undefined}
        disabled={navDisabled}
        onClick={() => onNavigate('settings')}
      >
        <Settings size={14} strokeWidth={1.75} aria-hidden="true" />
        {!collapsedMode && <span className="wts-bottom-label">设置</span>}
        {settingsOffline && (
          <span className="wts-bottom-connection-badge" aria-hidden="true">
            <ConnectionState connection={connectionStatus} active={active} />
          </span>
        )}
      </button>
    );

    return (
      <nav
        className={collapsedMode ? 'wts-bottom-bar wts-rail-utilities' : 'wts-bottom-bar'}
        aria-label={collapsedMode ? '工作台与全局入口' : '工作台与设置'}
      >
        {collapsedMode ? (
          <Hint side={hintSide} label={taskCenterHintLabel}>
            {navDisabled ? (
              <span className="wts-bottom-hint-span" tabIndex={-1}>
                {taskCenterButton}
              </span>
            ) : (
              taskCenterButton
            )}
          </Hint>
        ) : (
          taskCenterButton
        )}

        <Hint side={hintSide} label={settingsHintLabel}>
          {navDisabled ? (
            <span className="wts-bottom-hint-span" tabIndex={-1}>
              {settingsButton}
            </span>
          ) : (
            settingsButton
          )}
        </Hint>

        <NativeQuotaRing
          api={api}
          projectId={activeProjectId}
          conversationId={activeConversationId}
          connected={connected}
          visible={active}
          refreshKey={treeVersion}
          placement="sidebar"
        />

        {agentUpdateButton && (
          <Hint side={hintSide} label={agentUpdateHintLabel}>
            {navDisabled ? (
              <span className="wts-bottom-hint-span" tabIndex={-1}>
                {agentUpdateButton}
              </span>
            ) : (
              agentUpdateButton
            )}
          </Hint>
        )}

        <AppUpdateControl
          api={api}
          connected={connected}
          collapsed={collapsedMode}
          disabled={navDisabled}
          hintSide={hintSide}
        />
      </nav>
    );
  };

  if (effectiveCollapsed) {
    const automationsAriaLabel =
      unreadAutomationsCount > 0
        ? `自动化（${unreadAutomationsCount} 项未读）`
        : '自动化';

    return (
      <div ref={rootRef} className="workspace-tree-sidebar is-collapsed" data-collapsed="true">
        <div className="wts-rail-top">
          <button
            type="button"
            className="rail-home"
            aria-label="返回项目入口"
            title="项目入口"
            disabled={homeDisabled}
            onClick={onHome}
          >
            <Prism />
          </button>
          <IconButton
            size="sm"
            className="directory-toggle wts-header-btn"
            label="展开左侧栏"
            title={`展开左侧栏（${sidebarShortcut}）`}
            aria-expanded={false}
            icon={<PanelLeftOpen size={16} strokeWidth={1.75} />}
            onClick={onToggleCollapse}
          />
        </div>

        <nav className="wts-rail-nav" aria-label="主导航">
          <Hint side="right" label="新对话">
            <button
              type="button"
              className="wts-rail-nav-btn wts-rail-new-chat"
              aria-label="新对话"
              disabled={mutationDisabled}
              aria-busy={creatingScratch || undefined}
              onClick={() => void handleSmartNewConversation()}
            >
              {creatingScratch ? (
                <LoaderCircle size={14} strokeWidth={1.75} className="spin" aria-hidden="true" />
              ) : (
                <SquarePen size={14} strokeWidth={1.75} aria-hidden="true" />
              )}
            </button>
          </Hint>
          <Hint side="right" label={automationsAriaLabel}>
            <button
              type="button"
              className={`wts-rail-nav-btn${route === 'automations' ? ' is-active' : ''}`}
              aria-label={automationsAriaLabel}
              aria-current={route === 'automations' ? 'page' : undefined}
              disabled={navDisabled}
              onClick={() => onNavigate('automations')}
            >
              <CalendarClock size={14} strokeWidth={1.75} aria-hidden="true" />
              {unreadAutomationsCount > 0 && (
                <span className="wts-bottom-dot is-live" aria-hidden="true" />
              )}
            </button>
          </Hint>
          <Hint side="right" label="团队">
            <button
              type="button"
              className={`wts-rail-nav-btn${route === 'teams' ? ' is-active' : ''}`}
              aria-label="团队"
              aria-current={route === 'teams' ? 'page' : undefined}
              disabled={navDisabled}
              onClick={() => onNavigate('teams')}
            >
              <Users size={14} strokeWidth={1.75} aria-hidden="true" />
            </button>
          </Hint>
          <Hint side="right" label="资源库">
            <button
              type="button"
              className={`wts-rail-nav-btn${route === 'resources' ? ' is-active' : ''}`}
              aria-label="资源库"
              aria-current={route === 'resources' ? 'page' : undefined}
              disabled={navDisabled}
              onClick={() => onNavigate('resources')}
            >
              <Library size={14} strokeWidth={1.75} aria-hidden="true" />
            </button>
          </Hint>
        </nav>

        <nav className="wts-rail-projects" aria-label="项目快捷切换">
          {tree.regularProjects.map(project => {
            const isActive = project.project_id === activeProjectId;
            const node = nodeByProjectId.get(project.project_id);
            const effectiveStatus =
              node?.effectiveStatus ??
              normalizeConversationStatus((project as { status: unknown }).status);
            const railTitle = node?.problemMessage
              ? `${project.name}\n${displayPath(project.workspace)}\n${PROJECT_STATUS_LABEL[effectiveStatus]}：${node.problemMessage}`
              : `${project.name}\n${displayPath(project.workspace)}`;
            const showDot =
              effectiveStatus === 'running' ||
              effectiveStatus === 'needs_attention' ||
              effectiveStatus === 'paused';
            const hue = projectHue(project.project_id || project.name);
            const monogram = projectMonogram(project.name);
            const statusLabel = PROJECT_STATUS_LABEL[effectiveStatus];
            const selectDisabled = treeLocked || (!isActive && !connected);
            return (
              <button
                key={project.project_id}
                type="button"
                className={`wts-rail-project${isActive ? ' is-active' : ''}`}
                data-project-hue={hue}
                aria-label={`${project.name}（${statusLabel}）`}
                aria-current={isActive ? 'true' : undefined}
                title={railTitle}
                disabled={selectDisabled}
                onClick={() => void handleSelectProject(project.project_id)}
              >
                <span className="wts-rail-monogram" aria-hidden="true">
                  {monogram}
                </span>
                {showDot && (
                  <span
                    className="wts-rail-dot"
                    data-status={effectiveStatus}
                    aria-hidden="true"
                  />
                )}
              </button>
            );
          })}
          <Hint side="right" label={addFolderTitle}>
            <button
              type="button"
              className="wts-rail-add"
              aria-label={addFolderTitle}
              disabled={treeLocked || !connected}
              aria-busy={directoryPickerPending || undefined}
              onClick={handleAddFolder}
            >
              {directoryPickerPending ? (
                <LoaderCircle size={16} strokeWidth={1.75} className="spin" aria-hidden="true" />
              ) : (
                <FolderPlus size={16} strokeWidth={1.75} aria-hidden="true" />
              )}
            </button>
          </Hint>
        </nav>

        <div className="wts-bottom wts-rail-bottom">{renderBottomBar(true)}</div>
      </div>
    );
  }

  const trimmedFilter = tree.filterQuery.trim();
  const effectiveProjectsExpanded = Boolean(trimmedFilter) || projectsSectionExpanded;
  const effectiveChatsExpanded = Boolean(trimmedFilter) || chatsSectionExpanded;
  const hasFilterEmptyState =
    Boolean(trimmedFilter) && tree.projectNodes.length === 0 && tree.scratchNodes.length === 0;
  const addFolderDisabled = treeLocked || !connected;
  const addFolderButton = (
    <button
      type="button"
      className="wts-section-action-btn"
      aria-label={addFolderTitle}
      aria-busy={directoryPickerPending || undefined}
      disabled={addFolderDisabled}
      onClick={handleAddFolder}
    >
      {directoryPickerPending ? (
        <LoaderCircle size={16} strokeWidth={1.75} className="spin" aria-hidden="true" />
      ) : (
        <FolderPlus size={16} strokeWidth={1.75} aria-hidden="true" />
      )}
    </button>
  );
  const newStandaloneButton = (
    <button
      type="button"
      className="wts-section-action-btn"
      aria-label="新建独立对话"
      aria-busy={creatingScratch || undefined}
      disabled={mutationDisabled}
      onClick={() => void handleQuickNewScratchConversation()}
    >
      {creatingScratch ? (
        <LoaderCircle size={16} strokeWidth={1.75} className="spin" aria-hidden="true" />
      ) : (
        <Plus size={16} strokeWidth={1.75} aria-hidden="true" />
      )}
    </button>
  );

  return (
    <div ref={rootRef} className="workspace-tree-sidebar" data-collapsed="false">
      <div
        className="wts-header"
        onMouseDown={headerDragHandlers.onMouseDown}
        onDoubleClick={headerDragHandlers.onDoubleClick}
      >
        <button
          type="button"
          className="wts-brand"
          aria-label="返回项目入口"
          title="项目入口"
          disabled={homeDisabled}
          onClick={onHome}
        >
          <Prism />
          <strong className="wts-brand-title">PrismLab</strong>
        </button>

        <div className="wts-header-actions">
          <IconButton
            size="sm"
            className="directory-toggle wts-header-btn"
            label="收起左侧栏"
            title={`收起左侧栏（${sidebarShortcut}）`}
            aria-expanded={true}
            icon={<PanelLeftClose size={16} strokeWidth={1.75} />}
            onClick={onToggleCollapse}
          />
          {onCloseMobile && (
            <IconButton
              size="sm"
              className="mobile-close wts-mobile-close"
              label="收起导航"
              icon={<X size={16} strokeWidth={1.75} />}
              onClick={onCloseMobile}
            />
          )}
        </div>
      </div>

      <nav className="wts-top-nav" aria-label="主导航">
        <button
          type="button"
          className="wts-top-nav-item wts-new-chat-btn"
          disabled={mutationDisabled}
          aria-busy={creatingScratch || undefined}
          onClick={() => void handleSmartNewConversation()}
        >
          {creatingScratch ? (
            <LoaderCircle size={14} strokeWidth={1.75} className="spin" aria-hidden="true" />
          ) : (
            <SquarePen size={14} strokeWidth={1.75} aria-hidden="true" />
          )}
          <span className="wts-top-nav-label">新对话</span>
        </button>

        <button
          type="button"
          className={`wts-top-nav-item${route === 'automations' ? ' is-active' : ''}`}
          aria-label={
            unreadAutomationsCount > 0
              ? `自动化（${unreadAutomationsCount} 项未读）`
              : undefined
          }
          aria-current={route === 'automations' ? 'page' : undefined}
          disabled={navDisabled}
          onClick={() => onNavigate('automations')}
        >
          <CalendarClock size={14} strokeWidth={1.75} aria-hidden="true" />
          <span className="wts-top-nav-label">自动化</span>
          {unreadAutomationsCount > 0 && (
            <span className="wts-nav-badge is-live tabular-nums" aria-hidden="true">
              {unreadAutomationsCount > 99 ? '99+' : unreadAutomationsCount}
            </span>
          )}
        </button>

        <button
          type="button"
          className={`wts-top-nav-item${route === 'teams' ? ' is-active' : ''}`}
          aria-current={route === 'teams' ? 'page' : undefined}
          disabled={navDisabled}
          onClick={() => onNavigate('teams')}
        >
          <Users size={14} strokeWidth={1.75} aria-hidden="true" />
          <span className="wts-top-nav-label">团队</span>
        </button>

        <button
          type="button"
          className={`wts-top-nav-item${route === 'resources' ? ' is-active' : ''}`}
          aria-current={route === 'resources' ? 'page' : undefined}
          disabled={navDisabled}
          onClick={() => onNavigate('resources')}
        >
          <Library size={14} strokeWidth={1.75} aria-hidden="true" />
          <span className="wts-top-nav-label">资源库</span>
        </button>
      </nav>

      {filterBarVisible && (
        <div id={filterBarId} className="wts-filter-bar">
          <Search size={14} strokeWidth={1.75} className="wts-filter-icon" aria-hidden="true" />
          <input
            ref={filterInputRef}
            type="search"
            className="wts-filter-input"
            aria-label="筛选项目或对话"
            placeholder="筛选项目或对话…"
            value={tree.filterQuery}
            autoComplete="off"
            spellCheck={false}
            onChange={event => tree.setFilterQuery(event.target.value)}
            onCompositionStart={() => {
              filterComposingRef.current = true;
            }}
            onCompositionEnd={() => {
              filterComposingRef.current = false;
            }}
            onKeyDown={handleFilterKeyDown}
          />
          {tree.filterQuery ? (
            <button
              type="button"
              className="wts-filter-clear"
              aria-label="清空筛选"
              title="清空筛选"
              onClick={() => {
                tree.setFilterQuery('');
                filterInputRef.current?.focus();
              }}
            >
              <X size={14} strokeWidth={1.75} aria-hidden="true" />
            </button>
          ) : (
            onOpenCommandPalette && (
              <button
                type="button"
                className="wts-filter-palette"
                aria-label="打开全局搜索与命令面板"
                title={`命令面板（${searchShortcut}）`}
                disabled={navDisabled}
                onClick={onOpenCommandPalette}
              >
                <kbd>{searchShortcut}</kbd>
              </button>
            )
          )}
        </div>
      )}

      <div ref={treeScrollRef} className="wts-tree-scroll">
        {hasFilterEmptyState ? (
          <div className="wts-empty-state" role="status">
            <p>没有匹配“{trimmedFilter}”的项目或对话</p>
            <TextButton
              onClick={() => {
                tree.setFilterQuery('');
                filterInputRef.current?.focus();
              }}
            >
              清空筛选
            </TextButton>
          </div>
        ) : (
          <div
            ref={treeRootRef}
            className="wts-tree"
            role="tree"
            aria-label="项目与对话目录"
            onKeyDown={handleTreeKeyDown}
          >
            <section className="wts-section" data-section="projects" aria-label="项目">
              <div className="wts-section-header">
                <button
                  type="button"
                  className="wts-section-toggle"
                  aria-expanded={effectiveProjectsExpanded}
                  onClick={toggleProjectsSection}
                >
                  <ChevronDown size={12} strokeWidth={1.75} className="wts-section-chevron" aria-hidden="true" />
                  <span>项目</span>
                </button>
                <div className="wts-section-actions">
                  <Hint side="top" label="筛选项目与对话">
                    <button
                      ref={searchToggleRef}
                      type="button"
                      className={`wts-section-action-btn${filterBarVisible ? ' is-on' : ''}`}
                      aria-label="筛选项目与对话"
                      aria-expanded={filterBarVisible}
                      aria-controls={filterBarVisible ? filterBarId : undefined}
                      onClick={handleSearchToggle}
                    >
                      <Search size={16} strokeWidth={1.75} aria-hidden="true" />
                    </button>
                  </Hint>
                  <Hint side="top" label={addFolderTitle}>
                    {addFolderDisabled ? (
                      <span className="wts-bottom-hint-span" tabIndex={-1}>
                        {addFolderButton}
                      </span>
                    ) : (
                      addFolderButton
                    )}
                  </Hint>
                </div>
              </div>

              <div
                className="wts-section-collapse"
                data-expanded={effectiveProjectsExpanded ? 'true' : 'false'}
                aria-hidden={!effectiveProjectsExpanded || undefined}
                inert={!effectiveProjectsExpanded}
              >
                <div className="wts-section-collapse-inner">
                  {tree.regularProjects.length === 0 ? (
                    <div className="wts-section-empty">
                      <p>暂无项目</p>
                      <button
                        type="button"
                        className="wts-section-empty-cta"
                        disabled={addFolderDisabled}
                        onClick={handleAddFolder}
                      >
                        <FolderPlus size={12} strokeWidth={1.75} aria-hidden="true" />
                        <span>打开文件夹</span>
                      </button>
                    </div>
                  ) : tree.projectNodes.length === 0 ? (
                    <div className="wts-section-empty-quiet">无匹配项目</div>
                  ) : (
                    tree.projectNodes.map(node => {
              const { project } = node;
              const projectId = project.project_id;
              const fullPath = displayPath(project.workspace);
              const projectMenuOpen =
                openMenu?.kind === 'project' && openMenu.projectId === projectId;
              const showRestStatus =
                node.effectiveStatus === 'running' ||
                node.effectiveStatus === 'needs_attention' ||
                node.effectiveStatus === 'paused';
              const hasRestMeta = showRestStatus || (!node.isExpanded && node.conversationCount > 0);
              const projectSupportsMulti =
                supportsMultiConversation || Boolean(project.default_conversation_id);
              const isCreatingHere = creatingProjectId === projectId;
              const canRevealProject = Boolean(revealProjectHandler || api?.revealWorkspacePath);
              const projectTooltip = node.problemMessage
                ? `${project.name}\n${fullPath}\n${PROJECT_STATUS_LABEL[node.effectiveStatus]}：${node.problemMessage}`
                : `${project.name}\n${fullPath}`;
              const statusDotTitle = node.problemMessage
                ? `${PROJECT_STATUS_LABEL[node.effectiveStatus]}：${node.problemMessage}`
                : PROJECT_STATUS_LABEL[node.effectiveStatus];

              return (
                <div
                  key={projectId}
                  className={`wts-project-node${node.isActive ? ' is-active-project' : ''}${node.isPinned ? ' is-pinned' : ''}`}
                  role="treeitem"
                  aria-level={1}
                  aria-expanded={projectSupportsMulti ? node.isExpanded : undefined}
                  aria-selected={node.isActive}
                >
                  <div
                    className="wts-project-row"
                    data-active={node.isActive ? 'true' : undefined}
                    data-expanded={node.isExpanded ? 'true' : 'false'}
                    data-has-meta={hasRestMeta ? 'true' : undefined}
                    data-menu-open={projectMenuOpen ? 'true' : undefined}
                    onContextMenu={event => {
                      if (treeLocked) return;
                      event.preventDefault();
                      event.stopPropagation();
                      openProjectContextMenu(projectId, event.currentTarget);
                    }}
                  >
                    <button
                      type="button"
                      className="wts-project-trigger wts-tree-focusable"
                      data-tree-kind="project"
                      data-project-id={projectId}
                      title={projectTooltip}
                      onClick={() => handleProjectRowClick(node)}
                    >
                      <span className="wts-project-icon" aria-hidden="true">
                        <span className="wts-icon-rest">
                          {node.isExpanded ? (
                            <FolderOpen size={14} strokeWidth={1.75} />
                          ) : (
                            <Folder size={14} strokeWidth={1.75} />
                          )}
                        </span>
                        <span className="wts-icon-hover">
                          <ChevronRight size={14} strokeWidth={1.75} className="wts-project-chevron" />
                        </span>
                      </span>
                      <span className="wts-project-name">{project.name}</span>
                      {node.isPinned && (
                        <Pin size={12} strokeWidth={1.75} className="wts-project-pin-mark" aria-label="已置顶项目" />
                      )}
                    </button>

                    <div className="wts-project-right">
                      {hasRestMeta && (
                        <div className="wts-project-meta">
                          {showRestStatus && (
                            <span
                              className="wts-status-dot"
                              data-status={node.effectiveStatus}
                              role="img"
                              aria-label={statusDotTitle}
                              title={statusDotTitle}
                            >
                              {renderProjectStatusGlyph(node.effectiveStatus)}
                            </span>
                          )}
                          {!node.isExpanded && node.conversationCount > 0 && (
                            <span className="wts-project-count tabular-nums">
                              {node.conversationCount}
                            </span>
                          )}
                        </div>
                      )}

                      <div className="wts-project-actions">
                        <button
                          type="button"
                          className="wts-row-action"
                          aria-label={`在 ${project.name} 中新建对话`}
                          title="新建对话"
                          disabled={mutationDisabled}
                          onClick={event => {
                            event.stopPropagation();
                            void handleQuickNewConversation(projectId);
                          }}
                        >
                          {isCreatingHere ? (
                            <LoaderCircle size={16} strokeWidth={1.75} className="spin" aria-hidden="true" />
                          ) : (
                            <Plus size={16} strokeWidth={1.75} aria-hidden="true" />
                          )}
                        </button>
                        <button
                          type="button"
                          className="wts-row-action"
                          aria-label={`${project.name}：项目操作`}
                          title="项目操作"
                          aria-haspopup="menu"
                          aria-expanded={projectMenuOpen}
                          onClick={event => {
                            event.stopPropagation();
                            toggleProjectMenu(projectId, event.currentTarget);
                          }}
                        >
                          <Ellipsis size={16} strokeWidth={1.75} aria-hidden="true" />
                        </button>
                      </div>
                    </div>

                    {projectMenuOpen && (
                      <div
                        className="menu wts-popover wts-row-popover"
                        role="menu"
                        aria-label={`${project.name} 项目操作`}
                        data-placement={openMenu.placement}
                      >
                        <button
                          type="button"
                          role="menuitem"
                          className="menu-item"
                          disabled={mutationDisabled}
                          onClick={() => {
                            closeMenu(true);
                            void handleQuickNewConversation(projectId);
                          }}
                        >
                          <Plus size={14} strokeWidth={1.75} aria-hidden="true" />
                          <span>新建对话</span>
                        </button>
                        {!node.isActive && (
                          <button
                            type="button"
                            role="menuitem"
                            className="menu-item"
                            disabled={treeLocked || !connected}
                            onClick={() => {
                              closeMenu(true);
                              void handleSelectProject(projectId);
                            }}
                          >
                            <FolderOpen size={14} strokeWidth={1.75} aria-hidden="true" />
                            <span>打开项目</span>
                          </button>
                        )}
                        <button
                          type="button"
                          role="menuitem"
                          className="menu-item"
                          onClick={() => {
                            closeMenu(true);
                            tree.togglePinProject(projectId);
                          }}
                        >
                          {node.isPinned ? (
                            <PinOff size={14} strokeWidth={1.75} aria-hidden="true" />
                          ) : (
                            <Pin size={14} strokeWidth={1.75} aria-hidden="true" />
                          )}
                          <span>{node.isPinned ? '取消置顶' : '置顶'}</span>
                        </button>
                        {canRevealProject && (
                          <button
                            type="button"
                            role="menuitem"
                            className="menu-item"
                            disabled={!connected}
                            onClick={() => {
                              closeMenu(true);
                              void handleRevealProject(projectId);
                            }}
                          >
                            <FolderOpen size={14} strokeWidth={1.75} aria-hidden="true" />
                            <span>打开目录</span>
                          </button>
                        )}
                        <button
                          type="button"
                          role="menuitem"
                          className="menu-item"
                          disabled={!connected || node.loading}
                          onClick={() => {
                            closeMenu(true);
                            void tree.refreshProject(projectId);
                          }}
                        >
                          <RefreshCw size={14} strokeWidth={1.75} className={node.loading ? 'spin' : undefined} aria-hidden="true" />
                          <span>刷新</span>
                        </button>
                        {node.isActive && (
                          <>
                            <hr className="menu-separator" />
                            <button
                              type="button"
                              role="menuitem"
                              className="menu-item"
                              disabled={navDisabled}
                              onClick={() => {
                                closeMenu(false);
                                onNavigate('task-center');
                              }}
                            >
                              <ClipboardList size={14} strokeWidth={1.75} aria-hidden="true" />
                              <span>打开任务中心</span>
                            </button>
                          </>
                        )}
                        <hr className="menu-separator" />
                        <button
                          type="button"
                          role="menuitem"
                          className="menu-item"
                          disabled={homeDisabled}
                          onClick={() => {
                            closeMenu(true);
                            (onManageProjects ?? onHome)();
                          }}
                        >
                          <Folder size={14} strokeWidth={1.75} aria-hidden="true" />
                          <span>管理全部项目</span>
                        </button>
                        {projectSupportsMulti && (
                          <button
                            type="button"
                            role="menuitem"
                            className="menu-item"
                            onClick={() => {
                              closeMenu(true);
                              tree.expandProject(projectId);
                              tree.toggleShowArchived(projectId);
                            }}
                          >
                            <Archive size={14} strokeWidth={1.75} aria-hidden="true" />
                            <span>
                              {node.showingArchived ? '隐藏已归档对话' : '查看已归档对话'}
                            </span>
                            {node.archivedCount > 0 && (
                              <span className="menu-item-end tabular-nums">
                                {node.archivedCount}
                              </span>
                            )}
                          </button>
                        )}
                      </div>
                    )}
                  </div>

                  {projectSupportsMulti && (
                    <div
                      className="wts-group-collapse"
                      data-expanded={node.isExpanded ? 'true' : 'false'}
                      aria-hidden={!node.isExpanded || undefined}
                      inert={!node.isExpanded}
                    >
                      <div className="wts-group-collapse-inner">
                        {(node.isExpanded || node.loaded) && (
                          <div className="wts-conversation-list" role="group" aria-label={`${project.name} 的对话`}>
                            {node.loading && !node.loaded && node.visibleConversations.length === 0 ? (
                              <div className="wts-loading-rows" aria-busy="true" aria-label="正在读取对话">
                                <span className="wts-loading-bar" />
                                <span className="wts-loading-bar is-short" />
                              </div>
                            ) : node.error && node.visibleConversations.length === 0 ? (
                              <div className="wts-project-error" role="status">
                                <span title={node.error}>对话列表未读取</span>
                                <button
                                  type="button"
                                  className="wts-row-action"
                                  aria-label={`重新读取 ${project.name} 的对话`}
                                  title="重试"
                                  disabled={!connected || node.loading}
                                  onClick={() => void tree.refreshProject(projectId)}
                                >
                                    <RefreshCw
                                      size={16}
                                      strokeWidth={1.75}
                                      className={node.loading ? 'spin' : undefined}
                                      aria-hidden="true"
                                    />
                                  </button>
                                </div>
                              ) : node.visibleConversations.length === 0 && !tree.filterQuery.trim() ? (
                                <button
                                  type="button"
                                  className="wts-empty-conv-cta"
                                  disabled={mutationDisabled}
                                  onClick={() => void handleQuickNewConversation(projectId)}
                                >
                                  <Plus size={12} strokeWidth={1.75} aria-hidden="true" />
                                  <span>新建对话</span>
                                </button>
                              ) : (
                                <>
                                  {renderStratifiedConversations(node, false)}

                                  {node.hiddenCount > 0 && (
                                    <button
                                      type="button"
                                      className="wts-watermark-toggle tabular-nums"
                                      onClick={() =>
                                        handleToggleWatermark(
                                          projectId,
                                          false,
                                          node.isWatermarkExpanded,
                                        )
                                      }
                                    >
                                      <Plus size={12} strokeWidth={1.75} aria-hidden="true" />
                                      <span>展开其余 {node.hiddenCount} 个对话</span>
                                    </button>
                                  )}

                                  {node.isWatermarkExpanded && node.hasWatermarkOverflow && (
                                    <button
                                      type="button"
                                      className="wts-watermark-toggle"
                                      onClick={() =>
                                        handleToggleWatermark(
                                          projectId,
                                          false,
                                          node.isWatermarkExpanded,
                                        )
                                      }
                                    >
                                      <ChevronUp size={12} strokeWidth={1.75} aria-hidden="true" />
                                      <span>收起</span>
                                    </button>
                                  )}
                                </>
                              )}

                            {node.showingArchived && (
                              <div className="wts-archived-section">
                                <div className="wts-archived-heading">
                                  <span>已归档</span>
                                  {node.archivedConversations.length > 0 && (
                                    <span className="tabular-nums">
                                      {node.archivedConversations.length}
                                    </span>
                                  )}
                                </div>
                                {node.archivedConversations.length > 0 ? (
                                  node.archivedConversations.map(item =>
                                    renderConversationRow(node, item, true),
                                  )
                                ) : (
                                  <div className="wts-archived-empty">暂无已归档对话</div>
                                )}
                              </div>
                            )}
                          </div>
                        )}
                      </div>
                    </div>
                  )}
                </div>
              );
            })
                  )}
                </div>
              </div>
            </section>

            <section className="wts-section" data-section="conversations" aria-label="对话">
              <div className="wts-section-header">
                <button
                  type="button"
                  className="wts-section-toggle"
                  aria-expanded={effectiveChatsExpanded}
                  onClick={toggleChatsSection}
                >
                  <ChevronDown size={12} strokeWidth={1.75} className="wts-section-chevron" aria-hidden="true" />
                  <span>对话</span>
                </button>
                <div className="wts-section-actions">
                  <Hint side="top" label="新建独立对话">
                    {mutationDisabled ? (
                      <span className="wts-bottom-hint-span" tabIndex={-1}>
                        {newStandaloneButton}
                      </span>
                    ) : (
                      newStandaloneButton
                    )}
                  </Hint>
                </div>
              </div>

              <div
                className="wts-section-collapse"
                data-expanded={effectiveChatsExpanded ? 'true' : 'false'}
                aria-hidden={!effectiveChatsExpanded || undefined}
                inert={!effectiveChatsExpanded}
              >
                <div className="wts-section-collapse-inner">
                  <div className="wts-standalone-list">
                    {tree.scratchNodes.length === 0 ? (
                      trimmedFilter ? (
                        <div className="wts-section-empty-quiet">无匹配对话</div>
                      ) : (
                        <button
                          type="button"
                          className="wts-standalone-empty"
                          disabled={mutationDisabled}
                          onClick={() => void handleQuickNewScratchConversation()}
                        >
                          <Plus size={12} strokeWidth={1.75} aria-hidden="true" />
                          <span>暂无独立对话</span>
                        </button>
                      )
                    ) : (
                      tree.scratchNodes.map(scratchNode => {
                        const scratchId = scratchNode.project.project_id;
                        return (
                          <div key={scratchId} className="wts-standalone-group">
                            {scratchNode.loading &&
                            !scratchNode.loaded &&
                            scratchNode.visibleConversations.length === 0 ? (
                              <div
                                className="wts-loading-rows is-standalone"
                                aria-busy="true"
                                aria-label="正在读取独立对话"
                              >
                                <span className="wts-loading-bar" />
                                <span className="wts-loading-bar is-short" />
                              </div>
                            ) : scratchNode.error &&
                              scratchNode.visibleConversations.length === 0 ? (
                              <div className="wts-project-error is-standalone" role="status">
                                <span title={scratchNode.error}>独立对话未读取</span>
                                <button
                                  type="button"
                                  className="wts-row-action"
                                  aria-label="重新读取独立对话"
                                  title="重试"
                                  disabled={!connected || scratchNode.loading}
                                  onClick={() => void tree.refreshProject(scratchId)}
                                >
                                  <RefreshCw
                                    size={16}
                                    strokeWidth={1.75}
                                    className={scratchNode.loading ? 'spin' : undefined}
                                    aria-hidden="true"
                                  />
                                </button>
                              </div>
                            ) : scratchNode.visibleConversations.length === 0 && !trimmedFilter ? (
                              <button
                                type="button"
                                className="wts-standalone-empty"
                                disabled={mutationDisabled}
                                onClick={() => void handleQuickNewScratchConversation()}
                              >
                                <Plus size={12} strokeWidth={1.75} aria-hidden="true" />
                                <span>暂无独立对话</span>
                              </button>
                            ) : (
                              <>
                                {renderStratifiedConversations(scratchNode, true)}

                                {scratchNode.hiddenCount > 0 && (
                                  <button
                                    type="button"
                                    className="wts-watermark-toggle is-standalone tabular-nums"
                                    onClick={() =>
                                      handleToggleWatermark(
                                        scratchId,
                                        true,
                                        scratchNode.isWatermarkExpanded,
                                      )
                                    }
                                  >
                                    <Plus size={12} strokeWidth={1.75} aria-hidden="true" />
                                    <span>展开其余 {scratchNode.hiddenCount} 个对话</span>
                                  </button>
                                )}

                                {scratchNode.isWatermarkExpanded &&
                                  scratchNode.hasWatermarkOverflow && (
                                    <button
                                      type="button"
                                      className="wts-watermark-toggle is-standalone"
                                      onClick={() =>
                                        handleToggleWatermark(
                                          scratchId,
                                          true,
                                          scratchNode.isWatermarkExpanded,
                                        )
                                      }
                                    >
                                      <ChevronUp size={12} strokeWidth={1.75} aria-hidden="true" />
                                      <span>收起</span>
                                    </button>
                                  )}
                              </>
                            )}

                            {scratchNode.archivedCount > 0 && (
                              <button
                                type="button"
                                className="wts-standalone-archived-toggle tabular-nums"
                                onClick={() => tree.toggleShowArchived(scratchId)}
                              >
                                <Archive size={12} strokeWidth={1.75} aria-hidden="true" />
                                <span>
                                  {scratchNode.showingArchived
                                    ? '隐藏已归档对话'
                                    : `已归档对话（${scratchNode.archivedCount}）`}
                                </span>
                              </button>
                            )}

                            {scratchNode.showingArchived && (
                              <div className="wts-archived-section is-standalone">
                                {scratchNode.archivedConversations.length > 0 ? (
                                  scratchNode.archivedConversations.map(item =>
                                    renderConversationRow(scratchNode, item, true, true),
                                  )
                                ) : (
                                  <div className="wts-archived-empty is-standalone">
                                    暂无已归档对话
                                  </div>
                                )}
                              </div>
                            )}
                          </div>
                        );
                      })
                    )}
                  </div>
                </div>
              </div>
            </section>
          </div>
        )}
      </div>

      <div className="wts-bottom">{renderBottomBar(false)}</div>

      {deleteTarget && (
        <Modal
          title="删除对话"
          subtitle={deleteTarget.name}
          className="confirm-dialog"
          dismissButton={false}
          onClose={() => {
            if (!deleting) setDeleteTarget(null);
          }}
          closeDisabled={deleting}
          restoreFocusTo={menuTriggerRef.current}
        >
          <div className="modal-body">
            <p className="wts-delete-confirm-body">
              聊天记录、任务和会话状态会被删除，工作区文件不受影响。
            </p>
          </div>
          <ModalFooter>
            <Button
              variant="secondary"
              data-autofocus
              disabled={deleting}
              onClick={() => setDeleteTarget(null)}
            >
              取消
            </Button>
            <Button
              variant="danger"
              busy={deleting}
              disabled={deleting}
              onClick={() => void confirmDelete()}
            >
              确认删除
            </Button>
          </ModalFooter>
        </Modal>
      )}
    </div>
  );
});

WorkspaceTreeSidebar.displayName = 'WorkspaceTreeSidebar';

export default WorkspaceTreeSidebar;

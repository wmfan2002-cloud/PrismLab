import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { asApiError, type ApiClient } from '../api';
import { displayPath } from '../chat/labels';
import {
  PINNED_PROJECTS_KEY,
  readPinnedProjectIds,
  readRecentProjectIds,
  togglePinnedProjectId,
} from '../chat/projectMonogram';
import type { ConversationSummary, Project } from '../chat/types';

export { PINNED_PROJECTS_KEY };

export const SIDEBAR_EXPANDED_PROJECTS_KEY = 'prismlab:sidebar-expanded-projects';
export const LAST_ACTIVE_TARGET_KEY = 'prismlab:last-active-target';
export const DEFAULT_CONVERSATION_WATERMARK = 5;

const PINNED_PROJECTS_EVENT = 'prismlab:pinned-projects-changed';
const MAX_CONCURRENT_FETCHES = 4;

export type MultiProjectTreeApi = Pick<ApiClient, 'conversations'> &
  Partial<Pick<ApiClient, 'revealWorkspacePath'>>;

export type NormalizedStatus = Project['status'];

/**
 * Normalize a project or conversation status payload that may arrive either as a plain string
 * (`'needs_attention'`) or as a structured object (`{ needs_attention: true, message? }` /
 * `{ needs_attention: { message? } }` / `{ status: '...' }`).
 */
export function normalizeConversationStatus(raw: unknown): NormalizedStatus {
  if (typeof raw === 'string') {
    if (
      raw === 'closed' ||
      raw === 'idle' ||
      raw === 'running' ||
      raw === 'paused' ||
      raw === 'needs_attention'
    ) {
      return raw;
    }
    return 'idle';
  }
  if (raw && typeof raw === 'object') {
    const record = raw as Record<string, unknown>;
    if (record.needs_attention) return 'needs_attention';
    if (typeof record.status === 'string') return normalizeConversationStatus(record.status);
    if (typeof record.kind === 'string') return normalizeConversationStatus(record.kind);
    if (record.running) return 'running';
    if (record.paused) return 'paused';
    if (record.closed) return 'closed';
  }
  return 'idle';
}

/** Extract an attention/problem tooltip message from `open_problem?.message` or structured `status` objects. */
export function extractProblemMessage(item: unknown): string | null {
  if (!item || typeof item !== 'object') return null;
  const record = item as Record<string, unknown>;
  const openProblem = record.open_problem;
  if (typeof openProblem === 'string' && openProblem.trim()) {
    return openProblem.trim();
  }
  if (openProblem && typeof openProblem === 'object') {
    const problemRecord = openProblem as Record<string, unknown>;
    for (const key of ['message', 'detail', 'summary', 'reason'] as const) {
      const value = problemRecord[key];
      if (typeof value === 'string' && value.trim()) return value.trim();
    }
  }
  const status = record.status;
  if (status && typeof status === 'object') {
    const statusRecord = status as Record<string, unknown>;
    if (typeof statusRecord.message === 'string' && statusRecord.message.trim()) {
      return statusRecord.message.trim();
    }
    if (statusRecord.needs_attention && typeof statusRecord.needs_attention === 'object') {
      const nested = statusRecord.needs_attention as Record<string, unknown>;
      if (typeof nested.message === 'string' && nested.message.trim()) {
        return nested.message.trim();
      }
    }
  }
  return null;
}

export interface LastActiveTarget {
  projectId: string;
  conversationId: string | null;
}

export interface UseMultiProjectTreeOptions {
  api?: MultiProjectTreeApi | null;
  projects: readonly Project[];
  activeProjectId?: string | null;
  activeConversationId?: string | null;
  preloadedConversations?: Record<string, ConversationSummary[]>;
  connected?: boolean;
  watermark?: number;
  pinnedProjectIds?: readonly string[];
  onTogglePinProject?: (projectId: string) => void;
}

export interface TreeProjectNode {
  project: Project;
  isActive: boolean;
  isPinned: boolean;
  isExpanded: boolean;
  isAutoExpandedByFilter: boolean;
  effectiveStatus: Project['status'];
  problemMessage: string | null;
  loading: boolean;
  error: string | null;
  loaded: boolean;
  conversationCount: number;
  visibleConversations: ConversationSummary[];
  hiddenCount: number;
  hasWatermarkOverflow: boolean;
  isWatermarkExpanded: boolean;
  archivedConversations: ConversationSummary[];
  archivedCount: number;
  showingArchived: boolean;
}

export interface UseMultiProjectTreeResult {
  orderedProjects: Project[];
  regularProjects: Project[];
  scratchProjects: Project[];
  nodes: TreeProjectNode[];
  projectNodes: TreeProjectNode[];
  scratchNodes: TreeProjectNode[];
  expandedProjects: ReadonlySet<string>;
  pinnedProjects: readonly string[];
  pinnedProjectSet: ReadonlySet<string>;
  expandedWatermarks: ReadonlySet<string>;
  conversationsByProject: Readonly<Record<string, ConversationSummary[]>>;
  loadingProjects: ReadonlySet<string>;
  errorByProject: Readonly<Record<string, string>>;
  filterQuery: string;
  setFilterQuery: (query: string) => void;
  toggleProjectExpanded: (projectId: string) => void;
  expandProject: (projectId: string) => void;
  collapseProject: (projectId: string) => void;
  togglePinProject: (projectId: string) => void;
  toggleWatermark: (projectId: string) => void;
  toggleShowArchived: (projectId: string) => void;
  promoteProjectOrder: (projectId: string) => void;
  refreshProject: (projectId: string) => Promise<ConversationSummary[] | null>;
  refreshExpandedProjects: () => Promise<void>;
  optimisticPatchConversation: (
    projectId: string,
    conversationId: string,
    patch: Partial<Pick<ConversationSummary, 'name' | 'pinned' | 'archived' | 'status'>>,
  ) => void;
  optimisticRemoveConversation: (projectId: string, conversationId: string) => void;
}

/**
 * Formats an epoch-ms timestamp into a compact relative time label for sidebar rows
 * (`刚刚`, `5m`, `2h`, `3d`, `2mo`, `1y`). Returns `null` when absent or invalid.
 */
export function formatCompactRelativeTime(
  updatedAtMs: number | null | undefined,
  nowMs = Date.now(),
): string | null {
  if (typeof updatedAtMs !== 'number' || !Number.isFinite(updatedAtMs) || updatedAtMs <= 0) {
    return null;
  }
  const diffSec = Math.max(0, Math.floor((nowMs - updatedAtMs) / 1000));
  if (diffSec < 60) return '刚刚';
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return `${diffMin}m`;
  const diffHours = Math.floor(diffMin / 60);
  if (diffHours < 24) return `${diffHours}h`;
  const diffDays = Math.floor(diffHours / 24);
  if (diffDays < 30) return `${diffDays}d`;
  const diffMonths = Math.floor(diffDays / 30);
  if (diffMonths < 12) return `${diffMonths}mo`;
  return `${Math.floor(diffDays / 365)}y`;
}

function readStoredStringList(key: string): string[] {
  try {
    if (typeof window === 'undefined' || !window.localStorage) return [];
    const parsed: unknown = JSON.parse(window.localStorage.getItem(key) ?? '[]');
    if (Array.isArray(parsed)) {
      return [...new Set(parsed.filter((item): item is string => typeof item === 'string' && item.length > 0))];
    }
  } catch {
    /* ignore storage errors */
  }
  return [];
}

function writeStoredStringList(key: string, values: Iterable<string>): void {
  try {
    if (typeof window === 'undefined' || !window.localStorage) return;
    window.localStorage.setItem(key, JSON.stringify([...values]));
  } catch {
    /* ignore storage errors */
  }
}

/** Reads the last active `{ projectId, conversationId }` persisted under `prismlab:last-active-target`. */
export function readLastActiveTarget(): LastActiveTarget | null {
  try {
    if (typeof window === 'undefined' || !window.localStorage) return null;
    const raw = window.localStorage.getItem(LAST_ACTIVE_TARGET_KEY);
    if (!raw) return null;
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object') return null;
    const record = parsed as Record<string, unknown>;
    if (typeof record.projectId !== 'string' || !record.projectId.trim()) return null;
    const conversationId =
      typeof record.conversationId === 'string' && record.conversationId.trim()
        ? record.conversationId
        : null;
    return { projectId: record.projectId, conversationId };
  } catch {
    return null;
  }
}

/** Persists (or clears) the last active `{ projectId, conversationId }` in `prismlab:last-active-target`. */
export function saveLastActiveTarget(target: LastActiveTarget | null): void {
  try {
    if (typeof window === 'undefined' || !window.localStorage) return;
    if (!target || !target.projectId.trim()) {
      window.localStorage.removeItem(LAST_ACTIVE_TARGET_KEY);
      return;
    }
    window.localStorage.setItem(
      LAST_ACTIVE_TARGET_KEY,
      JSON.stringify({
        projectId: target.projectId,
        conversationId: target.conversationId ?? null,
      }),
    );
  } catch {
    /* ignore storage errors */
  }
}

function normalizeConversationItem(item: ConversationSummary): ConversationSummary {
  const normalizedStatus = normalizeConversationStatus((item as { status: unknown }).status);
  const statusProblem = extractProblemMessage({ status: (item as { status: unknown }).status });
  const existingProblem = (item as Record<string, unknown>).open_problem;
  if (item.status === normalizedStatus && (!statusProblem || existingProblem)) {
    return item;
  }
  const normalized: ConversationSummary & { open_problem?: { message: string } } = {
    ...item,
    status: normalizedStatus,
  };
  if (statusProblem && !existingProblem) {
    normalized.open_problem = { message: statusProblem };
  }
  return normalized;
}

function sanitizeProjectConversations(
  projectId: string,
  items: readonly ConversationSummary[] | undefined,
): ConversationSummary[] {
  if (!items || items.length === 0) return [];
  return items
    .filter(item => item.project_id === projectId)
    .map(normalizeConversationItem);
}

function normalizePreloadedMap(
  preloaded?: Record<string, ConversationSummary[]>,
): Record<string, ConversationSummary[]> {
  if (!preloaded) return {};
  const next: Record<string, ConversationSummary[]> = {};
  for (const [projectId, items] of Object.entries(preloaded)) {
    next[projectId] = sanitizeProjectConversations(projectId, items);
  }
  return next;
}

function deriveEffectiveProjectStatus(
  project: Project,
  conversations: readonly ConversationSummary[] | undefined,
): Project['status'] {
  const projectStatus = normalizeConversationStatus((project as { status: unknown }).status);
  if (projectStatus === 'needs_attention') return 'needs_attention';
  if (conversations && conversations.length > 0) {
    if (conversations.some(item => normalizeConversationStatus((item as { status: unknown }).status) === 'needs_attention')) {
      return 'needs_attention';
    }
    if (conversations.some(item => normalizeConversationStatus((item as { status: unknown }).status) === 'running')) {
      return 'running';
    }
    if (projectStatus === 'running') return 'running';
    if (projectStatus === 'paused') return 'paused';
    const openItems = conversations.filter(item => item.open && !item.archived);
    if (
      openItems.length > 0 &&
      openItems.every(item => normalizeConversationStatus((item as { status: unknown }).status) === 'paused')
    ) {
      return 'paused';
    }
  }
  return projectStatus;
}

function deriveProjectProblemMessage(
  project: Project,
  conversations: readonly ConversationSummary[] | undefined,
): string | null {
  const own = extractProblemMessage(project);
  if (own) return own;
  if (conversations) {
    for (const item of conversations) {
      const msg = extractProblemMessage(item);
      if (msg) return msg;
    }
  }
  return null;
}

function selectWithWatermark(
  nonArchived: readonly ConversationSummary[],
  activeConversationId: string | null | undefined,
  isProjectActive: boolean,
  watermark: number,
  expanded: boolean,
): { visible: ConversationSummary[]; hiddenCount: number; hasOverflow: boolean } {
  const isPriority = (item: ConversationSummary) => {
    const status = normalizeConversationStatus((item as { status: unknown }).status);
    return (
      (isProjectActive && item.conversation_id === activeConversationId) ||
      Boolean(item.pinned) ||
      status === 'running' ||
      status === 'needs_attention'
    );
  };

  let priorityCount = 0;
  for (const item of nonArchived) {
    if (isPriority(item)) priorityCount += 1;
  }

  let regularSlots = Math.max(0, watermark - priorityCount);
  const foldedVisible: ConversationSummary[] = [];
  for (const item of nonArchived) {
    if (isPriority(item)) {
      foldedVisible.push(item);
    } else if (regularSlots > 0) {
      foldedVisible.push(item);
      regularSlots -= 1;
    }
  }

  const foldedHiddenCount = Math.max(0, nonArchived.length - foldedVisible.length);
  if (expanded) {
    return {
      visible: [...nonArchived],
      hiddenCount: 0,
      hasOverflow: foldedHiddenCount > 0,
    };
  }
  return {
    visible: foldedVisible,
    hiddenCount: foldedHiddenCount,
    hasOverflow: foldedHiddenCount > 0,
  };
}

export function useMultiProjectTree({
  api = null,
  projects,
  activeProjectId = null,
  activeConversationId = null,
  preloadedConversations,
  connected = true,
  watermark = DEFAULT_CONVERSATION_WATERMARK,
  pinnedProjectIds,
  onTogglePinProject,
}: UseMultiProjectTreeOptions): UseMultiProjectTreeResult {
  const [expandedProjects, setExpandedProjects] = useState<Set<string>>(() => {
    const stored = new Set(readStoredStringList(SIDEBAR_EXPANDED_PROJECTS_KEY));
    if (activeProjectId) stored.add(activeProjectId);
    return stored;
  });

  const [internalPinnedProjects, setInternalPinnedProjects] = useState<string[]>(() =>
    readPinnedProjectIds(),
  );
  const [expandedWatermarks, setExpandedWatermarks] = useState<Set<string>>(() => new Set());
  const [showArchivedProjects, setShowArchivedProjects] = useState<Set<string>>(() => new Set());
  const [filterQuery, setFilterQuery] = useState('');

  // Snapshot recent project order once per session so switching projects / updating lastOpenedAt
  // never jumps rows underneath the pointer. Only explicit re-open/add promotes an unpinned project.
  const [initialRecentProjects] = useState<string[]>(() => readRecentProjectIds());
  const [explicitPromotedProjects, setExplicitPromotedProjects] = useState<string[]>([]);
  const discoveryRankRef = useRef<Map<string, number>>(new Map());
  const initialHydratedRef = useRef(false);
  const nextNewProjectRankRef = useRef(-1);

  const [conversationsByProject, setConversationsByProject] = useState<
    Record<string, ConversationSummary[]>
  >(() => normalizePreloadedMap(preloadedConversations));
  const [loadingProjects, setLoadingProjects] = useState<Set<string>>(() => new Set());
  const [errorByProject, setErrorByProject] = useState<Record<string, string>>({});

  const mountedRef = useRef(true);
  const apiRef = useRef(api);
  apiRef.current = api;
  const connectedRef = useRef(connected);
  connectedRef.current = connected;

  const fetchedForApiRef = useRef<WeakMap<MultiProjectTreeApi, Set<string>>>(new WeakMap());
  const inFlightRef = useRef<Set<string>>(new Set());
  const requestVersionRef = useRef<Map<string, number>>(new Map());
  const lastAutoExpandedProjectRef = useRef<string | null>(activeProjectId ?? null);
  const prevPreloadedRef = useRef<Record<string, ConversationSummary[]> | undefined>(
    preloadedConversations,
  );

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // Keep pinned projects synced across tabs and sibling components using `prismlab:pinned-projects`.
  useEffect(() => {
    if (pinnedProjectIds !== undefined) return;
    const onStorage = (event: StorageEvent) => {
      if (event.key === PINNED_PROJECTS_KEY) {
        setInternalPinnedProjects(readPinnedProjectIds());
      }
    };
    const onCustomPinChange = (event: Event) => {
      const detail = (event as CustomEvent<unknown>).detail;
      if (Array.isArray(detail)) {
        setInternalPinnedProjects(
          detail.filter((item): item is string => typeof item === 'string' && item.length > 0),
        );
      } else {
        setInternalPinnedProjects(readPinnedProjectIds());
      }
    };
    window.addEventListener('storage', onStorage);
    window.addEventListener(PINNED_PROJECTS_EVENT, onCustomPinChange);
    return () => {
      window.removeEventListener('storage', onStorage);
      window.removeEventListener(PINNED_PROJECTS_EVENT, onCustomPinChange);
    };
  }, [pinnedProjectIds]);

  // Auto-expand when activeProjectId switches to a new project.
  useEffect(() => {
    if (!activeProjectId) {
      lastAutoExpandedProjectRef.current = null;
      return;
    }
    if (lastAutoExpandedProjectRef.current === activeProjectId) return;
    lastAutoExpandedProjectRef.current = activeProjectId;
    setExpandedProjects(previous => {
      if (previous.has(activeProjectId)) return previous;
      const next = new Set(previous);
      next.add(activeProjectId);
      writeStoredStringList(SIDEBAR_EXPANDED_PROJECTS_KEY, next);
      return next;
    });
  }, [activeProjectId]);

  // Sync `prismlab:last-active-target` whenever the active project/conversation changes.
  useEffect(() => {
    if (!activeProjectId) return;
    saveLastActiveTarget({
      projectId: activeProjectId,
      conversationId: activeConversationId ?? null,
    });
  }, [activeProjectId, activeConversationId]);

  // Seed from `preloadedConversations` immediately without issuing extra HTTP requests.
  useEffect(() => {
    if (preloadedConversations === prevPreloadedRef.current) return;
    prevPreloadedRef.current = preloadedConversations;
    if (!preloadedConversations) return;
    const normalized = normalizePreloadedMap(preloadedConversations);
    const keys = Object.keys(normalized);
    if (keys.length === 0) return;
    setConversationsByProject(previous => ({ ...previous, ...normalized }));
    setErrorByProject(previous => {
      let changed = false;
      const next = { ...previous };
      for (const projectId of keys) {
        if (projectId in next) {
          delete next[projectId];
          changed = true;
        }
      }
      return changed ? next : previous;
    });
  }, [preloadedConversations]);

  const getFetchedSet = useCallback((client: MultiProjectTreeApi): Set<string> => {
    let set = fetchedForApiRef.current.get(client);
    if (!set) {
      set = new Set<string>();
      fetchedForApiRef.current.set(client, set);
    }
    return set;
  }, []);

  const fetchSingleProject = useCallback(
    async (projectId: string, force: boolean): Promise<ConversationSummary[] | null> => {
      const client = apiRef.current;
      if (!client || !connectedRef.current) return null;
      const fetchedSet = getFetchedSet(client);
      if (!force && (fetchedSet.has(projectId) || inFlightRef.current.has(projectId))) {
        return null;
      }

      const version = (requestVersionRef.current.get(projectId) ?? 0) + 1;
      requestVersionRef.current.set(projectId, version);
      inFlightRef.current.add(projectId);
      setLoadingProjects(previous => {
        if (previous.has(projectId)) return previous;
        const next = new Set(previous);
        next.add(projectId);
        return next;
      });

      const isCurrent = () =>
        mountedRef.current &&
        apiRef.current === client &&
        requestVersionRef.current.get(projectId) === version;

      try {
        const result = await client.conversations(projectId);
        const scopedItems = sanitizeProjectConversations(projectId, result.items);
        if (isCurrent()) {
          fetchedSet.add(projectId);
          setConversationsByProject(previous => ({
            ...previous,
            [projectId]: scopedItems,
          }));
          setErrorByProject(previous => {
            if (!(projectId in previous)) return previous;
            const next = { ...previous };
            delete next[projectId];
            return next;
          });
        }
        return scopedItems;
      } catch (failure) {
        if (isCurrent()) {
          const err = asApiError(failure);
          // On older services without multi-conversation routes (404), mark fetched so we don't loop.
          if (err.status === 404) {
            fetchedSet.add(projectId);
            setConversationsByProject(previous =>
              projectId in previous ? previous : { ...previous, [projectId]: [] },
            );
          } else {
            setErrorByProject(previous => ({ ...previous, [projectId]: err.message }));
          }
        }
        return null;
      } finally {
        if (requestVersionRef.current.get(projectId) === version) {
          inFlightRef.current.delete(projectId);
        }
        if (mountedRef.current && requestVersionRef.current.get(projectId) === version) {
          setLoadingProjects(previous => {
            if (!previous.has(projectId)) return previous;
            const next = new Set(previous);
            next.delete(projectId);
            return next;
          });
        }
      }
    },
    [getFetchedSet],
  );

  // Lazy-fetch only active, open, or user-expanded projects that were NOT already preloaded.
  useEffect(() => {
    const client = api;
    if (!client || !connected || projects.length === 0) return;

    const fetchedSet = getFetchedSet(client);
    const projectIds = new Set(projects.map(item => item.project_id));
    const candidates: string[] = [];
    const seen = new Set<string>();

    const enqueue = (projectId: string | null | undefined) => {
      if (!projectId || seen.has(projectId) || !projectIds.has(projectId)) return;
      seen.add(projectId);
      if (preloadedConversations && Object.prototype.hasOwnProperty.call(preloadedConversations, projectId)) {
        fetchedSet.add(projectId);
        return;
      }
      if (fetchedSet.has(projectId) || inFlightRef.current.has(projectId)) return;
      candidates.push(projectId);
    };

    enqueue(activeProjectId);
    for (const id of expandedProjects) enqueue(id);
    for (const project of projects) {
      if (project.open || project.is_scratch) enqueue(project.project_id);
    }

    if (candidates.length === 0) return;

    let cancelled = false;
    void (async () => {
      for (let index = 0; index < candidates.length; index += MAX_CONCURRENT_FETCHES) {
        if (cancelled || !mountedRef.current || apiRef.current !== client || !connectedRef.current) {
          break;
        }
        const batch = candidates.slice(index, index + MAX_CONCURRENT_FETCHES);
        await Promise.allSettled(batch.map(id => fetchSingleProject(id, false)));
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [
    api,
    connected,
    projects,
    activeProjectId,
    expandedProjects,
    preloadedConversations,
    getFetchedSet,
    fetchSingleProject,
  ]);

  const refreshProject = useCallback(
    async (projectId: string): Promise<ConversationSummary[] | null> => {
      return fetchSingleProject(projectId, true);
    },
    [fetchSingleProject],
  );

  const refreshExpandedProjects = useCallback(async () => {
    const client = apiRef.current;
    if (!client || !connectedRef.current) return;
    const targets = new Set<string>();
    if (activeProjectId) targets.add(activeProjectId);
    for (const id of expandedProjects) targets.add(id);
    for (const project of projects) {
      if (project.is_scratch) targets.add(project.project_id);
    }
    const list = [...targets];
    for (let index = 0; index < list.length; index += MAX_CONCURRENT_FETCHES) {
      if (!mountedRef.current || apiRef.current !== client || !connectedRef.current) break;
      const batch = list.slice(index, index + MAX_CONCURRENT_FETCHES);
      await Promise.allSettled(batch.map(id => fetchSingleProject(id, true)));
    }
  }, [activeProjectId, expandedProjects, projects, fetchSingleProject]);

  const optimisticPatchConversation = useCallback(
    (
      projectId: string,
      conversationId: string,
      patch: Partial<Pick<ConversationSummary, 'name' | 'pinned' | 'archived' | 'status'>>,
    ) => {
      setConversationsByProject(previous => {
        const list = previous[projectId];
        if (!list) return previous;
        let updated = false;
        const nextList = list.map(entry => {
          if (entry.conversation_id !== conversationId) return entry;
          updated = true;
          return { ...entry, ...patch };
        });
        if (!updated) return previous;
        return { ...previous, [projectId]: nextList };
      });
    },
    [],
  );

  const optimisticRemoveConversation = useCallback(
    (projectId: string, conversationId: string) => {
      setConversationsByProject(previous => {
        const list = previous[projectId];
        if (!list) return previous;
        const nextList = list.filter(entry => entry.conversation_id !== conversationId);
        if (nextList.length === list.length) return previous;
        return { ...previous, [projectId]: nextList };
      });
    },
    [],
  );

  const pinnedProjects = pinnedProjectIds ?? internalPinnedProjects;
  const pinnedProjectSet = useMemo(() => new Set(pinnedProjects), [pinnedProjects]);

  const togglePinProject = useCallback(
    (projectId: string) => {
      if (pinnedProjectIds !== undefined && onTogglePinProject) {
        onTogglePinProject(projectId);
        return;
      }
      const next = togglePinnedProjectId(projectId);
      setInternalPinnedProjects(next);
      if (typeof window !== 'undefined') {
        window.dispatchEvent(new CustomEvent(PINNED_PROJECTS_EVENT, { detail: next }));
      }
      onTogglePinProject?.(projectId);
    },
    [pinnedProjectIds, onTogglePinProject],
  );

  const expandProject = useCallback((projectId: string) => {
    setExpandedProjects(previous => {
      if (previous.has(projectId)) return previous;
      const next = new Set(previous);
      next.add(projectId);
      writeStoredStringList(SIDEBAR_EXPANDED_PROJECTS_KEY, next);
      return next;
    });
  }, []);

  const collapseProject = useCallback((projectId: string) => {
    setExpandedProjects(previous => {
      if (!previous.has(projectId)) return previous;
      const next = new Set(previous);
      next.delete(projectId);
      writeStoredStringList(SIDEBAR_EXPANDED_PROJECTS_KEY, next);
      return next;
    });
  }, []);

  const toggleProjectExpanded = useCallback((projectId: string) => {
    setExpandedProjects(previous => {
      const next = new Set(previous);
      if (next.has(projectId)) next.delete(projectId);
      else next.add(projectId);
      writeStoredStringList(SIDEBAR_EXPANDED_PROJECTS_KEY, next);
      return next;
    });
  }, []);

  const toggleWatermark = useCallback((projectId: string) => {
    setExpandedWatermarks(previous => {
      const next = new Set(previous);
      if (next.has(projectId)) next.delete(projectId);
      else next.add(projectId);
      return next;
    });
  }, []);

  const toggleShowArchived = useCallback((projectId: string) => {
    setShowArchivedProjects(previous => {
      const next = new Set(previous);
      if (next.has(projectId)) next.delete(projectId);
      else next.add(projectId);
      return next;
    });
  }, []);

  const promoteProjectOrder = useCallback((projectId: string) => {
    setExplicitPromotedProjects(previous => [
      projectId,
      ...previous.filter(id => id !== projectId),
    ]);
  }, []);

  // Stable project sort: pinned first, then explicitly added/re-opened projects, then initial
  // session MRU snapshot & initial discovery rank (decoupled from abrupt lastOpenedAt jumps).
  const orderedProjects = useMemo(() => {
    const rankMap = discoveryRankRef.current;
    const isInitialBatch = !initialHydratedRef.current && projects.length > 0;
    for (const project of projects) {
      if (!rankMap.has(project.project_id)) {
        if (isInitialBatch || !initialHydratedRef.current) {
          rankMap.set(project.project_id, rankMap.size);
        } else {
          // Newly added project after initial hydration floats to top of unpinned list.
          rankMap.set(project.project_id, nextNewProjectRankRef.current--);
        }
      }
    }
    if (isInitialBatch) {
      initialHydratedRef.current = true;
    }

    const pinRank = new Map(pinnedProjects.map((id, index) => [id, index]));
    const promotedRank = new Map(explicitPromotedProjects.map((id, index) => [id, index]));
    const recentRank = new Map(initialRecentProjects.map((id, index) => [id, index]));

    return [...projects].sort((left, right) => {
      const leftPinned = pinRank.has(left.project_id);
      const rightPinned = pinRank.has(right.project_id);
      if (leftPinned !== rightPinned) return leftPinned ? -1 : 1;
      if (leftPinned && rightPinned) {
        return pinRank.get(left.project_id)! - pinRank.get(right.project_id)!;
      }
      const leftPromoted = promotedRank.get(left.project_id) ?? Number.MAX_SAFE_INTEGER;
      const rightPromoted = promotedRank.get(right.project_id) ?? Number.MAX_SAFE_INTEGER;
      if (leftPromoted !== rightPromoted) return leftPromoted - rightPromoted;

      const leftRank = rankMap.get(left.project_id) ?? 0;
      const rightRank = rankMap.get(right.project_id) ?? 0;
      const leftIsNewlyAdded = leftRank < 0;
      const rightIsNewlyAdded = rightRank < 0;
      if (leftIsNewlyAdded !== rightIsNewlyAdded) return leftIsNewlyAdded ? -1 : 1;
      if (leftIsNewlyAdded && rightIsNewlyAdded) return leftRank - rightRank;

      const leftRecent = recentRank.get(left.project_id) ?? Number.MAX_SAFE_INTEGER;
      const rightRecent = recentRank.get(right.project_id) ?? Number.MAX_SAFE_INTEGER;
      if (leftRecent !== rightRecent) return leftRecent - rightRecent;
      return leftRank - rightRank;
    });
  }, [projects, pinnedProjects, explicitPromotedProjects, initialRecentProjects]);

  const effectiveConversationsMap = useMemo(() => {
    if (!preloadedConversations) return conversationsByProject;
    const merged: Record<string, ConversationSummary[]> = { ...conversationsByProject };
    for (const [projectId, items] of Object.entries(preloadedConversations)) {
      if (!(projectId in merged)) {
        merged[projectId] = sanitizeProjectConversations(projectId, items);
      }
    }
    return merged;
  }, [conversationsByProject, preloadedConversations]);

  const nodes = useMemo<TreeProjectNode[]>(() => {
    const term = filterQuery.trim().toLocaleLowerCase();
    const result: TreeProjectNode[] = [];

    for (const project of orderedProjects) {
      const projectId = project.project_id;
      const isActive = projectId === activeProjectId;
      const isPinned = pinnedProjectSet.has(projectId);
      const hasLoadedList = Object.prototype.hasOwnProperty.call(
        effectiveConversationsMap,
        projectId,
      );
      const rawConversations = effectiveConversationsMap[projectId] ?? [];
      const scopedConversations =
        project.is_scratch && rawConversations.length > 1
          ? rawConversations.filter(
              item =>
                !(
                  item.conversation_id === 'default' &&
                  item.name === '主要对话' &&
                  !item.updated_at_ms &&
                  !(isActive && activeConversationId === 'default')
                ),
            )
          : rawConversations;

      // Keep pinned conversations first; when both items expose updated_at_ms, order newest first
      // while preserving stable service order when timestamps are absent or equal.
      const sortedConversations = [...scopedConversations].sort((left, right) => {
        const pinDiff = Number(Boolean(right.pinned)) - Number(Boolean(left.pinned));
        if (pinDiff !== 0) return pinDiff;
        const leftTs =
          typeof left.updated_at_ms === 'number' && Number.isFinite(left.updated_at_ms)
            ? left.updated_at_ms
            : null;
        const rightTs =
          typeof right.updated_at_ms === 'number' && Number.isFinite(right.updated_at_ms)
            ? right.updated_at_ms
            : null;
        if (leftTs !== null && rightTs !== null && rightTs !== leftTs) {
          return rightTs - leftTs;
        }
        return 0;
      });

      const nonArchived = sortedConversations.filter(item => !item.archived);
      const archived = sortedConversations.filter(item => Boolean(item.archived));

      const showingArchived =
        showArchivedProjects.has(projectId) ||
        (isActive && archived.some(item => item.conversation_id === activeConversationId));
      const effectiveStatus = deriveEffectiveProjectStatus(
        project,
        hasLoadedList ? scopedConversations : undefined,
      );
      const problemMessage = deriveProjectProblemMessage(
        project,
        hasLoadedList ? scopedConversations : undefined,
      );

      if (term) {
        const projectMatches =
          !project.is_scratch &&
          (project.name.toLocaleLowerCase().includes(term) ||
            displayPath(project.workspace).toLocaleLowerCase().includes(term));
        const matchingNonArchived = nonArchived.filter(item =>
          item.name.toLocaleLowerCase().includes(term),
        );
        const matchingArchived = showingArchived
          ? archived.filter(item => item.name.toLocaleLowerCase().includes(term))
          : [];

        if (!projectMatches && matchingNonArchived.length === 0 && matchingArchived.length === 0) {
          continue;
        }

        const visibleConversations =
          matchingNonArchived.length > 0 ? matchingNonArchived : projectMatches ? nonArchived : [];
        const manuallyExpanded = expandedProjects.has(projectId);
        const shouldAutoExpand =
          matchingNonArchived.length > 0 || matchingArchived.length > 0 || (projectMatches && nonArchived.length > 0);

        result.push({
          project,
          isActive,
          isPinned,
          isExpanded: Boolean(project.is_scratch) || manuallyExpanded || shouldAutoExpand,
          isAutoExpandedByFilter: !project.is_scratch && !manuallyExpanded && shouldAutoExpand,
          effectiveStatus,
          problemMessage,
          loading: loadingProjects.has(projectId),
          error: errorByProject[projectId] ?? null,
          loaded: hasLoadedList,
          conversationCount: hasLoadedList
            ? nonArchived.length
            : (project.conversation_count ?? 0),
          visibleConversations,
          hiddenCount: 0,
          hasWatermarkOverflow: false,
          isWatermarkExpanded: false,
          archivedConversations: matchingArchived,
          archivedCount: archived.length,
          showingArchived,
        });
        continue;
      }

      const isWatermarkExpanded = expandedWatermarks.has(projectId);
      const { visible, hiddenCount, hasOverflow } = selectWithWatermark(
        nonArchived,
        activeConversationId,
        isActive,
        watermark,
        isWatermarkExpanded,
      );

      result.push({
        project,
        isActive,
        isPinned,
        isExpanded: Boolean(project.is_scratch) || expandedProjects.has(projectId),
        isAutoExpandedByFilter: false,
        effectiveStatus,
        problemMessage,
        loading: loadingProjects.has(projectId),
        error: errorByProject[projectId] ?? null,
        loaded: hasLoadedList,
        conversationCount: hasLoadedList
          ? nonArchived.length
          : (project.conversation_count ?? 0),
        visibleConversations: visible,
        hiddenCount,
        hasWatermarkOverflow: hasOverflow,
        isWatermarkExpanded,
        archivedConversations: archived,
        archivedCount: archived.length,
        showingArchived,
      });
    }

    return result;
  }, [
    orderedProjects,
    activeProjectId,
    activeConversationId,
    pinnedProjectSet,
    effectiveConversationsMap,
    showArchivedProjects,
    expandedProjects,
    expandedWatermarks,
    loadingProjects,
    errorByProject,
    filterQuery,
    watermark,
  ]);

  const regularProjects = useMemo(
    () => orderedProjects.filter(project => !project.is_scratch),
    [orderedProjects],
  );
  const scratchProjects = useMemo(
    () => orderedProjects.filter(project => Boolean(project.is_scratch)),
    [orderedProjects],
  );
  const projectNodes = useMemo(
    () => nodes.filter(node => !node.project.is_scratch),
    [nodes],
  );
  const scratchNodes = useMemo(
    () => nodes.filter(node => Boolean(node.project.is_scratch)),
    [nodes],
  );

  return {
    orderedProjects,
    regularProjects,
    scratchProjects,
    nodes,
    projectNodes,
    scratchNodes,
    expandedProjects,
    pinnedProjects,
    pinnedProjectSet,
    expandedWatermarks,
    conversationsByProject: effectiveConversationsMap,
    loadingProjects,
    errorByProject,
    filterQuery,
    setFilterQuery,
    toggleProjectExpanded,
    expandProject,
    collapseProject,
    togglePinProject,
    toggleWatermark,
    toggleShowArchived,
    promoteProjectOrder,
    refreshProject,
    refreshExpandedProjects,
    optimisticPatchConversation,
    optimisticRemoveConversation,
  };
}

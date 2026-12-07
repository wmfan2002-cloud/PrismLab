import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ApiError } from '../api';
import { createEventParser, STREAM_MAX_RETRY_MS, STREAM_RETRY_MS, STREAM_SILENCE_MS } from '../chat/feed/feedStream';
import { errorDetail } from '../ui/ErrorDetail';
import {
  BrowserApi,
  extractStatusFromMutation,
  extractTabFromMutation,
  normalizeAgentAction,
  normalizeBrowserDialog,
  normalizeBrowserFrame,
  normalizeBrowserRect,
  normalizeBrowserStatus,
  normalizeBrowserUrl,
} from './browserApi';
import {
  VIEWPORT_PRESETS,
  type BrowserActionLedgerEntry,
  type BrowserAgentAction,
  type BrowserAgentActionPhase,
  type BrowserControlMode,
  type BrowserDialog,
  type BrowserFrame,
  type BrowserHistoryAction,
  type BrowserInputPayload,
  type BrowserPickedReference,
  type BrowserRect,
  type BrowserScreenshotResult,
  type BrowserStatus,
  type BrowserStreamState,
  type BrowserTabSummary,
  type BrowserViewportPreset,
  type ConsoleEntry,
  type NetworkEntry,
} from './types';

const RECENT_URLS_KEY = 'prismlab:browser-recent-urls';
const MAX_RECENT_URLS = 8;
const MAX_DIAGNOSTIC_ENTRIES = 300;
export const MAX_ACTION_LEDGER_ENTRIES = 200;
const AGENT_DONE_LINGER_MS = 2600;

export const QUICK_BROWSER_CHIPS: readonly { label: string; url: string; kind: 'local' | 'remote' }[] = [
  { label: 'localhost:3000', url: 'http://localhost:3000', kind: 'local' },
  { label: 'localhost:5173', url: 'http://localhost:5173', kind: 'local' },
  { label: 'localhost:8000', url: 'http://localhost:8000', kind: 'local' },
  { label: 'arxiv.org', url: 'https://arxiv.org', kind: 'remote' },
  { label: 'github.com', url: 'https://github.com', kind: 'remote' },
];

function readRecentUrls(): string[] {
  try {
    const raw = window.localStorage.getItem(RECENT_URLS_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((item): item is string => typeof item === 'string' && /^https?:\/\//i.test(item))
      .slice(0, MAX_RECENT_URLS);
  } catch {
    return [];
  }
}

function writeRecentUrls(urls: string[]): void {
  try {
    window.localStorage.setItem(RECENT_URLS_KEY, JSON.stringify(urls.slice(0, MAX_RECENT_URLS)));
  } catch {
    /* Storage may be unavailable in private browsing contexts. */
  }
}

function retryDelayMs(failures: number, status?: number): number {
  if (status === 409 || status === 429) return STREAM_MAX_RETRY_MS;
  return Math.min(15000, STREAM_RETRY_MS * 2 ** Math.max(0, failures - 1));
}

function isPermanentAuthError(status?: number): boolean {
  return status === 401 || status === 403;
}

/** A failed browser action as the panel shows it: one sentence, plus the raw text for the collapsed 「详情」. */
export type BrowserSessionError = { summary: string; detail: string };

/** Failures whose next step differs from the action's own "X 失败，请重试。" (codes from api.ts and browser/hub.rs). */
const BROWSER_ERROR_SUMMARIES: Readonly<Record<string, string>> = {
  network_error: '无法连接本地服务，请检查启动终端是否仍在运行。',
  authentication_required: '连接密钥已失效，请用本次服务启动时的密钥重新连接。',
  cdp_error: '浏览器没有连上，请重试。',
  browser_launch_failed: '浏览器没有启动，请重试。',
  browser_timeout: '浏览器没有响应，请重试。',
  browser_not_running: '浏览器已关闭，请重新打开网页。',
  browser_not_found: '未检测到本地浏览器。',
  browser_policy_denied: '这个网址不能在内置浏览器打开。',
};

/** The sentence never carries the raw message; `errorDetail` keeps it (with code and HTTP status) for 「详情」. */
function browserError(failure: unknown, fallback: string): BrowserSessionError {
  const code = failure instanceof ApiError ? failure.code : '';
  return { summary: BROWSER_ERROR_SUMMARIES[code] ?? fallback, detail: errorDetail(failure) };
}

const HISTORY_FAILURES: Readonly<Record<BrowserHistoryAction, string>> = {
  back: '后退失败，请重试。',
  forward: '前进失败，请重试。',
  reload: '刷新失败，请重试。',
  hard_reload: '刷新失败，请重试。',
  stop: '停止加载失败，请重试。',
};

function nextRefId(): string {
  try {
    return `bref-${crypto.randomUUID()}`;
  } catch {
    return `bref-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
  }
}

export function isConsoleError(entry: ConsoleEntry): boolean {
  return entry.level === 'error';
}

export function isNetworkError(entry: NetworkEntry): boolean {
  return entry.failed === true || (typeof entry.status === 'number' && entry.status >= 400);
}

export function buildActionLedgerKey(
  action: Pick<BrowserAgentAction, 'tab_id' | 'timestamp_ms' | 'tool' | 'summary'>,
): string {
  return `${action.tab_id}\u0000${action.timestamp_ms}\u0000${action.tool}\u0000${action.summary.trim()}`;
}

/**
 * Appends or upserts an observed factual `BrowserAgentAction` into a bounded chronological ledger.
 * Dedupes by `tab_id + timestamp_ms + tool + summary` and transitions `running` -> `done`/`error`.
 */
export function upsertActionLedgerEntry(
  entries: BrowserActionLedgerEntry[],
  action: BrowserAgentAction & { updated_at_ms?: number },
  maxEntries = MAX_ACTION_LEDGER_ENTRIES,
): BrowserActionLedgerEntry[] {
  const cap = Math.max(1, maxEntries);
  const phase: BrowserAgentActionPhase = action.phase ?? 'done';
  const summary = action.summary.trim();
  const actorLabel = action.actor_label.trim() || 'Agent';
  const rect = normalizeBrowserRect(action.rect);
  const updatedAtMs = Math.max(
    action.timestamp_ms,
    typeof action.updated_at_ms === 'number' ? action.updated_at_ms : action.timestamp_ms,
  );
  const key = buildActionLedgerKey({
    tab_id: action.tab_id,
    timestamp_ms: action.timestamp_ms,
    tool: action.tool,
    summary,
  });

  // 1. Exact deduplication by `tab_id + timestamp_ms + tool + summary` (also matching a transitioned entry's `updated_at_ms`).
  const exactIndex = entries.findIndex(
    item =>
      item.id === key ||
      (item.updated_at_ms === action.timestamp_ms &&
        item.tab_id === action.tab_id &&
        item.tool === action.tool &&
        item.summary === summary),
  );
  if (exactIndex >= 0) {
    const existing = entries[exactIndex];
    const nextPhase: BrowserAgentActionPhase =
      existing.phase === 'running' && phase !== 'running'
        ? phase
        : existing.phase !== 'running' && phase === 'running'
          ? existing.phase
          : phase;
    const nextRect = rect ?? existing.rect ?? null;
    const nextActor = actorLabel || existing.actor_label;
    const nextUpdatedAtMs = Math.max(existing.updated_at_ms ?? existing.timestamp_ms, updatedAtMs);
    const rectAdded = nextRect !== null && existing.rect == null;
    if (
      existing.phase === nextPhase &&
      existing.actor_label === nextActor &&
      !rectAdded &&
      (existing.updated_at_ms ?? existing.timestamp_ms) === nextUpdatedAtMs
    ) {
      return entries;
    }
    const next = [...entries];
    next[exactIndex] = {
      ...existing,
      actor_label: nextActor,
      phase: nextPhase,
      rect: nextRect,
      updated_at_ms: nextUpdatedAtMs,
    };
    return next;
  }

  // 2. Transition a matching in-flight `running` entry when its completion arrives with a newer timestamp.
  if (phase !== 'running') {
    for (let idx = entries.length - 1; idx >= 0; idx -= 1) {
      const candidate = entries[idx];
      if (
        candidate.phase === 'running' &&
        candidate.tab_id === action.tab_id &&
        candidate.actor_label === actorLabel &&
        candidate.tool === action.tool &&
        candidate.summary === summary &&
        action.timestamp_ms >= candidate.timestamp_ms
      ) {
        const next = [...entries];
        next[idx] = {
          ...candidate,
          phase,
          rect: rect ?? candidate.rect ?? null,
          updated_at_ms: updatedAtMs,
        };
        return next;
      }
    }
  }

  const entry: BrowserActionLedgerEntry = {
    id: key,
    tab_id: action.tab_id,
    actor_label: actorLabel,
    tool: action.tool,
    summary,
    phase,
    rect,
    timestamp_ms: action.timestamp_ms,
    updated_at_ms: updatedAtMs,
  };
  const next = [...entries, entry];
  return next.length > cap ? next.slice(next.length - cap) : next;
}

function mergeHydratedActionLedger(
  previous: BrowserActionLedgerEntry[],
  hydrated: BrowserActionLedgerEntry[],
  maxEntries = MAX_ACTION_LEDGER_ENTRIES,
): BrowserActionLedgerEntry[] {
  if (hydrated.length === 0) return previous;
  let merged: BrowserActionLedgerEntry[] = [];
  for (const entry of hydrated) {
    merged = upsertActionLedgerEntry(merged, entry, maxEntries);
  }
  for (const entry of previous) {
    merged = upsertActionLedgerEntry(merged, entry, maxEntries);
  }
  return merged;
}

export type UseBrowserSessionOptions = {
  projectId: string;
  conversationId?: string | null;
  visible: boolean;
  diagnosticsOpen?: boolean;
  token?: string;
  transport?: typeof fetch;
};

function consoleEntryKey(entry: ConsoleEntry): string | null {
  if (entry.id) return `id:${entry.id}`;
  if (typeof entry.seq === 'number') return `seq:${entry.seq}`;
  return null;
}

function extractConsoleEntry(raw: Record<string, unknown>, fallbackTabId?: string): ConsoleEntry | null {
  const candidate =
    raw.entry && typeof raw.entry === 'object' ? (raw.entry as Record<string, unknown>) : raw;
  if (typeof candidate.text !== 'string') return null;
  return {
    id: typeof candidate.id === 'string' ? candidate.id : undefined,
    seq: typeof candidate.seq === 'number' ? candidate.seq : undefined,
    tab_id: typeof candidate.tab_id === 'string' ? candidate.tab_id : fallbackTabId,
    level: typeof candidate.level === 'string' ? candidate.level : 'log',
    text: candidate.text,
    source: typeof candidate.source === 'string' ? candidate.source : null,
    url: typeof candidate.url === 'string' ? candidate.url : null,
    line: typeof candidate.line === 'number' ? candidate.line : null,
    column: typeof candidate.column === 'number' ? candidate.column : null,
    timestamp_ms: typeof candidate.timestamp_ms === 'number' ? candidate.timestamp_ms : Date.now(),
  };
}

function extractNetworkEntry(raw: Record<string, unknown>, fallbackTabId?: string): NetworkEntry | null {
  const candidate =
    raw.entry && typeof raw.entry === 'object' ? (raw.entry as Record<string, unknown>) : raw;
  if (typeof candidate.url !== 'string') return null;
  return {
    id: typeof candidate.id === 'string' ? candidate.id : undefined,
    request_id: typeof candidate.request_id === 'string' ? candidate.request_id : undefined,
    tab_id: typeof candidate.tab_id === 'string' ? candidate.tab_id : fallbackTabId,
    method: typeof candidate.method === 'string' ? candidate.method : 'GET',
    url: candidate.url,
    path: typeof candidate.path === 'string' ? candidate.path : null,
    status: typeof candidate.status === 'number' ? candidate.status : null,
    status_text: typeof candidate.status_text === 'string' ? candidate.status_text : null,
    resource_type: typeof candidate.resource_type === 'string' ? candidate.resource_type : null,
    failed: typeof candidate.failed === 'boolean' ? candidate.failed : undefined,
    error_text: typeof candidate.error_text === 'string' ? candidate.error_text : null,
    duration_ms: typeof candidate.duration_ms === 'number' ? candidate.duration_ms : null,
    timestamp_ms: typeof candidate.timestamp_ms === 'number' ? candidate.timestamp_ms : Date.now(),
  };
}

export function useBrowserSession({
  projectId,
  conversationId,
  visible,
  diagnosticsOpen = false,
  token,
  transport,
}: UseBrowserSessionOptions) {
  const api = useMemo(
    () => new BrowserApi(projectId, conversationId, token, transport),
    [projectId, conversationId, token, transport],
  );

  const [status, setStatus] = useState<BrowserStatus | null>(null);
  const [loadingStatus, setLoadingStatus] = useState(false);
  const [streamState, setStreamState] = useState<BrowserStreamState>('idle');
  const [framesByTab, setFramesByTab] = useState<Record<string, BrowserFrame>>({});
  const [agentAction, setAgentAction] = useState<BrowserAgentAction | null>(null);
  const [actionLedger, setActionLedger] = useState<BrowserActionLedgerEntry[]>([]);
  const [highlightedActionRect, setHighlightedActionRect] = useState<BrowserRect | null>(null);
  const [pendingDialog, setPendingDialog] = useState<BrowserDialog | null>(null);
  const [consoleEntries, setConsoleEntries] = useState<ConsoleEntry[]>([]);
  const [networkEntries, setNetworkEntries] = useState<NetworkEntry[]>([]);
  const [viewportPreset, setViewportPreset] = useState<BrowserViewportPreset>('desktop');
  const [pickMode, setPickMode] = useState(false);
  const [picking, setPicking] = useState(false);
  const [capturing, setCapturing] = useState(false);
  const [shuttingDown, setShuttingDown] = useState(false);
  const [busyNavigation, setBusyNavigation] = useState(false);
  const [references, setReferences] = useState<BrowserPickedReference[]>([]);
  const [highlightedReferenceId, setHighlightedReferenceId] = useState<string | null>(null);
  const [recentUrls, setRecentUrls] = useState<string[]>(readRecentUrls);
  const [error, setError] = useState<BrowserSessionError | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const ackedSessionRef = useRef<Map<string, number | string>>(new Map());
  const seenNetworkKeysRef = useRef<Set<string>>(new Set());
  const scopeGenRef = useRef(0);
  const mountedRef = useRef(true);
  const activeApiRef = useRef(api);
  activeApiRef.current = api;
  const agentActionRef = useRef<BrowserAgentAction | null>(agentAction);
  agentActionRef.current = agentAction;
  const agentClearTimerRef = useRef<number | undefined>(undefined);
  const noticeTimerRef = useRef<number | undefined>(undefined);
  const diagRefreshTimerRef = useRef<number | undefined>(undefined);
  const lastEventIdRef = useRef<string | null>(null);
  const streamLiveRef = useRef(false);
  const activeTabIdRef = useRef<string | null>(null);
  const diagnosticsOpenRef = useRef(diagnosticsOpen);
  diagnosticsOpenRef.current = diagnosticsOpen;
  const diagVersionRef = useRef(0);
  const actionLedgerVersionRef = useRef(0);
  const skipDiagSigRef = useRef<string | null>(null);
  const lastDiagTabRef = useRef<string | null>(null);
  const refreshDiagnosticsRef = useRef<((tabId?: string | null) => Promise<void>) | null>(null);
  const reconnectStreamRef = useRef<(() => void) | null>(null);

  const isStaleScope = useCallback(
    (scopeGen: number, expectedApi: BrowserApi) =>
      !mountedRef.current || scopeGenRef.current !== scopeGen || activeApiRef.current !== expectedApi,
    [],
  );

  const pushNotice = useCallback((message: string, durationMs = 2600) => {
    window.clearTimeout(noticeTimerRef.current);
    setNotice(message);
    noticeTimerRef.current = window.setTimeout(() => {
      setNotice(current => (current === message ? null : current));
    }, durationMs);
  }, []);

  const recordRecentUrl = useCallback((rawUrl: string) => {
    const trimmed = rawUrl.trim();
    if (!/^https?:\/\//i.test(trimmed)) return;
    setRecentUrls(previous => {
      if (previous[0] === trimmed) return previous;
      const next = [trimmed, ...previous.filter(item => item !== trimmed)].slice(0, MAX_RECENT_URLS);
      writeRecentUrls(next);
      return next;
    });
  }, []);

  const clearRecentUrls = useCallback(() => {
    setRecentUrls([]);
    writeRecentUrls([]);
  }, []);

  const recordAgentAction = useCallback((action: BrowserAgentAction) => {
    setActionLedger(previous => upsertActionLedgerEntry(previous, action));
  }, []);

  const refreshActionLedger = useCallback(
    async (signal?: AbortSignal) => {
      const scopeGen = scopeGenRef.current;
      const version = actionLedgerVersionRef.current;
      try {
        const result = await api.listActions(undefined, signal);
        if (signal?.aborted || isStaleScope(scopeGen, api) || version !== actionLedgerVersionRef.current) return;
        if (result.actions.length > 0) {
          setActionLedger(previous => mergeHydratedActionLedger(previous, result.actions));
        }
      } catch {
        /* Action ledger hydration is best-effort and degrades gracefully when unavailable. */
      }
    },
    [api, isStaleScope],
  );

  const clearActionLedger = useCallback(() => {
    actionLedgerVersionRef.current += 1;
    setActionLedger([]);
    setHighlightedActionRect(null);
    void api.clearActions().catch(() => undefined);
  }, [api]);

  const applyStatus = useCallback(
    (next: BrowserStatus) => {
      setStatus(next);
      setPendingDialog(next.pending_dialog ?? null);
      const validIds = new Set(next.tabs.map(tab => tab.id));
      setFramesByTab(previous => {
        let changed = false;
        const filtered: Record<string, BrowserFrame> = {};
        for (const [tabId, frame] of Object.entries(previous)) {
          if (validIds.has(tabId)) {
            filtered[tabId] = frame;
          } else {
            changed = true;
          }
        }
        return changed ? filtered : previous;
      });
      const active = next.tabs.find(tab => tab.id === next.active_tab_id) ?? next.tabs[0] ?? null;
      activeTabIdRef.current = active?.id ?? null;
      if (next.last_agent_action) {
        recordAgentAction(next.last_agent_action);
      }
      if (next.last_agent_action && next.last_agent_action.phase === 'running') {
        const incoming = next.last_agent_action;
        window.clearTimeout(agentClearTimerRef.current);
        setAgentAction(current =>
          current && current.phase === 'running' && current.timestamp_ms > incoming.timestamp_ms
            ? current
            : incoming,
        );
      } else if (!next.running) {
        window.clearTimeout(agentClearTimerRef.current);
        setAgentAction(null);
        setHighlightedActionRect(null);
      }
      if (active?.viewport_preset) {
        setViewportPreset(active.viewport_preset);
      }
      if (active?.url) {
        recordRecentUrl(active.url);
      }
    },
    [recordAgentAction, recordRecentUrl],
  );

  const mergeTabSummary = useCallback(
    (tab: BrowserTabSummary) => {
      setStatus(previous => {
        if (!previous) return previous;
        const exists = previous.tabs.some(item => item.id === tab.id);
        const tabs = exists
          ? previous.tabs.map(item => (item.id === tab.id ? { ...item, ...tab } : item))
          : [...previous.tabs, tab];
        return {
          ...previous,
          running: true,
          active_tab_id: tab.id,
          tabs,
        };
      });
      activeTabIdRef.current = tab.id;
      if (tab.viewport_preset) {
        setViewportPreset(tab.viewport_preset);
      }
      if (tab.url) {
        recordRecentUrl(tab.url);
      }
    },
    [recordRecentUrl],
  );

  // Reset per-scope state when switching projects or conversations.
  useEffect(() => {
    scopeGenRef.current += 1;
    diagVersionRef.current += 1;
    actionLedgerVersionRef.current += 1;
    window.clearTimeout(agentClearTimerRef.current);
    window.clearTimeout(noticeTimerRef.current);
    window.clearTimeout(diagRefreshTimerRef.current);
    diagRefreshTimerRef.current = undefined;
    setStatus(null);
    setLoadingStatus(false);
    setFramesByTab({});
    agentActionRef.current = null;
    setAgentAction(null);
    setActionLedger([]);
    setHighlightedActionRect(null);
    setPendingDialog(null);
    setConsoleEntries([]);
    setNetworkEntries([]);
    setPickMode(false);
    setPicking(false);
    setCapturing(false);
    setShuttingDown(false);
    setBusyNavigation(false);
    setReferences([]);
    setHighlightedReferenceId(null);
    setError(null);
    setNotice(null);
    ackedSessionRef.current.clear();
    seenNetworkKeysRef.current.clear();
    skipDiagSigRef.current = null;
    lastDiagTabRef.current = null;
    lastEventIdRef.current = null;
    activeTabIdRef.current = null;
  }, [api]);

  const refreshStatus = useCallback(
    async (signal?: AbortSignal) => {
      const scopeGen = scopeGenRef.current;
      setLoadingStatus(true);
      try {
        const snapshot = await api.status(signal);
        if (signal?.aborted || isStaleScope(scopeGen, api)) return null;
        applyStatus(snapshot);
        setError(null);
        return snapshot;
      } catch (failure) {
        if (signal?.aborted || isStaleScope(scopeGen, api)) return null;
        setError(browserError(failure, '浏览器状态没有载入，请重试。'));
        return null;
      } finally {
        if (!signal?.aborted && !isStaleScope(scopeGen, api)) setLoadingStatus(false);
      }
    },
    [api, applyStatus, isStaleScope],
  );

  // Cleanup timers and invalidate in-flight scope mutations on unmount.
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      scopeGenRef.current += 1;
      window.clearTimeout(agentClearTimerRef.current);
      window.clearTimeout(noticeTimerRef.current);
      window.clearTimeout(diagRefreshTimerRef.current);
    };
  }, []);

  // Main visibility-aware status + SSE stream lifecycle.
  useEffect(() => {
    if (!visible) {
      streamLiveRef.current = false;
      setStreamState('idle');
      return;
    }

    let disposed = false;
    let streamController: AbortController | null = null;
    let retryTimer: number | undefined;
    let failures = 0;
    let refused = false;

    const statusController = new AbortController();
    void refreshStatus(statusController.signal);
    void refreshActionLedger(statusController.signal);

    const stopStream = () => {
      window.clearTimeout(retryTimer);
      retryTimer = undefined;
      if (streamController) {
        streamController.abort();
        streamController = null;
      }
      streamLiveRef.current = false;
    };

    const connect = () => {
      if (disposed || refused || streamController || document.visibilityState === 'hidden') return;
      const controller = new AbortController();
      streamController = controller;
      setStreamState(failures > 0 ? 'reconnecting' : 'connecting');

      void (async () => {
        let silenceTimer: number | undefined;
        let httpStatus: number | undefined;
        let streamFailure: unknown = null;
        let serverClosing = false;

        const armSilence = () => {
          window.clearTimeout(silenceTimer);
          silenceTimer = window.setTimeout(() => controller.abort(), STREAM_SILENCE_MS);
        };
        armSilence();

        try {
          const body = await api.stream({
            signal: controller.signal,
            lastEventId: lastEventIdRef.current,
          });
          if (disposed || controller.signal.aborted) {
            void body.cancel().catch(() => undefined);
            return;
          }

          const reader = body.getReader();
          const cancelReader = () => {
            void reader.cancel().catch(() => undefined);
          };
          controller.signal.addEventListener('abort', cancelReader, { once: true });

          const parse = createEventParser(event => {
            if (disposed || streamController !== controller) return;
            if (event.id) lastEventIdRef.current = event.id;

            if (event.event === 'closing' || event.event === 'closed') {
              serverClosing = true;
              window.clearTimeout(agentClearTimerRef.current);
              setStatus(previous =>
                previous
                  ? {
                      ...previous,
                      running: false,
                      active_tab_id: null,
                      tabs: [],
                      pending_dialog: null,
                      last_agent_action: null,
                    }
                  : previous,
              );
              setFramesByTab({});
              setPendingDialog(null);
              setAgentAction(null);
              setHighlightedActionRect(null);
              setPickMode(false);
              ackedSessionRef.current.clear();
              activeTabIdRef.current = null;
              return;
            }

            if (event.event === 'state' || event.event === 'status') {
              try {
                const normalized = normalizeBrowserStatus(JSON.parse(event.data));
                if (normalized) {
                  applyStatus(normalized);
                  setError(null);
                }
              } catch {
                /* Ignore malformed state payloads. */
              }
              return;
            }

            if (event.event === 'control_mode') {
              try {
                const payload = JSON.parse(event.data) as { control_mode?: unknown };
                if (payload?.control_mode === 'shared' || payload?.control_mode === 'human_takeover') {
                  const nextMode = payload.control_mode;
                  setStatus(previous => (previous ? { ...previous, control_mode: nextMode } : previous));
                }
              } catch {
                /* Ignore malformed control_mode payloads. */
              }
              return;
            }

            if (event.event === 'frame') {
              try {
                const frame = normalizeBrowserFrame(JSON.parse(event.data));
                if (!frame) return;
                setFramesByTab(previous => {
                  const existing = previous[frame.tab_id];
                  if (existing && frame.seq < existing.seq && frame.seq > 1) {
                    return previous;
                  }
                  return { ...previous, [frame.tab_id]: frame };
                });

                // Only ack when server includes an explicit CDP session_id; routes.rs acks internally in hub.rs.
                if (
                  frame.session_id !== '' &&
                  ackedSessionRef.current.get(frame.tab_id) !== frame.session_id
                ) {
                  ackedSessionRef.current.set(frame.tab_id, frame.session_id);
                  void api.ackFrame(frame.tab_id, frame.session_id, controller.signal).catch(() => undefined);
                }
              } catch {
                /* Ignore malformed frame payloads. */
              }
              return;
            }

            if (event.event === 'agent_action') {
              try {
                const action = normalizeAgentAction(JSON.parse(event.data), activeTabIdRef.current ?? '');
                if (!action) return;
                window.clearTimeout(agentClearTimerRef.current);
                const phase = action.phase ?? 'done';
                const prevAction = agentActionRef.current;
                const settledAction: BrowserAgentAction =
                  !action.rect &&
                  phase !== 'running' &&
                  prevAction?.rect &&
                  prevAction.tab_id === action.tab_id &&
                  prevAction.tool === action.tool
                    ? { ...action, rect: prevAction.rect }
                    : action;
                agentActionRef.current = settledAction;
                setAgentAction(settledAction);
                recordAgentAction(settledAction);
                const targetTabId = action.tab_id || activeTabIdRef.current;
                if (targetTabId) {
                  setStatus(previous => {
                    if (!previous) return previous;
                    let changed = false;
                    const tabs = previous.tabs.map(tab => {
                      if (tab.id !== targetTabId) return tab;
                      const nextActive = phase === 'running';
                      const nextLabel = nextActive ? action.actor_label : tab.agent_label;
                      if (tab.agent_active === nextActive && tab.agent_label === nextLabel) return tab;
                      changed = true;
                      return { ...tab, agent_active: nextActive, agent_label: nextLabel };
                    });
                    return changed ? { ...previous, tabs } : previous;
                  });
                }
                if (phase === 'done' || phase === 'error') {
                  agentClearTimerRef.current = window.setTimeout(() => {
                    if (agentActionRef.current === settledAction) {
                      agentActionRef.current = null;
                    }
                    setAgentAction(current => (current === settledAction ? null : current));
                  }, AGENT_DONE_LINGER_MS);
                }
              } catch {
                /* Ignore malformed agent_action payloads. */
              }
              return;
            }

            if (event.event === 'diagnostic') {
              try {
                const raw = JSON.parse(event.data) as Record<string, unknown>;
                if (!raw || typeof raw !== 'object') return;
                const isExceptionEvent = raw.kind === 'exception';
                const kind =
                  raw.kind === 'console' || isExceptionEvent
                    ? 'console'
                    : raw.kind === 'network' || raw.kind === 'all'
                      ? raw.kind
                      : typeof raw.text === 'string'
                        ? 'console'
                        : typeof raw.url === 'string'
                          ? 'network'
                          : null;
                const targetTabId =
                  typeof raw.tab_id === 'string'
                    ? raw.tab_id
                    : raw.entry &&
                        typeof raw.entry === 'object' &&
                        typeof (raw.entry as Record<string, unknown>).tab_id === 'string'
                      ? ((raw.entry as Record<string, unknown>).tab_id as string)
                      : (activeTabIdRef.current ?? undefined);

                if (raw.cleared === true) {
                  diagVersionRef.current += 1;
                  if (!kind || kind === 'all' || kind === 'console') setConsoleEntries([]);
                  if (!kind || kind === 'all' || kind === 'network') {
                    setNetworkEntries([]);
                    seenNetworkKeysRef.current.clear();
                  }
                  if (targetTabId) {
                    setStatus(previous => {
                      if (!previous) return previous;
                      return {
                        ...previous,
                        tabs: previous.tabs.map(tab => {
                          if (tab.id !== targetTabId) return tab;
                          const nextConsole = !kind || kind === 'all' || kind === 'console' ? 0 : tab.console_count;
                          const nextNetwork = !kind || kind === 'all' || kind === 'network' ? 0 : tab.network_count;
                          const nextConsoleSig = tab.console_seq ?? nextConsole ?? 0;
                          const nextNetworkSig = tab.network_seq ?? nextNetwork ?? 0;
                          skipDiagSigRef.current = `${targetTabId}:${nextConsoleSig}:${nextNetworkSig}`;
                          return {
                            ...tab,
                            console_count: nextConsole,
                            network_count: nextNetwork,
                            error_count: !kind || kind === 'all' ? 0 : undefined,
                          };
                        }),
                      };
                    });
                  }
                  return;
                }

                let hadEntry = false;
                let bumpedError = false;
                let isNewNetworkEntry = true;

                if (kind === 'console') {
                  const entry = extractConsoleEntry(raw, targetTabId);
                  if (entry) {
                    hadEntry = true;
                    bumpedError = isConsoleError(entry);
                    const key = consoleEntryKey(entry);
                    setConsoleEntries(previous => {
                      if (key && previous.some(item => consoleEntryKey(item) === key)) return previous;
                      const next = [...previous, entry];
                      return next.length > MAX_DIAGNOSTIC_ENTRIES
                        ? next.slice(next.length - MAX_DIAGNOSTIC_ENTRIES)
                        : next;
                    });
                  } else {
                    bumpedError = isExceptionEvent || raw.level === 'error' || raw.is_error === true;
                  }
                } else if (kind === 'network') {
                  const entry = extractNetworkEntry(raw, targetTabId);
                  if (entry) {
                    hadEntry = true;
                    bumpedError = isNetworkError(entry);
                    const key = entry.request_id ?? entry.id;
                    if (key) {
                      if (seenNetworkKeysRef.current.has(key)) {
                        isNewNetworkEntry = false;
                      } else {
                        seenNetworkKeysRef.current.add(key);
                      }
                    }
                    setNetworkEntries(previous => {
                      if (key) {
                        const index = previous.findIndex(item => (item.request_id ?? item.id) === key);
                        if (index >= 0) {
                          const updated = [...previous];
                          updated[index] = { ...updated[index], ...entry };
                          return updated;
                        }
                      }
                      const next = [...previous, entry];
                      return next.length > MAX_DIAGNOSTIC_ENTRIES
                        ? next.slice(next.length - MAX_DIAGNOSTIC_ENTRIES)
                        : next;
                    });
                  } else {
                    bumpedError =
                      raw.failed === true ||
                      raw.is_error === true ||
                      (typeof raw.status === 'number' && raw.status >= 400);
                  }
                }

                const explicitConsole = typeof raw.console_count === 'number' ? raw.console_count : undefined;
                const explicitNetwork = typeof raw.network_count === 'number' ? raw.network_count : undefined;
                const explicitConsoleSeq = typeof raw.console_seq === 'number' ? raw.console_seq : undefined;
                const explicitNetworkSeq = typeof raw.network_seq === 'number' ? raw.network_seq : undefined;
                const explicitError = typeof raw.error_count === 'number' ? raw.error_count : undefined;

                if (
                  targetTabId &&
                  (kind === 'console' ||
                    kind === 'network' ||
                    explicitConsole !== undefined ||
                    explicitNetwork !== undefined ||
                    explicitConsoleSeq !== undefined ||
                    explicitNetworkSeq !== undefined ||
                    explicitError !== undefined)
                ) {
                  setStatus(previous => {
                    if (!previous) return previous;
                    return {
                      ...previous,
                      tabs: previous.tabs.map(tab => {
                        if (tab.id !== targetTabId) return tab;
                        const nextConsole =
                          explicitConsole !== undefined
                            ? explicitConsole
                            : kind === 'console'
                              ? (tab.console_count ?? 0) + 1
                              : tab.console_count;
                        const nextNetwork =
                          explicitNetwork !== undefined
                            ? explicitNetwork
                            : kind === 'network' && isNewNetworkEntry
                              ? (tab.network_count ?? 0) + 1
                              : tab.network_count;
                        const nextConsoleSeq =
                          explicitConsoleSeq !== undefined
                            ? explicitConsoleSeq
                            : kind === 'console'
                              ? (tab.console_seq ?? tab.console_count ?? 0) + 1
                              : tab.console_seq;
                        const nextNetworkSeq =
                          explicitNetworkSeq !== undefined
                            ? explicitNetworkSeq
                            : kind === 'network'
                              ? (tab.network_seq ?? tab.network_count ?? 0) + 1
                              : tab.network_seq;
                        const nextError =
                          explicitError !== undefined
                            ? explicitError
                            : bumpedError
                              ? (tab.error_count ?? 0) + 1
                              : tab.error_count;
                        if (hadEntry) {
                          const sigConsole = nextConsoleSeq ?? nextConsole ?? 0;
                          const sigNetwork = nextNetworkSeq ?? nextNetwork ?? 0;
                          skipDiagSigRef.current = `${targetTabId}:${sigConsole}:${sigNetwork}`;
                        }
                        return {
                          ...tab,
                          console_count: nextConsole,
                          network_count: nextNetwork,
                          console_seq: nextConsoleSeq,
                          network_seq: nextNetworkSeq,
                          error_count: nextError,
                        };
                      }),
                    };
                  });
                }

                if (!hadEntry && diagnosticsOpenRef.current && (!targetTabId || targetTabId === activeTabIdRef.current)) {
                  window.clearTimeout(diagRefreshTimerRef.current);
                  diagRefreshTimerRef.current = window.setTimeout(() => {
                    diagRefreshTimerRef.current = undefined;
                    void refreshDiagnosticsRef.current?.(targetTabId ?? activeTabIdRef.current);
                  }, 150);
                }
              } catch {
                /* Ignore malformed diagnostic payloads. */
              }
              return;
            }

            if (event.event === 'dialog') {
              try {
                const dialog = normalizeBrowserDialog(JSON.parse(event.data), activeTabIdRef.current ?? '');
                setPendingDialog(dialog);
              } catch {
                /* Ignore malformed dialog payloads. */
              }
            }
          });

          failures = 0;
          streamLiveRef.current = true;
          setStreamState('live');

          try {
            while (!serverClosing && !disposed && !controller.signal.aborted) {
              const { done, value } = await reader.read();
              if (done || disposed || controller.signal.aborted) break;
              armSilence();
              parse(value);
            }
          } finally {
            controller.signal.removeEventListener('abort', cancelReader);
            cancelReader();
          }
        } catch (failure) {
          streamFailure = failure;
          if (failure instanceof ApiError) {
            httpStatus = failure.status;
          } else {
            const candidateStatus = (failure as { status?: unknown } | null)?.status;
            if (typeof candidateStatus === 'number') httpStatus = candidateStatus;
          }
        } finally {
          window.clearTimeout(silenceTimer);
        }

        if (disposed || streamController !== controller) return;
        streamController = null;
        streamLiveRef.current = false;

        if (isPermanentAuthError(httpStatus)) {
          refused = true;
          setStreamState('error');
          setError(browserError(streamFailure, '浏览器画面没有连上，请重新连接本地服务。'));
          return;
        }

        failures += 1;
        setStreamState('reconnecting');
        const delay = retryDelayMs(failures, serverClosing ? 409 : httpStatus);
        retryTimer = window.setTimeout(() => {
          retryTimer = undefined;
          connect();
        }, delay);
      })();
    };

    const handleVisibility = () => {
      if (document.visibilityState === 'hidden') {
        stopStream();
        setStreamState('idle');
      } else {
        void refreshStatus();
        void refreshActionLedger();
        connect();
      }
    };

    reconnectStreamRef.current = () => {
      if (disposed || refused || streamController) return;
      window.clearTimeout(retryTimer);
      retryTimer = undefined;
      failures = 0;
      connect();
    };

    document.addEventListener('visibilitychange', handleVisibility);
    connect();

    return () => {
      disposed = true;
      reconnectStreamRef.current = null;
      statusController.abort();
      window.clearTimeout(diagRefreshTimerRef.current);
      diagRefreshTimerRef.current = undefined;
      document.removeEventListener('visibilitychange', handleVisibility);
      stopStream();
      setStreamState('idle');
    };
  }, [api, visible, applyStatus, refreshStatus, refreshActionLedger, recordAgentAction]);

  const activeTab: BrowserTabSummary | null = useMemo(() => {
    if (!status || status.tabs.length === 0) return null;
    return status.tabs.find(tab => tab.id === status.active_tab_id) ?? status.tabs[0] ?? null;
  }, [status]);

  const activeTabId = activeTab?.id ?? null;
  activeTabIdRef.current = activeTabId;

  const activeFrame: BrowserFrame | null = activeTabId ? (framesByTab[activeTabId] ?? null) : null;

  // Hydrate console & network diagnostics whenever active tab or its diagnostic counts change while visible.
  const refreshDiagnostics = useCallback(
    async (tabId?: string | null, signal?: AbortSignal) => {
      const targetTab = tabId ?? activeTabId;
      if (!targetTab) return;
      const scopeGen = scopeGenRef.current;
      const version = diagVersionRef.current;
      try {
        const result = await api.diagnostics(targetTab, { kind: 'all' }, signal);
        if (signal?.aborted || isStaleScope(scopeGen, api) || version !== diagVersionRef.current) return;
        if (Array.isArray(result.console)) {
          setConsoleEntries(result.console.slice(-MAX_DIAGNOSTIC_ENTRIES));
        }
        if (Array.isArray(result.network)) {
          const slice = result.network.slice(-MAX_DIAGNOSTIC_ENTRIES);
          seenNetworkKeysRef.current = new Set(
            slice.map(item => item.request_id ?? item.id).filter((key): key is string => Boolean(key)),
          );
          setNetworkEntries(slice);
        }
      } catch {
        /* Diagnostics hydration is best-effort. */
      }
    },
    [api, activeTabId, isStaleScope],
  );
  refreshDiagnosticsRef.current = refreshDiagnostics;

  const activeConsoleSeq = activeTab?.console_seq ?? activeTab?.console_count ?? 0;
  const activeNetworkSeq = activeTab?.network_seq ?? activeTab?.network_count ?? 0;

  useEffect(() => {
    if (!visible || !activeTabId) {
      if (!activeTabId) {
        lastDiagTabRef.current = null;
        skipDiagSigRef.current = null;
        setConsoleEntries([]);
        setNetworkEntries([]);
      }
      return;
    }
    const tabChanged = lastDiagTabRef.current !== activeTabId;
    lastDiagTabRef.current = activeTabId;
    const currentSig = `${activeTabId}:${activeConsoleSeq}:${activeNetworkSeq}`;
    if (!tabChanged && skipDiagSigRef.current === currentSig) {
      skipDiagSigRef.current = null;
      return;
    }
    skipDiagSigRef.current = null;
    const controller = new AbortController();
    void refreshDiagnostics(activeTabId, controller.signal);
    return () => controller.abort();
  }, [visible, activeTabId, activeConsoleSeq, activeNetworkSeq, refreshDiagnostics]);

  const activeConsoleEntries = useMemo(
    () => consoleEntries.filter(entry => !entry.tab_id || entry.tab_id === activeTabId),
    [consoleEntries, activeTabId],
  );

  const activeNetworkEntries = useMemo(
    () => networkEntries.filter(entry => !entry.tab_id || entry.tab_id === activeTabId),
    [networkEntries, activeTabId],
  );

  const errorCount = useMemo(() => {
    const consoleErrors = activeConsoleEntries.filter(isConsoleError).length;
    const networkErrors = activeNetworkEntries.filter(isNetworkError).length;
    return Math.max(consoleErrors + networkErrors, activeTab?.error_count ?? 0);
  }, [activeConsoleEntries, activeNetworkEntries, activeTab?.error_count]);

  const applyMutationResult = useCallback(
    async (payload: unknown, scopeGen?: number, expectedApi?: BrowserApi) => {
      const checkStale = () =>
        scopeGen !== undefined && expectedApi !== undefined
          ? isStaleScope(scopeGen, expectedApi)
          : !mountedRef.current;
      if (checkStale()) return;
      const extractedStatus = extractStatusFromMutation(payload);
      if (extractedStatus) {
        applyStatus(extractedStatus);
        return;
      }
      const extractedTab = extractTabFromMutation(payload);
      if (extractedTab) {
        mergeTabSummary(extractedTab);
      }
      if (!streamLiveRef.current) {
        await refreshStatus();
      }
    },
    [applyStatus, isStaleScope, mergeTabSummary, refreshStatus],
  );

  const openTab = useCallback(
    async (rawUrl?: string) => {
      const scopeGen = scopeGenRef.current;
      const normalized = rawUrl ? normalizeBrowserUrl(rawUrl) : undefined;
      setBusyNavigation(true);
      setError(null);
      try {
        const result = await api.createTab(normalized);
        if (isStaleScope(scopeGen, api)) return;
        if (normalized) recordRecentUrl(normalized);
        await applyMutationResult(result, scopeGen, api);
        if (isStaleScope(scopeGen, api)) return;
        if (!streamLiveRef.current) {
          reconnectStreamRef.current?.();
        }
      } catch (failure) {
        if (isStaleScope(scopeGen, api)) return;
        setError(browserError(failure, normalized ? '打开网页失败，请重试。' : '新建标签页失败，请重试。'));
      } finally {
        if (!isStaleScope(scopeGen, api)) {
          setBusyNavigation(false);
        }
      }
    },
    [api, applyMutationResult, isStaleScope, recordRecentUrl],
  );

  const selectTab = useCallback(
    async (tabId: string) => {
      const scopeGen = scopeGenRef.current;
      setError(null);
      setStatus(previous => (previous ? { ...previous, active_tab_id: tabId } : previous));
      try {
        const result = await api.selectTab(tabId);
        if (isStaleScope(scopeGen, api)) return;
        await applyMutationResult(result, scopeGen, api);
      } catch (failure) {
        if (isStaleScope(scopeGen, api)) return;
        setError(browserError(failure, '切换标签页失败，请重试。'));
      }
    },
    [api, applyMutationResult, isStaleScope],
  );

  const closeTab = useCallback(
    async (tabId: string) => {
      const scopeGen = scopeGenRef.current;
      setError(null);
      try {
        const result = await api.closeTab(tabId);
        if (isStaleScope(scopeGen, api)) return;
        ackedSessionRef.current.delete(tabId);
        await applyMutationResult(result, scopeGen, api);
      } catch (failure) {
        if (isStaleScope(scopeGen, api)) return;
        setError(browserError(failure, '关闭标签页失败，请重试。'));
      }
    },
    [api, applyMutationResult, isStaleScope],
  );

  const navigate = useCallback(
    async (rawUrl: string) => {
      const normalized = normalizeBrowserUrl(rawUrl);
      if (!normalized) return;
      if (!activeTabId) {
        await openTab(normalized);
        return;
      }
      const scopeGen = scopeGenRef.current;
      setBusyNavigation(true);
      setError(null);
      try {
        const result = await api.navigate(activeTabId, normalized);
        if (isStaleScope(scopeGen, api)) return;
        recordRecentUrl(normalized);
        await applyMutationResult(result, scopeGen, api);
        if (isStaleScope(scopeGen, api)) return;
        if (!streamLiveRef.current) {
          reconnectStreamRef.current?.();
        }
      } catch (failure) {
        if (isStaleScope(scopeGen, api)) return;
        setError(browserError(failure, '打开网页失败，请重试。'));
      } finally {
        if (!isStaleScope(scopeGen, api)) {
          setBusyNavigation(false);
        }
      }
    },
    [api, activeTabId, openTab, applyMutationResult, isStaleScope, recordRecentUrl],
  );

  const goHistory = useCallback(
    async (action: BrowserHistoryAction) => {
      if (!activeTabId) return;
      const scopeGen = scopeGenRef.current;
      setError(null);
      try {
        const result = await api.history(activeTabId, action);
        if (isStaleScope(scopeGen, api)) return;
        await applyMutationResult(result, scopeGen, api);
      } catch (failure) {
        if (isStaleScope(scopeGen, api)) return;
        setError(browserError(failure, HISTORY_FAILURES[action]));
      }
    },
    [api, activeTabId, applyMutationResult, isStaleScope],
  );

  const changeViewport = useCallback(
    async (preset: BrowserViewportPreset) => {
      setViewportPreset(preset);
      if (!activeTabId) return;
      const scopeGen = scopeGenRef.current;
      setError(null);
      const config = VIEWPORT_PRESETS[preset];
      try {
        const result = await api.setViewport(activeTabId, {
          preset: config.preset,
          width: config.width,
          height: config.height,
          device_scale_factor: config.device_scale_factor,
        });
        if (isStaleScope(scopeGen, api)) return;
        await applyMutationResult(result, scopeGen, api);
      } catch (failure) {
        if (isStaleScope(scopeGen, api)) return;
        setError(browserError(failure, '切换视口失败，请重试。'));
      }
    },
    [api, activeTabId, applyMutationResult, isStaleScope],
  );

  const setControlMode = useCallback(
    async (mode: BrowserControlMode) => {
      const scopeGen = scopeGenRef.current;
      setError(null);
      setStatus(previous => (previous ? { ...previous, control_mode: mode } : previous));
      try {
        const result = await api.setControlMode(mode);
        if (isStaleScope(scopeGen, api)) return;
        await applyMutationResult(result, scopeGen, api);
        if (isStaleScope(scopeGen, api)) return;
        pushNotice(mode === 'human_takeover' ? '已切到人工接管' : '已切回共享观察');
      } catch (failure) {
        if (isStaleScope(scopeGen, api)) return;
        setError(browserError(failure, mode === 'human_takeover' ? '人工接管失败，请重试。' : '切回共享观察失败，请重试。'));
        void refreshStatus();
      }
    },
    [api, applyMutationResult, isStaleScope, pushNotice, refreshStatus],
  );

  const sendInput = useCallback(
    (payload: BrowserInputPayload) => {
      if (!activeTabId) return;
      const scopeGen = scopeGenRef.current;
      void api.sendInput(activeTabId, payload).catch(failure => {
        if (isStaleScope(scopeGen, api)) return;
        if (payload.kind !== 'move') {
          setError(browserError(failure, '输入没有送达页面，请重试。'));
        }
      });
    },
    [api, activeTabId, isStaleScope],
  );

  const respondDialog = useCallback(
    async (accept: boolean, promptText?: string) => {
      const targetTab = pendingDialog?.tab_id || activeTabId;
      if (!targetTab) return;
      const scopeGen = scopeGenRef.current;
      setError(null);
      try {
        const result = await api.respondDialog(targetTab, {
          accept,
          ...(promptText !== undefined ? { prompt_text: promptText } : {}),
        });
        if (isStaleScope(scopeGen, api)) return;
        setPendingDialog(null);
        await applyMutationResult(result, scopeGen, api);
      } catch (failure) {
        if (isStaleScope(scopeGen, api)) return;
        setError(browserError(failure, '回应页面弹窗失败，请重试。'));
      }
    },
    [api, pendingDialog?.tab_id, activeTabId, applyMutationResult, isStaleScope],
  );

  const pickAt = useCallback(
    async (x: number, y: number, cropRect?: (rect: BrowserRect) => string | null) => {
      if (!activeTabId || picking) return null;
      const scopeGen = scopeGenRef.current;
      setPicking(true);
      setError(null);
      try {
        const result = await api.pickElement(activeTabId, x, y, { saveToAttachments: true });
        if (isStaleScope(scopeGen, api)) return null;
        const cropDataUrl = result.crop_base64
          ? `data:image/png;base64,${result.crop_base64}`
          : cropRect
            ? cropRect(result.rect)
            : null;
        const reference: BrowserPickedReference = {
          id: nextRefId(),
          tab_id: activeTabId,
          page_url: activeTab?.url ?? '',
          page_title: activeTab?.title ?? '',
          picked_at_ms: Date.now(),
          note: '',
          crop_data_url: cropDataUrl,
          result,
        };
        setReferences(previous => [...previous, reference]);
        setHighlightedReferenceId(reference.id);
        pushNotice(`已框选 <${result.tag.toLowerCase()}> 元素`);
        return reference;
      } catch (failure) {
        if (isStaleScope(scopeGen, api)) return null;
        setError(browserError(failure, '框选元素失败，请重试。'));
        return null;
      } finally {
        if (!isStaleScope(scopeGen, api)) {
          setPicking(false);
        }
      }
    },
    [api, activeTabId, activeTab?.url, activeTab?.title, isStaleScope, picking, pushNotice],
  );

  const captureScreenshot = useCallback(
    async (options?: { fullPage?: boolean }): Promise<BrowserScreenshotResult | null> => {
      if (!activeTabId || capturing) return null;
      const scopeGen = scopeGenRef.current;
      setCapturing(true);
      setError(null);
      try {
        const result = await api.screenshot(activeTabId, {
          full_page: options?.fullPage ?? false,
          save_to_attachments: true,
        });
        if (isStaleScope(scopeGen, api)) return null;
        pushNotice(result.path ? '截图已保存到工作区附件' : '截图已完成');
        return result;
      } catch (failure) {
        if (isStaleScope(scopeGen, api)) return null;
        setError(browserError(failure, '截图失败，请重试。'));
        return null;
      } finally {
        if (!isStaleScope(scopeGen, api)) {
          setCapturing(false);
        }
      }
    },
    [api, activeTabId, capturing, isStaleScope, pushNotice],
  );

  const updateReferenceNote = useCallback((id: string, note: string) => {
    setReferences(previous => previous.map(item => (item.id === id ? { ...item, note } : item)));
  }, []);

  const removeReference = useCallback((id: string) => {
    setReferences(previous => previous.filter(item => item.id !== id));
    setHighlightedReferenceId(current => (current === id ? null : current));
  }, []);

  const clearReferences = useCallback(() => {
    setReferences([]);
    setHighlightedReferenceId(null);
  }, []);

  const clearDiagnostics = useCallback(
    (kind?: 'console' | 'network') => {
      diagVersionRef.current += 1;
      window.clearTimeout(diagRefreshTimerRef.current);
      diagRefreshTimerRef.current = undefined;
      if (!kind || kind === 'console') setConsoleEntries([]);
      if (!kind || kind === 'network') {
        setNetworkEntries([]);
        seenNetworkKeysRef.current.clear();
      }
      if (activeTabId) {
        setStatus(previous => {
          if (!previous) return previous;
          return {
            ...previous,
            tabs: previous.tabs.map(tab => {
              if (tab.id !== activeTabId) return tab;
              const nextConsole = !kind || kind === 'console' ? 0 : tab.console_count;
              const nextNetwork = !kind || kind === 'network' ? 0 : tab.network_count;
              const nextConsoleSig = tab.console_seq ?? nextConsole ?? 0;
              const nextNetworkSig = tab.network_seq ?? nextNetwork ?? 0;
              skipDiagSigRef.current = `${activeTabId}:${nextConsoleSig}:${nextNetworkSig}`;
              return {
                ...tab,
                console_count: nextConsole,
                network_count: nextNetwork,
                error_count: !kind ? 0 : undefined,
              };
            }),
          };
        });
        void api.diagnostics(activeTabId, { kind: kind ?? 'all', clear: true }).catch(() => undefined);
      }
    },
    [api, activeTabId],
  );

  const shutdownSession = useCallback(async () => {
    if (shuttingDown) return;
    const scopeGen = scopeGenRef.current;
    setShuttingDown(true);
    setError(null);
    try {
      await api.shutdown();
      if (isStaleScope(scopeGen, api)) return;
      diagVersionRef.current += 1;
      window.clearTimeout(agentClearTimerRef.current);
      window.clearTimeout(diagRefreshTimerRef.current);
      diagRefreshTimerRef.current = undefined;
      setStatus(previous =>
        previous
          ? {
              ...previous,
              running: false,
              active_tab_id: null,
              tabs: [],
              pending_dialog: null,
              last_agent_action: null,
            }
          : previous,
      );
      setFramesByTab({});
      setPendingDialog(null);
      agentActionRef.current = null;
      setAgentAction(null);
      setHighlightedActionRect(null);
      setConsoleEntries([]);
      setNetworkEntries([]);
      setPickMode(false);
      ackedSessionRef.current.clear();
      seenNetworkKeysRef.current.clear();
      activeTabIdRef.current = null;
      pushNotice('已关闭浏览器');
    } catch (failure) {
      if (isStaleScope(scopeGen, api)) return;
      setError(browserError(failure, '关闭浏览器失败，请重试。'));
    } finally {
      if (!isStaleScope(scopeGen, api)) {
        setShuttingDown(false);
      }
    }
  }, [api, isStaleScope, pushNotice, shuttingDown]);

  const dismissError = useCallback(() => setError(null), []);

  return {
    api,
    status,
    loadingStatus,
    streamState,
    activeTab,
    activeTabId,
    activeFrame,
    agentAction,
    actionLedger,
    refreshActionLedger,
    clearActionLedger,
    highlightedActionRect,
    setHighlightedActionRect,
    pendingDialog,
    consoleEntries: activeConsoleEntries,
    networkEntries: activeNetworkEntries,
    errorCount,
    viewportPreset,
    pickMode,
    setPickMode,
    togglePickMode: useCallback(() => setPickMode(value => !value), []),
    picking,
    capturing,
    shuttingDown,
    busyNavigation,
    references,
    highlightedReferenceId,
    setHighlightedReferenceId,
    recentUrls,
    clearRecentUrls,
    error,
    dismissError,
    notice,
    refreshStatus,
    refreshDiagnostics,
    openTab,
    selectTab,
    closeTab,
    navigate,
    goHistory,
    changeViewport,
    setControlMode,
    sendInput,
    respondDialog,
    pickAt,
    captureScreenshot,
    updateReferenceNote,
    removeReference,
    clearReferences,
    clearDiagnostics,
    shutdownSession,
  };
}

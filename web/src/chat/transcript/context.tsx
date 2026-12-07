import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from 'react';
import { errorDetail } from '../../ui';
import type { AgentInstance, ResolvedConversationRef, WorkerCard } from '../types';
import type { ConversationRefCandidate } from '../conversationRefs';
import type { ActivityDetail, ActivityDetailText, TurnView } from '../feed/types';
import type { MessageDraftAction } from '../messageDraft';
import type { WorkspaceFileTarget } from '../../files/types';
import type { MaterialRef } from '../../materials/types';

export type TranscriptLoaders = {
  activity?: (activityId: string) => Promise<ActivityDetail>;
  detail?: (activityId: string, detailId: string) => Promise<ActivityDetailText>;
};
export type TranscriptCallbacks = {
  /** `runId` is the record's own Run when it has one, so a host can avoid opening a different Run of the task. */
  onOpenTask?: (taskId: string, runId?: string | null) => void;
  onOpenRun?: (taskId: string, runId: string) => void;
  /** Opens the existing ApprovalDialog. The transcript never approves or denies anything itself. */
  onOpenApproval?: (approvalId: string) => void;
  onOpenQuestion?: (questionId: string) => void;
  /** Draft-only actions supplied by the main conversation; other transcript hosts omit them. */
  onQuote?: MessageDraftAction; onReuse?: MessageDraftAction; draftActionsDisabled?: boolean;
  /** A host-owned reader performs the authenticated read only after this click. */
  onOpenFile?: (target: WorkspaceFileTarget) => void; fileActionsDisabled?: boolean;
  /** Opens the saved material version and exact discussion, without starting another Run. */
  onOpenMaterialComment?: (material: MaterialRef, threadId: string) => void;
  /** Gives a failed turn's input to the project assistant again, as a new message. Only the main conversation supplies it. */
  onRetryTurn?: (turnId: string) => void; retryDisabled?: boolean;
  onQueueCurrentNext?: (messageId: string) => void; currentNextDisabled?: boolean;
  /** Optional local message bookmark state/toggle supplied by the main conversation host. */
  isBookmarked?: (messageId: string) => boolean;
  onToggleBookmark?: (item: { messageId: string; excerpt: string; role: string }) => void;
  /** Optional independent conversation fork action supplied by the main conversation host. */
  onForkMessage?: (item: { messageId: string; excerpt: string }) => void;
  forkDisabled?: boolean;
  /** Floating right-side TurnInfoCard inspection state supplied by the main conversation host. */
  inspectedTurnId?: string | null;
  onInspectTurnDetails?: (turn: TurnView) => void;
  /** Instant local lookup for internal PrismLab conversation IDs (multi-project tree + resolved cache). */
  conversationLookup?: (conversationId: string) => ConversationRefCandidate | null;
  /** Async fallback resolver calling `GET /api/v1/conversations/resolve/{id}`. */
  resolveConversationRef?: (conversationId: string) => Promise<ResolvedConversationRef | null>;
  /** Opens a referenced PrismLab conversation (same or cross-project). */
  onOpenConversationRef?: (projectId: string, conversationId: string) => void;
  /** Current project ID used to decide whether to show a cross-project tag on reference chips. */
  currentProjectId?: string;
};
const MAX_DISCLOSURES = 500;
const noopDisclosureSubscribe = () => () => undefined;
const returnUndefined = () => undefined;

class DisclosureStore {
  private readonly map = new Map<string, boolean>();
  private readonly keyListeners = new Map<string, Set<() => void>>();

  readonly view: ReadonlyMap<string, boolean> = this.map;

  get = (id: string): boolean | undefined => this.map.get(id);

  toggle = (id: string, fallback = false): void => {
    const next = !(this.map.get(id) ?? fallback);
    if (this.map.has(id)) this.map.delete(id);
    this.map.set(id, next);
    this.evictIfNeeded(id);
    const set = this.keyListeners.get(id);
    if (set) {
      for (const listener of set) listener();
    }
  };

  subscribeKey = (id: string, listener: () => void): (() => void) => {
    let set = this.keyListeners.get(id);
    if (!set) {
      set = new Set();
      this.keyListeners.set(id, set);
    }
    set.add(listener);
    return () => {
      set!.delete(listener);
      if (set!.size === 0 && this.keyListeners.get(id) === set) {
        this.keyListeners.delete(id);
      }
    };
  };

  subscribeKeys = (ids: readonly string[], listener: () => void): (() => void) => {
    if (ids.length === 0) return () => undefined;
    const unique = ids.length === 1 ? ids : Array.from(new Set(ids));
    const unsubscribes = unique.map(id => this.subscribeKey(id, listener));
    return () => {
      for (const unsub of unsubscribes) unsub();
    };
  };

  private evictIfNeeded(preserveId: string): void {
    if (this.map.size <= MAX_DISCLOSURES) return;
    for (const key of this.map.keys()) {
      if (this.map.size <= MAX_DISCLOSURES) break;
      if (key === preserveId || this.keyListeners.has(key)) continue;
      this.map.delete(key);
    }
    if (this.map.size > MAX_DISCLOSURES * 2) {
      for (const key of this.map.keys()) {
        if (this.map.size <= MAX_DISCLOSURES * 2) break;
        if (key === preserveId) continue;
        this.map.delete(key);
        const set = this.keyListeners.get(key);
        if (set) {
          for (const listener of set) listener();
        }
      }
    }
  }
}

type Value = TranscriptCallbacks & {
  instances: AgentInstance[]; workers: WorkerCard[]; loaders: TranscriptLoaders;
  disclosures: ReadonlyMap<string, boolean>; toggle: (id: string, fallback?: boolean) => void;
};
export const TranscriptContext = createContext<Value | null>(null);
const DisclosureStoreContext = createContext<DisclosureStore | null>(null);
const standalone: Value = { instances: [], workers: [], loaders: {}, disclosures: new Map(), toggle: () => undefined };
export function useTranscript() { return useContext(TranscriptContext) ?? standalone; }

/** Shared instances, detail loaders, navigation callbacks and disclosure state for transcript components. */
export function TranscriptProvider({ children, instances, workers = [], loaders, onOpenTask, onOpenRun, onOpenApproval, onOpenQuestion, onQuote, onReuse, draftActionsDisabled, onOpenFile, fileActionsDisabled, onOpenMaterialComment, onRetryTurn, retryDisabled, onQueueCurrentNext, currentNextDisabled, isBookmarked, onToggleBookmark, onForkMessage, forkDisabled, inspectedTurnId, onInspectTurnDetails, conversationLookup, resolveConversationRef, onOpenConversationRef, currentProjectId }: TranscriptCallbacks & { children: ReactNode; instances: AgentInstance[]; workers?: WorkerCard[]; loaders?: TranscriptLoaders }) {
  const storeRef = useRef<DisclosureStore | null>(null);
  if (!storeRef.current) storeRef.current = new DisclosureStore();
  const store = storeRef.current;
  const stableLoaders = useMemo(() => loaders ?? {}, [loaders]);
  const value = useMemo(() => ({ instances, workers, loaders: stableLoaders, disclosures: store.view, toggle: store.toggle, onOpenTask, onOpenRun, onOpenApproval, onOpenQuestion, onQuote, onReuse, draftActionsDisabled, onOpenFile, fileActionsDisabled, onOpenMaterialComment, onRetryTurn, retryDisabled, onQueueCurrentNext, currentNextDisabled, isBookmarked, onToggleBookmark, onForkMessage, forkDisabled, inspectedTurnId, onInspectTurnDetails, conversationLookup, resolveConversationRef, onOpenConversationRef, currentProjectId }), [instances, workers, stableLoaders, store, onOpenTask, onOpenRun, onOpenApproval, onOpenQuestion, onQuote, onReuse, draftActionsDisabled, onOpenFile, fileActionsDisabled, onOpenMaterialComment, onRetryTurn, retryDisabled, onQueueCurrentNext, currentNextDisabled, isBookmarked, onToggleBookmark, onForkMessage, forkDisabled, inspectedTurnId, onInspectTurnDetails, conversationLookup, resolveConversationRef, onOpenConversationRef, currentProjectId]);
  return (
    <DisclosureStoreContext.Provider value={store}>
      <TranscriptContext.Provider value={value}>{children}</TranscriptContext.Provider>
    </DisclosureStoreContext.Provider>
  );
}

/** Subscribes to a single disclosure key via useSyncExternalStore without re-rendering sibling rows. */
export function useDisclosureOpen(id: string, fallback = false): boolean {
  const store = useContext(DisclosureStoreContext);
  const subscribe = useCallback(
    (listener: () => void) => (store ? store.subscribeKey(id, listener) : noopDisclosureSubscribe()),
    [store, id],
  );
  const getSnapshot = useCallback(
    () => (store ? store.get(id) : undefined),
    [store, id],
  );
  const stored = useSyncExternalStore(subscribe, getSnapshot, returnUndefined);
  return stored ?? fallback;
}

/** Subscribes to whether a single disclosure key was explicitly set to `true`. */
export function useDisclosureExplicitOpen(id: string): boolean {
  const store = useContext(DisclosureStoreContext);
  const subscribe = useCallback(
    (listener: () => void) => (store ? store.subscribeKey(id, listener) : noopDisclosureSubscribe()),
    [store, id],
  );
  const getSnapshot = useCallback(
    () => (store ? store.get(id) === true : false),
    [store, id],
  );
  return useSyncExternalStore(subscribe, getSnapshot, () => false);
}

/** Subscribes only to the given disclosure ids and re-renders only when the boolean aggregate flips. */
export function useDisclosureAnyOpen(ids: readonly string[]): boolean {
  const store = useContext(DisclosureStoreContext);
  const idsRef = useRef(ids);
  idsRef.current = ids;
  const signatureKey = ids.join('\0');
  const subscribe = useCallback(
    (listener: () => void) => (store ? store.subscribeKeys(idsRef.current, listener) : noopDisclosureSubscribe()),
    [store, signatureKey],
  );
  const getSnapshot = useCallback(() => {
    if (!store) return false;
    for (const id of idsRef.current) {
      if (store.get(id) === true) return true;
    }
    return false;
  }, [store, signatureKey]);
  return useSyncExternalStore(subscribe, getSnapshot, () => false);
}

/** Subscribes only to the given disclosure ids and returns a compact signature of keys currently `=== true`. */
export function useDisclosureOpenKeySignature(ids: readonly string[]): string {
  const store = useContext(DisclosureStoreContext);
  const idsRef = useRef(ids);
  idsRef.current = ids;
  const signatureKey = ids.join('\0');
  const subscribe = useCallback(
    (listener: () => void) => (store ? store.subscribeKeys(idsRef.current, listener) : noopDisclosureSubscribe()),
    [store, signatureKey],
  );
  const getSnapshot = useCallback(() => {
    if (!store) return '';
    let result = '';
    for (const id of idsRef.current) {
      if (store.get(id) === true) result = result ? `${result}\0${id}` : id;
    }
    return result;
  }, [store, signatureKey]);
  return useSyncExternalStore(subscribe, getSnapshot, () => '');
}

/**
 * Expanded/collapsed state keyed by record id. Inside a Transcript it survives regrouping and polling updates
 * while isolating re-renders strictly to rows subscribed to `id`; standalone components keep local state.
 */
export function useDisclosure(id: string, fallback = false): [boolean, () => void] {
  const store = useContext(DisclosureStoreContext);
  const [local, setLocal] = useState<boolean>();
  const subscribe = useCallback(
    (listener: () => void) => (store ? store.subscribeKey(id, listener) : noopDisclosureSubscribe()),
    [store, id],
  );
  const getSnapshot = useCallback(
    () => (store ? store.get(id) : undefined),
    [store, id],
  );
  const stored = useSyncExternalStore(subscribe, getSnapshot, returnUndefined);
  const toggleLocal = useCallback(() => setLocal(value => !(value ?? fallback)), [fallback]);
  const toggleShared = useCallback(() => store?.toggle(id, fallback), [store, id, fallback]);
  return store ? [stored ?? fallback, toggleShared] : [local ?? fallback, toggleLocal];
}

type SharedClock = {
  now: number;
  timer: number | undefined;
  listeners: Set<() => void>;
  onVisibility: () => void;
};

const sharedClocks = new Map<number, SharedClock>();
const noopClockSubscribe = () => () => undefined;

function subscribeSharedClock(interval: number, listener: () => void) {
  let clock = sharedClocks.get(interval);
  const start = (target: SharedClock) => {
    if (target.timer !== undefined || target.listeners.size === 0 || (typeof document !== 'undefined' && document.visibilityState === 'hidden')) return;
    target.timer = window.setInterval(() => {
      target.now = Date.now();
      for (const sub of target.listeners) sub();
    }, interval);
  };
  const stop = (target: SharedClock) => {
    if (target.timer !== undefined) {
      window.clearInterval(target.timer);
      target.timer = undefined;
    }
  };
  if (!clock) {
    const created: SharedClock = {
      now: Date.now(),
      timer: undefined,
      listeners: new Set(),
      onVisibility: () => {
        if (document.visibilityState === 'hidden') {
          stop(created);
        } else {
          created.now = Date.now();
          for (const sub of created.listeners) sub();
          start(created);
        }
      },
    };
    clock = created;
    sharedClocks.set(interval, created);
  }
  const wasEmpty = clock.listeners.size === 0;
  clock.listeners.add(listener);
  if (wasEmpty) {
    clock.now = Date.now();
    if (typeof document !== 'undefined') document.addEventListener('visibilitychange', clock.onVisibility);
    start(clock);
  }
  return () => {
    clock.listeners.delete(listener);
    if (clock.listeners.size === 0) {
      stop(clock);
      if (typeof document !== 'undefined') document.removeEventListener('visibilitychange', clock.onVisibility);
      if (sharedClocks.get(interval) === clock) sharedClocks.delete(interval);
    }
  };
}

/** Shared visibility-aware wall clock that ticks only while `active` and the document is visible (elapsed "已用 12s" labels). */
export function useNow(active: boolean, interval = 1000) {
  const fallbackNow = useRef<number>(Date.now());
  const subscribe = useCallback(
    (listener: () => void) => (active ? subscribeSharedClock(interval, listener) : noopClockSubscribe()),
    [active, interval],
  );
  const getSnapshot = useCallback(() => {
    if (!active) return fallbackNow.current;
    const clock = sharedClocks.get(interval);
    if (clock) {
      fallbackNow.current = clock.now;
      return clock.now;
    }
    return fallbackNow.current;
  }, [active, interval]);
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

type Lazy<T> = { status: 'idle' | 'loading' | 'done' | 'error'; value?: T; valueKey?: string; error?: string };
/**
 * Fetch-on-demand for details. Once requested, a change of `key` (e.g. a newer activity `rev`) reloads while keeping
 * the previous value available (`isCurrent` identifies whether it belongs to this key);
 * late responses from superseded requests are ignored. Callers must label retained stale data or use a current preview.
 * `error` is the raw failure text for 「详情」; callers show their own one-sentence summary.
 */
export function useLazy<T>(load: (() => Promise<T>) | undefined, key: string, auto = false) {
  const [view, setView] = useState<Lazy<T>>({ status: 'idle' });
  const loader = useRef(load); loader.current = load;
  const latestKey = useRef(key); latestKey.current = key;
  const request = useRef(0); const requested = useRef(auto);
  const start = useCallback(() => {
    const current = loader.current; if (!current) return;
    requested.current = true; const id = ++request.current; const valueKey = latestKey.current;
    setView(previous => ({ status: 'loading', value: previous.value, valueKey: previous.valueKey }));
    current().then(
      value => { if (request.current === id && latestKey.current === valueKey) setView({ status: 'done', value, valueKey }); },
      error => { if (request.current === id && latestKey.current === valueKey) setView(previous => ({ status: 'error', value: previous.value, valueKey: previous.valueKey, error: errorDetail(error) })); },
    );
  }, []);
  useEffect(() => { if (requested.current) start(); }, [key, start]);
  useEffect(() => () => { request.current++; }, []);
  return { ...view, isCurrent: view.valueKey === key, start, available: !!load };
}

import { useEffect, useRef, useState } from 'react';
import { getRuntimeConnection, resolveApiUrl, subscribeRuntimeConnection } from '../runtimeConnection';

export type ServiceEventTopic =
  | 'feed'
  | 'conversation'
  | 'projects'
  | 'automations'
  | 'service'
  | 'agents'
  | 'operation'
  | 'resync'
  | 'closing';

export interface ServiceEventPayloads {
  feed: { project_id: string; conversation_id: string; rev: string };
  conversation: { project_id: string; conversation_id: string; state_version?: number; app_gen?: number; feed_rev?: string };
  projects: { reason: string; project_id?: string; conversation_id?: string };
  automations: { generation: number; unread_count: number };
  service: { version: number; phase: string };
  agents: { generation: number };
  operation: { kind: string; id: string; state: string };
  resync: { reason: string };
  closing: { reason: string };
}

export type ServiceStreamStatus = 'idle' | 'connecting' | 'live' | 'unsupported' | 'reconnecting' | 'auth_blocked';

export const BACKOFF_STEPS_MS = [1_000, 2_000, 4_000, 8_000, 15_000, 30_000] as const;
export const SERVICE_STREAM_SILENCE_MS = 45_000;

const KNOWN_TOPICS: ReadonlySet<string> = new Set<ServiceEventTopic>([
  'feed',
  'conversation',
  'projects',
  'automations',
  'service',
  'agents',
  'operation',
  'resync',
  'closing',
]);

export type RawServiceSseEvent = {
  event: string;
  id: string | null;
  data: string;
};

/** Bounded exponential backoff: 1s -> 2s -> 4s -> 8s -> 15s -> 30s with +/-15% jitter. */
export function serviceStreamBackoffDelay(failures: number, jitterRatio = Math.random()): number {
  const index = Math.min(BACKOFF_STEPS_MS.length - 1, Math.max(0, failures - 1));
  const base = BACKOFF_STEPS_MS[index];
  const clamped = Math.max(0, Math.min(1, Number.isFinite(jitterRatio) ? jitterRatio : 0.5));
  const factor = 0.85 + clamped * 0.3;
  return Math.round(Math.min(BACKOFF_STEPS_MS[BACKOFF_STEPS_MS.length - 1], base * factor));
}

/** Incremental `text/event-stream` decoder handling arbitrary chunk boundaries, CRLF/CR/LF, comments, and UTF-8. */
export function createServiceEventParser(onEvent: (event: RawServiceSseEvent) => void): (chunk: Uint8Array) => void {
  const decoder = new TextDecoder();
  let buffer = '';
  let data: string[] = [];
  let name = '';
  let id: string | null = null;
  let firstChunk = true;

  function processLine(text: string): void {
    if (text === '') {
      if (data.length > 0) {
        onEvent({ event: name || 'message', id, data: data.join('\n') });
      }
      data = [];
      name = '';
      id = null;
      return;
    }
    if (text.startsWith(':')) return;
    const colon = text.indexOf(':');
    const field = colon < 0 ? text : text.slice(0, colon);
    let value = colon < 0 ? '' : text.slice(colon + 1);
    if (value.startsWith(' ')) value = value.slice(1);
    if (field === 'data') {
      data.push(value);
    } else if (field === 'event') {
      name = value;
    } else if (field === 'id' && !value.includes('\0')) {
      id = value;
    }
  }

  return (chunk: Uint8Array) => {
    let decoded = decoder.decode(chunk, { stream: true });
    if (firstChunk) {
      firstChunk = false;
      if (decoded.startsWith('\uFEFF')) decoded = decoded.slice(1);
    }
    buffer += decoded;
    for (;;) {
      const end = /\r\n|\r|\n/.exec(buffer);
      if (!end || (end[0] === '\r' && end.index === buffer.length - 1)) return;
      processLine(buffer.slice(0, end.index));
      buffer = buffer.slice(end.index + end[0].length);
    }
  };
}

function isDocumentHidden(): boolean {
  if (typeof document === 'undefined') return false;
  return document.visibilityState === 'hidden' || document.hidden === true;
}

type ConnectionKeyParts = {
  apiOrigin: string;
  token: string;
  serviceId: string;
  ended: boolean;
};

function readConnectionParts(): ConnectionKeyParts {
  const conn = getRuntimeConnection();
  return {
    apiOrigin: typeof conn?.apiOrigin === 'string' ? conn.apiOrigin : '',
    token: typeof conn?.token === 'string' ? conn.token.trim() : '',
    serviceId: typeof conn?.serviceId === 'string' ? conn.serviceId : '',
    ended: conn?.desktopState?.state === 'ended',
  };
}

function makeConnectionKey(parts: Pick<ConnectionKeyParts, 'apiOrigin' | 'token' | 'serviceId'>): string {
  return JSON.stringify([parts.apiOrigin, parts.serviceId, parts.token]);
}

function makeServiceKey(parts: Pick<ConnectionKeyParts, 'apiOrigin' | 'serviceId'>): string {
  return JSON.stringify([parts.apiOrigin, parts.serviceId]);
}

type TopicListener<T extends ServiceEventTopic = ServiceEventTopic> = (payload: ServiceEventPayloads[T]) => void;

class ServiceEventStreamManager {
  private readonly topicListeners = new Map<ServiceEventTopic, Set<TopicListener>>();
  private readonly statusListeners = new Set<(status: ServiceStreamStatus) => void>();

  private status: ServiceStreamStatus = 'idle';
  private controller: AbortController | null = null;
  private retryTimer: number | undefined;
  private failures = 0;
  private lastEventId: string | null = null;
  private activeConnectionKey: string | null = null;
  private activeServiceKey: string | null = null;
  private unsupportedKey: string | null = null;
  private authBlockedKey: string | null = null;
  private hasConnectedBefore = false;
  private needsResyncOnOpen = false;
  private attached = false;
  private unsubRuntime: (() => void) | null = null;

  private totalTopicListeners(): number {
    let count = 0;
    for (const set of this.topicListeners.values()) count += set.size;
    return count;
  }

  getStatus(): ServiceStreamStatus {
    return this.status;
  }

  subscribeTopic<T extends ServiceEventTopic>(topic: T, listener: TopicListener<T>): () => void {
    let set = this.topicListeners.get(topic);
    if (!set) {
      set = new Set();
      this.topicListeners.set(topic, set);
    }
    set.add(listener as TopicListener);
    this.ensureAttached();
    this.syncConnection(false);

    let active = true;
    return () => {
      if (!active) return;
      active = false;
      const bucket = this.topicListeners.get(topic);
      if (bucket) {
        bucket.delete(listener as TopicListener);
        if (bucket.size === 0) this.topicListeners.delete(topic);
      }
      if (this.totalTopicListeners() === 0) {
        this.disconnectToIdle();
        if (this.statusListeners.size === 0) {
          this.detach();
        }
      }
    };
  }

  subscribeStatus(listener: (status: ServiceStreamStatus) => void): () => void {
    this.statusListeners.add(listener);
    this.ensureAttached();
    let active = true;
    return () => {
      if (!active) return;
      active = false;
      this.statusListeners.delete(listener);
      if (this.statusListeners.size === 0 && this.totalTopicListeners() === 0) {
        this.detach();
      }
    };
  }

  reconnect(): void {
    this.unsupportedKey = null;
    this.authBlockedKey = null;
    this.failures = 0;
    this.stopRetry();
    this.abortCurrent();
    if (this.totalTopicListeners() === 0) {
      this.setStatus('idle');
      return;
    }
    this.needsResyncOnOpen = this.hasConnectedBefore;
    this.syncConnection(true);
  }

  resetForTest(): void {
    this.stopRetry();
    this.abortCurrent();
    this.detach();
    this.topicListeners.clear();
    this.statusListeners.clear();
    this.status = 'idle';
    this.failures = 0;
    this.lastEventId = null;
    this.activeConnectionKey = null;
    this.activeServiceKey = null;
    this.unsupportedKey = null;
    this.authBlockedKey = null;
    this.hasConnectedBefore = false;
    this.needsResyncOnOpen = false;
  }

  private setStatus(next: ServiceStreamStatus): void {
    if (this.status === next) return;
    this.status = next;
    for (const listener of [...this.statusListeners]) {
      try {
        listener(next);
      } catch {
        // Isolate subscriber exceptions so status propagation completes cleanly.
      }
    }
  }

  private emitTopic<T extends ServiceEventTopic>(topic: T, payload: ServiceEventPayloads[T]): void {
    const set = this.topicListeners.get(topic);
    if (!set || set.size === 0) return;
    for (const listener of [...set]) {
      try {
        (listener as TopicListener<T>)(payload);
      } catch {
        // One faulty subscriber must never break the multiplexed stream.
      }
    }
  }

  private ensureAttached(): void {
    if (this.attached) return;
    this.attached = true;
    this.unsubRuntime = subscribeRuntimeConnection(this.handleRuntimeChange);
    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', this.handleVisibility);
    }
  }

  private detach(): void {
    if (!this.attached) return;
    this.attached = false;
    this.unsubRuntime?.();
    this.unsubRuntime = null;
    if (typeof document !== 'undefined') {
      document.removeEventListener('visibilitychange', this.handleVisibility);
    }
  }

  private readonly handleRuntimeChange = (): void => {
    this.syncConnection(true);
  };

  private readonly handleVisibility = (): void => {
    if (isDocumentHidden()) return;
    if (this.totalTopicListeners() === 0) return;
    const parts = readConnectionParts();
    if (!parts.token || parts.ended) return;
    const key = makeConnectionKey(parts);
    if (this.unsupportedKey === key || this.authBlockedKey === key) return;
    if (!this.controller) {
      this.stopRetry();
      this.failures = 0;
      this.connect(parts, key);
    }
  };

  private stopRetry(): void {
    if (this.retryTimer !== undefined) {
      globalThis.clearTimeout(this.retryTimer);
      this.retryTimer = undefined;
    }
  }

  private abortCurrent(): void {
    const current = this.controller;
    this.controller = null;
    current?.abort();
  }

  private disconnectToIdle(): void {
    this.stopRetry();
    this.abortCurrent();
    this.failures = 0;
    this.needsResyncOnOpen = false;
    this.setStatus('idle');
  }

  private syncConnection(fromRotationOrReconnect: boolean): void {
    if (this.totalTopicListeners() === 0) {
      this.disconnectToIdle();
      return;
    }

    const parts = readConnectionParts();
    if (!parts.token || parts.ended) {
      const prevKey = this.activeConnectionKey;
      this.activeConnectionKey = null;
      this.activeServiceKey = null;
      this.lastEventId = null;
      this.hasConnectedBefore = false;
      this.needsResyncOnOpen = false;
      this.disconnectToIdle();
      if (prevKey && !parts.token) {
        this.unsupportedKey = null;
        this.authBlockedKey = null;
      }
      return;
    }

    const nextKey = makeConnectionKey(parts);
    const nextServiceKey = makeServiceKey(parts);
    const rotated = this.activeConnectionKey !== null && this.activeConnectionKey !== nextKey;
    const serviceChanged = this.activeServiceKey !== null && this.activeServiceKey !== nextServiceKey;

    if (rotated) {
      this.stopRetry();
      this.abortCurrent();
      this.failures = 0;
      if (serviceChanged) {
        this.lastEventId = null;
      }
      if (this.unsupportedKey !== nextKey) this.unsupportedKey = null;
      if (this.authBlockedKey !== nextKey) this.authBlockedKey = null;
      this.activeConnectionKey = nextKey;
      this.activeServiceKey = nextServiceKey;
      this.needsResyncOnOpen = false;
      this.emitTopic('resync', { reason: 'reconnected' });
      this.connect(parts, nextKey);
      return;
    }

    this.activeConnectionKey = nextKey;
    this.activeServiceKey = nextServiceKey;

    if (this.unsupportedKey === nextKey) {
      this.setStatus('unsupported');
      return;
    }
    if (this.authBlockedKey === nextKey) {
      this.setStatus('auth_blocked');
      return;
    }
    if (this.controller) return;
    if (this.retryTimer !== undefined && !fromRotationOrReconnect) return;

    this.stopRetry();
    this.connect(parts, nextKey);
  }

  private connect(parts: ConnectionKeyParts, connectionKey: string): void {
    if (this.controller || this.totalTopicListeners() === 0 || !parts.token || parts.ended) return;
    if (this.unsupportedKey === connectionKey) {
      this.setStatus('unsupported');
      return;
    }
    if (this.authBlockedKey === connectionKey) {
      this.setStatus('auth_blocked');
      return;
    }

    this.stopRetry();
    const controller = new AbortController();
    this.controller = controller;
    this.setStatus(this.failures > 0 || this.hasConnectedBefore ? 'reconnecting' : 'connecting');
    void this.runStream(controller, parts, connectionKey);
  }

  private async runStream(
    controller: AbortController,
    parts: ConnectionKeyParts,
    connectionKey: string,
  ): Promise<void> {
    let silenceTimer: number | undefined;
    const armSilence = () => {
      if (silenceTimer !== undefined) globalThis.clearTimeout(silenceTimer);
      silenceTimer = globalThis.setTimeout(() => {
        if (this.controller === controller) controller.abort();
      }, SERVICE_STREAM_SILENCE_MS) as unknown as number;
    };
    const clearSilence = () => {
      if (silenceTimer !== undefined) {
        globalThis.clearTimeout(silenceTimer);
        silenceTimer = undefined;
      }
    };

    let httpStatus: number | undefined;
    let receivedClosing = false;
    let receivedBytes = false;
    let becameLive = false;

    armSilence();
    try {
      const headers: Record<string, string> = {
        Authorization: `Bearer ${parts.token}`,
        Accept: 'text/event-stream',
      };
      if (this.lastEventId) {
        headers['Last-Event-ID'] = this.lastEventId;
      }

      const response = await globalThis.fetch(resolveApiUrl('/api/v1/events', parts.apiOrigin), {
        method: 'GET',
        headers,
        credentials: 'omit',
        cache: 'no-store',
        signal: controller.signal,
      });

      if (this.controller !== controller || controller.signal.aborted) return;

      httpStatus = response.status;
      if (httpStatus === 404 || httpStatus === 405) {
        this.controller = null;
        this.unsupportedKey = connectionKey;
        this.setStatus('unsupported');
        return;
      }
      if (httpStatus === 401 || httpStatus === 403) {
        this.controller = null;
        this.authBlockedKey = connectionKey;
        this.setStatus('auth_blocked');
        return;
      }

      const contentType = response.headers?.get?.('content-type') ?? '';
      if (response.ok && contentType.toLowerCase().includes('text/html')) {
        // SPA HTML fallback when an older backend/proxy does not implement /api/v1/events.
        this.controller = null;
        this.unsupportedKey = connectionKey;
        this.setStatus('unsupported');
        return;
      }

      if (!response.ok || !response.body) {
        throw new Error(`HTTP ${httpStatus}`);
      }

      const reader = response.body.getReader();
      const cancelReader = () => {
        void reader.cancel().catch(() => undefined);
      };
      controller.signal.addEventListener('abort', cancelReader, { once: true });

      const parse = createServiceEventParser(raw => {
        if (this.controller !== controller) return;
        if (raw.id !== null && raw.id.length > 0) {
          this.lastEventId = raw.id;
        }
        if (!KNOWN_TOPICS.has(raw.event)) return;
        let parsed: unknown;
        try {
          parsed = JSON.parse(raw.data);
        } catch {
          return;
        }
        if (!parsed || typeof parsed !== 'object') return;
        const topic = raw.event as ServiceEventTopic;
        if (topic === 'closing') {
          receivedClosing = true;
        }
        this.emitTopic(topic, parsed as ServiceEventPayloads[typeof topic]);
      });

      becameLive = true;
      const shouldEmitResync = this.needsResyncOnOpen;
      this.needsResyncOnOpen = false;
      this.hasConnectedBefore = true;
      this.setStatus('live');
      if (shouldEmitResync) {
        this.emitTopic('resync', { reason: 'reconnected' });
      }

      try {
        while (!receivedClosing && !controller.signal.aborted) {
          const { done, value } = await reader.read();
          if (done || controller.signal.aborted) break;
          armSilence();
          if (value && value.byteLength > 0) {
            if (!receivedBytes) {
              receivedBytes = true;
              this.failures = 0;
            }
            parse(value);
          }
        }
      } finally {
        controller.signal.removeEventListener('abort', cancelReader);
        cancelReader();
      }
    } catch {
      // Transient network error, silence abort, or stream read failure: handled below.
    } finally {
      clearSilence();
    }

    if (this.controller !== controller) return;
    this.controller = null;

    if (this.totalTopicListeners() === 0) {
      this.setStatus('idle');
      return;
    }

    const latestParts = readConnectionParts();
    if (!latestParts.token || latestParts.ended) {
      this.setStatus('idle');
      return;
    }
    const latestKey = makeConnectionKey(latestParts);
    if (latestKey !== connectionKey) {
      this.syncConnection(true);
      return;
    }

    if (becameLive || this.hasConnectedBefore) {
      this.needsResyncOnOpen = true;
    }

    this.failures += 1;
    this.setStatus('reconnecting');

    const delayMs =
      receivedClosing || httpStatus === 409 || httpStatus === 429
        ? serviceStreamBackoffDelay(BACKOFF_STEPS_MS.length)
        : serviceStreamBackoffDelay(this.failures);

    this.retryTimer = globalThis.setTimeout(() => {
      this.retryTimer = undefined;
      this.syncConnection(false);
    }, delayMs) as unknown as number;
  }
}

const manager = new ServiceEventStreamManager();

export function subscribeServiceEvent<T extends ServiceEventTopic>(
  topic: T,
  listener: (payload: ServiceEventPayloads[T]) => void,
): () => void {
  return manager.subscribeTopic(topic, listener);
}

export function subscribeServiceStreamStatus(
  listener: (status: ServiceStreamStatus) => void,
): () => void {
  return manager.subscribeStatus(listener);
}

export function getServiceStreamStatus(): ServiceStreamStatus {
  return manager.getStatus();
}

export function reconnectServiceEventStream(): void {
  manager.reconnect();
}

/** Test-only helper to clear singleton state between Vitest cases. */
export function resetServiceEventStreamForTest(): void {
  manager.resetForTest();
}

/** Reactive React hook observing the unified service event stream status. */
export function useServiceStreamStatus(): ServiceStreamStatus {
  const [status, setStatus] = useState<ServiceStreamStatus>(() => getServiceStreamStatus());
  useEffect(() => {
    setStatus(getServiceStreamStatus());
    return subscribeServiceStreamStatus(setStatus);
  }, []);
  return status;
}

export interface PushDrivenRefreshOptions {
  /** Whether automatic refreshing is active (e.g. connected && visible && labActive). */
  enabled: boolean;
  /** Optional key (e.g. memoized callback or scope string) whose change restarts the lifecycle and re-runs `immediate`. */
  scopeKey?: unknown;
  /** Callback invoked to perform a refresh. */
  onRefresh: () => void | Promise<void>;
  /** Service event topics that should trigger a debounced refresh. `resync` is always included automatically. */
  topics: readonly ServiceEventTopic[];
  /** Optional filter predicate for incoming push events. */
  match?: <T extends ServiceEventTopic>(topic: T, payload: ServiceEventPayloads[T]) => boolean;
  /** Debounce delay for push-triggered refreshes (default: 400ms). */
  debounceMs?: number;
  /** Safety-net polling interval while SSE stream is `live` (default: 45_000ms; null disables safety polling when live). */
  liveFallbackMs?: number | null;
  /** Fallback polling interval while SSE stream is NOT `live` (null disables fallback polling). */
  fallbackMs: number | null;
  /** Optional dynamic fallback interval getter (used when cadence depends on active/settled/error state). */
  getFallbackMs?: () => number | null;
  /** Trigger an immediate refresh when enabled (default: true). */
  immediate?: boolean;
  /** Refresh on window focus when visible (default: true). */
  refreshOnFocus?: boolean;
  /** Refresh on document visibilitychange to visible (default: true). */
  refreshOnVisible?: boolean;
  /** Optional gate checked before automatic timer/push/focus/visible refreshes. */
  shouldAutoRefresh?: () => boolean;
}

/**
 * Shared push-first + slow-safety-fallback refresh hook.
 * - Subscribes to the unified `/api/v1/events` SSE stream on the requested topics + `resync`.
 * - While SSE is `live`, refreshes reactively (debounced) and relaxes any safety timer to `liveFallbackMs` (45s default).
 * - While SSE is disconnected/unsupported/idle (including unit tests without `/api/v1/events`), runs `fallbackMs`.
 * - Automatically pauses all timers while `document.hidden` / `visibilityState === 'hidden'` and resumes on return.
 */
export function usePushDrivenRefresh({
  enabled,
  scopeKey,
  onRefresh,
  topics,
  match,
  debounceMs = 400,
  liveFallbackMs = 45_000,
  fallbackMs,
  getFallbackMs,
  immediate = true,
  refreshOnFocus = true,
  refreshOnVisible = true,
  shouldAutoRefresh,
}: PushDrivenRefreshOptions): void {
  const onRefreshRef = useRef(onRefresh);
  onRefreshRef.current = onRefresh;
  const matchRef = useRef(match);
  matchRef.current = match;
  const shouldAutoRefreshRef = useRef(shouldAutoRefresh);
  shouldAutoRefreshRef.current = shouldAutoRefresh;
  const getFallbackMsRef = useRef(getFallbackMs);
  getFallbackMsRef.current = getFallbackMs;

  const topicsKey = topics.join('\0');

  useEffect(() => {
    if (!enabled) return;
    let alive = true;
    let intervalId: number | undefined;
    let timeoutId: number | undefined;
    let debounceId: number | undefined;
    let dirtyWhileHidden = false;
    let streamLive = getServiceStreamStatus() === 'live';

    const clearPollingTimer = () => {
      if (intervalId !== undefined) {
        window.clearInterval(intervalId);
        intervalId = undefined;
      }
      if (timeoutId !== undefined) {
        window.clearTimeout(timeoutId);
        timeoutId = undefined;
      }
    };

    const clearDebounce = () => {
      if (debounceId !== undefined) {
        window.clearTimeout(debounceId);
        debounceId = undefined;
      }
    };

    const canAuto = (): boolean => {
      if (!alive || isDocumentHidden()) return false;
      return shouldAutoRefreshRef.current ? shouldAutoRefreshRef.current() : true;
    };

    const invokeRefresh = () => {
      if (!alive || isDocumentHidden()) return;
      if (shouldAutoRefreshRef.current && !shouldAutoRefreshRef.current()) return;
      void onRefreshRef.current();
    };

    const resolveDelay = (): number | null => {
      if (getFallbackMsRef.current) {
        const dynamic = getFallbackMsRef.current();
        if (dynamic === null) return null;
        return streamLive ? (liveFallbackMs === null ? null : Math.max(dynamic, liveFallbackMs)) : dynamic;
      }
      return streamLive ? liveFallbackMs : fallbackMs;
    };

    const armPollingTimer = () => {
      clearPollingTimer();
      if (!alive || isDocumentHidden()) return;
      const delay = resolveDelay();
      if (delay === null || delay <= 0) return;

      if (getFallbackMsRef.current) {
        timeoutId = window.setTimeout(() => {
          timeoutId = undefined;
          if (!alive) return;
          if (canAuto()) void onRefreshRef.current();
          armPollingTimer();
        }, delay);
      } else {
        intervalId = window.setInterval(() => {
          if (canAuto()) void onRefreshRef.current();
        }, delay);
      }
    };

    const scheduleDebouncedRefresh = () => {
      if (!alive) return;
      if (isDocumentHidden()) {
        dirtyWhileHidden = true;
        return;
      }
      if (shouldAutoRefreshRef.current && !shouldAutoRefreshRef.current()) return;
      clearDebounce();
      if (debounceMs <= 0) {
        invokeRefresh();
        return;
      }
      debounceId = window.setTimeout(() => {
        debounceId = undefined;
        invokeRefresh();
      }, debounceMs);
    };

    const topicList = new Set<ServiceEventTopic>(topicsKey ? (topicsKey.split('\0') as ServiceEventTopic[]) : []);
    topicList.add('resync');

    const unsubs: Array<() => void> = [];
    for (const topic of topicList) {
      unsubs.push(
        subscribeServiceEvent(topic, payload => {
          if (!alive) return;
          if (matchRef.current && !matchRef.current(topic, payload)) return;
          scheduleDebouncedRefresh();
        }),
      );
    }

    unsubs.push(
      subscribeServiceStreamStatus(nextStatus => {
        if (!alive) return;
        const nextLive = nextStatus === 'live';
        if (nextLive !== streamLive) {
          streamLive = nextLive;
          armPollingTimer();
        }
      }),
    );

    const onVisibilityChange = () => {
      if (!alive) return;
      if (isDocumentHidden()) {
        clearPollingTimer();
        clearDebounce();
        return;
      }
      const hadDirty = dirtyWhileHidden;
      dirtyWhileHidden = false;
      armPollingTimer();
      if (refreshOnVisible || hadDirty) {
        invokeRefresh();
      }
    };

    const onFocus = () => {
      if (!alive || !refreshOnFocus || isDocumentHidden()) return;
      invokeRefresh();
    };

    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', onVisibilityChange);
    }
    if (typeof window !== 'undefined' && refreshOnFocus) {
      window.addEventListener('focus', onFocus);
    }

    if (immediate) {
      if (isDocumentHidden()) {
        dirtyWhileHidden = true;
      } else {
        void onRefreshRef.current();
      }
    }
    armPollingTimer();

    return () => {
      alive = false;
      clearPollingTimer();
      clearDebounce();
      for (const unsub of unsubs) unsub();
      if (typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', onVisibilityChange);
      }
      if (typeof window !== 'undefined' && refreshOnFocus) {
        window.removeEventListener('focus', onFocus);
      }
    };
  }, [enabled, scopeKey, topicsKey, debounceMs, liveFallbackMs, fallbackMs, immediate, refreshOnFocus, refreshOnVisible]);
}

/**
 * Guarded UI clock hook: ticks at `intervalMs` ONLY while `enabled` AND the document is visible.
 * Immediately pauses when `document.hidden` becomes true, and ticks once + re-arms when visible again.
 */
export function useVisibilityClock(enabled: boolean, intervalMs: number): number {
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    if (!enabled) return;
    let timer: number | undefined;

    const clear = () => {
      if (timer !== undefined) {
        window.clearInterval(timer);
        timer = undefined;
      }
    };

    const start = () => {
      clear();
      if (isDocumentHidden()) return;
      setNow(Date.now());
      timer = window.setInterval(() => {
        if (!isDocumentHidden()) setNow(Date.now());
      }, intervalMs);
    };

    const onVisibilityChange = () => {
      if (isDocumentHidden()) {
        clear();
      } else {
        start();
      }
    };

    start();
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      clear();
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [enabled, intervalMs]);

  return now;
}

/** Bounded-concurrency async map to prevent N+1 HTTP request bursts. */
export async function mapWithConcurrency<T, R>(
  items: readonly T[],
  concurrency: number,
  worker: (item: T, index: number) => Promise<R>,
): Promise<R[]> {
  if (items.length === 0) return [];
  const limit = Math.max(1, Math.min(items.length, Math.floor(concurrency)));
  const results = new Array<R>(items.length);
  let cursor = 0;

  async function runWorker(): Promise<void> {
    while (cursor < items.length) {
      const index = cursor;
      cursor += 1;
      results[index] = await worker(items[index], index);
    }
  }

  await Promise.all(Array.from({ length: limit }, () => runWorker()));
  return results;
}

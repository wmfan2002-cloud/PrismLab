import { useCallback, useEffect, useRef, useState } from 'react';
import { ApiError, asApiError } from '../../api';
import { applyFeed, applyHistory, compactFeedState, compareDecimal, emptyFeed, feedIsActive, type FeedState } from './feedStore';
import type { FeedSource } from './feedApi';
import { subscribeFeedStream } from './feedStream';
import type { ActivityDetail, ActivityDetailText, FeedScope } from './types';

export const ACTIVE_INTERVAL_MS = 700;
export const IDLE_INTERVAL_MS = 3000;
/** While the push stream delivers, polling only guards against a silently missed notification. */
export const STREAM_SAFETY_INTERVAL_MS = 30000;
export const MAX_BACKOFF_MS = 30000;
/** Max `more` pages merged into `store.current` before committing one React state update and yielding a frame. */
export const DRAIN_BATCH_PAGES = 8;
/** One animation frame yield between catch-up drain batches so WebView2 can paint and handle input. */
export const DRAIN_YIELD_MS = 16;
/** Failure n (1-based) waits 3s, 6s, 12s, 24s, then 30s; shown records are never cleared. */
export function backoffDelay(failures: number) { return Math.min(MAX_BACKOFF_MS, IDLE_INTERVAL_MS * 2 ** Math.max(0, failures - 1)); }
export function scopeKey(scope: FeedScope) { return scope === 'main' ? 'main' : `run\n${scope.task}\n${scope.run}`; }

export type FeedStreamStatus = 'live' | 'disconnected';

export type ProjectFeed = {
  feed: FeedState; loaded: boolean; error: ApiError | null; visibleError: ApiError | null; failures: number;
  /** Whether the shared SSE push stream is currently delivering frames for this project. */
  streamStatus: FeedStreamStatus;
  /** True while a manual refresh/retry is in flight. */
  refreshing: boolean;
  /** Alias for an active manual retry so callers can render explicit retry spinners. */
  retrying: boolean;
  /** Fetch now (coalesced with any request in flight). */
  refresh: () => void;
  /** Force an immediate fresh request, bypassing any stuck/in-flight request. */
  retry: () => void;
  /** Prepend the previous window (`before=feed.history`); a no-op without a cursor or while one is loading. */
  loadEarlier: () => void;
  loadingEarlier: boolean;
  /** Failure of the last history request (also reported through `onFailure`); cleared by the next attempt. */
  earlierError: ApiError | null;
  loadActivity: (activityId: string) => Promise<ActivityDetail>;
  loadDetail: (activityId: string, detailId: string) => Promise<ActivityDetailText>;
};
type View = {
  id: string; feed: FeedState; loaded: boolean; error: ApiError | null; failures: number;
  refreshing: boolean; retrying: boolean; loadingEarlier: boolean; earlierError: ApiError | null;
};
function blank(id: string): View {
  return { id, feed: emptyFeed, loaded: false, error: null, failures: 0, refreshing: false, retrying: false, loadingEarlier: false, earlierError: null };
}

/**
 * API.md §7 incremental polling: one request at a time; 700ms while any turn is writing/accepted/running, else 3s;
 * paused while the document is hidden and fetched immediately when it becomes visible; `more` pages are fetched
 * right away with `since=rev`; failures back off without discarding what is already displayed.
 *
 * Merged records belong to the Project + scope: a replaced `source` (token renewal) or a pause (`enabled=false`)
 * keeps them and continues from the same `since` cursor; responses of a replaced source are discarded. History
 * (`before`) pages never move the `since` cursor.
 *
 * API.md §9 push: when the source offers `feedStream`, an invalidation newer than the cursor triggers the same read
 * at once. While the stream delivers, the timer only polls every 30s as a safety net; when it drops (error, refusal,
 * Lab exiting) the feed reads immediately and returns to the cadence above. Stream failures are never reported as
 * feed failures: the reads report connectivity.
 */
export function useProjectFeed({ source, projectId, scope, enabled = true, limit, onFailure, onSuccess, onInvalidate }: {
  source: FeedSource; projectId: string; scope: FeedScope; enabled?: boolean; limit?: number;
  onFailure?: (error: ApiError) => void; onSuccess?: () => void; onInvalidate?: (rev: string) => void;
}): ProjectFeed {
  const id = JSON.stringify([projectId, source.conversationId ?? 'default', scopeKey(scope)]);
  const [view, setView] = useState<View>(() => blank(id));
  const [streamStatus, setStreamStatus] = useState<FeedStreamStatus>('disconnected');
  const store = useRef({ id, feed: emptyFeed });
  const callbacks = useRef({ onFailure, onSuccess, onInvalidate }); callbacks.current = { onFailure, onSuccess, onInvalidate };
  const scopeRef = useRef(scope); scopeRef.current = scope;
  const refreshRef = useRef<() => void>(() => undefined);
  const retryRef = useRef<() => void>(() => undefined);
  const earlierRef = useRef<() => void>(() => undefined);

  useEffect(() => {
    if (store.current.id !== id) store.current = { id, feed: emptyFeed };
    // A history or manual refresh request of the previous run of this effect is discarded below; its spinner must not outlive it.
    setView(current => current.id !== id
      ? blank(id)
      : (current.loadingEarlier || current.refreshing || current.retrying)
        ? { ...current, loadingEarlier: false, refreshing: false, retrying: false }
        : current);
    setStreamStatus('disconnected');
    if (!enabled) return;
    const query = scopeRef.current; const extra = limit === undefined ? {} : { limit };
    let alive = true; let failures = 0; let authBlocked = false; let streamLive = false; let generation = 0;
    let streamFrame: number | undefined;
    let timer: number | undefined; let drainTimer: number | undefined;
    let inFlight = false; let again = false; let earlierInFlight = false;
    function stopTimer() {
      window.clearTimeout(timer); timer = undefined;
      window.clearTimeout(drainTimer); drainTimer = undefined;
    }
    function cadence(feed: FeedState) { return streamLive ? STREAM_SAFETY_INTERVAL_MS : feedIsActive(feed) ? ACTIVE_INTERVAL_MS : IDLE_INTERVAL_MS; }
    function tick() { timer = undefined; if (!authBlocked && document.visibilityState !== 'hidden') void read(); }
    function commit(feed: FeedState, patch: Partial<Omit<View, 'id' | 'feed'>>) {
      store.current = { id, feed };
      setView(current => {
        const base = current.id === id ? current : blank(id);
        const next: View = { ...base, ...patch, feed };
        if (
          current.id === id
          && current.feed === next.feed
          && current.loaded === next.loaded
          && current.error === next.error
          && current.failures === next.failures
          && current.refreshing === next.refreshing
          && current.retrying === next.retrying
          && current.loadingEarlier === next.loadingEarlier
          && current.earlierError === next.earlierError
        ) {
          return current;
        }
        return next;
      });
    }
    async function read(options?: { manual?: boolean; gen?: number }): Promise<void> {
      if (!alive) return;
      const manual = Boolean(options?.manual);
      const reqGen = options?.gen ?? generation;
      if (!manual && authBlocked) { stopTimer(); return; }
      if (!manual && inFlight) { again = true; return; }
      if (manual) authBlocked = false;
      inFlight = true; stopTimer();
      if (manual) {
        setView(current => ({ ...(current.id === id ? current : blank(id)), refreshing: true, retrying: true }));
      }
      let delay = IDLE_INTERVAL_MS; let more = false; let failed = false;
      let pagesFetched = 0; let batchUpdated = false; let needsCompaction = false;
      try {
        while (pagesFetched < DRAIN_BATCH_PAGES) {
          const cursor = store.current.feed.rev;
          const response = await source.feed(projectId, { scope: query, since: cursor, ...extra });
          if (!alive || reqGen !== generation) return;
          // The request without `since` is the latest window, which also carries the history cursor.
          // Defer settled-activity compaction until the batch finishes so multi-page catch-up sorts once per batch.
          const prevFeed = store.current.feed;
          const merged = applyFeed(prevFeed, response, { window: cursor === null, deferCompaction: true });
          if (merged.activities !== prevFeed.activities || merged.turns !== prevFeed.turns) {
            needsCompaction = true;
          }
          store.current = { id, feed: merged };
          batchUpdated = true;
          pagesFetched += 1;
          failures = 0;
          authBlocked = false;
          // A `more` page that does not advance `rev` would loop forever; fall back to the normal cadence instead.
          more = response.more && merged.rev !== cursor;
          if (!more || document.visibilityState === 'hidden') break;
        }
        if (needsCompaction) {
          store.current = { id, feed: compactFeedState(store.current.feed) };
        }
        commit(store.current.feed, { loaded: true, error: null, failures: 0, refreshing: false, retrying: false });
        callbacks.current.onSuccess?.();
        delay = cadence(store.current.feed);
      } catch (failure) {
        if (!alive || reqGen !== generation) return;
        failed = true;
        more = false;
        if (needsCompaction) {
          store.current = { id, feed: compactFeedState(store.current.feed) };
        }
        const error = asApiError(failure);
        if (error.status === 401) authBlocked = true;
        failures++;
        const count = failures;
        if (batchUpdated) {
          commit(store.current.feed, { loaded: true, error, failures: count, refreshing: false, retrying: false });
        } else {
          setView(current => ({ ...(current.id === id ? current : blank(id)), error, failures: count, refreshing: false, retrying: false }));
        }
        callbacks.current.onFailure?.(error);
        delay = backoffDelay(failures);
      } finally {
        if (reqGen === generation) inFlight = false;
      }
      if (!alive || reqGen !== generation || document.visibilityState === 'hidden') { again = false; return; }
      if (authBlocked) { again = false; return; }
      if (more && !failed) {
        again = false;
        drainTimer = window.setTimeout(() => {
          drainTimer = undefined;
          if (alive && reqGen === generation && !authBlocked && document.visibilityState !== 'hidden') {
            void read({ gen: reqGen });
          }
        }, DRAIN_YIELD_MS);
        return;
      }
      if (again && !failed && failures === 0) { again = false; return read({ gen: reqGen }); }
      if (failed || failures > 0) again = false;
      timer = window.setTimeout(tick, delay);
    }
    function invalidateAndRefresh() {
      if (!alive) return;
      generation += 1;
      failures = 0;
      authBlocked = false;
      stopTimer();
      inFlight = false;
      again = false;
      void read({ manual: true, gen: generation });
    }
    async function earlier() {
      const cursor = store.current.feed.history;
      if (!alive || earlierInFlight || cursor === null) return;
      earlierInFlight = true;
      setView(current => current.id === id ? { ...current, loadingEarlier: true, earlierError: null } : current);
      try {
        const response = await source.feed(projectId, { scope: query, before: cursor, ...extra });
        if (!alive) return;
        if (response.history_before != null && compareDecimal(response.history_before, cursor) >= 0) {
          throw new ApiError('history_cursor_stalled', '历史读取未推进，请重试。', 409);
        }
        commit(applyHistory(store.current.feed, response), { loadingEarlier: false });
      } catch (failure) {
        if (!alive) return;
        const error = asApiError(failure);
        setView(current => current.id === id ? { ...current, loadingEarlier: false, earlierError: error } : current);
        callbacks.current.onFailure?.(error);
      } finally { earlierInFlight = false; }
    }
    function visibility() {
      if (document.visibilityState === 'hidden') {
        stopTimer();
        if (streamFrame !== undefined) window.cancelAnimationFrame(streamFrame);
        streamFrame = undefined;
      }
      else if (!authBlocked) void read();
    }
    refreshRef.current = () => { void read(); };
    retryRef.current = () => { invalidateAndRefresh(); };
    earlierRef.current = () => { void earlier(); };
    document.addEventListener('visibilitychange', visibility);
    const unsubscribe = subscribeFeedStream(source, projectId, {
      invalidate(rev) {
        const cursor = store.current.feed.rev;
        if (document.visibilityState === 'hidden' || streamFrame !== undefined || cursor !== null && compareDecimal(rev, cursor) <= 0) return;
        // Several agents may invalidate the same feed in one frame. Read their
        // newest server state once; the response cursor still drains every page.
        streamFrame = window.requestAnimationFrame(() => {
          streamFrame = undefined;
          if (alive && !authBlocked && document.visibilityState !== 'hidden') {
            if (failures === 0) void read();
            callbacks.current.onInvalidate?.(rev);
          }
        });
      },
      live(value) {
        const lost = streamLive && !value; streamLive = value;
        setStreamStatus(value ? 'live' : 'disconnected');
        // Changes may have landed while the stream was dropping: read now, then poll at the normal cadence. A
        // pending failure backoff keeps its own timer.
        if (lost && failures === 0 && !authBlocked && document.visibilityState !== 'hidden') void read();
      },
    });
    if (document.visibilityState !== 'hidden') void read();
    return () => {
      alive = false; stopTimer(); refreshRef.current = () => undefined; retryRef.current = () => undefined; earlierRef.current = () => undefined;
      if (streamFrame !== undefined) window.cancelAnimationFrame(streamFrame);
      document.removeEventListener('visibilitychange', visibility); unsubscribe();
    };
  }, [source, projectId, id, enabled, limit]);

  const refresh = useCallback(() => refreshRef.current(), []);
  const retry = useCallback(() => retryRef.current(), []);
  const loadEarlier = useCallback(() => earlierRef.current(), []);
  const loadActivity = useCallback((activityId: string) => source.activity(projectId, activityId), [source, projectId]);
  const loadDetail = useCallback((activityId: string, detailId: string) => source.activityDetail(projectId, activityId, detailId), [source, projectId]);
  const current = view.id === id ? view : blank(id);
  const feedEmpty = !current.loaded && Object.keys(current.feed.messages).length === 0 && Object.keys(current.feed.turns).length === 0;
  // Suppress a transient 1st failure when auto-retry is already scheduled in 3s and shown records are intact.
  // 401 pauses background polling until explicit recovery, so it must surface immediately.
  const visibleError = current.error && (current.failures >= 2 || current.error.status === 401 || feedEmpty) ? current.error : null;
  return {
    feed: current.feed,
    loaded: current.loaded,
    error: current.error,
    visibleError,
    failures: current.failures,
    streamStatus: enabled ? streamStatus : 'disconnected',
    refreshing: current.refreshing,
    retrying: current.retrying,
    loadingEarlier: current.loadingEarlier,
    earlierError: current.earlierError,
    refresh,
    retry,
    loadEarlier,
    loadActivity,
    loadDetail,
  };
}

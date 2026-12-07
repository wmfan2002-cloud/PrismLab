import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { resetServiceEventStreamForTest } from '../events/serviceEventStream';
import { setRuntimeConnection } from '../runtimeConnection';
import {
  IDLE_OVERVIEW_INTERVAL_MS,
  isTeamOverviewIdle,
  LIVE_SAFETY_INTERVAL_MS,
  MAX_BACKOFF_MS,
  PUSH_DEBOUNCE_MS,
  subscribeTeamOverview,
  teamOverviewBackoffDelay,
  type TeamOverviewSubscription,
} from './teamOverviewStore';
import type { TeamDetail, TeamOverview, TeamOverviewItem } from './types';

function makeDetail(extra: Partial<TeamDetail> = {}): TeamDetail {
  return {
    coordinator: null,
    collaborators: [],
    execution_active: false,
    total_tasks: 0,
    task_counts: {
      awaiting_authorization: 0,
      pending_execution: 0,
      running: 0,
      awaiting_review: 0,
      completed: 0,
      needs_attention: 0,
      paused: 0,
      cancelled: 0,
    },
    attention: { questions: 0, approvals: 0, recoveries: 0 },
    work: [],
    work_total: 0,
    ...extra,
  };
}

function makeItem(extra: Partial<TeamOverviewItem> = {}): TeamOverviewItem {
  return {
    project_id: 'p',
    conversation_id: 'default',
    name: '主对话',
    workspace: 'D:/study',
    open: true,
    status: 'idle',
    detail: makeDetail(),
    ...extra,
  };
}

function makeOverview(items: TeamOverviewItem[] = [makeItem()]): TeamOverview {
  return { project_id: 'p', items };
}

describe('teamOverviewStore polling cadence and backoff', () => {
  const activeSubs: TeamOverviewSubscription[] = [];
  let visibility: DocumentVisibilityState = 'visible';

  beforeEach(() => {
    vi.useFakeTimers();
    visibility = 'visible';
    vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => visibility);
  });

  afterEach(() => {
    while (activeSubs.length > 0) {
      activeSubs.pop()?.unsubscribe();
    }
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  it('computes bounded exponential backoff capped at 60s and classifies idle vs active overviews', () => {
    expect([1, 2, 3, 4, 5].map(n => teamOverviewBackoffDelay(8_000, n))).toEqual([8_000, 16_000, 32_000, MAX_BACKOFF_MS, MAX_BACKOFF_MS]);
    expect([1, 2, 3, 4, 5].map(n => teamOverviewBackoffDelay(5_000, n))).toEqual([5_000, 10_000, 20_000, 40_000, MAX_BACKOFF_MS]);

    expect(isTeamOverviewIdle(null)).toBe(false);
    expect(isTeamOverviewIdle(makeOverview([makeItem(), makeItem({ conversation_id: 'closed', open: false, status: 'closed', detail: null })]))).toBe(true);
    expect(isTeamOverviewIdle(makeOverview([makeItem({ status: 'running' })]))).toBe(false);
    expect(isTeamOverviewIdle(makeOverview([makeItem({ detail: makeDetail({ execution_active: true }) })]))).toBe(false);
    expect(isTeamOverviewIdle(makeOverview([makeItem({ detail: makeDetail({ attention: { questions: 1, approvals: 0, recoveries: 0 } }) })]))).toBe(false);
    expect(isTeamOverviewIdle(makeOverview([makeItem({ detail: makeDetail({ attention: { questions: 0, approvals: 1, recoveries: 0 } }) })]))).toBe(false);
    expect(isTeamOverviewIdle(makeOverview([makeItem({ detail: makeDetail({ attention: { questions: 0, approvals: 0, recoveries: 1 } }) })]))).toBe(false);
  });

  it('relaxes idle polling from 8s to 20s for background notices while preserving 5s Monitor fast-mode', async () => {
    const api = new ApiClient('key');
    const idleOverview = makeOverview();
    const activeOverview = makeOverview([makeItem({ detail: makeDetail({ execution_active: true }) })]);
    const spy = vi.spyOn(api, 'teamOverview')
      .mockResolvedValueOnce(idleOverview)
      .mockResolvedValueOnce(activeOverview)
      .mockResolvedValue(idleOverview);

    const noticeSub = subscribeTeamOverview(api, 'p', { intervalMs: 8_000, background: false });
    activeSubs.push(noticeSub);

    await vi.advanceTimersByTimeAsync(0);
    expect(spy).toHaveBeenCalledTimes(1);

    // All conversations idle + intervalMs >= 8000 => relaxed to 20_000ms.
    await vi.advanceTimersByTimeAsync(IDLE_OVERVIEW_INTERVAL_MS - 1);
    expect(spy).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(spy).toHaveBeenCalledTimes(2);

    // Active execution returned => returns to 8_000ms cadence.
    await vi.advanceTimersByTimeAsync(7_999);
    expect(spy).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1);
    expect(spy).toHaveBeenCalledTimes(3);

    // Monitor subscriber joins with fast-mode intervalMs=5000 (< 8000) => stays at 5_000ms even when idle.
    const monitorSub = subscribeTeamOverview(api, 'p', { intervalMs: 5_000, background: false });
    activeSubs.push(monitorSub);
    await vi.advanceTimersByTimeAsync(4_999);
    expect(spy).toHaveBeenCalledTimes(3);
    await vi.advanceTimersByTimeAsync(1);
    expect(spy).toHaveBeenCalledTimes(4);
  });

  it('backs off exponentially on transient errors up to 60s and resets on recovery', async () => {
    const api = new ApiClient('key');
    const serverError = new ApiError('server_error', '服务暂时不可用', 503);
    const onError = vi.fn();
    const onData = vi.fn();
    const spy = vi.spyOn(api, 'teamOverview')
      .mockRejectedValueOnce(serverError)
      .mockRejectedValueOnce(serverError)
      .mockRejectedValueOnce(serverError)
      .mockRejectedValueOnce(serverError)
      .mockResolvedValue(makeOverview());

    const sub = subscribeTeamOverview(api, 'p', { intervalMs: 8_000, background: false, onError, onData });
    activeSubs.push(sub);

    await vi.advanceTimersByTimeAsync(0);
    expect(spy).toHaveBeenCalledTimes(1);
    expect(onError).toHaveBeenCalledTimes(1);

    // Failure 1 -> 8s
    await vi.advanceTimersByTimeAsync(7_999);
    expect(spy).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(spy).toHaveBeenCalledTimes(2);

    // Failure 2 -> 16s
    await vi.advanceTimersByTimeAsync(15_999);
    expect(spy).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1);
    expect(spy).toHaveBeenCalledTimes(3);

    // Failure 3 -> 32s
    await vi.advanceTimersByTimeAsync(31_999);
    expect(spy).toHaveBeenCalledTimes(3);
    await vi.advanceTimersByTimeAsync(1);
    expect(spy).toHaveBeenCalledTimes(4);

    // Failure 4 -> capped at 60s; 5th call succeeds and resets backoff to healthy idle cadence (20s).
    await vi.advanceTimersByTimeAsync(59_999);
    expect(spy).toHaveBeenCalledTimes(4);
    await vi.advanceTimersByTimeAsync(1);
    expect(spy).toHaveBeenCalledTimes(5);
    expect(onData).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(IDLE_OVERVIEW_INTERVAL_MS - 1);
    expect(spy).toHaveBeenCalledTimes(5);
    await vi.advanceTimersByTimeAsync(1);
    expect(spy).toHaveBeenCalledTimes(6);
  });

  it('pauses automatic polling and focus refreshes on 401 until explicit refresh()', async () => {
    const api = new ApiClient('key');
    const authError = new ApiError('authentication_required', '连接密钥已失效', 401);
    const onError = vi.fn();
    const onData = vi.fn();
    const spy = vi.spyOn(api, 'teamOverview')
      .mockRejectedValueOnce(authError)
      .mockResolvedValue(makeOverview());

    const sub = subscribeTeamOverview(api, 'p', { intervalMs: 8_000, background: false, onError, onData });
    activeSubs.push(sub);

    await vi.advanceTimersByTimeAsync(0);
    expect(spy).toHaveBeenCalledTimes(1);
    expect(onError).toHaveBeenCalledWith(authError);

    // Automatic timers and window focus must not spam 401s while auth-blocked.
    await vi.advanceTimersByTimeAsync(120_000);
    window.dispatchEvent(new Event('focus'));
    await vi.advanceTimersByTimeAsync(0);
    expect(spy).toHaveBeenCalledTimes(1);

    // Explicit refresh clears the 401 pause and resumes normal polling.
    await sub.refresh();
    expect(spy).toHaveBeenCalledTimes(2);
    expect(onData).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(IDLE_OVERVIEW_INTERVAL_MS);
    expect(spy).toHaveBeenCalledTimes(3);
  });

  it('stretches safety poll to 60s when serviceEventStream is live and refreshes reactively on push events', async () => {
    const originalFetch = globalThis.fetch;
    const encoder = new TextEncoder();
    let sseCtrl!: ReadableStreamDefaultController<Uint8Array>;
    const sseBody = new ReadableStream<Uint8Array>({ start(c) { sseCtrl = c; } });
    globalThis.fetch = vi.fn().mockResolvedValue(
      new Response(sseBody, { status: 200, headers: { 'Content-Type': 'text/event-stream' } }),
    ) as unknown as typeof fetch;

    try {
      setRuntimeConnection({ mode: 'browser', apiOrigin: '', token: 'live-key', serviceId: null });
      const api = new ApiClient('live-key');
      const spy = vi.spyOn(api, 'teamOverview').mockResolvedValue(
        makeOverview([makeItem({ detail: makeDetail({ execution_active: true }) })]),
      );

      const sub = subscribeTeamOverview(api, 'p', { intervalMs: 5_000, background: false });
      activeSubs.push(sub);

      await vi.advanceTimersByTimeAsync(0);
      expect(spy).toHaveBeenCalledTimes(1);

      // Even with a 5s subscriber and active execution, live SSE stretches safety poll to 60s.
      await vi.advanceTimersByTimeAsync(25_000);
      expect(spy).toHaveBeenCalledTimes(1);

      // Unrelated project event is ignored; matching conversation event triggers 300ms debounced refresh.
      sseCtrl.enqueue(encoder.encode('event: conversation\ndata: {"project_id":"other","conversation_id":"default"}\n\n'));
      sseCtrl.enqueue(encoder.encode('event: conversation\ndata: {"project_id":"p","conversation_id":"default"}\n\n'));
      sseCtrl.enqueue(encoder.encode('event: projects\ndata: {"reason":"updated","project_id":"p"}\n\n'));
      await vi.advanceTimersByTimeAsync(PUSH_DEBOUNCE_MS - 1);
      expect(spy).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(1);
      expect(spy).toHaveBeenCalledTimes(2);

      // Safety net still fires at 60s while the stream stays alive with keepalives.
      await vi.advanceTimersByTimeAsync(20_000);
      sseCtrl.enqueue(encoder.encode(': keepalive\n\n'));
      await vi.advanceTimersByTimeAsync(20_000);
      sseCtrl.enqueue(encoder.encode(': keepalive\n\n'));
      await vi.advanceTimersByTimeAsync(LIVE_SAFETY_INTERVAL_MS - 40_001);
      expect(spy).toHaveBeenCalledTimes(2);
      await vi.advanceTimersByTimeAsync(1);
      expect(spy).toHaveBeenCalledTimes(3);
    } finally {
      while (activeSubs.length > 0) activeSubs.pop()?.unsubscribe();
      resetServiceEventStreamForTest();
      setRuntimeConnection({ mode: 'browser', apiOrigin: '', token: '', serviceId: null, desktopState: null });
      globalThis.fetch = originalFetch;
    }
  });
});

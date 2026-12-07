import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setRuntimeConnection } from '../runtimeConnection';
import {
  BACKOFF_STEPS_MS,
  SERVICE_STREAM_SILENCE_MS,
  createServiceEventParser,
  getServiceStreamStatus,
  mapWithConcurrency,
  reconnectServiceEventStream,
  resetServiceEventStreamForTest,
  serviceStreamBackoffDelay,
  subscribeServiceEvent,
  subscribeServiceStreamStatus,
  usePushDrivenRefresh,
  useVisibilityClock,
  type RawServiceSseEvent,
  type ServiceStreamStatus,
} from './serviceEventStream';

interface MockSseStream {
  stream: ReadableStream<Uint8Array>;
  send: (text: string) => void;
  sendBytes: (bytes: Uint8Array) => void;
  end: () => void;
  fail: (err?: Error) => void;
  cancelled: ReturnType<typeof vi.fn>;
}

function createMockSseStream(): MockSseStream {
  const encoder = new TextEncoder();
  const cancelled = vi.fn();
  let controller!: ReadableStreamDefaultController<Uint8Array>;
  const stream = new ReadableStream<Uint8Array>({
    start(ctrl) {
      controller = ctrl;
    },
    cancel() {
      cancelled();
    },
  });
  return {
    stream,
    send: (text: string) => controller.enqueue(encoder.encode(text)),
    sendBytes: (bytes: Uint8Array) => controller.enqueue(bytes),
    end: () => controller.close(),
    fail: (err = new Error('stream_broken')) => controller.error(err),
    cancelled,
  };
}

async function flushMicrotasks(rounds = 6): Promise<void> {
  for (let i = 0; i < rounds; i += 1) {
    await Promise.resolve();
  }
}

describe('serviceEventStream', () => {
  let visibility: DocumentVisibilityState = 'visible';
  let hidden = false;
  let cleanups: Array<() => void> = [];
  const originalFetch = globalThis.fetch;

  function setVisibility(state: DocumentVisibilityState): void {
    visibility = state;
    hidden = state === 'hidden';
    document.dispatchEvent(new Event('visibilitychange'));
  }

  beforeEach(() => {
    vi.useFakeTimers();
    visibility = 'visible';
    hidden = false;
    vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => visibility);
    vi.spyOn(document, 'hidden', 'get').mockImplementation(() => hidden);
    vi.spyOn(Math, 'random').mockReturnValue(0.5); // deterministic 1.0x backoff factor
    resetServiceEventStreamForTest();
    setRuntimeConnection({ mode: 'browser', apiOrigin: '', token: '', serviceId: null, desktopState: null });
  });

  afterEach(() => {
    for (const stop of cleanups) stop();
    cleanups = [];
    resetServiceEventStreamForTest();
    setRuntimeConnection({ mode: 'browser', apiOrigin: '', token: '', serviceId: null, desktopState: null });
    globalThis.fetch = originalFetch;
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  it('parses SSE events across arbitrary chunk splits, comments, CRLF, BOM, and UTF-8 bytes', () => {
    const events: RawServiceSseEvent[] = [];
    const push = createServiceEventParser(ev => events.push(ev));
    const encoder = new TextEncoder();
    const utf8 = encoder.encode('id: 9\nevent: projects\ndata: {"reason":"中文"}\n\n');

    push(encoder.encode('\uFEFF: ready\r\n\r\nid: 1'));
    push(encoder.encode('0\r\nevent: conv'));
    push(encoder.encode('ersation\rdata: {"project_id":"p1",'));
    push(encoder.encode('\r\ndata: "conversation_id":"c1"}\r'));
    push(encoder.encode('\n\r\n'));
    push(utf8.slice(0, 32));
    push(utf8.slice(32));

    expect(events).toEqual([
      {
        event: 'conversation',
        id: '10',
        data: '{"project_id":"p1",\n"conversation_id":"c1"}',
      },
      {
        event: 'projects',
        id: '9',
        data: '{"reason":"中文"}',
      },
    ]);
  });

  it('computes bounded exponential backoff 1s -> 2s -> 4s -> 8s -> 15s -> 30s with jitter', () => {
    expect([1, 2, 3, 4, 5, 6, 8].map(n => serviceStreamBackoffDelay(n, 0.5))).toEqual([
      ...BACKOFF_STEPS_MS,
      30_000,
    ]);
    expect(serviceStreamBackoffDelay(1, 0)).toBe(850);
    expect(serviceStreamBackoffDelay(1, 1)).toBe(1150);
    expect(serviceStreamBackoffDelay(6, 1)).toBe(30_000);
  });

  it('stays idle with zero fetches when token is empty or no subscribers exist', async () => {
    const fetchMock = vi.fn();
    globalThis.fetch = fetchMock as unknown as typeof fetch;

    cleanups.push(subscribeServiceEvent('conversation', vi.fn()));
    await flushMicrotasks();

    expect(fetchMock).not.toHaveBeenCalled();
    expect(getServiceStreamStatus()).toBe('idle');
    expect(vi.getTimerCount()).toBe(0);
  });

  it('opens a single multiplexed connection shared by multiple subscribers and dispatches typed payloads + Last-Event-ID', async () => {
    const sse = createMockSseStream();
    const fetchMock = vi.fn().mockResolvedValue(
      new Response(sse.stream, { status: 200, headers: { 'Content-Type': 'text/event-stream' } }),
    );
    globalThis.fetch = fetchMock as unknown as typeof fetch;

    setRuntimeConnection({ mode: 'desktop', apiOrigin: 'http://127.0.0.1:4321', token: 'tok-1', serviceId: 'svc-1' });

    const statuses: ServiceStreamStatus[] = [];
    const onFeed = vi.fn();
    const onConv = vi.fn();
    const onAuto = vi.fn();

    cleanups.push(subscribeServiceStreamStatus(s => statuses.push(s)));
    cleanups.push(subscribeServiceEvent('feed', onFeed));
    cleanups.push(subscribeServiceEvent('conversation', onConv));
    cleanups.push(subscribeServiceEvent('automations', onAuto));

    await flushMicrotasks();
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(fetchMock).toHaveBeenCalledWith(
      'http://127.0.0.1:4321/api/v1/events',
      expect.objectContaining({
        credentials: 'omit',
        headers: expect.objectContaining({
          Authorization: 'Bearer tok-1',
          Accept: 'text/event-stream',
        }),
      }),
    );
    expect(getServiceStreamStatus()).toBe('live');
    expect(statuses).toEqual(['connecting', 'live']);

    sse.send(': ready\n\n');
    sse.send('id: 42\nevent: feed\ndata: {"project_id":"p1","conversation_id":"default","rev":"99"}\n\n');
    sse.send('id: 43\nevent: conversation\ndata: {"project_id":"p1","conversation_id":"default","state_version":7}\n\n');
    sse.send('id: 44\nevent: automations\ndata: {"generation":3,"unread_count":2}\n\n');
    sse.send('event: conversation\ndata: not-json\n\n');
    await flushMicrotasks();

    expect(onFeed).toHaveBeenCalledWith({ project_id: 'p1', conversation_id: 'default', rev: '99' });
    expect(onConv).toHaveBeenCalledWith({ project_id: 'p1', conversation_id: 'default', state_version: 7 });
    expect(onAuto).toHaveBeenCalledWith({ generation: 3, unread_count: 2 });

    // Disconnect transiently and verify Last-Event-ID is sent on reconnect + resync emitted.
    const sse2 = createMockSseStream();
    fetchMock.mockResolvedValueOnce(
      new Response(sse2.stream, { status: 200, headers: { 'Content-Type': 'text/event-stream' } }),
    );
    const onResync = vi.fn();
    cleanups.push(subscribeServiceEvent('resync', onResync));

    sse.fail();
    await flushMicrotasks();
    expect(getServiceStreamStatus()).toBe('reconnecting');

    await vi.advanceTimersByTimeAsync(1_000);
    await flushMicrotasks();
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(fetchMock.mock.calls[1][1]?.headers).toMatchObject({
      'Last-Event-ID': '44',
    });
    expect(getServiceStreamStatus()).toBe('live');
    expect(onResync).toHaveBeenCalledWith({ reason: 'reconnected' });
  });

  it('marks 404/405 as unsupported and stops reconnecting until apiOrigin or token changes', async () => {
    const fetchMock = vi.fn().mockResolvedValue(new Response('', { status: 404 }));
    globalThis.fetch = fetchMock as unknown as typeof fetch;

    setRuntimeConnection({ mode: 'browser', apiOrigin: '', token: 'legacy-tok', serviceId: null });
    cleanups.push(subscribeServiceEvent('projects', vi.fn()));
    await flushMicrotasks();

    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(getServiceStreamStatus()).toBe('unsupported');

    await vi.advanceTimersByTimeAsync(120_000);
    setVisibility('hidden');
    setVisibility('visible');
    await flushMicrotasks();
    expect(fetchMock).toHaveBeenCalledTimes(1);

    // Changing token re-enables probing against the new connection.
    const sse = createMockSseStream();
    fetchMock.mockResolvedValueOnce(
      new Response(sse.stream, { status: 200, headers: { 'Content-Type': 'text/event-stream' } }),
    );
    setRuntimeConnection({ token: 'new-tok' });
    await flushMicrotasks();
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(getServiceStreamStatus()).toBe('live');
  });

  it('pauses on 401 auth_blocked until reconnectServiceEventStream() or credential rotation', async () => {
    const fetchMock = vi.fn().mockResolvedValue(new Response('', { status: 401 }));
    globalThis.fetch = fetchMock as unknown as typeof fetch;

    setRuntimeConnection({ mode: 'browser', apiOrigin: '', token: 'bad-tok', serviceId: null });
    cleanups.push(subscribeServiceEvent('service', vi.fn()));
    await flushMicrotasks();

    expect(getServiceStreamStatus()).toBe('auth_blocked');
    await vi.advanceTimersByTimeAsync(60_000);
    expect(fetchMock).toHaveBeenCalledTimes(1);

    const sse = createMockSseStream();
    fetchMock.mockResolvedValueOnce(
      new Response(sse.stream, { status: 200, headers: { 'Content-Type': 'text/event-stream' } }),
    );
    reconnectServiceEventStream();
    await flushMicrotasks();

    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(getServiceStreamStatus()).toBe('live');
  });

  it('reconnects immediately when tab becomes visible during backoff and honors silence timeout', async () => {
    const sse1 = createMockSseStream();
    const sse2 = createMockSseStream();
    const fetchMock = vi
      .fn()
      .mockRejectedValueOnce(new TypeError('offline'))
      .mockResolvedValueOnce(new Response(sse1.stream, { status: 200, headers: { 'Content-Type': 'text/event-stream' } }))
      .mockResolvedValueOnce(new Response(sse2.stream, { status: 200, headers: { 'Content-Type': 'text/event-stream' } }));
    globalThis.fetch = fetchMock as unknown as typeof fetch;

    setRuntimeConnection({ mode: 'browser', apiOrigin: '', token: 'tok-vis', serviceId: null });
    cleanups.push(subscribeServiceEvent('agents', vi.fn()));
    await flushMicrotasks();

    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(getServiceStreamStatus()).toBe('reconnecting');

    // Tab becomes hidden then visible -> immediate reconnect without waiting for backoff timer.
    setVisibility('hidden');
    setVisibility('visible');
    await flushMicrotasks();
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(getServiceStreamStatus()).toBe('live');

    // Silence bound aborts stuck connection and reconnects after 1s.
    await vi.advanceTimersByTimeAsync(SERVICE_STREAM_SILENCE_MS);
    await flushMicrotasks();
    expect(sse1.cancelled).toHaveBeenCalled();
    expect(getServiceStreamStatus()).toBe('reconnecting');

    await vi.advanceTimersByTimeAsync(1_000);
    await flushMicrotasks();
    expect(fetchMock).toHaveBeenCalledTimes(3);
    expect(getServiceStreamStatus()).toBe('live');
  });

  it('aborts old stream, resets Last-Event-ID on apiOrigin/serviceId rotation, reconnects and emits resync', async () => {
    const sse1 = createMockSseStream();
    const sse2 = createMockSseStream();
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(new Response(sse1.stream, { status: 200, headers: { 'Content-Type': 'text/event-stream' } }))
      .mockResolvedValueOnce(new Response(sse2.stream, { status: 200, headers: { 'Content-Type': 'text/event-stream' } }));
    globalThis.fetch = fetchMock as unknown as typeof fetch;

    setRuntimeConnection({ mode: 'desktop', apiOrigin: 'http://127.0.0.1:4001', token: 'tok-a', serviceId: 'svc-a' });
    const onResync = vi.fn();
    cleanups.push(subscribeServiceEvent('resync', onResync));
    await flushMicrotasks();

    sse1.send('id: 77\nevent: projects\ndata: {"reason":"created"}\n\n');
    await flushMicrotasks();
    expect(onResync).not.toHaveBeenCalled();

    setRuntimeConnection({ mode: 'desktop', apiOrigin: 'http://127.0.0.1:4002', token: 'tok-b', serviceId: 'svc-b' });
    await flushMicrotasks();

    expect(sse1.cancelled).toHaveBeenCalled();
    expect(onResync).toHaveBeenCalledWith({ reason: 'reconnected' });
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(fetchMock.mock.calls[1][0]).toBe('http://127.0.0.1:4002/api/v1/events');
    expect((fetchMock.mock.calls[1][1]?.headers as Record<string, string>)['Last-Event-ID']).toBeUndefined();
  });

  it('closes connection cleanly when the last subscriber leaves', async () => {
    const sse = createMockSseStream();
    const fetchMock = vi.fn().mockResolvedValue(
      new Response(sse.stream, { status: 200, headers: { 'Content-Type': 'text/event-stream' } }),
    );
    globalThis.fetch = fetchMock as unknown as typeof fetch;

    setRuntimeConnection({ mode: 'browser', apiOrigin: '', token: 'tok-last', serviceId: null });
    const stop1 = subscribeServiceEvent('projects', vi.fn());
    const stop2 = subscribeServiceEvent('agents', vi.fn());
    await flushMicrotasks();
    expect(getServiceStreamStatus()).toBe('live');

    stop1();
    expect(sse.cancelled).not.toHaveBeenCalled();
    stop2();
    await flushMicrotasks();

    expect(sse.cancelled).toHaveBeenCalled();
    expect(getServiceStreamStatus()).toBe('idle');
  });

  it('usePushDrivenRefresh debounces matching push events, stretches safety timer when live, and pauses when hidden', async () => {
    const sse = createMockSseStream();
    const fetchMock = vi.fn().mockResolvedValue(
      new Response(sse.stream, { status: 200, headers: { 'Content-Type': 'text/event-stream' } }),
    );
    globalThis.fetch = fetchMock as unknown as typeof fetch;
    setRuntimeConnection({ mode: 'browser', apiOrigin: '', token: 'tok-hook', serviceId: null });

    const onRefresh = vi.fn();
    renderHook(() =>
      usePushDrivenRefresh({
        enabled: true,
        onRefresh,
        topics: ['conversation'],
        match: (topic, payload) =>
          topic === 'resync' || (topic === 'conversation' && (payload as { project_id: string }).project_id === 'p1'),
        debounceMs: 500,
        liveFallbackMs: 45_000,
        fallbackMs: 5_000,
      }),
    );

    await act(async () => {
      await flushMicrotasks();
    });
    expect(onRefresh).toHaveBeenCalledTimes(1);
    expect(getServiceStreamStatus()).toBe('live');

    // Old 5s fallback does NOT fire while SSE is live.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(15_000);
    });
    expect(onRefresh).toHaveBeenCalledTimes(1);

    // Non-matching project event is ignored; burst of matching events coalesces into 1 debounced refresh.
    await act(async () => {
      sse.send('event: conversation\ndata: {"project_id":"other","conversation_id":"default"}\n\n');
      sse.send('event: conversation\ndata: {"project_id":"p1","conversation_id":"default"}\n\n');
      sse.send('event: conversation\ndata: {"project_id":"p1","conversation_id":"default"}\n\n');
      await flushMicrotasks();
      await vi.advanceTimersByTimeAsync(499);
    });
    expect(onRefresh).toHaveBeenCalledTimes(1);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(onRefresh).toHaveBeenCalledTimes(2);

    // Hidden tab pauses timers and defers push refreshes until visible again.
    await act(async () => {
      setVisibility('hidden');
      sse.send('event: conversation\ndata: {"project_id":"p1","conversation_id":"default"}\n\n');
      await flushMicrotasks();
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(onRefresh).toHaveBeenCalledTimes(2);

    await act(async () => {
      setVisibility('visible');
    });
    expect(onRefresh).toHaveBeenCalledTimes(3);
  });

  it('useVisibilityClock pauses while hidden and ticks immediately upon visibility return', () => {
    const start = Date.UTC(2026, 11, 6, 10, 0, 0);
    vi.setSystemTime(start);
    const { result } = renderHook(() => useVisibilityClock(true, 1_000));
    expect(result.current).toBe(start);

    act(() => {
      vi.advanceTimersByTime(3_000);
    });
    expect(result.current).toBe(start + 3_000);

    act(() => {
      setVisibility('hidden');
      vi.advanceTimersByTime(10_000);
    });
    // Still frozen at timestamp from before hiding.
    expect(result.current).toBe(start + 3_000);

    act(() => {
      setVisibility('visible');
    });
    expect(result.current).toBe(start + 13_000);
  });

  it('mapWithConcurrency caps in-flight operations to concurrency limit while preserving order', async () => {
    let active = 0;
    let maxActive = 0;
    const resolvers: Array<() => void> = [];

    const promise = mapWithConcurrency([10, 20, 30, 40, 50, 60], 3, async value => {
      active += 1;
      maxActive = Math.max(maxActive, active);
      await new Promise<void>(resolve => resolvers.push(resolve));
      active -= 1;
      return value * 2;
    });

    await flushMicrotasks();
    expect(active).toBe(3);
    expect(maxActive).toBe(3);

    while (resolvers.length > 0) {
      const next = resolvers.shift()!;
      next();
      await flushMicrotasks();
    }

    const result = await promise;
    expect(maxActive).toBe(3);
    expect(result).toEqual([20, 40, 60, 80, 100, 120]);
  });
});

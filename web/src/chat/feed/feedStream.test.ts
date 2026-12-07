import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../../api';
import { resetServiceEventStreamForTest } from '../../events/serviceEventStream';
import { setRuntimeConnection } from '../../runtimeConnection';
import { CLOSING, KEEPALIVE, READY, invalidation, settle, streamingSource } from '../../test/feedStreamFixtures';
import type { FeedSource } from './feedApi';
import { STREAM_MAX_RETRY_MS, STREAM_SILENCE_MS, createEventParser, streamRetryDelay, subscribeFeedStream, type FeedStreamListener, type StreamEvent } from './feedStream';

function listener() { return { invalidate: vi.fn<FeedStreamListener['invalidate']>(), live: vi.fn<FeedStreamListener['live']>() }; }
function parse(...chunks: (string | Uint8Array)[]) {
  const events: StreamEvent[] = []; const push = createEventParser(event => events.push(event));
  const encoder = new TextEncoder();
  for (const chunk of chunks) push(typeof chunk === 'string' ? encoder.encode(chunk) : chunk);
  return events;
}
let visibility: DocumentVisibilityState = 'visible';
function setVisibility(value: DocumentVisibilityState) { visibility = value; document.dispatchEvent(new Event('visibilitychange')); }
let cleanups: (() => void)[] = [];
function subscribe(...args: Parameters<typeof subscribeFeedStream>) { const stop = subscribeFeedStream(...args); cleanups.push(stop); return stop; }

beforeEach(() => {
  vi.useFakeTimers(); visibility = 'visible';
  vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => visibility);
});
afterEach(() => { for (const stop of cleanups) stop(); cleanups = []; vi.useRealTimers(); });

describe('event-stream decoding', () => {
  it('dispatches events at blank lines, skips comments and keeps ids per event', () => {
    expect(parse(READY, invalidation('7'), KEEPALIVE, CLOSING)).toEqual([
      { event: 'invalidate', id: '7', data: '{"rev":"7"}' },
      { event: 'closing', id: null, data: '{"reason":"service_stopping"}' },
    ]);
    expect(parse('data: a\ndata:b\nfield-without-colon\nretry: 5\n\nevent: only-a-name\n\n')).toEqual([{ event: 'message', id: null, data: 'a\nb' }]);
  });
  it('joins fields split across chunks, including CRLF and multi-byte characters', () => {
    const bytes = new TextEncoder().encode('data: 中文\r\n\r\n');
    expect(parse('id: 1', '2\r', '\nevent: invalid', 'ate\rdata: {"rev":"12"}\r', '\r\n', bytes.slice(0, 8), bytes.slice(8))).toEqual([
      { event: 'invalidate', id: '12', data: '{"rev":"12"}' },
      { event: 'message', id: null, data: '中文' },
    ]);
  });
  it('backs off reconnects to 30s and waits the maximum after a limit or stop refusal', () => {
    expect([1, 2, 3, 4, 5, 6, 9].map(failures => streamRetryDelay(failures))).toEqual([1000, 2000, 4000, 8000, 16000, 30000, 30000]);
    expect(streamRetryDelay(1, 429)).toBe(STREAM_MAX_RETRY_MS); expect(streamRetryDelay(1, 409)).toBe(STREAM_MAX_RETRY_MS);
    expect(streamRetryDelay(2, 500)).toBe(2000);
  });
});

describe('shared project stream', () => {
  it('opens one connection per source and Project, shared by every listener, and forwards only counters', async () => {
    const { source, opens } = streamingSource();
    const first = listener(); const second = listener();
    subscribe(source, 'p', first); subscribe(source, 'p', second);
    await settle();
    expect(source.feedStream).toHaveBeenCalledTimes(1);
    expect(opens[0]).toMatchObject({ projectId: 'p', lastEventId: null });
    opens[0].stream.send(invalidation('10')); await settle();
    expect(first.live).toHaveBeenCalledWith(true); expect(second.live).toHaveBeenCalledWith(true);
    expect(first.invalidate).toHaveBeenCalledWith('10'); expect(second.invalidate).toHaveBeenCalledWith('10');
    // A listener joining a delivering stream learns at once that it is live.
    const third = listener(); subscribe(source, 'p', third); expect(third.live).toHaveBeenCalledWith(true);
    // Malformed counters and unknown events are ignored.
    opens[0].stream.send('event: invalidate\ndata: {"rev":"01"}\n\nevent: invalidate\ndata: oops\n\nevent: other\ndata: {"rev":"11"}\n\n'); await settle();
    expect(first.invalidate).toHaveBeenCalledTimes(1);
    subscribe(source, 'other-project', listener()); await settle();
    expect(source.feedStream).toHaveBeenCalledTimes(2);
  });
  it('reconnects with backoff after a drop, sending the last announced counter', async () => {
    const { source, opens } = streamingSource();
    const events = listener(); subscribe(source, 'p', events); await settle();
    opens[0].stream.send(invalidation('20')); await settle();
    opens[0].stream.fail(); await settle();
    expect(events.live).toHaveBeenLastCalledWith(false);
    await vi.advanceTimersByTimeAsync(999); expect(source.feedStream).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1); await settle(); expect(source.feedStream).toHaveBeenCalledTimes(2);
    expect(opens[1].lastEventId).toBe('20');
    // A connection that ends before any frame counts as a further failure: 2s next.
    opens[1].stream.end(); await settle();
    await vi.advanceTimersByTimeAsync(1999); expect(source.feedStream).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1); await settle(); expect(source.feedStream).toHaveBeenCalledTimes(3);
    // Any frame proves the stream healthy again, so the next drop retries after 1s.
    opens[2].stream.send(READY); await settle(); opens[2].stream.fail(); await settle();
    await vi.advanceTimersByTimeAsync(1000); await settle(); expect(source.feedStream).toHaveBeenCalledTimes(4);
  });
  it('waits the maximum after a limit refusal or a closing frame, and stops after an authentication refusal', async () => {
    const { source, opens, refusals } = streamingSource();
    refusals.push({ status: 429 });
    subscribe(source, 'p', listener()); await settle();
    await vi.advanceTimersByTimeAsync(STREAM_MAX_RETRY_MS - 1); expect(source.feedStream).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1); await settle(); expect(source.feedStream).toHaveBeenCalledTimes(2);
    opens[0].stream.send(READY + CLOSING); await settle();
    expect(opens[0].stream.cancelled).toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(STREAM_MAX_RETRY_MS - 1); expect(source.feedStream).toHaveBeenCalledTimes(2);
    refusals.push({ status: 401 });
    await vi.advanceTimersByTimeAsync(1); await settle(); expect(source.feedStream).toHaveBeenCalledTimes(3);
    await vi.advanceTimersByTimeAsync(10 * STREAM_MAX_RETRY_MS); setVisibility('hidden'); setVisibility('visible'); await settle();
    expect(source.feedStream).toHaveBeenCalledTimes(3);
  });
  it('abandons a silent connection after the heartbeat bound', async () => {
    const { source, opens } = streamingSource();
    const events = listener(); subscribe(source, 'p', events); await settle();
    opens[0].stream.send(READY); await settle();
    await vi.advanceTimersByTimeAsync(STREAM_SILENCE_MS - 1); opens[0].stream.send(KEEPALIVE); await settle();
    await vi.advanceTimersByTimeAsync(STREAM_SILENCE_MS - 1); expect(opens[0].signal.aborted).toBe(false);
    await vi.advanceTimersByTimeAsync(1); await settle();
    expect(opens[0].signal.aborted).toBe(true); expect(opens[0].stream.cancelled).toHaveBeenCalled(); expect(events.live).toHaveBeenLastCalledWith(false);
    await vi.advanceTimersByTimeAsync(1000); await settle(); expect(source.feedStream).toHaveBeenCalledTimes(2);
  });
  it('closes while the page is hidden and reopens at once when it is shown', async () => {
    const { source, opens } = streamingSource();
    const events = listener(); subscribe(source, 'p', events); await settle();
    opens[0].stream.send(invalidation('5')); await settle();
    setVisibility('hidden'); await settle();
    expect(opens[0].signal.aborted).toBe(true); expect(opens[0].stream.cancelled).toHaveBeenCalled(); expect(events.live).toHaveBeenLastCalledWith(false);
    await vi.advanceTimersByTimeAsync(10 * STREAM_MAX_RETRY_MS); expect(source.feedStream).toHaveBeenCalledTimes(1);
    setVisibility('visible'); await settle();
    expect(source.feedStream).toHaveBeenCalledTimes(2); expect(opens[1].lastEventId).toBe('5');
  });
  it('does not open while hidden, and a failed open while hidden does not retry until shown', async () => {
    visibility = 'hidden';
    const { source, refusals } = streamingSource();
    subscribe(source, 'p', listener()); await settle(); expect(source.feedStream).not.toHaveBeenCalled();
    refusals.push({ status: 0 }); setVisibility('visible'); await settle(); expect(source.feedStream).toHaveBeenCalledTimes(1);
    setVisibility('hidden'); await vi.advanceTimersByTimeAsync(STREAM_MAX_RETRY_MS); expect(source.feedStream).toHaveBeenCalledTimes(1);
  });
  it('aborts the read when the last listener leaves, and a later listener starts a new connection', async () => {
    const { source, opens } = streamingSource();
    const stopFirst = subscribe(source, 'p', listener()); const stopSecond = subscribe(source, 'p', listener()); await settle();
    opens[0].stream.send(READY); await settle();
    stopFirst(); stopFirst(); expect(opens[0].signal.aborted).toBe(false);
    stopSecond(); await settle();
    expect(opens[0].signal.aborted).toBe(true); expect(opens[0].stream.cancelled).toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(10 * STREAM_MAX_RETRY_MS); expect(source.feedStream).toHaveBeenCalledTimes(1);
    subscribe(source, 'p', listener()); await settle(); expect(source.feedStream).toHaveBeenCalledTimes(2); expect(opens[1].lastEventId).toBeNull();
  });
  it('drops an open that completes after its listener already left', async () => {
    const { source } = streamingSource();
    let release!: () => void; const gate = new Promise<void>(resolve => { release = resolve; });
    const opened = source.feedStream.getMockImplementation()!;
    source.feedStream.mockImplementationOnce(async (projectId, open) => { await gate; return opened(projectId, open); });
    const stop = subscribe(source, 'p', listener()); await settle(); stop();
    release(); await settle();
    await vi.advanceTimersByTimeAsync(10 * STREAM_MAX_RETRY_MS); expect(source.feedStream).toHaveBeenCalledTimes(1);
  });
  it('is a no-op for a source without a push stream', () => {
    const { source } = streamingSource();
    const polling: FeedSource = { feed: source.feed, activity: source.activity, activityDetail: source.activityDetail };
    const events = listener(); subscribe(polling, 'p', events)();
    expect(events.live).not.toHaveBeenCalled();
  });
});

describe('unified serviceEventStream multiplexing and legacy fallback', () => {
  const originalFetch = globalThis.fetch;

  function mockSseBody() {
    const encoder = new TextEncoder();
    let ctrl!: ReadableStreamDefaultController<Uint8Array>;
    const stream = new ReadableStream<Uint8Array>({ start(c) { ctrl = c; } });
    return { stream, send: (chunk: string) => ctrl.enqueue(encoder.encode(chunk)), close: () => ctrl.close() };
  }

  afterEach(() => {
    resetServiceEventStreamForTest();
    setRuntimeConnection({ mode: 'browser', apiOrigin: '', token: '', serviceId: null, desktopState: null });
    globalThis.fetch = originalFetch;
  });

  it('multiplexes feed events through /api/v1/events without opening per-conversation feed streams', async () => {
    const sse = mockSseBody();
    const fetchMock = vi.fn().mockResolvedValue(
      new Response(sse.stream, { status: 200, headers: { 'Content-Type': 'text/event-stream' } }),
    );
    globalThis.fetch = fetchMock as unknown as typeof fetch;
    setRuntimeConnection({ mode: 'browser', apiOrigin: '', token: 'unified-tok', serviceId: null });

    const transport = vi.fn();
    const clientA = new ApiClient('unified-tok', transport as unknown as typeof fetch, 'p1', 'conv-a');
    const clientB = new ApiClient('unified-tok', transport as unknown as typeof fetch, 'p1', 'conv-b');
    const listenerA = listener();
    const listenerB = listener();

    subscribe(clientA, 'p1', listenerA);
    subscribe(clientB, 'p1', listenerB);
    await settle();

    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(fetchMock.mock.calls[0][0]).toBe('/api/v1/events');
    expect(transport).not.toHaveBeenCalled();
    expect(listenerA.live).toHaveBeenCalledWith(true);
    expect(listenerB.live).toHaveBeenCalledWith(true);

    sse.send('event: feed\ndata: {"project_id":"p1","conversation_id":"conv-a","rev":"15"}\n\n');
    sse.send('event: feed\ndata: {"project_id":"p1","conversation_id":"conv-b","rev":"22"}\n\n');
    await settle();

    expect(listenerA.invalidate).toHaveBeenCalledTimes(1);
    expect(listenerA.invalidate).toHaveBeenCalledWith('15');
    expect(listenerB.invalidate).toHaveBeenCalledTimes(1);
    expect(listenerB.invalidate).toHaveBeenCalledWith('22');

    // Resync cycles live(false)->live(true) to prompt catch-up reads.
    sse.send('event: resync\ndata: {"reason":"lagged"}\n\n');
    await settle();
    expect(listenerA.live.mock.calls.slice(-2)).toEqual([[false], [true]]);
  });

  it('falls back to legacy feedStream on 404 and deduplicates duplicate ApiClient clones by stable key', async () => {
    const legacySse = mockSseBody();
    const fetchMock = vi.fn().mockResolvedValue(new Response('', { status: 404 }));
    globalThis.fetch = fetchMock as unknown as typeof fetch;
    setRuntimeConnection({ mode: 'browser', apiOrigin: '', token: 'legacy-tok', serviceId: null });

    const transport = vi.fn().mockResolvedValue(
      new Response(legacySse.stream, { status: 200, headers: { 'Content-Type': 'text/event-stream' } }),
    );
    const clone1 = new ApiClient('legacy-tok', transport as unknown as typeof fetch, 'p1', 'conv-1');
    const clone2 = new ApiClient('legacy-tok', transport as unknown as typeof fetch, 'p1', 'conv-1');
    const l1 = listener();
    const l2 = listener();

    subscribe(clone1, 'p1', l1);
    subscribe(clone2, 'p1', l2);
    await settle();

    // /api/v1/events returned 404 -> both duplicate ApiClient clones share ONE legacy feed stream.
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(transport).toHaveBeenCalledTimes(1);

    legacySse.send(READY + invalidation('33'));
    await settle();
    expect(l1.invalidate).toHaveBeenCalledWith('33');
    expect(l2.invalidate).toHaveBeenCalledWith('33');
  });
});

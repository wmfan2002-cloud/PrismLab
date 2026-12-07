import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiError } from '../../api';
import { activity, feedMessage, feedResponse, turnView } from '../../test/feedFixtures';
import type { FeedSource } from './feedApi';
import { MAX_SETTLED_ACTIVITY_OUTPUT_CHARS } from './feedStore';
import type { FeedResponse, FeedScope } from './types';
import { invalidation, READY, settle, streamingSource } from '../../test/feedStreamFixtures';
import { backoffDelay, DRAIN_BATCH_PAGES, DRAIN_YIELD_MS, scopeKey, STREAM_SAFETY_INTERVAL_MS, useProjectFeed } from './useProjectFeed';

function source(...responses: (FeedResponse | Error)[]) {
  const queue = [...responses];
  const feed = vi.fn<FeedSource['feed']>().mockImplementation(async () => {
    const next = queue.length > 1 ? queue.shift()! : queue[0] ?? feedResponse();
    if (next instanceof Error) throw next;
    return next;
  });
  return { feed, activity: vi.fn<FeedSource['activity']>(), activityDetail: vi.fn<FeedSource['activityDetail']>() } satisfies FeedSource;
}
async function advance(ms: number) { await act(async () => { await vi.advanceTimersByTimeAsync(ms); }); }
let visibility: DocumentVisibilityState = 'visible';
function setVisibility(value: DocumentVisibilityState) { visibility = value; act(() => { document.dispatchEvent(new Event('visibilitychange')); }); }
const running = feedResponse({ rev: '10', turns: [turnView({ state: 'running' })] });
const idle = feedResponse({ rev: '11', turns: [turnView({ rev: '11', state: 'completed' })] });

beforeEach(() => {
  vi.useFakeTimers(); visibility = 'visible';
  vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => visibility);
});
afterEach(() => { vi.useRealTimers(); });

describe('incremental feed polling', () => {
  it('clears records and cursors when switching independent teams of the same Project', async () => {
    const a = { ...source(feedResponse({ rev: '99', messages: [feedMessage({ id: 'shared-id', rev: '99', text: 'A 的记录' })] })), conversationId: 'a' };
    const b = { ...source(feedResponse({ rev: '2', messages: [feedMessage({ id: 'shared-id', rev: '2', text: 'B 的记录' })] })), conversationId: 'b' };
    const hook = renderHook(({ source }) => useProjectFeed({ source, projectId: 'p', scope: 'main' }), { initialProps: { source: a } });
    await advance(0); expect(hook.result.current.feed.messages['shared-id'].text).toBe('A 的记录');
    hook.rerender({ source: b }); await advance(0);
    expect(b.feed).toHaveBeenCalledWith('p', { scope: 'main', since: null });
    expect(hook.result.current.feed.messages['shared-id'].text).toBe('B 的记录');
    expect(hook.result.current.feed.rev).toBe('2');
  });
  it('polls every 700ms while a turn is active and every 3s once idle, sending the merged rev as `since`', async () => {
    const api = source(running, running, idle, idle);
    const { result } = renderHook(() => useProjectFeed({ source: api, projectId: 'p', scope: 'main' }));
    await advance(0);
    expect(api.feed).toHaveBeenCalledTimes(1); expect(api.feed).toHaveBeenLastCalledWith('p', { scope: 'main', since: null });
    expect(result.current.loaded).toBe(true); expect(result.current.feed.turns['turn-c1'].state).toBe('running');
    await advance(699); expect(api.feed).toHaveBeenCalledTimes(1);
    await advance(1); expect(api.feed).toHaveBeenCalledTimes(2); expect(api.feed).toHaveBeenLastCalledWith('p', { scope: 'main', since: '10' });
    await advance(700); expect(api.feed).toHaveBeenCalledTimes(3); expect(result.current.feed.turns['turn-c1'].state).toBe('completed');
    await advance(2999); expect(api.feed).toHaveBeenCalledTimes(3);
    await advance(1); expect(api.feed).toHaveBeenCalledTimes(4); expect(api.feed).toHaveBeenLastCalledWith('p', { scope: 'main', since: '11' });
  });
  it('fetches the next page immediately when `more` is set, and stops chaining if rev does not advance', async () => {
    const api = source(feedResponse({ rev: '5', more: true, messages: [feedMessage({ id: 'a', rev: '5' })] }), feedResponse({ rev: '9', more: true, messages: [feedMessage({ id: 'b', rev: '9' })] }), feedResponse({ rev: '9', more: true }));
    const { result } = renderHook(() => useProjectFeed({ source: api, projectId: 'p', scope: 'main', limit: 2 }));
    await advance(0);
    expect(api.feed.mock.calls.map(([, query]) => query.since)).toEqual([null, '5', '9']);
    expect(api.feed).toHaveBeenLastCalledWith('p', { scope: 'main', since: '9', limit: 2 });
    expect(Object.keys(result.current.feed.messages)).toEqual(['a', 'b']);
    await advance(2999); expect(api.feed).toHaveBeenCalledTimes(3); await advance(1); expect(api.feed).toHaveBeenCalledTimes(4);
  });
  it('pauses while the document is hidden and fetches immediately when it becomes visible', async () => {
    const api = source(idle);
    renderHook(() => useProjectFeed({ source: api, projectId: 'p', scope: 'main' }));
    await advance(0); expect(api.feed).toHaveBeenCalledTimes(1);
    setVisibility('hidden'); await advance(30000); expect(api.feed).toHaveBeenCalledTimes(1);
    setVisibility('visible'); await advance(0); expect(api.feed).toHaveBeenCalledTimes(2);
    await advance(3000); expect(api.feed).toHaveBeenCalledTimes(3);
  });
  it('does not start polling in a hidden tab until it is shown', async () => {
    visibility = 'hidden'; const api = source(idle);
    renderHook(() => useProjectFeed({ source: api, projectId: 'p', scope: 'main' }));
    await advance(10000); expect(api.feed).not.toHaveBeenCalled();
    setVisibility('visible'); await advance(0); expect(api.feed).toHaveBeenCalledTimes(1);
  });
  it('backs off after failures without clearing what is already shown, and recovers on success', async () => {
    const failure = new ApiError('network_error', '无法连接本地服务。', 0);
    const api = source(feedResponse({ rev: '3', messages: [feedMessage({ id: 'kept', rev: '3' })] }), failure, failure, feedResponse({ rev: '4' }));
    const failed = vi.fn(); const succeeded = vi.fn();
    const { result } = renderHook(() => useProjectFeed({ source: api, projectId: 'p', scope: 'main', onFailure: failed, onSuccess: succeeded }));
    await advance(0); expect(succeeded).toHaveBeenCalledTimes(1);
    await advance(3000); expect(api.feed).toHaveBeenCalledTimes(2);
    expect(result.current.error?.code).toBe('network_error'); expect(result.current.failures).toBe(1); expect(failed).toHaveBeenCalledWith(failure);
    expect(result.current.feed.messages.kept).toBeDefined();
    await advance(2999); expect(api.feed).toHaveBeenCalledTimes(2); await advance(1); expect(api.feed).toHaveBeenCalledTimes(3);
    expect(result.current.failures).toBe(2); expect(result.current.feed.messages.kept).toBeDefined();
    await advance(5999); expect(api.feed).toHaveBeenCalledTimes(3); await advance(1); expect(api.feed).toHaveBeenCalledTimes(4);
    expect(result.current.error).toBeNull(); expect(result.current.failures).toBe(0); expect(api.feed).toHaveBeenLastCalledWith('p', { scope: 'main', since: '3' });
  });
  it('wraps unknown failures as connection errors', async () => {
    const api = source(new TypeError('offline') as Error);
    const { result } = renderHook(() => useProjectFeed({ source: api, projectId: 'p', scope: 'main' }));
    await advance(0); expect(result.current.error).toBeInstanceOf(ApiError); expect(result.current.error?.code).toBe('network_error');
  });
  it('coalesces a manual refresh with the request in flight', async () => {
    let release!: (value: FeedResponse) => void;
    const api = source(idle); api.feed.mockImplementationOnce(() => new Promise(resolve => { release = resolve; }));
    const { result } = renderHook(() => useProjectFeed({ source: api, projectId: 'p', scope: 'main' }));
    await advance(0); act(() => { result.current.refresh(); result.current.refresh(); });
    expect(api.feed).toHaveBeenCalledTimes(1);
    await act(async () => { release(running); await vi.advanceTimersByTimeAsync(0); });
    expect(api.feed).toHaveBeenCalledTimes(2); expect(api.feed).toHaveBeenLastCalledWith('p', { scope: 'main', since: '10' });
  });
  it('resets and refetches from scratch when the scope changes; a run scope passes task and run', async () => {
    const api = source(running);
    const { result, rerender } = renderHook(({ scope }: { scope: FeedScope }) => useProjectFeed({ source: api, projectId: 'p', scope }), { initialProps: { scope: 'main' as FeedScope } });
    await advance(0); expect(result.current.feed.rev).toBe('10');
    rerender({ scope: { task: 'task-one', run: 'run-one' } });
    expect(result.current.feed.rev).toBeNull(); expect(result.current.loaded).toBe(false);
    await advance(0); expect(api.feed).toHaveBeenLastCalledWith('p', { scope: { task: 'task-one', run: 'run-one' }, since: null });
    rerender({ scope: { task: 'task-one', run: 'run-one' } }); await advance(0);
    expect(api.feed).toHaveBeenCalledTimes(2);
  });
  it('stays idle when disabled and stops polling after unmount', async () => {
    const api = source(idle);
    const { rerender, unmount } = renderHook(({ enabled }) => useProjectFeed({ source: api, projectId: 'p', scope: 'main', enabled }), { initialProps: { enabled: false } });
    await advance(10000); expect(api.feed).not.toHaveBeenCalled();
    rerender({ enabled: true }); await advance(0); expect(api.feed).toHaveBeenCalledTimes(1);
    unmount(); await advance(10000); expect(api.feed).toHaveBeenCalledTimes(1);
  });
  it('binds detail loaders to the project', async () => {
    const api = source(idle);
    const { result } = renderHook(() => useProjectFeed({ source: api, projectId: 'p', scope: 'main' }));
    void result.current.loadActivity('act-1'); void result.current.loadDetail('act-1', 'd1');
    expect(api.activity).toHaveBeenCalledWith('p', 'act-1'); expect(api.activityDetail).toHaveBeenCalledWith('p', 'act-1', 'd1');
  });
  it('exposes the backoff schedule and stable scope keys', () => {
    expect([1, 2, 3, 4, 5, 9].map(backoffDelay)).toEqual([3000, 6000, 12000, 24000, 30000, 30000]);
    expect(scopeKey('main')).toBe('main'); expect(scopeKey({ task: 't', run: 'r' })).toBe(scopeKey({ task: 't', run: 'r' }));
  });
  it('suppresses transient 1st-failure visibleError while loaded, surfaces on repeated failures, and lets retry bypass an in-flight read', async () => {
    const failure = new ApiError('network_error', '无法连接本地服务。', 0);
    const api = source(feedResponse({ rev: '3', messages: [feedMessage({ id: 'kept', rev: '3' })] }), failure, failure, feedResponse({ rev: '4' }));
    const { result } = renderHook(() => useProjectFeed({ source: api, projectId: 'p', scope: 'main' }));
    await advance(0); expect(result.current.visibleError).toBeNull();
    await advance(3000); expect(result.current.failures).toBe(1); expect(result.current.visibleError).toBeNull();
    await advance(3000); expect(result.current.failures).toBe(2); expect(result.current.visibleError?.code).toBe('network_error');

    let releaseFirst!: (value: FeedResponse) => void;
    let releaseRetry!: (value: FeedResponse) => void;
    api.feed.mockImplementationOnce(() => new Promise(resolve => { releaseFirst = resolve; }));
    api.feed.mockImplementationOnce(() => new Promise(resolve => { releaseRetry = resolve; }));
    act(() => { result.current.refresh(); });
    expect(api.feed).toHaveBeenCalledTimes(4);
    act(() => { result.current.retry(); });
    expect(api.feed).toHaveBeenCalledTimes(5);
    expect(result.current.refreshing).toBe(true);
    expect(result.current.retrying).toBe(true);
    await act(async () => { releaseFirst(feedResponse({ rev: '99' })); await vi.advanceTimersByTimeAsync(0); });
    expect(result.current.feed.rev).toBe('3');
    await act(async () => { releaseRetry(feedResponse({ rev: '5' })); await vi.advanceTimersByTimeAsync(0); });
    expect(result.current.refreshing).toBe(false);
    expect(result.current.retrying).toBe(false);
    expect(result.current.feed.rev).toBe('5');
    expect(result.current.visibleError).toBeNull();
  });
  it('respects backoff delay when refresh is queued during a failing request, while manual retry runs immediately', async () => {
    let rejectFirst!: (reason: unknown) => void;
    const api = source(feedResponse({ rev: '2' }));
    api.feed.mockImplementationOnce(() => new Promise((_, reject) => { rejectFirst = reject; }));
    const { result } = renderHook(() => useProjectFeed({ source: api, projectId: 'p', scope: 'main' }));
    await advance(0);
    expect(api.feed).toHaveBeenCalledTimes(1);
    act(() => { result.current.refresh(); });
    await act(async () => {
      rejectFirst(new ApiError('server_error', '服务暂时不可用', 503));
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(result.current.failures).toBe(1);
    expect(api.feed).toHaveBeenCalledTimes(1);
    await advance(2999);
    expect(api.feed).toHaveBeenCalledTimes(1);
    api.feed.mockRejectedValueOnce(new ApiError('server_error', '服务暂时不可用', 503));
    await advance(1);
    expect(api.feed).toHaveBeenCalledTimes(2);
    expect(result.current.failures).toBe(2);
    api.feed.mockResolvedValueOnce(feedResponse({ rev: '3' }));
    act(() => { result.current.retry(); });
    await advance(0);
    expect(api.feed).toHaveBeenCalledTimes(3);
    expect(result.current.failures).toBe(0);
    expect(result.current.feed.rev).toBe('3');
  });
  it('yields one frame between 8-page catch-up batches and compacts settled activities once per batch', async () => {
    const huge = 'z'.repeat(MAX_SETTLED_ACTIVITY_OUTPUT_CHARS + 128);
    let page = 0;
    const api = {
      feed: vi.fn<FeedSource['feed']>().mockImplementation(async () => {
        page += 1;
        const rev = String(page);
        return feedResponse({
          rev,
          more: page < 10,
          turns: page === 1 ? [turnView({ id: 'turn-done', rev: '1', state: 'completed' })] : [],
          activities: [activity({
            id: `act-${page}`,
            rev,
            order: rev,
            turn_id: 'turn-done',
            status: 'completed',
            output_preview: { text: huge, total_bytes: huge.length, truncated: false },
          })],
        });
      }),
      activity: vi.fn<FeedSource['activity']>(),
      activityDetail: vi.fn<FeedSource['activityDetail']>(),
    } satisfies FeedSource;
    const { result } = renderHook(() => useProjectFeed({ source: api, projectId: 'p', scope: 'main' }));
    await advance(0);
    expect(api.feed).toHaveBeenCalledTimes(DRAIN_BATCH_PAGES);
    expect(result.current.feed.activities['act-1'].output_preview?.text.length).toBe(MAX_SETTLED_ACTIVITY_OUTPUT_CHARS);
    expect(result.current.feed.activities['act-8'].output_preview?.truncated).toBe(true);
    await advance(DRAIN_YIELD_MS - 1);
    expect(api.feed).toHaveBeenCalledTimes(DRAIN_BATCH_PAGES);
    await advance(1);
    expect(api.feed).toHaveBeenCalledTimes(10);
    expect(result.current.feed.activities['act-10'].output_preview?.truncated).toBe(true);
  });
  it('pauses automatic polling on 401 until explicit retry', async () => {
    const authError = new ApiError('authentication_required', '连接密钥已失效', 401);
    const failed = vi.fn();
    const api = source(feedResponse({ rev: '1' }), authError, feedResponse({ rev: '2' }));
    const { result } = renderHook(() => useProjectFeed({ source: api, projectId: 'p', scope: 'main', onFailure: failed }));
    await advance(0);
    expect(api.feed).toHaveBeenCalledTimes(1);
    await advance(3000);
    expect(api.feed).toHaveBeenCalledTimes(2);
    expect(result.current.error?.status).toBe(401);
    expect(failed).toHaveBeenCalledTimes(1);
    await advance(60000);
    expect(api.feed).toHaveBeenCalledTimes(2);
    act(() => { result.current.retry(); });
    await advance(0);
    expect(api.feed).toHaveBeenCalledTimes(3);
    expect(result.current.error).toBeNull();
    expect(result.current.feed.rev).toBe('2');
  });
});

describe('push invalidation', () => {
  function pushed(...responses: FeedResponse[]) {
    const queue = [...responses];
    return streamingSource(async () => queue.length > 1 ? queue.shift()! : queue[0] ?? feedResponse());
  }
  async function flush() { await act(async () => { await settle(); }); }
  async function flushFrame() { await act(async () => { await settle(); await vi.advanceTimersByTimeAsync(16); await settle(); }); }

  it('reads at once for a newer counter, ignores known ones, and only polls as a safety net while live', async () => {
    const { source, latest } = pushed(running, running, idle);
    renderHook(() => useProjectFeed({ source, projectId: 'p', scope: 'main' }));
    await advance(0); expect(source.feed).toHaveBeenCalledTimes(1); expect(source.feedStream).toHaveBeenCalledTimes(1);
    // The first frame states the counter the page already has: nothing to read.
    latest().stream.send(invalidation('10')); await flushFrame(); expect(source.feed).toHaveBeenCalledTimes(1);
    latest().stream.send(invalidation('11')); await flushFrame();
    expect(source.feed).toHaveBeenCalledTimes(2); expect(source.feed).toHaveBeenLastCalledWith('p', { scope: 'main', since: '10' });
    // A running turn would poll every 700ms; with the stream live the timer waits 30s.
    await advance(STREAM_SAFETY_INTERVAL_MS - 1); expect(source.feed).toHaveBeenCalledTimes(2);
    await advance(1); expect(source.feed).toHaveBeenCalledTimes(3);
  });
  it('reads immediately when the stream drops and returns to the normal cadence until it is back', async () => {
    const failed = vi.fn();
    const { source, latest } = pushed(idle);
    renderHook(() => useProjectFeed({ source, projectId: 'p', scope: 'main', onFailure: failed }));
    await advance(0); latest().stream.send(READY); await flush();
    latest().stream.fail(); await flush();
    expect(source.feed).toHaveBeenCalledTimes(2); expect(source.feed).toHaveBeenLastCalledWith('p', { scope: 'main', since: '11' });
    // Reconnecting after 1s: the open itself is not a read, and polling continues every 3s meanwhile.
    await advance(1000); expect(source.feedStream).toHaveBeenCalledTimes(2); expect(source.feed).toHaveBeenCalledTimes(2);
    await advance(2000); expect(source.feed).toHaveBeenCalledTimes(3);
    latest().stream.send(READY); await flush();
    await advance(3000); expect(source.feed).toHaveBeenCalledTimes(4);
    await advance(STREAM_SAFETY_INTERVAL_MS - 1); expect(source.feed).toHaveBeenCalledTimes(4);
    expect(failed).not.toHaveBeenCalled();
  });
  it('keeps polling at the normal cadence when the stream is refused, without reporting a failure', async () => {
    const failed = vi.fn();
    const { source, refusals } = pushed(idle);
    refusals.push({ status: 429, code: 'stream_limit' });
    renderHook(() => useProjectFeed({ source, projectId: 'p', scope: 'main', onFailure: failed }));
    await advance(0); expect(source.feed).toHaveBeenCalledTimes(1);
    await advance(3000); expect(source.feed).toHaveBeenCalledTimes(2);
    await advance(3000); expect(source.feed).toHaveBeenCalledTimes(3);
    expect(failed).not.toHaveBeenCalled();
  });
  it('keeps a pending failure backoff when the stream drops', async () => {
    const { source, latest } = pushed(idle);
    renderHook(() => useProjectFeed({ source, projectId: 'p', scope: 'main' }));
    await advance(0); latest().stream.send(READY); await flush();
    source.feed.mockRejectedValueOnce(new ApiError('network_error', '无法连接本地服务。', 0));
    latest().stream.send(invalidation('12')); await flushFrame(); expect(source.feed).toHaveBeenCalledTimes(2);
    latest().stream.fail(); await flush(); expect(source.feed).toHaveBeenCalledTimes(2);
    await advance(3000); expect(source.feed).toHaveBeenCalledTimes(3);
  });
  it('shares one stream between the main and run scopes and aborts it with the last unmount', async () => {
    const { source, latest } = pushed(idle);
    const main = renderHook(() => useProjectFeed({ source, projectId: 'p', scope: 'main' }));
    const run = renderHook(() => useProjectFeed({ source, projectId: 'p', scope: { task: 't', run: 'r' } }));
    await advance(0); expect(source.feedStream).toHaveBeenCalledTimes(1); expect(source.feed).toHaveBeenCalledTimes(2);
    latest().stream.send(invalidation('30')); await flushFrame(); expect(source.feed).toHaveBeenCalledTimes(4);
    main.unmount(); expect(latest().signal.aborted).toBe(false);
    run.unmount(); await flush();
    expect(latest().signal.aborted).toBe(true); expect(latest().stream.cancelled).toHaveBeenCalled();
    await advance(STREAM_SAFETY_INTERVAL_MS * 2); expect(source.feedStream).toHaveBeenCalledTimes(1); expect(source.feed).toHaveBeenCalledTimes(4);
  });
  it('exposes streamStatus as live while the push stream delivers and disconnected when it drops', async () => {
    const { source, latest } = pushed(idle);
    const { result } = renderHook(() => useProjectFeed({ source, projectId: 'p', scope: 'main' }));
    await advance(0);
    expect(result.current.streamStatus).toBe('disconnected');
    latest().stream.send(READY);
    await flush();
    expect(result.current.streamStatus).toBe('live');
    latest().stream.fail();
    await flush();
    expect(result.current.streamStatus).toBe('disconnected');
  });
});

describe('history and source changes', () => {
  function deferred<T>() { let resolve!: (value: T) => void; let reject!: (error: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
  const window = feedResponse({ rev: '50', history_before: '1001', messages: [feedMessage({ id: 'new', sequence: '1010', rev: '50' })] });
  const older = feedResponse({ rev: '90', history_before: '700', messages: [feedMessage({ id: 'old', sequence: '800', rev: '12' })] });

  it('loads the previous window with `before=history_before` without moving the `since` cursor', async () => {
    const api = source(window, feedResponse({ rev: '50' }));
    const { result } = renderHook(() => useProjectFeed({ source: api, projectId: 'p', scope: 'main', limit: 100 }));
    await advance(0); expect(result.current.feed.history).toBe('1001');
    const page = deferred<FeedResponse>(); api.feed.mockReturnValueOnce(page.promise);
    act(() => { result.current.loadEarlier(); result.current.loadEarlier(); });
    expect(result.current.loadingEarlier).toBe(true); expect(api.feed).toHaveBeenCalledTimes(2);
    expect(api.feed).toHaveBeenLastCalledWith('p', { scope: 'main', before: '1001', limit: 100 });
    await act(async () => { page.resolve(older); });
    expect(result.current.loadingEarlier).toBe(false); expect(Object.keys(result.current.feed.messages).sort()).toEqual(['new', 'old']);
    expect(result.current.feed.history).toBe('700'); expect(result.current.feed.rev).toBe('50');
    await advance(3000); expect(api.feed).toHaveBeenLastCalledWith('p', { scope: 'main', since: '50', limit: 100 });
  });
  it('does nothing without a history cursor', async () => {
    const api = source(feedResponse({ rev: '5', history_before: null }));
    const { result } = renderHook(() => useProjectFeed({ source: api, projectId: 'p', scope: 'main' }));
    act(() => { result.current.loadEarlier(); }); await advance(0); expect(api.feed).toHaveBeenCalledTimes(1);
    act(() => { result.current.loadEarlier(); }); expect(api.feed).toHaveBeenCalledTimes(1); expect(result.current.loadingEarlier).toBe(false);
  });
  it('reports a failed history page through onFailure, keeps the records and the cursor for a retry', async () => {
    const failure = new ApiError('network_error', '无法连接本地服务。', 0); const failed = vi.fn();
    const api = source(window, feedResponse({ rev: '50' }));
    const { result } = renderHook(() => useProjectFeed({ source: api, projectId: 'p', scope: 'main', onFailure: failed }));
    await advance(0); api.feed.mockRejectedValueOnce(failure);
    await act(async () => { result.current.loadEarlier(); });
    expect(failed).toHaveBeenCalledWith(failure); expect(result.current.loadingEarlier).toBe(false); expect(result.current.error).toBeNull(); expect(result.current.earlierError).toBe(failure);
    expect(result.current.feed.history).toBe('1001'); expect(result.current.feed.messages.new).toBeDefined();
    api.feed.mockResolvedValueOnce(older); await act(async () => { result.current.loadEarlier(); });
    expect(result.current.feed.messages.old).toBeDefined(); expect(result.current.earlierError).toBeNull();
  });
  it('keeps shown records and continues from the same cursor when the source is replaced, discarding old responses', async () => {
    const first = source(window); const late = deferred<FeedResponse>();
    const { result, rerender } = renderHook(({ api }: { api: FeedSource }) => useProjectFeed({ source: api, projectId: 'p', scope: 'main' }), { initialProps: { api: first as FeedSource } });
    await advance(0); first.feed.mockReturnValueOnce(late.promise); await advance(3000); expect(first.feed).toHaveBeenCalledTimes(2);
    const second = source(feedResponse({ rev: '60', messages: [feedMessage({ id: 'renewed', rev: '60' })] }));
    rerender({ api: second });
    expect(result.current.loaded).toBe(true); expect(result.current.feed.messages.new).toBeDefined();
    await advance(0); expect(second.feed).toHaveBeenCalledWith('p', { scope: 'main', since: '50' });
    await act(async () => { late.resolve(feedResponse({ rev: '99', messages: [feedMessage({ id: 'stale-client', rev: '99' })] })); });
    expect(result.current.feed.messages['stale-client']).toBeUndefined(); expect(result.current.feed.messages.renewed).toBeDefined();
    expect(result.current.feed.rev).toBe('60'); expect(result.current.feed.history).toBe('1001');
  });
  it('drops a history page of a replaced source and clears its loading state', async () => {
    const first = source(window); const page = deferred<FeedResponse>();
    const { result, rerender } = renderHook(({ api }: { api: FeedSource }) => useProjectFeed({ source: api, projectId: 'p', scope: 'main' }), { initialProps: { api: first as FeedSource } });
    await advance(0); first.feed.mockReturnValueOnce(page.promise); act(() => { result.current.loadEarlier(); }); expect(result.current.loadingEarlier).toBe(true);
    const second = source(feedResponse({ rev: '50' })); rerender({ api: second }); await advance(0);
    expect(result.current.loadingEarlier).toBe(false);
    await act(async () => { page.resolve(older); }); expect(result.current.feed.messages.old).toBeUndefined();
    second.feed.mockResolvedValueOnce(older); await act(async () => { result.current.loadEarlier(); });
    expect(second.feed).toHaveBeenLastCalledWith('p', { scope: 'main', before: '1001' }); expect(result.current.feed.messages.old).toBeDefined();
  });
  it('keeps shown records while disabled and resumes from the same cursor', async () => {
    const api = source(window, feedResponse({ rev: '50' }));
    const { result, rerender } = renderHook(({ enabled }) => useProjectFeed({ source: api, projectId: 'p', scope: 'main', enabled }), { initialProps: { enabled: true } });
    await advance(0); rerender({ enabled: false }); await advance(10000);
    expect(api.feed).toHaveBeenCalledTimes(1); expect(result.current.feed.messages.new).toBeDefined(); expect(result.current.loaded).toBe(true);
    act(() => { result.current.loadEarlier(); result.current.refresh(); }); expect(api.feed).toHaveBeenCalledTimes(1);
    rerender({ enabled: true }); await advance(0); expect(api.feed).toHaveBeenLastCalledWith('p', { scope: 'main', since: '50' });
  });
});

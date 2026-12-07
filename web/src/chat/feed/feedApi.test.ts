import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../../api';
import { error, json } from '../../test/fixtures';
import { feedDiff, mainFeed } from '../../test/feedFixtures';
import { activityDetailPath, activityPath, feedPath, feedStreamPath, type FeedSource } from './feedApi';

describe('feed endpoints', () => {
  it('builds the contract query for each scope without leaking task/run into the main scope', () => {
    expect(feedPath('project one', { scope: 'main' })).toBe('/projects/project%20one/feed?scope=main');
    expect(feedPath('p', { scope: 'main', since: '1842', limit: 200 })).toBe('/projects/p/feed?scope=main&since=1842&limit=200');
    expect(feedPath('p', { scope: { task: 'task/1', run: 'run 1' }, since: null })).toBe('/projects/p/feed?scope=run&task=task%2F1&run=run+1');
    expect(activityPath('p', 'act:turn-1:toolu_01')).toBe('/projects/p/activities/act%3Aturn-1%3Atoolu_01');
    expect(activityDetailPath('p', 'a', 'd/1')).toBe('/projects/p/activities/a/details/d%2F1');
  });
  it('asks for older history with `before`, never together with `since`', () => {
    expect(feedPath('p', { scope: 'main', before: '1201' })).toBe('/projects/p/feed?scope=main&before=1201');
    expect(feedPath('p', { scope: { task: 't', run: 'r' }, before: '9', limit: 50 })).toBe('/projects/p/feed?scope=run&task=t&run=r&before=9&limit=50');
    expect(feedPath('p', { scope: 'main', since: '7', before: '3' })).toBe('/projects/p/feed?scope=main&since=7');
    expect(feedPath('p', { scope: 'main', since: null, before: null })).toBe('/projects/p/feed?scope=main');
  });
  it('is served by ApiClient with the same authenticated, uncached, credential-free GET', async () => {
    const transport = vi.fn<typeof fetch>().mockResolvedValue(json(mainFeed));
    const source: FeedSource = new ApiClient('secret', transport);
    await expect(source.feed('p', { scope: 'main', since: '7' })).resolves.toEqual(mainFeed);
    const [url, init] = transport.mock.calls[0];
    expect(url).toBe('/api/v1/projects/p/feed?scope=main&since=7');
    expect(init).toMatchObject({ method: 'GET', headers: { Authorization: 'Bearer secret' }, cache: 'no-store', credentials: 'omit' });
    expect(init?.signal).toBeInstanceOf(AbortSignal); expect(init?.body).toBeUndefined();
  });
  it('reads activity and detail endpoints', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => json(feedDiff));
    const client = new ApiClient('k', transport);
    await client.activity('p', 'a'); await expect(client.activityDetail('p', 'a', 'd1')).resolves.toEqual(feedDiff);
    expect(transport.mock.calls.map(([url]) => url)).toEqual(['/api/v1/projects/p/activities/a', '/api/v1/projects/p/activities/a/details/d1']);
  });
  it('maps contract errors, unreadable bodies and network failures to ApiError', async () => {
    const failing = new ApiClient('k', vi.fn<typeof fetch>().mockResolvedValue(error('invalid_request', 400)));
    await expect(failing.feed('p', { scope: 'main' })).rejects.toMatchObject({ code: 'invalid_request', status: 400, message: '服务错误：invalid_request' });
    const bare = new ApiClient('k', vi.fn<typeof fetch>().mockResolvedValue(json({}, 404)));
    await expect(bare.activity('p', 'missing')).rejects.toMatchObject({ code: 'request_failed', status: 404 });
    const garbled = new ApiClient('k', vi.fn<typeof fetch>().mockResolvedValue(new Response('<html>', { status: 502 })));
    await expect(garbled.feed('p', { scope: 'main' })).rejects.toMatchObject({ code: 'invalid_response', status: 502 });
    const offline = new ApiClient('k', vi.fn<typeof fetch>().mockRejectedValue(new TypeError('offline')));
    const failure: unknown = await offline.feed('p', { scope: 'main' }).catch((value: unknown) => value);
    expect(failure).toBeInstanceOf(ApiError); expect((failure as ApiError).code).toBe('network_error'); expect((failure as ApiError).uncertain).toBe(true);
  });
});

describe('feed push stream', () => {
  const events = () => new Response(new ReadableStream<Uint8Array>(), { headers: { 'Content-Type': 'text/event-stream; charset=utf-8' } });
  it('sends the token and the known counter only in headers, with no timeout of its own', async () => {
    vi.useFakeTimers();
    try {
      const transport = vi.fn<typeof fetch>().mockImplementation(async () => events());
      const client = new ApiClient('secret', transport); const controller = new AbortController();
      const body = await client.feedStream('project one', { lastEventId: '1842', signal: controller.signal });
      expect(body).toBeInstanceOf(ReadableStream);
      const [url, init] = transport.mock.calls[0];
      expect(feedStreamPath('project one')).toBe('/projects/project%20one/feed/stream');
      expect(url).toBe('/api/v1/projects/project%20one/feed/stream'); expect(String(url)).not.toContain('secret');
      expect(init).toMatchObject({ method: 'GET', headers: { Authorization: 'Bearer secret', Accept: 'text/event-stream', 'Last-Event-ID': '1842' }, cache: 'no-store', credentials: 'omit' });
      expect(init?.signal).toBe(controller.signal);
      await vi.advanceTimersByTimeAsync(60000); expect(controller.signal.aborted).toBe(false);
      await client.feedStream('p', { lastEventId: null, signal: controller.signal });
      expect(transport.mock.calls[1][1]?.headers).not.toHaveProperty('Last-Event-ID');
    } finally { vi.useRealTimers(); }
  });
  it('rejects refusals, unreadable answers and network failures with their status', async () => {
    const signal = new AbortController().signal;
    const open = (response: Response | Error) => new ApiClient('k', vi.fn<typeof fetch>().mockImplementation(async () => { if (response instanceof Error) throw response; return response; })).feedStream('p', { lastEventId: null, signal });
    await expect(open(error('stream_limit', 429))).rejects.toMatchObject({ code: 'stream_limit', status: 429, message: '服务错误：stream_limit' });
    await expect(open(new Response('<html>', { status: 503 }))).rejects.toMatchObject({ code: 'request_failed', status: 503 });
    await expect(open(new TypeError('offline'))).rejects.toMatchObject({ code: 'network_error', status: 0 });
    let cancelled = false;
    const notEvents = new Response(new ReadableStream<Uint8Array>({ cancel() { cancelled = true; } }), { headers: { 'Content-Type': 'application/json' } });
    await expect(open(notEvents)).rejects.toMatchObject({ code: 'invalid_response', status: 0 });
    expect(cancelled).toBe(true);
    await expect(open(new Response(null, { status: 200, headers: { 'Content-Type': 'text/event-stream' } }))).rejects.toMatchObject({ code: 'invalid_response' });
  });
});

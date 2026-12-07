import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError, asApiError, newId, readToken, saveToken } from './api';
import { error, json, requirements, task, workspace } from './test/fixtures';

describe('authenticated API client', () => {
  it('extracts the fragment token, immediately removes it, and stores only per-tab', () => {
    window.history.replaceState(null, '', '/?view=tasks#token=abc%2F123');
    expect(readToken()).toBe('abc/123'); expect(location.hash).toBe(''); expect(location.search).toBe('?view=tasks');
    expect(readToken()).toBe('abc/123'); expect(localStorage.length).toBe(0);
    saveToken(''); expect(readToken()).toBe('');
  });
  it('keeps connection possible with disabled session storage', () => {
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new Error('denied'); });
    window.history.replaceState(null, '', '/#token=memory-only');
    expect(readToken()).toBe('memory-only'); expect(location.hash).toBe('');
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => { throw new Error('denied'); });
    expect(readToken()).toBe('');
  });
  it('authenticates GET and POST with encoded IDs and keyset cursors', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => json(workspace));
    const api = new ApiClient('private-key', transport);
    await api.workspace(); await api.tasks('a/b?中文'); await api.task('a/b?中文'); await api.audit('a/b?中文', '18446744073709551615'); await api.sessions('s/?');
    await api.create({ command_id: 'c', task_id: 't', requirements });
    await api.command('a/b?中文', { command_id: 'c2', expected_version: '18446744073709551615', action: { type: 'resume' } });
    expect(transport.mock.calls.map(call => call[0])).toEqual([
      '/api/v1/workspace', '/api/v1/tasks?limit=50&after=a%2Fb%3F%E4%B8%AD%E6%96%87', '/api/v1/tasks/a%2Fb%3F%E4%B8%AD%E6%96%87',
      '/api/v1/tasks/a%2Fb%3F%E4%B8%AD%E6%96%87/audit?limit=50&after=18446744073709551615', '/api/v1/sessions?limit=50&after=s%2F%3F',
      '/api/v1/tasks', '/api/v1/tasks/a%2Fb%3F%E4%B8%AD%E6%96%87/commands',
    ]);
    for (const [, init] of transport.mock.calls) expect(init).toMatchObject({ headers: expect.objectContaining({ Authorization: 'Bearer private-key' }), cache: 'no-store', credentials: 'omit' });
    expect(transport.mock.calls[5][1]).toMatchObject({ method: 'POST', body: JSON.stringify({ command_id: 'c', task_id: 't', requirements }) });
  });
  it('preserves the browser global receiver for native fetch', async () => {
    const browserFetch = vi.spyOn(globalThis, 'fetch').mockImplementation(function (this: unknown) {
      if (this !== globalThis) throw new TypeError('Illegal invocation');
      return Promise.resolve(json(workspace));
    });
    expect(await new ApiClient('key').workspace()).toEqual(workspace);
    expect(browserFetch).toHaveBeenCalledTimes(1);
  });
  it('addresses service lifecycle independently of the selected project and preserves its exact scope', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => json({ phase: 'stopping' }, 202));
    const api = new ApiClient('launch-key', transport).forProject('current-project');
    const body = { command_id: 'shutdown/a?', service_id: 'this-boot', expected_version: '18446744073709551615', project_ids: ['first', 'second'] };
    await api.service(); await api.shutdown(body); await api.finishShutdown(body.command_id, { service_id: 'this-boot', acknowledge_unconfirmed: false }); await api.retryShutdown(body.command_id, { service_id: 'this-boot' });
    expect(transport.mock.calls.map(([path]) => path)).toEqual(['/api/v1/service', '/api/v1/service/shutdown', '/api/v1/service/shutdown/shutdown%2Fa%3F/finish', '/api/v1/service/shutdown/shutdown%2Fa%3F/retry']);
    expect(transport.mock.calls[1][1]).toMatchObject({ method: 'POST', body: JSON.stringify(body) });
    expect(transport.mock.calls[2][1]).toMatchObject({ method: 'POST', body: JSON.stringify({ service_id: 'this-boot', acknowledge_unconfirmed: false }) });
    expect(transport.mock.calls[3][1]).toMatchObject({ method: 'POST', body: JSON.stringify({ service_id: 'this-boot' }) });
    for (const [, init] of transport.mock.calls) expect(init).toMatchObject({ headers: expect.objectContaining({ Authorization: 'Bearer launch-key' }), credentials: 'omit', cache: 'no-store' });
  });
  it('retains error codes and classifies uncertain write outcomes', async () => {
    const api = new ApiClient('k', vi.fn<typeof fetch>().mockResolvedValue(error('version_conflict', 409)));
    await expect(api.task('one')).rejects.toMatchObject({ code: 'version_conflict', status: 409, uncertain: false });
    const offline = new ApiClient('k', vi.fn<typeof fetch>().mockRejectedValue(new TypeError('fetch failed')));
    await expect(offline.create({ command_id: 'c', task_id: 't', requirements })).rejects.toMatchObject({ code: 'network_error', uncertain: true });
    expect(new ApiError('busy', 'busy', 503).uncertain).toBe(true);
    const known = new ApiError('forbidden', 'no', 403); expect(asApiError(known)).toBe(known);
  });
  it('does not treat invalid JSON or failed responses as success', async () => {
    const invalid = new ApiClient('k', vi.fn<typeof fetch>().mockResolvedValue(new Response('html', { status: 200 })));
    await expect(invalid.task('t')).rejects.toMatchObject({ code: 'invalid_response', uncertain: true });
    const forbidden = new ApiClient('k', vi.fn<typeof fetch>().mockResolvedValue(new Response('html', { status: 403 })));
    await expect(forbidden.workspace()).rejects.toMatchObject({ status: 403, uncertain: false });
    const missing = new ApiClient('k', vi.fn<typeof fetch>().mockResolvedValue(json({}, 400)));
    await expect(missing.workspace()).rejects.toMatchObject({ code: 'request_failed', status: 400 });
  });
  it('preserves versions as strings and creates unique request IDs', async () => {
    const value = task({ version: '18446744073709551615' });
    expect((await new ApiClient('k', vi.fn<typeof fetch>().mockResolvedValue(json(value))).task('t')).version).toBe(value.version);
    expect(newId('command')).toMatch(/^command-/); expect(newId('task')).not.toBe(newId('task'));
  });
  it('bounds a stalled request without claiming that a mutation was rejected', async () => {
    vi.useFakeTimers();
    const transport = vi.fn<typeof fetch>().mockImplementation((_input, init) => new Promise((_resolve, reject) => {
      init!.signal!.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')));
    }));
    const pending = new ApiClient('k', transport).create({ command_id: 'c', task_id: 't', requirements });
    const result = expect(pending).rejects.toMatchObject({ code: 'request_timeout', uncertain: true });
    await vi.advanceTimersByTimeAsync(12000); await result; vi.useRealTimers();
  });
});

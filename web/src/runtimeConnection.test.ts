import { afterEach, describe, expect, it, vi } from 'vitest';
import { renderHook, act } from '@testing-library/react';
import { ApiClient, readLaunchToken, readToken, saveToken } from './api';
import { AgentConfigApi } from './settings/api';
import { AutomationsApi } from './automations/api';
import { TeamPresetsApi } from './teams/api';
import { MagpieAndAccountsApi } from './settings/magpieAndAccountsApi';
import { BrowserApi } from './browser/browserApi';
import {
  applyDesktopConnectionState,
  getRuntimeConnection,
  resolveApiUrl,
  resolveSandboxUrl,
  setRuntimeConnection,
  subscribeRuntimeConnection,
  useRuntimeConnection,
} from './runtimeConnection';
import { json, workspace } from './test/fixtures';

function resetConnection() {
  setRuntimeConnection({
    mode: 'browser',
    apiOrigin: '',
    token: '',
    serviceId: null,
    desktopState: null,
  });
}

afterEach(() => {
  delete window.__TAURI_INTERNALS__;
  window.sessionStorage.clear();
  window.localStorage.clear();
  window.history.replaceState(null, '', '/');
  resetConnection();
  vi.restoreAllMocks();
});

describe('runtimeConnection store and URL resolvers', () => {
  it('defaults to browser mode with relative API paths and notifies subscribers only on changes', () => {
    const listener = vi.fn();
    const unsub = subscribeRuntimeConnection(listener);
    const first = getRuntimeConnection();
    expect(first).toEqual({
      mode: 'browser',
      apiOrigin: '',
      token: '',
      serviceId: null,
      desktopState: null,
    });
    expect(resolveApiUrl('/api/v1/workspace')).toBe('/api/v1/workspace');
    expect(resolveApiUrl('api/v1/workspace')).toBe('api/v1/workspace');

    setRuntimeConnection({ mode: 'browser', apiOrigin: '', token: '' });
    expect(getRuntimeConnection()).toBe(first);
    expect(listener).not.toHaveBeenCalled();

    setRuntimeConnection({ token: 'abc' });
    expect(listener).toHaveBeenCalledTimes(1);
    expect(getRuntimeConnection().token).toBe('abc');
    unsub();
  });

  it('tracks desktop connection lifecycle transitions while preserving context across recovering and ended', () => {
    const { result } = renderHook(() => useRuntimeConnection());

    act(() => {
      applyDesktopConnectionState({
        state: 'connecting',
        title: '正在打开工作台',
        message: '正在启动本地服务。',
      });
    });
    expect(result.current.mode).toBe('desktop');
    expect(result.current.desktopState?.state).toBe('connecting');

    act(() => {
      applyDesktopConnectionState({
        state: 'connected',
        apiOrigin: 'http://127.0.0.1:43123///',
        token: 'desktop-mem-token',
        serviceId: 'svc-1',
        mode: 'owned',
      });
    });
    expect(result.current).toEqual({
      mode: 'desktop',
      apiOrigin: 'http://127.0.0.1:43123',
      token: 'desktop-mem-token',
      serviceId: 'svc-1',
      desktopState: {
        state: 'connected',
        apiOrigin: 'http://127.0.0.1:43123',
        token: 'desktop-mem-token',
        serviceId: 'svc-1',
        mode: 'owned',
      },
    });
    expect(resolveApiUrl('/api/v1/projects')).toBe('http://127.0.0.1:43123/api/v1/projects');
    expect(resolveApiUrl('api/v1/projects')).toBe('http://127.0.0.1:43123/api/v1/projects');
    expect(resolveApiUrl('/api/v1/projects', 'http://127.0.0.1:50000/')).toBe('http://127.0.0.1:50000/api/v1/projects');
    expect(resolveApiUrl('/api/v1/projects', '')).toBe('/api/v1/projects');

    // Recovering keeps existing apiOrigin/token/serviceId intact so workbench does not lose drafts.
    act(() => {
      applyDesktopConnectionState({
        state: 'recovering',
        previousServiceId: 'svc-1',
        title: '正在恢复本地服务',
        message: '请稍候…',
      });
    });
    expect(result.current.apiOrigin).toBe('http://127.0.0.1:43123');
    expect(result.current.token).toBe('desktop-mem-token');
    expect(result.current.serviceId).toBe('svc-1');
    expect(result.current.desktopState?.state).toBe('recovering');

    // Ended preserves apiOrigin/token and carries serviceId for LabLifecycle.
    act(() => {
      applyDesktopConnectionState({
        state: 'ended',
        serviceId: 'svc-1',
        code: '0',
        title: '后台已结束',
        message: '页面保留。',
      });
    });
    expect(result.current.serviceId).toBe('svc-1');
    expect(result.current.desktopState?.state).toBe('ended');
  });

  it('strictly validates and resolves sandbox HTML URLs against the active origin', () => {
    const fallbackOrigin = window.location.origin;
    expect(resolveSandboxUrl('/sandbox/html/render_123-ABC')).toBe(`${fallbackOrigin}/sandbox/html/render_123-ABC`);

    applyDesktopConnectionState({
      state: 'connected',
      apiOrigin: 'http://127.0.0.1:45678/',
      token: 'tok',
      serviceId: 'svc-2',
      mode: 'owned',
    });
    expect(resolveSandboxUrl('/sandbox/html/abc_123-XYZ')).toBe('http://127.0.0.1:45678/sandbox/html/abc_123-XYZ');
    expect(resolveSandboxUrl('/sandbox/html/abc_123', 'http://127.0.0.1:49999/')).toBe('http://127.0.0.1:49999/sandbox/html/abc_123');

    for (const invalid of [
      '',
      '/sandbox/html/',
      '/sandbox/html/a/b',
      '/sandbox/html/a?x=1',
      '/sandbox/html/a#frag',
      '/sandbox/html/../secret',
      '//evil.example/sandbox/html/abc',
      'https://evil.example/sandbox/html/abc',
      '/api/v1/sandbox/html/abc',
    ]) {
      expect(resolveSandboxUrl(invalid)).toBeNull();
    }
    expect(resolveSandboxUrl('/sandbox/html/valid', 'http://127.0.0.1:45678/extra')).toBeNull();
    expect(resolveSandboxUrl('/sandbox/html/valid', 'javascript:alert(1)')).toBeNull();
  });

  it('keeps Desktop tokens strictly in memory without touching sessionStorage, localStorage, or URL hash', () => {
    window.history.replaceState(null, '', '/#token=ignored-in-desktop');
    applyDesktopConnectionState({
      state: 'connected',
      apiOrigin: 'http://127.0.0.1:41234',
      token: 'mem-secret',
      serviceId: 'svc-mem',
      mode: 'owned',
    });

    expect(readLaunchToken()).toBeNull();
    expect(window.location.hash).toBe('#token=ignored-in-desktop');
    expect(readToken()).toBe('mem-secret');

    saveToken('rotated-mem-secret');
    expect(readToken()).toBe('rotated-mem-secret');
    expect(window.sessionStorage.length).toBe(0);
    expect(window.localStorage.length).toBe(0);
  });

  it('routes all 6 API clients cross-origin via runtimeConnection or explicit apiOrigin while staying backward-compatible', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async (input) => {
      const url = String(input);
      if (url.includes('/workspace-file')) {
        return new Response('ok', {
          status: 200,
          headers: {
            'content-type': 'text/plain',
            'content-length': '2',
            'x-prismlab-file-path': encodeURIComponent('notes.txt'),
            'x-prismlab-file-name': encodeURIComponent('notes.txt'),
            'x-prismlab-read-at-ms': '100',
          },
        });
      }
      if (url.includes('/stream')) {
        return new Response(new ReadableStream(), {
          status: 200,
          headers: { 'content-type': 'text/event-stream' },
        });
      }
      if (url.includes('/conversations/c1') && url.endsWith('/conversations/c1')) {
        return json({ deleted: true, project_id: 'p1', conversation_id: 'c1', remaining_conversation_ids: [] });
      }
      return json({ ...workspace, items: [], runs: [], available: true, running: false, tabs: [], path: 'attachments/a.txt', bytes: 3 });
    });

    // Browser mode: relative paths unchanged
    const browserApi = new ApiClient('tok', transport);
    expect(browserApi.baseUrl).toBe('/api/v1');
    await browserApi.workspace();
    expect(transport.mock.calls.at(-1)?.[0]).toBe('/api/v1/workspace');

    // Desktop mode: dynamic runtimeConnection origin applies automatically to all 6 clients
    applyDesktopConnectionState({
      state: 'connected',
      apiOrigin: 'http://127.0.0.1:44111/',
      token: 'desktop-tok',
      serviceId: 'svc-api',
      mode: 'owned',
    });

    const api = new ApiClient('desktop-tok', transport);
    expect(api.baseUrl).toBe('http://127.0.0.1:44111/api/v1');
    const scoped = api.forProject('p1').forConversation('p1', 'c1');
    expect(scoped.baseUrl).toBe('http://127.0.0.1:44111/api/v1');
    await scoped.workspace();
    await scoped.uploadAttachment('p1', new Blob(['abc']), 'a.txt');
    await scoped.workspaceFile('p1', 'notes.txt');
    await scoped.materialContent('p1', 'm1', '1');
    await scoped.feedStream('p1', { lastEventId: null, signal: new AbortController().signal });
    await api.deleteConversation('p1', 'c1');

    const agentConfig = new AgentConfigApi('desktop-tok', transport);
    await agentConfig.catalog();

    const automations = new AutomationsApi('desktop-tok', transport);
    await automations.list();

    const teamPresets = new TeamPresetsApi('desktop-tok', transport);
    await teamPresets.list();

    const magpie = new MagpieAndAccountsApi('desktop-tok', transport);
    await magpie.detectMagpie();

    const browser = new BrowserApi('p1', 'c1', undefined, transport);
    await browser.status();
    await browser.stream({ signal: new AbortController().signal });

    const calledUrls = transport.mock.calls.slice(1).map(([url]) => String(url));
    for (const url of calledUrls) {
      expect(url.startsWith('http://127.0.0.1:44111/api/v1/')).toBe(true);
    }

    // Explicit apiOrigin override takes precedence over runtimeConnection
    const overrideApi = new ApiClient('k', transport, undefined, undefined, 'http://127.0.0.1:49999/');
    expect(overrideApi.baseUrl).toBe('http://127.0.0.1:49999/api/v1');
    await overrideApi.forProject('p2').workspace();
    expect(transport.mock.calls.at(-1)?.[0]).toBe('http://127.0.0.1:49999/api/v1/projects/p2');

    const overrideBrowser = new BrowserApi('p2', null, 'k', transport, 'http://127.0.0.1:49999');
    await overrideBrowser.status();
    expect(transport.mock.calls.at(-1)?.[0]).toBe('http://127.0.0.1:49999/api/v1/projects/p2/browser/status');
  });
});

import { describe, expect, it, vi } from 'vitest';
import { json } from '../test/fixtures';
import { SECRET } from '../test/agentConfigFixtures';
import { AgentConfigApi, AgentConfigError, asConfigError, isExecutablePickerUnsupportedError } from './api';
import { resultUnknown } from './useWrite';

describe('agent-config API client', () => {
  it('uses the user connection, no-store and the exact routes with encoded identities', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => json({ items: [] }));
    const api = new AgentConfigApi('token', transport);
    await api.catalog(); await api.presets(); await api.channels(); await api.applied('claude'); await api.detections();
    await api.putChannel('a/b', { command_id: 'c', expected_version: '0', name: 'n', preset_id: null, provider_label: 'p', protocol: 'openai-responses', base_url: 'https://x.example/v1', auth: 'bearer', key: { op: 'set', value: SECRET }, models: [], default_model: null, allow_loopback_http: false });
    await api.deleteChannel('a/b', { command_id: 'd', expected_version: '1' });
    await api.preview('codex', { action: 'restore', expected_version: '2' });
    await api.apply('claude', { command_id: 'e', expected_version: '1', preview_id: 'p', confirm_native_write: true });
    await api.restore('claude', { command_id: 'f', expected_version: '2', preview_id: 'q', confirm_native_write: true });
    await api.release('codex', { command_id: 'g', expected_version: '3', confirm_release: true });
    await api.scan({ command_id: 'h', probe_versions: false });
    await api.checkPreview({ channel_id: 'a', channel_version: '1', kind: 'models', runtime: null, source: null, model: null });
    await api.runCheck({ command_id: 'i', expected_version: '1', request: { channel_id: 'a', channel_version: '1', kind: 'local_conditions', runtime: null, source: null, model: null }, preview_id: null, confirm_network: false, confirm_possible_charge: false });
    await api.check('check/?'); await api.operation('op/?');
    const calls = transport.mock.calls.map(([path, init]) => `${init?.method} ${String(path)}`);
    expect(calls).toEqual([
      'GET /api/v1/agent-config/catalog', 'GET /api/v1/agent-config/presets', 'GET /api/v1/agent-config/channels', 'GET /api/v1/agent-config/agents/claude/applied', 'GET /api/v1/agent-config/detections',
      'PUT /api/v1/agent-config/channels/a%2Fb', 'POST /api/v1/agent-config/channels/a%2Fb/delete', 'POST /api/v1/agent-config/agents/codex/preview',
      'POST /api/v1/agent-config/agents/claude/apply', 'POST /api/v1/agent-config/agents/claude/restore', 'POST /api/v1/agent-config/agents/codex/release',
      'POST /api/v1/agent-config/detections/scan', 'POST /api/v1/agent-config/checks/preview', 'POST /api/v1/agent-config/checks',
      'GET /api/v1/agent-config/checks/check%2F%3F', 'GET /api/v1/agent-config/operations/op%2F%3F',
    ]);
    for (const [path, init] of transport.mock.calls) {
      expect(init).toMatchObject({ cache: 'no-store', credentials: 'omit', headers: expect.objectContaining({ Authorization: 'Bearer token' }) });
      expect(String(path)).not.toContain(SECRET);
    }
    expect(JSON.parse(String(transport.mock.calls[5][1]?.body)).key).toEqual({ op: 'set', value: SECRET });
  });

  it('keeps the non-sensitive reason of an unavailable service and never echoes a request into an error', async () => {
    const transport = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(json({ error: { code: 'agent_config_unavailable', message: '初始化失败', reason: 'acl_unavailable' } }, 503))
      .mockResolvedValueOnce(json({ error: { code: 'invalid_config', message: '配置请求格式或字段不符合要求。' } }, 400))
      .mockResolvedValueOnce(new Response('not json', { status: 502 }))
      .mockResolvedValueOnce(json({ error: {} }, 500))
      .mockRejectedValueOnce(new TypeError('offline'));
    const api = new AgentConfigApi('token', transport);
    await expect(api.channels()).rejects.toMatchObject({ code: 'agent_config_unavailable', status: 503, reason: 'acl_unavailable' });
    const invalid = await api.putChannel('a', { command_id: 'c', expected_version: '0', name: 'n', preset_id: null, provider_label: 'p', protocol: 'openai-chat', base_url: 'https://x.example', auth: 'bearer', key: { op: 'set', value: SECRET }, models: [], default_model: null, allow_loopback_http: false }).then(() => null, (error: AgentConfigError) => error);
    expect(invalid).toBeInstanceOf(AgentConfigError); expect(invalid!.message).not.toContain(SECRET); expect(invalid!.reason).toBeUndefined();
    await expect(api.catalog()).rejects.toMatchObject({ code: 'invalid_response', status: 502 });
    await expect(api.presets()).rejects.toMatchObject({ code: 'request_failed', status: 500 });
    await expect(api.detections()).rejects.toMatchObject({ code: 'network_error', status: 0 });
  });

  it('times out a stalled request as an unknown result', async () => {
    vi.useFakeTimers();
    const transport = vi.fn<typeof fetch>().mockImplementation((_, init) => new Promise((_, reject) => init?.signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')))));
    const pending = new AgentConfigApi('token', transport).channels().then(() => null, (error: AgentConfigError) => error);
    await vi.advanceTimersByTimeAsync(12_000); const error = await pending; vi.useRealTimers();
    expect(error!.code).toBe('network_error'); expect(resultUnknown(error!)).toBe(true);
  });

  it('handles HTTP 413 payload_too_large and reads browser environment status', async () => {
    const transport = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(new Response('Payload Too Large', { status: 413 }))
      .mockResolvedValueOnce(json({
        detected: true,
        executable_name: 'chrome.exe',
        executable_path: 'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe',
        custom_path_override: false,
        allowed_origins_configured: false,
        tool_count: 12,
      }));
    const api = new AgentConfigApi('token', transport);
    await expect(api.channels()).rejects.toMatchObject({
      code: 'payload_too_large',
      status: 413,
      message: '请求内容过大，请精简模型数量或配置项后重试。',
    });
    const env = await api.browserEnvironment();
    expect(env).toMatchObject({ detected: true, executable_name: 'chrome.exe', tool_count: 12 });
    expect(String(transport.mock.calls[1][0])).toBe('/api/v1/browser/environment');
  });

  it('classifies only results that may have been committed as unknown', () => {
    expect(resultUnknown(new AgentConfigError('storage_unavailable', 'x', 503))).toBe(true);
    expect(resultUnknown(new AgentConfigError('network_error', 'x', 0))).toBe(true);
    for (const code of ['agent_config_starting', 'agent_config_unavailable', 'agent_config_not_configured', 'busy']) expect(resultUnknown(new AgentConfigError(code, 'x', 503))).toBe(false);
    expect(resultUnknown(new AgentConfigError('version_conflict', 'x', 409))).toBe(false);
    expect(asConfigError(new AgentConfigError('busy', 'x', 503)).code).toBe('busy'); expect(asConfigError(new Error('boom')).code).toBe('network_error');
  });

  it('queries executable picker capability and classifies unsupported picker errors without hiding busy errors', async () => {
    const transport = vi.fn<typeof fetch>().mockResolvedValueOnce(json({ supported: false }));
    const api = new AgentConfigApi('token', transport);
    expect(await api.executablePickerSupport()).toEqual({ supported: false });
    expect(String(transport.mock.calls[0][0])).toBe('/api/v1/agent-config/executable-picker');
    expect(transport.mock.calls[0][1]?.method).toBe('GET');

    expect(isExecutablePickerUnsupportedError(new AgentConfigError('executable_picker_unsupported', 'x', 409))).toBe(true);
    expect(isExecutablePickerUnsupportedError(new AgentConfigError('request_failed', 'x', 409))).toBe(true);
    expect(isExecutablePickerUnsupportedError(new AgentConfigError('not_found', 'x', 404))).toBe(true);
    expect(isExecutablePickerUnsupportedError(new AgentConfigError('not_implemented', 'x', 501))).toBe(true);
    expect(isExecutablePickerUnsupportedError(new AgentConfigError('unsupported', 'x', 400))).toBe(true);
    expect(isExecutablePickerUnsupportedError(new AgentConfigError('not_supported', 'x', 400))).toBe(true);
    expect(isExecutablePickerUnsupportedError(new AgentConfigError('executable_picker_busy', 'busy', 409))).toBe(false);
    expect(isExecutablePickerUnsupportedError(new AgentConfigError('service_stopping', 'stopping', 409))).toBe(false);
    expect(isExecutablePickerUnsupportedError(new AgentConfigError('network_error', 'offline', 0))).toBe(false);
  });
});

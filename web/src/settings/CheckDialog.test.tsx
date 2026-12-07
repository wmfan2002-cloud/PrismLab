import { act, fireEvent, render, renderHook, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { json } from '../test/fixtures';
import { agentConfigBackend, errorResponse } from '../test/agentConfigFixtures';
import type { CheckView, ChannelWrite } from './types';
import ChannelSettings from './ChannelSettings';
import { useOperationPoll } from './usePoll';
import { selectAgent } from '../test/agentSelect';

function setup(prepare?: (backend: ReturnType<typeof agentConfigBackend>) => void) {
  const backend = agentConfigBackend(); prepare?.(backend); vi.stubGlobal('fetch', backend.transport);
  render(<ChannelSettings token="key" connected/>); return backend;
}
async function openCheck() {
  fireEvent.click(await screen.findByRole('tab', { name: '模型与服务商' }));
  fireEvent.click(await screen.findByRole('tab', { name: 'API 渠道' }));
  fireEvent.click(await screen.findByRole('button', { name: '测试连通 合成 Anthropic' }));
  return screen.findByRole('dialog', { name: '测试渠道 · 合成 Anthropic' });
}
const checks = (state: ReturnType<typeof agentConfigBackend>['state']) => state.requests.filter(request => request.path === '/checks');
afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers(); });

describe('connectivity checks', () => {
  it('runs the local check without network confirmation and never presents unknown conditions as success', async () => {
    const { state } = setup(backend => { backend.state.checkOutcome = view => ({ ...view, state: 'failed', code: 'conditions_unknown', elapsed_ms: 3, local_conditions: [{ code: 'channel_fields', status: 'passed' }, { code: 'native_protocol', status: 'passed' }, { code: 'authentication_validity', status: 'unknown' }] }); });
    const dialog = await openCheck(); expect(within(dialog).getByText(/渠道版本 v1/)).toBeVisible(); expect(state.requests.some(request => request.path.startsWith('/checks'))).toBe(false);
    selectAgent('核对的 Agent', 'claude'); expect(within(dialog).getByRole('combobox', { name: '核对的 Agent' }).querySelector('[data-runtime="claude"] img')).not.toBeNull(); expect(checks(state)).toHaveLength(0); fireEvent.change(within(dialog).getByRole('combobox', { name: '配置来源' }), { target: { value: 'private_login' } });
    fireEvent.click(within(dialog).getByRole('button', { name: '运行本地检查' }));
    expect(await within(dialog).findByText('未发现阻断', {}, { timeout: 3000 })).toBeVisible(); expect(within(dialog).getByText('认证是否有效')).toBeVisible();
    expect(document.activeElement).toContainElement(within(dialog).getByText('未发现阻断')); expect(within(dialog).getByText('登录与实际启动情况尚未核对。')).toBeVisible();
    expect(checks(state)[0].body).toMatchObject({ preview_id: null, confirm_network: false, confirm_possible_charge: false, request: { kind: 'local_conditions', runtime: 'claude', source: 'private_login', model: null } });
    expect(state.requests.some(request => request.path === '/checks/preview')).toBe(false);
    const reads = state.requests.filter(request => request.path.startsWith('/checks/check-')).length; await new Promise(resolve => setTimeout(resolve, 1200)); expect(state.requests.filter(request => request.path.startsWith('/checks/check-')).length).toBe(reads);
    fireEvent.click(within(dialog).getByRole('button', { name: '再次测试' })); expect(within(dialog).getByRole('button', { name: '运行本地检查' })).toBeEnabled(); expect(checks(state)).toHaveLength(1);
  });
  it('lists models only after the network preview is confirmed and imports them into the channel draft', async () => {
    const { state } = setup(backend => { backend.state.checkOutcome = view => ({ ...view, state: 'succeeded', elapsed_ms: 40, models: Array.from({ length: 14 }, (_, index) => ({ id: `remote-${index}`, label: null, origin: 'remote' as const, observed_at: '2026-10-21T00:00:00Z' })) }); });
    const dialog = await openCheck(); fireEvent.click(within(dialog).getByRole('radio', { name: /获取模型列表/ })); expect(within(dialog).queryByRole('button', { name: '运行本地检查' })).not.toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole('button', { name: '预览请求' })); const preview = await within(dialog).findByRole('region', { name: '请求预览' });
    expect(within(preview).getByText('https://synthetic.example/anthropic/v1/models')).toBeVisible(); expect(within(preview).getByText('使用此渠道保存的密钥（不显示）')).toBeVisible(); expect(within(preview).getByText('通常不计费')).toBeVisible();
    const confirm = within(dialog).getByRole('button', { name: '确认联网获取' }); expect(confirm).toBeDisabled(); expect(checks(state)).toHaveLength(0);
    fireEvent.click(within(preview).getByRole('checkbox', { name: /我确认直连向 https:\/\/synthetic.example 发送请求，并使用此渠道的密钥/ })); fireEvent.click(confirm);
    expect(await within(dialog).findByText(/获取到 14 个模型，以下显示前 12 个/, {}, { timeout: 3000 })).toBeVisible();
    expect(checks(state)[0].body).toMatchObject({ preview_id: 'check-preview-1', confirm_network: true, confirm_possible_charge: false, request: { kind: 'models', model: 'synthetic-model' } });
    fireEvent.click(within(dialog).getByRole('button', { name: '导入模型…' })); const form = await screen.findByRole('dialog', { name: '编辑渠道 · 合成 Anthropic' });
    expect(within(form).getByRole('radio', { name: '设为默认模型 remote-13' })).toBeVisible(); expect(within(form).getByText('15 个')).toBeVisible();
    fireEvent.click(within(form).getByRole('button', { name: '保存修改' })); await waitFor(() => expect(state.requests.some(request => request.method === 'PUT')).toBe(true));
    const savedModels = (state.requests.find(request => request.method === 'PUT')!.body as ChannelWrite).models;
    expect(savedModels).toHaveLength(15); expect(savedModels.filter(model => model.origin === 'remote')).toHaveLength(14);
  });
  it('requires a separate charge confirmation for the minimal request and reports an unknown outcome without resending', async () => {
    const { state } = setup(backend => { backend.state.checkOutcome = view => ({ ...view, state: 'outcome_unknown', code: 'outcome_unknown' }); });
    const dialog = await openCheck(); fireEvent.click(within(dialog).getByRole('radio', { name: /最小请求/ }));
    const model = within(dialog).getByRole('combobox', { name: /^模型/ }); expect(model).toHaveValue('synthetic-model');
    fireEvent.change(model, { target: { value: '' } }); expect(within(dialog).getByRole('button', { name: '预览请求' })).toBeDisabled(); fireEvent.change(model, { target: { value: 'chosen-model' } });
    fireEvent.click(within(dialog).getByRole('button', { name: '预览请求' })); const preview = await within(dialog).findByRole('region', { name: '请求预览' });
    expect(within(preview).getByText('可能产生费用')).toBeVisible(); expect(within(preview).getByText('chosen-model')).toBeVisible();
    const send = within(dialog).getByRole('button', { name: '确认发送' });
    fireEvent.click(within(preview).getByRole('checkbox', { name: /我确认直连/ })); expect(send).toBeDisabled();
    fireEvent.click(within(preview).getByRole('checkbox', { name: /可能产生费用，且只会发送一次/ })); fireEvent.click(send);
    expect(await within(dialog).findByText(/上次请求可能已经发送并计费/, {}, { timeout: 3000 })).toBeVisible(); expect(within(dialog).getByText('结果未知')).toBeVisible();
    expect(checks(state)).toHaveLength(1); expect(checks(state)[0].body).toMatchObject({ confirm_network: true, confirm_possible_charge: true, request: { kind: 'minimal_request', model: 'chosen-model' } });
    fireEvent.click(within(dialog).getByRole('button', { name: '再次测试' })); expect(within(dialog).getByText('上次的最小请求可能已经发送并计费；再次发送会再次计费。')).toBeVisible(); expect(checks(state)).toHaveLength(1);
  });
  it('expires a preview, re-previews a stale one and keeps a conflicting channel version from being sent', async () => {
    const { state, fail } = setup();
    fail('POST /checks/preview', body => json({ preview_id: 'short', request: { ...body, model: 'synthetic-model' }, protocol: 'anthropic-messages', base_host: 'synthetic.example', target_origin: 'https://synthetic.example', target_path: '/anthropic/v1/models', requires_network: true, possible_charge: false, valid_for_seconds: 0.05 }));
    const dialog = await openCheck(); fireEvent.click(within(dialog).getByRole('radio', { name: /获取模型列表/ })); fireEvent.click(within(dialog).getByRole('button', { name: '预览请求' }));
    expect(await within(dialog).findByText('预览已过期，请重新预览。')).toBeVisible(); expect(within(dialog).getByRole('checkbox', { name: /我确认直连/ })).toBeDisabled();
    fireEvent.click(within(dialog).getByRole('button', { name: '重新预览' })); await waitFor(() => expect(within(dialog).getByRole('checkbox', { name: /我确认直连/ })).toBeEnabled());
    fail('POST /checks', errorResponse('preview_stale', 409), errorResponse('version_conflict', 409));
    fireEvent.click(within(dialog).getByRole('checkbox', { name: /我确认直连/ })); fireEvent.click(within(dialog).getByRole('button', { name: '确认联网获取' }));
    fireEvent.click(await within(dialog).findByRole('button', { name: '重新预览' })); await waitFor(() => expect(state.requests.filter(request => request.path === '/checks/preview')).toHaveLength(3));
    fireEvent.click(within(dialog).getByRole('checkbox', { name: /我确认直连/ })); fireEvent.click(within(dialog).getByRole('button', { name: '确认联网获取' }));
    expect(await within(dialog).findByText('渠道已更新，请关闭后按最新版本重新测试。')).toBeVisible();
    fail('POST /checks/preview', errorResponse('not_found', 404)); fireEvent.click(within(dialog).getByRole('radio', { name: /最小请求/ })); fireEvent.click(within(dialog).getByRole('button', { name: '预览请求' }));
    expect(await within(dialog).findByText('服务错误：not_found')).toBeInTheDocument();
  });
  it('reconciles an unknown submission only by reading its command record, never by resending it', async () => {
    const { state, fail } = setup(backend => { backend.state.checkOutcome = view => ({ ...view, state: 'failed', code: 'unauthorized', elapsed_ms: 80 }); });
    fail('POST /checks', (_, forward) => { forward(); return 'network'; });
    const dialog = await openCheck(); fireEvent.click(within(dialog).getByRole('button', { name: '运行本地检查' }));
    expect(await within(dialog).findByText('提交结果尚未确认')).toBeVisible(); expect(within(dialog).getByText(/只会按原命令读取已记录的状态，不会重新发送/)).toBeVisible();
    expect(within(dialog).queryByRole('button', { name: '重试同一请求' })).not.toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole('button', { name: '核对结果' })); expect(await within(dialog).findByText(/提供方拒绝了认证（401）/, {}, { timeout: 3000 })).toBeVisible(); expect(checks(state)).toHaveLength(1);
    fireEvent.click(within(dialog).getByRole('button', { name: '再次测试' })); fail('POST /checks', 'network');
    fireEvent.click(within(dialog).getByRole('button', { name: '运行本地检查' })); fireEvent.click(await within(dialog).findByRole('button', { name: '核对结果' }));
    fireEvent.click(await within(dialog).findByRole('button', { name: '放弃此请求' })); expect(within(dialog).getByRole('button', { name: '运行本地检查' })).toBeEnabled(); expect(checks(state)).toHaveLength(2);
  });
});

describe('operation polling', () => {
  const sending = { check_id: 'c', state: 'sending' } as CheckView;
  it('stops after a bounded number of reads, reports read errors and reads again only on request', async () => {
    vi.useFakeTimers(); const read = vi.fn<() => Promise<CheckView>>().mockRejectedValueOnce(new TypeError('offline')).mockResolvedValue(sending);
    const { result } = renderHook(() => useOperationPoll<CheckView>('c', sending, read));
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); }); expect(result.current.error?.code).toBe('network_error');
    await act(async () => { await vi.advanceTimersByTimeAsync(60_000); }); expect(result.current.stalled).toBe(true); const calls = read.mock.calls.length;
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); }); expect(read).toHaveBeenCalledTimes(calls);
    read.mockResolvedValueOnce({ ...sending, state: 'succeeded' }); await act(async () => { await result.current.refresh(); }); expect(result.current.value?.state).toBe('succeeded'); expect(result.current.stalled).toBe(false);
    read.mockRejectedValueOnce(new TypeError('offline')); await act(async () => { await result.current.refresh(); }); expect(result.current.error?.code).toBe('network_error');
  });
  it('does nothing without an operation', async () => {
    const read = vi.fn(); const { result } = renderHook(() => useOperationPoll<CheckView>(null, null, read));
    await act(async () => { await result.current.refresh(); }); expect(read).not.toHaveBeenCalled(); expect(result.current.value).toBeNull();
  });
});

import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { agent, agentConfigBackend, applied, channel, errorResponse } from '../test/agentConfigFixtures';
import ChannelSettings from './ChannelSettings';
import { POLL_LIMITS } from './usePoll';

function setup(prepare?: (backend: ReturnType<typeof agentConfigBackend>) => void) {
  const backend = agentConfigBackend(); prepare?.(backend); vi.stubGlobal('fetch', backend.transport);
  render(<ChannelSettings token="key" connected/>); return backend;
}
const stillSending = (backend: ReturnType<typeof agentConfigBackend>) => { backend.state.checkOutcome = view => view; };
const nonLoginStatus = (state: ReturnType<typeof agentConfigBackend>['state']) => state.requests.filter(request => request.path !== '/api/v1/agent-runtimes/login-status');
async function openChannels() {
  fireEvent.click(await screen.findByRole('tab', { name: '模型与服务商' }));
  fireEvent.click(await screen.findByRole('tab', { name: 'API 渠道' }));
}
beforeEach(() => { POLL_LIMITS.interval = 10; POLL_LIMITS.attempts = 2; });
afterEach(() => { POLL_LIMITS.interval = 1000; POLL_LIMITS.attempts = 60; vi.unstubAllGlobals(); });

describe('settings page structure', () => {
  it('opens the requested Agent card only for a configuration continuation', async () => {
    const backend = agentConfigBackend(); vi.stubGlobal('fetch', backend.transport);
    const view = render(<ChannelSettings token="key" connected initialRuntime="codex"/>);
    expect(await screen.findByRole('tab', { name: 'Agent 管理' })).toHaveAttribute('aria-selected', 'true');
    const card = await screen.findByRole('article', { name: 'Codex CLI 渠道' });
    await waitFor(() => expect(card.contains(document.activeElement)).toBe(true));
    expect(nonLoginStatus(backend.state).every(request => request.method === 'GET')).toBe(true);
    view.unmount(); render(<ChannelSettings token="key" connected/>);
    expect(await screen.findByRole('tab', { name: '常规与窗口' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByRole('tab', { name: 'Agent 管理' })).toHaveAttribute('aria-selected', 'false');
  });
  it('supports takeover close button, Escape key and legacy initialTab normalization', async () => {
    const backend = agentConfigBackend(); vi.stubGlobal('fetch', backend.transport);
    const onClose = vi.fn();
    const view = render(<ChannelSettings token="key" connected initialTab="channels" onClose={onClose}/>);
    expect(await screen.findByRole('tab', { name: '模型与服务商' })).toHaveAttribute('aria-selected', 'true');
    expect(await screen.findByRole('tab', { name: 'API 渠道' })).toHaveAttribute('aria-selected', 'true');
    fireEvent.click(screen.getByRole('button', { name: '返回工作台' }));
    expect(onClose).toHaveBeenCalledTimes(1);
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(onClose).toHaveBeenCalledTimes(2);
    view.unmount();
    render(<ChannelSettings token="key" connected initialTab="writers"/>);
    expect(await screen.findByRole('tab', { name: 'Agent 管理' })).toHaveAttribute('aria-selected', 'true');
  });
  it('explains writer scope without hiding adapted runtimes or manufacturing native writers', async () => {
    const backend = setup(next => { next.state.catalog.agents.push(...['opencode', 'pi'].map(id => agent({ id, display_name: id === 'pi' ? 'Pi' : 'OpenCode', config_writer: 'none', integration_status: 'integrated', automatic_only: true, install_guides: [] }))); });
    fireEvent.click(await screen.findByRole('tab', { name: 'Agent 管理' }));
    const list = await screen.findByRole('navigation', { name: '选择要配置的 Agent' });
    expect(within(list).getByRole('button', { name: /^Claude Code(?:\s|$)/ })).toBeVisible();
    expect(within(list).getByRole('button', { name: /^Codex CLI(?:\s|$)/ })).toBeVisible();
    expect(within(list).getByRole('button', { name: /^OpenCode(?:\s|$)/ })).toBeVisible();
    fireEvent.click(within(list).getByRole('button', { name: /^Pi(?:\s|$)/ }));
    expect(screen.getByRole('region', { name: 'Pi 状态与安装' })).toBeVisible();
    fireEvent.click(screen.getByRole('tab', { name: '配置' }));
    expect(screen.getByRole('article', { name: 'Pi 配置' })).toBeVisible();
    expect(screen.queryByRole('article', { name: 'Pi 渠道' })).not.toBeInTheDocument();
    expect(screen.queryByRole('article', { name: 'OpenCode 渠道' })).not.toBeInTheDocument();
    expect(nonLoginStatus(backend.state).every(request => request.method === 'GET')).toBe(true);
    expect(backend.state.requests.some(request => /agents\/(opencode|pi)\/applied/.test(request.path))).toBe(false);
  });
  it('selects a channel master row without network activity and keeps its detail across tabs', async () => {
    const backend = setup(next => { next.state.channels.push(channel({ id: 'secondary', name: '备用连接', default_model: null, models: [] })); });
    await openChannels();
    const row = await screen.findByRole('button', { name: '查看渠道 备用连接' });
    const before = backend.state.requests.length;
    fireEvent.click(row); expect(row).toHaveAttribute('aria-current', 'true');
    const detail = screen.getByRole('region', { name: '渠道详情 备用连接' });
    expect(within(detail).getByRole('heading', { name: '模型 0' })).toBeVisible();
    expect(within(detail).getByRole('button', { name: '添加模型' })).toBeVisible();
    expect(screen.queryByRole('button', { name: '编辑 合成 Anthropic' })).not.toBeInTheDocument();
    expect(backend.state.requests).toHaveLength(before);
    fireEvent.click(screen.getByRole('tab', { name: 'Agent 管理' })); fireEvent.click(screen.getByRole('tab', { name: '模型与服务商' }));
    expect(screen.getByRole('region', { name: '渠道详情 备用连接' })).toBeVisible();
    expect(nonLoginStatus(backend.state).every(request => request.method === 'GET')).toBe(true);
  });
  it('keeps details readable offline while disabling the selected channel write and network actions', async () => {
    const backend = agentConfigBackend(); vi.stubGlobal('fetch', backend.transport);
    const view = render(<ChannelSettings token="key" connected/>);
    await openChannels(); await screen.findByRole('region', { name: '渠道详情 合成 Anthropic' });
    view.rerender(<ChannelSettings token="key" connected={false}/>);
    expect(screen.getByRole('button', { name: '查看渠道 合成 Anthropic' })).toBeEnabled();
    for (const action of ['编辑', '删除', '测试连通', '用于 Agent']) expect(screen.getByRole('button', { name: `${action} 合成 Anthropic` })).toBeDisabled();
    expect(screen.getAllByText('synthetic-model')[0]).toBeVisible();
  });
  it('searches saved channel metadata and hands the exact channel to Agent configuration without writing', async () => {
    const backend = setup(next => { next.state.channels.push(channel({ id: 'responses', name: 'Responses 备用', protocol: 'openai-responses', auth: 'bearer', models: [{ id: 'research-model', label: null, origin: 'manual', observed_at: null }], default_model: 'research-model' })); });
    await openChannels();
    await screen.findByRole('article', { name: '渠道 Responses 备用' });
    fireEvent.change(screen.getByRole('textbox', { name: '搜索渠道' }), { target: { value: 'research-model' } });
    expect(screen.queryByRole('article', { name: '渠道 合成 Anthropic' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '清空渠道搜索' })); expect(screen.getByRole('textbox', { name: '搜索渠道' })).toHaveFocus();
    expect(screen.getByRole('article', { name: '渠道 合成 Anthropic' })).toBeVisible();
    fireEvent.change(screen.getByRole('textbox', { name: '搜索渠道' }), { target: { value: 'research-model' } });
    fireEvent.click(screen.getByRole('button', { name: '用于 Agent Responses 备用' }));
    expect(screen.getByRole('tab', { name: 'Agent 管理' })).toHaveAttribute('aria-selected', 'true');
    fireEvent.click(within(screen.getByRole('navigation', { name: '选择要配置的 Agent' })).getByRole('button', { name: /^Codex CLI(?:\s|$)/ }));
    expect(within(screen.getByRole('article', { name: 'Codex CLI 渠道' })).getByRole('combobox', { name: '选择渠道' })).toHaveDisplayValue('Responses 备用');
    fireEvent.click(within(screen.getByRole('navigation', { name: '选择要配置的 Agent' })).getByRole('button', { name: /^Claude Code(?:\s|$)/ }));
    expect(within(screen.getByRole('article', { name: 'Claude Code 渠道' })).getByRole('button', { name: '预览应用' })).toBeDisabled();
    expect(nonLoginStatus(backend.state).every(request => request.method === 'GET')).toBe(true);
  });
  it('keeps an open channel draft through a failed reload after a connection change', async () => {
    const backend = agentConfigBackend(); vi.stubGlobal('fetch', backend.transport);
    const { rerender } = render(<ChannelSettings token="first" connected/>);
    await openChannels();
    fireEvent.click(await screen.findByRole('button', { name: '编辑 合成 Anthropic' }));
    fireEvent.change(screen.getByRole('textbox', { name: '渠道名称' }), { target: { value: '必须保留的草稿' } });
    backend.fail('GET /catalog', errorResponse('storage_unavailable', 503)); rerender(<ChannelSettings token="second" connected/>);
    await screen.findByText('无法读取渠道配置'); expect(screen.getByRole('dialog')).toBeVisible(); expect(screen.getByRole('textbox', { name: '渠道名称' })).toHaveValue('必须保留的草稿');
    rerender(<ChannelSettings token="third" connected/>); await waitFor(() => expect(screen.queryByText('无法读取渠道配置')).not.toBeInTheDocument());
    expect(screen.getByRole('textbox', { name: '渠道名称' })).toHaveValue('必须保留的草稿');
  });
  it('shows the committed channel even when refreshing its list fails', async () => {
    const backend = setup(); await openChannels();
    fireEvent.click(await screen.findByRole('button', { name: '编辑 合成 Anthropic' }));
    fireEvent.change(screen.getByRole('textbox', { name: '渠道名称' }), { target: { value: '已经保存的新名称' } }); backend.fail('GET /channels', errorResponse('storage_unavailable', 503));
    fireEvent.click(screen.getByRole('button', { name: '保存修改' }));
    expect(await screen.findByRole('article', { name: '渠道 已经保存的新名称' })).toBeVisible(); expect(await screen.findByText('部分配置尚未刷新')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '重新读取配置' })); await waitFor(() => expect(screen.queryByText('部分配置尚未刷新')).not.toBeInTheDocument());
  });
  it('moves between consolidated settings tabs with the keyboard', async () => {
    setup(); const general = await screen.findByRole('tab', { name: '常规与窗口' }); expect(general).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByRole('tabpanel', { name: '常规与窗口' })).toBeVisible();
    const agents = screen.getByRole('tab', { name: 'Agent 管理' }); fireEvent.click(agents); expect(agents).toHaveAttribute('aria-selected', 'true');
    fireEvent.keyDown(agents, { key: 'ArrowDown' }); const providers = screen.getByRole('tab', { name: '模型与服务商' }); expect(providers).toHaveFocus(); expect(providers).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByRole('tabpanel', { name: '模型与服务商' })).toBeVisible();
    fireEvent.keyDown(providers, { key: 'ArrowRight' }); const collaboration = screen.getByRole('tab', { name: '协作偏好' }); expect(collaboration).toHaveFocus(); expect(collaboration).toHaveAttribute('aria-selected', 'true');
    fireEvent.keyDown(collaboration, { key: 'ArrowUp' }); expect(providers).toHaveFocus();
    fireEvent.keyDown(providers, { key: 'End' }); expect(screen.getByRole('tab', { name: '关于与更新' })).toHaveFocus();
    fireEvent.keyDown(screen.getByRole('tab', { name: '关于与更新' }), { key: 'Home' }); expect(general).toHaveFocus();
    fireEvent.keyDown(general, { key: 'Tab' }); expect(general).toHaveAttribute('aria-selected', 'true');
  });
  it('opens and closes each dialog without sending anything', async () => {
    const { state } = setup(backend => { backend.state.channels = []; });
    await openChannels();
    fireEvent.click((await screen.findAllByRole('button', { name: '新建渠道' }))[1]); fireEvent.click(within(await screen.findByRole('dialog', { name: '新建渠道' })).getByRole('button', { name: '取消' }));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); state.channels = [channel()];
    fireEvent.click(screen.getByRole('button', { name: '刷新渠道' })); fireEvent.click(await screen.findByRole('button', { name: '测试连通 合成 Anthropic' }));
    fireEvent.click(within(await screen.findByRole('dialog', { name: /测试渠道/ })).getByRole('button', { name: '关闭' })); expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '删除 合成 Anthropic' })); fireEvent.click(within(await screen.findByRole('dialog', { name: /删除渠道/ })).getByRole('button', { name: '关闭对话框' }));
    fireEvent.click(screen.getByRole('tab', { name: 'Agent 管理' })); fireEvent.click(screen.getByRole('button', { name: '读取版本…' }));
    fireEvent.click(within(await screen.findByRole('dialog', { name: '读取 Agent 版本' })).getByRole('button', { name: '关闭对话框' })); expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(nonLoginStatus(state).every(request => request.method === 'GET')).toBe(true);
  });
  it('cancels a release without writing anything', async () => {
    const { state } = setup(backend => { backend.state.applied.claude = applied('claude', { status: 'managed', version: '2', channel_id: 'channel-a', channel_version: '1' }); });
    fireEvent.click(await screen.findByRole('tab', { name: 'Agent 管理' }));
    fireEvent.click(await screen.findByRole('tab', { name: '配置' }));
    const claude = await screen.findByRole('article', { name: 'Claude Code 渠道' }); fireEvent.click(within(claude).getByRole('button', { name: '停止管理' }));
    fireEvent.click(within(await screen.findByRole('dialog', { name: /停止由 Lab 管理/ })).getByRole('button', { name: '取消' })); expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(state.requests.some(request => request.path.endsWith('/release'))).toBe(false);
  });
});

describe('bounded status reading', () => {
  it('stops re-reading a check that is still sending and reads again only on request', async () => {
    const backend = setup(stillSending);
    await openChannels();
    fireEvent.click(await screen.findByRole('button', { name: '测试连通 合成 Anthropic' })); const dialog = await screen.findByRole('dialog', { name: /测试渠道/ });
    fireEvent.click(within(dialog).getByRole('button', { name: '运行本地检查' })); expect(await within(dialog).findByText('检查仍在进行，已停止自动刷新。')).toBeVisible();
    const reads = backend.state.requests.filter(request => request.path.startsWith('/checks/check-')).length; expect(reads).toBe(2);
    backend.state.checkOutcome = view => ({ ...view, state: 'succeeded', elapsed_ms: 5 }); fireEvent.click(within(dialog).getByRole('button', { name: '刷新状态' }));
    expect(await within(dialog).findByText('已完成')).toBeVisible(); expect(backend.state.requests.filter(request => request.path === '/checks')).toHaveLength(1);
  });
  it('does the same for a drift check and a scan', async () => {
    const backend = setup(next => { stillSending(next); next.state.applied.claude = applied('claude', { status: 'managed', version: '2', channel_id: 'channel-a', channel_version: '1' }); });
    fireEvent.click(await screen.findByRole('tab', { name: 'Agent 管理' }));
    fireEvent.click(await screen.findByRole('tab', { name: '配置' }));
    const claude = await screen.findByRole('article', { name: 'Claude Code 渠道' });
    fireEvent.click(within(claude).getByText('配置详情与恢复')); fireEvent.click(within(claude).getByRole('button', { name: '检查外部修改' }));
    expect(await within(claude).findByText('检查仍在进行。')).toBeVisible();
    backend.state.checkOutcome = view => ({ ...view, state: 'failed', code: 'conditions_unknown', local_conditions: [{ code: 'native_configuration_and_drift', status: 'passed' }] });
    fireEvent.click(within(claude).getByRole('button', { name: '刷新状态' })); expect(await within(claude).findByText('本机配置与工作台记录一致。')).toBeVisible();
    backend.state.operations.set('scan-stuck', { kind: 'scan', receipt: { operation_id: 'o', command_id: 'scan-stuck', probe_versions: false, state: 'sending', result: null } });
    backend.state.detections = { operation_id: 'o', command_id: 'scan-stuck', probe_versions: false, state: 'sending', result: null };
    fireEvent.click(screen.getByRole('button', { name: '刷新设置' }));
    expect(await screen.findByText('检测仍在进行，已停止自动刷新。')).toBeVisible();
    backend.state.operations.set('scan-stuck', { kind: 'scan', receipt: { operation_id: 'o', command_id: 'scan-stuck', probe_versions: false, state: 'succeeded', result: { items: [] } } });
    fireEvent.click(screen.getByRole('button', { name: '刷新状态' })); await waitFor(() => expect(screen.getByText('本机可用 0 / 4')).toBeVisible());
  });
});

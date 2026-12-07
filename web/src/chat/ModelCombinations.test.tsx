import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { AgentConfigApi } from '../settings/api';
import { agentConfigBackend, channel, errorResponse } from '../test/agentConfigFixtures';
import { instances, runtimeCatalog } from '../test/chatFixtures';
import ChatModelPicker from './ChatModelPicker';
import { channelSource, configuredChannelModels, modelWriter, sourceChannel } from './modelChannels';
import { modelCombination, modelSourceLabel } from './modelPreferences';
import type { AgentInstance, NativeProfileState } from './types';

const direct: NativeProfileState = { configured: true, selection: { runtime: 'claude', source: { kind: 'direct_local' } }, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: true, fine: false, summary_only: true, reason: null } };
afterEach(() => localStorage.removeItem('prismlab:model-combinations:v1'));
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }
function setup(prepare?: (config: ReturnType<typeof agentConfigBackend>) => void, initialEffort: string | null = null, supportsEffort = true) {
  const config = agentConfigBackend(); prepare?.(config); const configApi = new AgentConfigApi('key', config.transport);
  const instance = { ...instances[1], model: 'old-model', reasoning_effort: initialEffort, availability: 'available' as const }; const api = new ApiClient('key');
  const claudeRuntime = { ...runtimeCatalog.items.find(item => item.runtime === 'claude')!, ...(supportsEffort ? { reasoning_efforts: ['low', 'high'] } : {}) };
  vi.spyOn(api, 'agentModels').mockResolvedValue({ runtime: claudeRuntime, items: [], default_model: null, notices: [] });
  const profile = vi.spyOn(api, 'nativeProfile').mockResolvedValue(direct);
  const save = vi.spyOn(api, 'saveInstance').mockImplementation(async (_project, _id, body) => ({ ...instance, version: String(BigInt(body.expected_version) + 1n), model: body.model, ...(body.reasoning_effort !== undefined ? { reasoning_effort: body.reasoning_effort } : {}) }));
  const directory = vi.spyOn(api, 'instances').mockResolvedValue({ items: [instance] });
  const props = { api, configApi, projectId: 'p', instance, instances: [instance], connected: true, onClose: vi.fn(), onSaved: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined), onFailure: vi.fn() };
  const view = render(<ChatModelPicker {...props}/>); return { ...config, ...view, props, api, configApi, instance, profile, save, directory };
}
async function openChannelTab(name = '合成 Anthropic') {
  const pill = await screen.findByRole('button', { name });
  fireEvent.click(pill);
  return screen.findByRole('group', { name: '渠道模型' });
}
async function previewChannel() {
  const group = await openChannelTab();
  fireEvent.click(within(group).getByRole('option', { name: /^synthetic-model/ }));
  await screen.findByRole('region', { name: '字段差异' });
}

describe('model channel combinations', () => {
  it('saves a changed effort for the same model in 1 click and remembers it', async () => {
    const b = setup();
    const effortGroup = await screen.findByRole('group', { name: '思考深度' });
    fireEvent.click(within(effortGroup).getByRole('button', { name: 'high' }));
    await waitFor(() => expect(b.props.onSaved).toHaveBeenCalled());
    expect(b.save.mock.calls[0][2]).toMatchObject({ model: 'old-model', reasoning_effort: 'high' });
    expect(JSON.parse(localStorage.getItem('prismlab:model-combinations:v1')!).recent[0].effort).toBe('high');
  });
  it('explicitly clears an effort and distinguishes native inheritance from none', async () => {
    const b = setup(undefined, 'high');
    const effortGroup = await screen.findByRole('group', { name: '思考深度' });
    fireEvent.click(within(effortGroup).getByRole('button', { name: '默认' }));
    await waitFor(() => expect(b.save).toHaveBeenCalled()); expect(b.save.mock.calls[0][2].reasoning_effort).toBeNull();
    expect(modelCombination(b.instance, 'old-model', { key: 'x', label: 'X', evidence: 'unknown' }, null).key).not.toBe(modelCombination(b.instance, 'old-model', { key: 'x', label: 'X', evidence: 'unknown' }, 'none').key);
  });
  it('keeps the selected effort through channel confirmation and a suspended model step', async () => {
    const b = setup(undefined, 'high');
    b.save.mockRejectedValueOnce(new ApiError('invalid_state', '暂不保存模型', 400));
    await previewChannel();
    fireEvent.click(screen.getByRole('button', { name: '备份并应用' }));
    await screen.findByText('暂不保存模型');
    expect(screen.getByText('high')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '稍后保存模型' }));
    fireEvent.click(screen.getByRole('button', { name: '继续完成组合' }));
    expect(screen.getByText('high')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '保存并完成' }));
    await waitFor(() => expect(b.props.onSaved).toHaveBeenCalled());
    expect(b.save.mock.calls[1][2]).toMatchObject({ model: 'synthetic-model' });
    expect(b.state.requests.filter(request => request.path.endsWith('/apply'))).toHaveLength(1);
  });
  it('applies a remembered effort and gives model-only its original preserve-effort meaning', async () => {
    const saved = modelCombination(instances[1], 'favorite-model', { key: 'unverified:old', label: '待核对', evidence: 'unknown' }, 'high');
    localStorage.setItem('prismlab:model-combinations:v1', JSON.stringify({ favorites: [saved], recent: [] })); const b = setup(undefined, 'low');
    await screen.findByRole('group', { name: '思考深度' }); fireEvent.click(within(screen.getByRole('group', { name: '收藏组合' })).getByRole('option'));
    await waitFor(() => expect(b.save).toHaveBeenCalled()); expect(b.save.mock.calls[0][2]).toMatchObject({ model: 'favorite-model', reasoning_effort: 'high' });
    b.unmount(); const next = setup(undefined, 'low'); await screen.findByRole('group', { name: '思考深度' }); fireEvent.click(within(screen.getByRole('group', { name: '收藏组合' })).getByRole('button', { name: '仅使用模型 favorite-model' }));
    await waitFor(() => expect(next.save).toHaveBeenCalled()); expect(next.save.mock.calls[0][2]).not.toHaveProperty('reasoning_effort');
  });
  it('does not invent effort capability on an older service and retains a model-only escape', async () => {
    const saved = modelCombination(instances[1], 'favorite-model', { key: 'unverified:old', label: '待核对', evidence: 'unknown' }, 'high');
    localStorage.setItem('prismlab:model-combinations:v1', JSON.stringify({ favorites: [saved], recent: [] })); const b = setup(undefined, null, false);
    await screen.findByText('未取得当前模型的思考选项'); expect(screen.queryByRole('group', { name: '思考深度' })).not.toBeInTheDocument();
    const option = within(screen.getByRole('group', { name: '收藏组合' })).getByRole('option'); expect(option).toHaveAttribute('aria-disabled', 'true'); fireEvent.click(option); expect(b.save).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '仅使用模型 favorite-model' })); await waitFor(() => expect(b.save).toHaveBeenCalled()); expect(b.save.mock.calls[0][2]).not.toHaveProperty('reasoning_effort');
  });
  it('lists compatible channel sources and models, preserving a default missing from the list and source evidence', async () => {
    const b = setup(config => { config.state.channels = [channel({ models: [], default_model: 'synthetic-model' }), channel({ id: 'incompatible', name: '不兼容渠道', protocol: 'openai-responses', auth: 'bearer', models: [{ id: 'not-for-claude', label: null, origin: 'manual', observed_at: null }] })]; });
    const sources = await screen.findByRole('group', { name: '模型来源' });
    expect(within(sources).queryByRole('button', { name: '不兼容渠道' })).not.toBeInTheDocument();
    const channels = await openChannelTab(); expect(within(channels).getByRole('option', { name: /^synthetic-model/ })).toBeVisible();
    expect(screen.queryByRole('option', { name: /not-for-claude/ })).not.toBeInTheDocument(); expect(screen.getByRole('option', { name: /^old-model/ })).toHaveAttribute('aria-selected', 'true');
    fireEvent.change(screen.getByLabelText('模型名称'), { target: { value: 'synthetic-model' } }); expect(within(channels).getByRole('option')).toBeVisible(); expect(within(screen.getByRole('group', { name: '当前选择' })).getByRole('option', { name: /^old-model/ })).toBeVisible();
    expect(b.state.requests.every(request => request.method === 'GET')).toBe(true); expect(b.profile).not.toHaveBeenCalled();
  });
  it('shows a channel read error rather than an empty list and retains model selection while retrying', async () => {
    const b = setup(config => config.fail('GET /channels', errorResponse('storage_unavailable', 503)));
    expect(await screen.findByRole('alert')).toHaveTextContent('渠道没有载入，请重试。'); expect(screen.getByRole('option', { name: /^old-model/ })).toHaveAttribute('aria-selected', 'true');
    fireEvent.click(screen.getByRole('button', { name: '重新读取渠道' }));
    await openChannelTab(); expect(b.save).not.toHaveBeenCalled();
  });
  it('search Enter by model name inside a channel tab opens its native diff preview without saving immediately', async () => {
    const b = setup(); await openChannelTab();
    b.rerender(<ChatModelPicker {...b.props} source={{ ...channelSource(channel()), evidence: 'last_run' }}/>);
    const search = screen.getByLabelText('模型名称'); fireEvent.change(search, { target: { value: 'synthetic' } });
    fireEvent.keyDown(search, { key: 'Enter' });
    const table = await screen.findByRole('region', { name: '字段差异' });
    expect(within(table).getByText('synthetic-model')).toBeVisible(); expect(b.save).not.toHaveBeenCalled(); expect(b.props.onClose).not.toHaveBeenCalled();
    expect(b.state.requests.some(request => request.path.endsWith('/apply'))).toBe(false);
  });
  it('applies the manual model and edited effort together without a separate current-model save', async () => {
    const b = setup(undefined, 'low'); await screen.findByRole('group', { name: '思考深度' });
    fireEvent.click(screen.getByRole('button', { name: '手动输入模型 ID' })); fireEvent.change(screen.getByLabelText('手动模型 ID'), { target: { value: 'custom-model' } });
    fireEvent.click(within(screen.getByRole('group', { name: '思考深度' })).getByRole('button', { name: 'high' }));
    expect(b.save).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '保存模型配置' })); await waitFor(() => expect(b.save).toHaveBeenCalledOnce());
    expect(b.save.mock.calls[0][2]).toMatchObject({ model: 'custom-model', reasoning_effort: 'high' }); expect(b.state.requests.every(request => request.method === 'GET')).toBe(true);
  });
  it('previews and confirms the native write before separately saving the instance model', async () => {
    const b = setup(); await previewChannel();
    expect(b.profile).toHaveBeenCalledWith('p', b.instance.instance_id); expect(b.state.requests.filter(request => request.path.endsWith('/apply'))).toHaveLength(0); expect(b.save).not.toHaveBeenCalled();
    expect(screen.getByText(/确认后备份并更新这些字段，之后可随时恢复原配置/)).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '备份并应用' }));
    await waitFor(() => expect(b.props.onSaved).toHaveBeenCalled());
    expect(b.save).toHaveBeenCalledExactlyOnceWith('p', b.instance.instance_id, { command_id: expect.any(String), expected_version: b.instance.version, label: b.instance.label, runtime: 'claude', model: 'synthetic-model' });
    const recent = JSON.parse(localStorage.getItem('prismlab:model-combinations:v1')!).recent[0]; expect(recent.source).toMatchObject({ evidence: 'written', channelId: 'channel-a', channelVersion: '1' }); expect(recent.effort).toBe('native');
    expect(b.state.requests.filter(request => request.path.endsWith('/apply'))).toHaveLength(1);
  });
  it('keeps private sources intact and offers an explicit model-only path', async () => {
    const b = setup(); b.profile.mockResolvedValue({ ...direct, selection: { runtime: 'claude', source: { kind: 'copy_local', source_root: 'C:/private', include_tools: false, copy_file_credentials: false } } });
    const group = await openChannelTab();
    fireEvent.click(within(group).getByRole('option'));
    await screen.findByText(/此实例使用独立配置/); expect(screen.getByRole('button', { name: '预览渠道配置' })).toBeDisabled(); expect(b.state.requests.some(request => request.path.endsWith('/preview') || request.path.endsWith('/apply'))).toBe(false);
    fireEvent.click(screen.getByRole('button', { name: '仅使用模型' })); await waitFor(() => expect(b.save).toHaveBeenCalledOnce()); expect(JSON.parse(localStorage.getItem('prismlab:model-combinations:v1')!).recent[0].source.evidence).toBe('native');
  });
  it('reconciles an uncertain native write before allowing the second step', async () => {
    const b = setup(config => config.fail('POST /agents/claude/apply', (_body, route) => { route(); return 'network'; })); await previewChannel();
    fireEvent.click(screen.getByRole('button', { name: '备份并应用' })); await screen.findByText('提交结果尚未确认');
    expect(screen.getByRole('button', { name: '关闭对话框' })).toBeDisabled(); expect(b.save).not.toHaveBeenCalled(); fireEvent.click(screen.getByRole('button', { name: '核对结果' }));
    await waitFor(() => expect(b.props.onSaved).toHaveBeenCalled());
    expect(b.save).toHaveBeenCalledTimes(1);
    expect(b.state.requests.filter(request => request.path.endsWith('/apply'))).toHaveLength(1); expect(b.state.requests.some(request => request.path.startsWith('/operations/'))).toBe(true);
  });
  it('preserves a successful channel step and retries the exact uncertain instance request', async () => {
    const b = setup(); b.save.mockRejectedValueOnce(new ApiError('network_error', '模型保存结果未知')); await previewChannel();
    fireEvent.click(screen.getByRole('button', { name: '备份并应用' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('模型保存结果未知'); expect(screen.getByText(/渠道“合成 Anthropic”已写入/)).toBeVisible();
    expect(screen.getByRole('button', { name: '稍后保存模型' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(b.props.onSaved).toHaveBeenCalled());
    expect(b.save.mock.calls[1]).toEqual(b.save.mock.calls[0]); expect(b.state.requests.filter(request => request.path.endsWith('/apply'))).toHaveLength(1);
  });
  it('auto-retries a same-runtime instance version_conflict once after the native channel write without re-applying the channel', async () => {
    const b = setup(); b.save.mockRejectedValueOnce(new ApiError('version_conflict', '实例已修改', 409)); b.directory.mockResolvedValue({ items: [{ ...b.instance, version: '9', label: '新的实例名' }] }); await previewChannel();
    fireEvent.click(screen.getByRole('button', { name: '备份并应用' }));
    await waitFor(() => expect(b.props.onSaved).toHaveBeenCalledOnce());
    expect(b.directory).toHaveBeenCalledTimes(1);
    expect(b.save).toHaveBeenCalledTimes(2);
    expect(b.save.mock.calls[0][2].expected_version).toBe(b.instance.version);
    expect(b.save.mock.calls[1][2]).toMatchObject({ expected_version: '9', label: '新的实例名', model: 'synthetic-model' });
    expect(b.state.requests.filter(request => request.path.endsWith('/apply'))).toHaveLength(1);
  });
  it('can leave and resume a successful channel step without writing the channel again', async () => {
    const b = setup(); b.save.mockRejectedValueOnce(new ApiError('invalid_state', '稍后保存', 400)); await previewChannel();
    fireEvent.click(screen.getByRole('button', { name: '备份并应用' }));
    await screen.findByText('稍后保存'); fireEvent.click(screen.getByRole('button', { name: '稍后保存模型' }));
    expect(screen.getByText(/已写入，模型 synthetic-model 尚未保存/)).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '继续完成组合' }));
    fireEvent.click(screen.getByRole('button', { name: '保存并完成' })); await waitFor(() => expect(b.props.onSaved).toHaveBeenCalled()); expect(b.state.requests.filter(request => request.path.endsWith('/apply'))).toHaveLength(1);
  });
  it('blocks the model step when the instance source or channel changes after the first write', async () => {
    const b = setup(); await previewChannel(); b.profile.mockResolvedValue({ ...direct, selection: { runtime: 'claude', source: { kind: 'private_login' } } });
    fireEvent.click(screen.getByRole('button', { name: '备份并应用' })); expect(await screen.findByRole('alert')).toHaveTextContent('配置来源已变化'); expect(b.save).not.toHaveBeenCalled();
    expect(b.state.applied.claude.status).toBe('managed'); expect(screen.getByText(/模型配置尚未保存/)).toBeVisible();
  });
  it('retains a removed channel combination for explanation instead of silently choosing another', async () => {
    const removedSource = channelSource(channel({ id: 'removed', name: '旧渠道' }));
    const saved = modelCombination({ ...instances[1], model: 'old-model' }, 'old-model', removedSource);
    localStorage.setItem('prismlab:model-combinations:v1', JSON.stringify({ favorites: [saved], recent: [] }));
    const b = setup();
    b.rerender(<ChatModelPicker {...b.props} source={removedSource}/>);
    fireEvent.click(await screen.findByRole('button', { name: '预览此渠道组合' }));
    await screen.findByText(/这个组合的渠道已不存在/);
    expect(screen.getByRole('button', { name: '预览渠道配置' })).toBeDisabled(); expect(b.state.requests.some(request => request.path.endsWith('/apply'))).toBe(false); expect(b.save).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '返回模型列表' }));
    expect(JSON.parse(localStorage.getItem('prismlab:model-combinations:v1')!).favorites[0].key).toBe(saved.key);
  });
  it('distinguishes identical short names, channel versions and efforts across favorites and recent choices', async () => {
    const first = modelCombination(instances[1], 'provider-a/gpt-research', channelSource(channel()), 'low');
    const nextVersion = modelCombination(instances[1], 'provider-a/gpt-research', channelSource(channel({ version: '2' })), 'high');
    const otherProvider = modelCombination(instances[1], 'provider-b/gpt-research', channelSource(channel()), 'high');
    localStorage.setItem('prismlab:model-combinations:v1', JSON.stringify({ favorites: [first, nextVersion], recent: [otherProvider] }));
    const b = setup(); await screen.findByRole('group', { name: '思考深度' });
    await openChannelTab();
    const favorites = screen.getByRole('group', { name: '收藏组合' }); const recent = screen.getByRole('group', { name: '最近选择' });
    expect(within(favorites).getAllByRole('option')).toHaveLength(2); expect(within(favorites).getAllByText('provider-a/gpt-research')).toHaveLength(2); expect(within(recent).getByText('provider-b/gpt-research')).toBeVisible();
    expect(within(favorites).getByRole('option', { name: /v1 · 思考 low/ })).toBeVisible(); expect(within(favorites).getByRole('option', { name: /v2 · 思考 high/ })).toBeVisible();
    fireEvent.change(screen.getByLabelText('模型名称'), { target: { value: 'high' } }); expect(within(favorites).getAllByRole('option')).toHaveLength(1); expect(within(recent).getByRole('option')).toBeVisible();
    fireEvent.click(within(favorites).getByRole('option')); await screen.findByRole('dialog', { name: '使用模型组合' });
    expect(screen.getByText('provider-a/gpt-research')).toBeVisible(); expect(screen.getByText('所选版本 v2')).toBeVisible(); expect(b.save).not.toHaveBeenCalled();
  });
  it('keeps model-only as an explicit dialog choice for channel combinations', async () => {
    const b = setup(undefined, 'low');
    b.profile.mockResolvedValue({ ...direct, selection: { runtime: 'claude', source: { kind: 'copy_local', source_root: 'C:/private', include_tools: false, copy_file_credentials: false } } });
    const channels = await openChannelTab();
    expect(within(channels).queryByRole('button', { name: /^仅使用模型/ })).not.toBeInTheDocument();
    fireEvent.click(within(channels).getByRole('option', { name: /^synthetic-model/ }));
    await screen.findByRole('dialog', { name: '使用模型组合' });
    fireEvent.click(screen.getByRole('button', { name: '仅使用模型' }));
    await waitFor(() => expect(b.save).toHaveBeenCalledOnce()); expect(b.save.mock.calls[0][2]).not.toHaveProperty('reasoning_effort'); expect(b.state.requests.every(request => request.method === 'GET')).toBe(true);
  });
  it('keeps the saved current effort visible while another effort switch is in flight', async () => {
    const b = setup(undefined, 'low'); const pending = deferred<AgentInstance>(); b.save.mockReturnValueOnce(pending.promise);
    const effortGroup = await screen.findByRole('group', { name: '思考深度' });
    expect(within(screen.getByRole('group', { name: '当前选择' })).getByRole('option')).toHaveAttribute('title', expect.stringContaining('思考 low'));
    fireEvent.click(within(effortGroup).getByRole('button', { name: 'high' }));
    expect(within(effortGroup).getByRole('button', { name: 'high' })).toHaveAttribute('aria-busy', 'true');
    expect(within(screen.getByRole('group', { name: '当前选择' })).getByRole('option')).toHaveAttribute('title', expect.stringContaining('思考 low'));
    expect(within(screen.getByRole('group', { name: '当前选择' })).getByRole('option')).toHaveAttribute('aria-disabled', 'true');
    await act(async () => pending.resolve({ ...b.instance, version: '2', reasoning_effort: 'high' }));
    await waitFor(() => expect(b.props.onSaved).toHaveBeenCalledOnce());
  });
  it.each([false, true])('can preview and reapply the current historical channel after native configuration changed (favorited: %s)', async favorite => {
    const channelA = channel({ default_model: 'old-model', models: [{ id: 'old-model', label: null, origin: 'manual', observed_at: null }] });
    const channelB = channel({ ...channelA, id: 'channel-b', name: '渠道 B' });
    const historicalSource = { ...channelSource(channelA), evidence: 'last_run' as const };
    const saved = modelCombination(instances[1], 'old-model', historicalSource, 'low');
    localStorage.setItem('prismlab:model-combinations:v1', JSON.stringify({ favorites: favorite ? [saved] : [], recent: [] }));
    const b = setup(config => { config.state.channels = [channelA, channelB]; config.state.applied.claude = { ...config.state.applied.claude, version: '8', status: 'managed', channel_id: channelB.id, channel_version: channelB.version }; }, 'low');
    b.rerender(<ChatModelPicker {...b.props} source={historicalSource}/>);
    await screen.findByRole('group', { name: '模型来源' });
    const current = screen.getByRole('group', { name: '当前选择' });
    expect(within(current).getByRole('option')).toHaveAttribute('title', 'claude · 上次运行来源 · 合成 Anthropic · 思考 low');
    expect(screen.getAllByRole('option').filter(option => option.getAttribute('aria-selected') === 'true')).toHaveLength(1);
    fireEvent.click(within(current).getByRole('button', { name: '预览此渠道组合' }));
    await screen.findByRole('region', { name: '字段差异' });
    expect(b.props.onClose).not.toHaveBeenCalled(); expect(b.save).not.toHaveBeenCalled();
    expect(b.state.requests.find(request => request.path.endsWith('/preview'))?.body).toMatchObject({ expected_version: '8', action: 'apply', channel_id: channelA.id, channel_version: channelA.version });
    expect(b.state.applied.claude.channel_id).toBe(channelB.id); expect(b.state.requests.some(request => request.path.endsWith('/apply'))).toBe(false); expect(b.save).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '备份并应用' }));
    await waitFor(() => expect(b.props.onSaved).toHaveBeenCalledWith(b.instance));
    expect(b.state.applied.claude.channel_id).toBe(channelA.id); expect(b.state.requests.filter(request => request.path.endsWith('/apply'))).toHaveLength(1);
    expect(b.save).not.toHaveBeenCalled(); expect(b.props.onRefresh).toHaveBeenCalledOnce();
    expect(JSON.parse(localStorage.getItem('prismlab:model-combinations:v1')!).recent[0]).toMatchObject({ model: 'old-model', effort: 'low', source: { channelId: channelA.id, evidence: 'written' } });
  });
  it('locks the current-channel preview while disconnected or an instance write is uncertain', async () => {
    const b = setup(); const source = { ...channelSource(channel()), evidence: 'last_run' as const };
    b.rerender(<ChatModelPicker {...b.props} source={source} connected={false}/>);
    expect(screen.getByRole('button', { name: '预览此渠道组合' })).toBeDisabled();
    b.rerender(<ChatModelPicker {...b.props} source={source}/>);
    b.save.mockRejectedValueOnce(new ApiError('network_error', '模型保存结果未知'));
    fireEvent.click(screen.getByRole('button', { name: '手动输入模型 ID' }));
    fireEvent.change(screen.getByLabelText('手动模型 ID'), { target: { value: 'replacement' } });
    fireEvent.click(screen.getByRole('button', { name: '保存模型配置' }));
    await screen.findByText('尚未确认请求结果'); expect(screen.getByRole('button', { name: '返回模型列表' })).toBeDisabled(); expect(screen.queryByRole('button', { name: '预览此渠道组合' })).not.toBeInTheDocument();
    expect(b.profile).not.toHaveBeenCalled(); expect(b.state.requests.some(request => request.path.endsWith('/preview') || request.path.endsWith('/apply'))).toBe(false);
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(b.props.onSaved).toHaveBeenCalled());
    expect(b.save.mock.calls[1]).toEqual(b.save.mock.calls[0]);
  });
});

describe('channel model identities', () => {
  it('uses source IDs and runtime protocols, not model prefixes, and keeps unknown sources unverified', () => {
    expect(sourceChannel({ key: 'unverified:any', label: '未知', evidence: 'unknown' })).toBeNull(); expect(sourceChannel({ key: 'channel:a:b:12', label: '渠道', evidence: 'last_run' })).toEqual({ id: 'a:b', version: '12' });
    expect(modelWriter('gemini')).toBeNull(); expect(configuredChannelModels('gemini', [channel()])).toEqual([]);
    expect(modelWriter('opencode')).toBe('opencode'); expect(configuredChannelModels('opencode', [channel({ auth: 'bearer' })])).toEqual([]);
    expect(configuredChannelModels('codex', [channel()])).toEqual([]); expect(modelSourceLabel(channelSource(channel()))).toBe('已配置渠道 · 合成 Anthropic'); expect(modelSourceLabel(channelSource(channel(), 'written'))).toBe('曾写入渠道 · 合成 Anthropic');
  });
});

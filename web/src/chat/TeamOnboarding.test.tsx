import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { catalogLaunchView, instances, project, runtimeCatalog } from '../test/chatFixtures';
import AgentSetup from './AgentSetup';
import type { AgentInstance, NativeProfileState } from './types';

function chooseCustomModel(label: RegExp, modelId: string) {
  fireEvent.click(screen.getByRole('combobox', { name: label }));
  const picker = screen.getByRole('dialog', { name: '选择模型' });
  fireEvent.click(within(picker).getByRole('button', { name: '自定义模型 ID' }));
  const custom = screen.getByRole('dialog', { name: '自定义模型' });
  fireEvent.change(within(custom).getByLabelText('模型 ID'), { target: { value: modelId } });
  fireEvent.click(within(custom).getByRole('button', { name: '采用此模型' }));
}
function setup() {
  const api = new ApiClient('key'); const saved = new Map<string, AgentInstance>();
  const configured = new Set<string>(instances.map(item => item.instance_id));
  const source: NativeProfileState = { configured: false, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: { source_root: 'D:\\native', global_config_file: null }, capabilities: { automatic: true, fine: false, summary_only: false, reason: null } };
  let currentProject = project({ mode: 'automatic', coordinator: { instance_id: instances[0].instance_id, session_id: null }, executor_ids: [instances[1].instance_id] });
  vi.spyOn(api, 'agentRuntimes').mockResolvedValue(runtimeCatalog);
  vi.spyOn(api, 'agentRuntimeLogin').mockResolvedValue({ items: [] });
  vi.spyOn(api, 'agentModels').mockImplementation(async (_project, runtime) => ({
    runtime: runtimeCatalog.items.find(item => item.runtime === runtime) ?? runtimeCatalog.items[1],
    items: [], default_model: null, notices: [],
  }));
  vi.spyOn(api, 'project').mockImplementation(async () => currentProject);
  vi.spyOn(api, 'instances').mockImplementation(async () => ({ items: [...instances, ...saved.values()] }));
  vi.spyOn(api, 'nativeProfile').mockImplementation(async (_project, id) => ({ ...source, configured: configured.has(id) }));
  vi.spyOn(api, 'previewNativeProfile').mockImplementation(async (_project, _id, selection) => ({ runtime: selection.runtime, source_root: 'D:\\native', private_native_root: 'D:\\private', files: [], notes: [], capabilities: source.capabilities }));
  const create = vi.spyOn(api, 'saveInstance').mockImplementation(async (_project, id, body) => {
    const instance = { ...instances[0], ...body, instance_id: id, version: '1', availability: 'requires_authorization' as const };
    saved.set(id, instance); return instance;
  });
  const saveProfile = vi.spyOn(api, 'saveNativeProfile').mockImplementation(async (_project, id) => { const instance = { ...saved.get(id)!, version: '2', availability: 'available' as const }; saved.set(id, instance); configured.add(id); return instance; });
  const launch = vi.spyOn(api, 'instanceLaunch').mockImplementation(async (_project, id) => catalogLaunchView(saved.get(id)!, runtimeCatalog.items.find(item => item.runtime === saved.get(id)!.runtime)!, configured.has(id)));
  const confirmLaunch = vi.spyOn(api, 'saveInstanceLaunch').mockImplementation(async (_project, id) => { const instance = { ...saved.get(id)!, version: '2', availability: 'available' as const }; saved.set(id, instance); configured.add(id); return instance; });
  const select = vi.spyOn(api, 'selectCoordinator').mockImplementation(async (_project, body) => {
    currentProject = { ...currentProject, version: String(Number(currentProject.version) + 1), coordinator: body.instance_id ? { instance_id: body.instance_id, session_id: null } : null, executor_ids: body.executor_ids, mode: body.mode };
    return currentProject;
  });
  const props = { api, project: currentProject, instances, connected: true, onClose: vi.fn(), onSaved: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined), onFailure: vi.fn() };
  return { ...render(<AgentSetup {...props}/>), props, create, saved, saveProfile, launch, confirmLaunch, select };
}
const RUNTIME_LABEL: Record<string, RegExp> = { codex: /Codex CLI/, claude: /Claude Code/, opencode: /OpenCode/ };
async function enter(runtime = 'codex') {
  fireEvent.click(screen.getByRole('button', { name: '添加助手' }));
  fireEvent.click(await screen.findByRole('radio', { name: RUNTIME_LABEL[runtime] ?? new RegExp(runtime, 'i') }));
  const summary = screen.getByText('名称与说明', { selector: 'summary' });
  if (!(summary.parentElement as HTMLDetailsElement).open) fireEvent.click(summary);
  fireEvent.change(screen.getByLabelText(/^名称/), { target: { value: '新协作助手' } });
}
describe('new team assistant continuity', () => {
  it('retains an existing model draft through an inactive settings round trip', async () => {
    const { props, rerender } = setup();
    await waitFor(() => expect(screen.getAllByRole('button', { name: '修改模型 分析实例' })[0]).toBeEnabled());
    fireEvent.click(screen.getAllByRole('button', { name: '修改模型 分析实例' })[0]);
    chooseCustomModel(/^模型/, 'model-before-settings');
    rerender(<AgentSetup {...props} active={false}/>); rerender(<AgentSetup {...props}/>);
    expect(screen.getByRole('combobox', { name: /^模型/ })).toHaveTextContent('model-before-settings');
  });
  it('uses a confirmed creation through a failed parent refresh, resumes its source and joins only by explicit choice', async () => {
    const { props, create, saveProfile, select } = setup(); props.onRefresh.mockRejectedValue(new Error('refresh delayed'));
    await enter(); chooseCustomModel(/^模型名称/, 'provider/draft');
    fireEvent.click(screen.getByRole('button', { name: '仅添加' }));
    const added = await screen.findByRole('region', { name: '刚创建的助手' });
    await waitFor(() => expect(added).toHaveTextContent('配置来源已登记'));
    await waitFor(() => expect(added).toHaveFocus());
    expect(added).toHaveTextContent('已保存，未加入本对话');
    expect(screen.getByRole('switch', { name: '启用协作助手 新协作助手' })).not.toBeChecked();
    expect(create).toHaveBeenCalledOnce(); expect(saveProfile.mock.calls[0][2].expected_version).toBe('1'); expect(select).not.toHaveBeenCalled();
    fireEvent.click(within(added).getByRole('button', { name: '查看配置来源' }));
    const source = await screen.findByRole('dialog', { name: '新协作助手 · 配置来源' }); expect(screen.getAllByRole('dialog')).toHaveLength(1);
    expect(source).toHaveTextContent('provider/draft');
    fireEvent.click(within(source).getByRole('button', { name: '返回' }));
    await waitFor(() => expect(screen.getByRole('region', { name: '刚创建的助手' })).toHaveFocus());
    fireEvent.click(within(screen.getByRole('region', { name: '刚创建的助手' })).getByRole('button', { name: '加入本对话' }));
    await waitFor(() => expect(select).toHaveBeenCalledOnce());
    expect(select.mock.calls[0][1]).toMatchObject({ instance_id: instances[0].instance_id, executor_ids: [instances[1].instance_id, create.mock.calls[0][1]] });
    await waitFor(() => expect(screen.getByRole('region', { name: '刚创建的助手' })).toHaveTextContent('已加入本对话'));
    expect(screen.getByRole('switch', { name: '启用协作助手 新协作助手' })).toBeChecked();
    expect(screen.getByRole('switch', { name: '启用协作助手 审查实例' })).toBeChecked();
  });
  it('continues a catalog assistant directly to executable confirmation and keeps the saved instance visible', async () => {
    const { create, launch, confirmLaunch, select } = setup(); await enter('opencode');
    fireEvent.click(screen.getByRole('button', { name: '仅添加' }));
    const added = await screen.findByRole('region', { name: '刚创建的助手' });
    await waitFor(() => expect(added).toHaveTextContent('启动程序已确认'));
    expect(launch).toHaveBeenCalledWith(project().project_id, create.mock.calls[0][1]);
    expect(confirmLaunch).toHaveBeenCalledOnce(); expect(select).not.toHaveBeenCalled();
    fireEvent.click(within(added).getByRole('button', { name: '确认启动程序' }));
    const dialog = await screen.findByRole('dialog', { name: '新协作助手 · 启动确认' }); expect(screen.getAllByRole('dialog')).toHaveLength(1);
    await waitFor(() => expect(within(dialog).getByRole('button', { name: '已确认启动程序' })).toBeDisabled());
  });
  it('retries an uncertain creation with the identical id and body before opening configuration', async () => {
    const { create, select } = setup(); create.mockRejectedValueOnce(new ApiError('network_error', '新增结果未知'));
    await enter(); fireEvent.click(screen.getByRole('button', { name: '仅添加' })); await screen.findByText('新增结果未知');
    expect(screen.getByLabelText(/^名称/)).toBeDisabled(); expect(screen.getByRole('button', { name: '取消新增' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    const added = await screen.findByRole('region', { name: '刚创建的助手' });
    await waitFor(() => expect(added).toHaveTextContent('配置来源已登记'));
    expect(create.mock.calls[1]).toEqual(create.mock.calls[0]); expect(select).not.toHaveBeenCalled();
  });
  it('keeps model drafts per runtime and prevents Enter or a team save from discarding the new draft', async () => {
    const { create, select } = setup();
    await waitFor(() => expect(screen.getByRole('radio', { name: /^自动/ })).toBeEnabled());
    fireEvent.click(screen.getByRole('switch', { name: '启用协作助手 审查实例' }));
    expect(screen.getByRole('button', { name: '保存协作选择' })).toBeEnabled();
    await enter();
    chooseCustomModel(/^模型名称/, 'codex-draft');
    fireEvent.click(screen.getByRole('radio', { name: /Claude Code/ }));
    expect(screen.getByRole('combobox', { name: /^模型名称/ })).toHaveTextContent('默认模型');
    chooseCustomModel(/^模型名称/, 'claude-draft');
    fireEvent.click(screen.getByRole('radio', { name: /Codex CLI/ }));
    expect(screen.getByRole('combobox', { name: /^模型名称/ })).toHaveTextContent('codex-draft');
    fireEvent.keyDown(screen.getByLabelText(/^名称/), { key: 'Enter' });
    expect(select).not.toHaveBeenCalled(); expect(create).not.toHaveBeenCalled(); expect(screen.getByRole('button', { name: '保存协作选择' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '收起' })); expect(screen.getByRole('button', { name: '保存协作选择' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '继续添加' })); expect(screen.getByRole('combobox', { name: /^模型名称/ })).toHaveTextContent('codex-draft');
    fireEvent.click(screen.getByRole('button', { name: '取消新增' })); await waitFor(() => expect(screen.getByRole('button', { name: '保存协作选择' })).toBeEnabled());
    expect(create).not.toHaveBeenCalled(); expect(select).not.toHaveBeenCalled();
  });
  it('does not join an unavailable assistant or bypass a locked team', async () => {
    const { props, create, rerender } = setup(); create.mockImplementationOnce(async (_project, id, body) => ({ ...instances[0], ...body, instance_id: id, version: '1', availability: 'missing' }));
    await enter(); fireEvent.click(screen.getByRole('button', { name: '仅添加' }));
    const added = await screen.findByRole('region', { name: '刚创建的助手' });
    expect(within(added).getByRole('button', { name: '加入本对话' })).toBeDisabled();
    const id = create.mock.calls[0][1];
    rerender(<AgentSetup {...props} instances={[...instances, { ...instances[0], instance_id: id, label: '新协作助手', availability: 'available' }]} project={{ ...props.project, available_actions: [], roster_lock_reason: '等待当前输入处理完毕' }}/>);
    expect(within(screen.getByRole('region', { name: '刚创建的助手' })).getByRole('button', { name: '加入本对话' })).toBeDisabled();
    expect(screen.getAllByText('等待当前输入处理完毕').length).toBeGreaterThan(0);
    await act(async () => undefined);
  });
});

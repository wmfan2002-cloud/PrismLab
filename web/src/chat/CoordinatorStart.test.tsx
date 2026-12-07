import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { LabLifecycleScope } from '../LabLifecycle';
import { catalogLaunchView, instances, project, runtimeCatalog, runtimeOption } from '../test/chatFixtures';
import CoordinatorStart from './CoordinatorStart';
import { AuthorizationDialog } from './AgentSetup';
import { PRESERVED_MODEL_HINT } from './labels';
import type { AgentInstance, NativeProfileState } from './types';
import { selectAgent } from '../test/agentSelect';
import { catalog as installationCatalog } from '../test/agentConfigFixtures';

function setup(existing: AgentInstance[] = [], configured = false, authorized = false, catalog = Promise.resolve(runtimeCatalog)) {
  const api = new ApiClient('key');
  const directory = new Map(existing.map(item => [item.instance_id, item]));
  let created = existing[0] ?? { ...instances[0], instance_id: 'new-coordinator' };
  const profile: NativeProfileState = { configured, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: { source_root: 'D:\\native', global_config_file: null }, capabilities: { automatic: true, fine: false, summary_only: false, reason: '精细模式目前不可用，需明确选择自动模式。' } };
  const snapshot = project({ authorization: { native_config: authorized, model_calls: authorized, max_turns: authorized ? 10 : 0, used_turns: 0 } });
  const add = vi.spyOn(api, 'saveInstance').mockImplementation(async (_project, id, body) => {
    created = { ...created, ...body, instance_id: id, version: '1', availability: 'available' };
    directory.set(id, created);
    return created;
  });
  const read = vi.spyOn(api, 'nativeProfile').mockImplementation(async () => ({ ...profile }));
  const preview = vi.spyOn(api, 'previewNativeProfile').mockImplementation(async (_project, _instance, selection) => ({ runtime: selection.runtime, source_root: 'D:\\native', private_native_root: 'D:\\private\\instance', files: [], notes: [], capabilities: profile.capabilities }));
  const save = vi.spyOn(api, 'saveNativeProfile').mockImplementation(async (_project, id, body) => {
    profile.configured = true; profile.selection = body.selection; profile.consent = body.consent;
    const base = directory.get(id) ?? created;
    const updated = { ...base, version: String(Number(base.version) + 1), availability: 'available' as const };
    directory.set(id, updated);
    return updated;
  });
  vi.spyOn(api, 'instances').mockImplementation(async () => ({ items: [...directory.values()] }));
  vi.spyOn(api, 'project').mockImplementation(async () => snapshot);
  const select = vi.spyOn(api, 'selectCoordinator').mockImplementation(async (_project, body) => project({ ...snapshot, version: '2', coordinator: body.instance_id ? { instance_id: body.instance_id, session_id: null } : null, executor_ids: body.executor_ids, mode: body.mode }));
  const previewCoordinator = vi.spyOn(api, 'previewCoordinator');
  const authorize = vi.spyOn(api, 'authorize').mockImplementation(async (_project, body) => project({ version: '3', coordinator: { instance_id: created.instance_id, session_id: null }, mode: 'automatic', authorization: { native_config: body.allow_native_config, model_calls: body.allow_model_calls, max_turns: body.max_turns, used_turns: 0 }, available_actions: ['send', 'authorize'] }));
  vi.spyOn(api, 'agentRuntimes').mockReturnValue(catalog);
  vi.spyOn(api, 'agentRuntimeLogin').mockResolvedValue({ items: [] });
  vi.spyOn(api, 'agentModels').mockResolvedValue({ runtime: runtimeCatalog.items[0], items: [], default_model: null, notices: [] });
  const send = vi.spyOn(api, 'sendMessage');
  const props = { api, project: snapshot, instances: existing, connected: true, onClose: vi.fn(), onProgress: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined), onFailure: vi.fn() };
  return { ...render(<CoordinatorStart {...props}/>), props, add, read, preview, save, select, previewCoordinator, authorize, send };
}

async function pickRuntime(displayName: string) {
  const matcher = new RegExp(`^${displayName.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}`);
  const radio = await screen.findByRole('radio', { name: matcher });
  fireEvent.click(radio);
}

function openAdvanced() {
  const summary = screen.getByText('高级选项（模型与团队）');
  const details = summary.closest('details');
  if (details && !details.open) fireEvent.click(summary);
}

function chooseCustomModel(modelId: string) {
  openAdvanced();
  fireEvent.click(screen.getByRole('combobox', { name: /^模型/ }));
  fireEvent.click(screen.getByRole('button', { name: '自定义模型 ID' }));
  fireEvent.change(screen.getByLabelText('模型 ID'), { target: { value: modelId } });
  fireEvent.click(screen.getByRole('button', { name: '采用此模型' }));
}

describe('first native coordinator setup', () => {
  it('keeps the instance draft through installation help and rechecks before continuing source setup', async () => {
    const user = userEvent.setup();
    const missing = { ...runtimeCatalog, items: runtimeCatalog.items.map(item => ({ ...item, detection: { ...item.detection, status: 'missing' as const, count: 0, reason: '未找到 Agent 入口。' } })) };
    const { props, add, save, send } = setup([], false, false, Promise.resolve(missing));
    vi.spyOn(props.api, 'agentCatalog').mockResolvedValue(installationCatalog());
    const unready = await screen.findByRole('list', { name: '未就绪或未安装的 Agent' });
    await user.click(within(unready).getByRole('button', { name: /^Codex CLI/ }));
    chooseCustomModel('research-model');
    fireEvent.change(screen.getByLabelText(/助手名称/), { target: { value: '研究助手草稿' } });
    const facts = screen.getByRole('region', { name: 'Codex CLI 的能力与检测结果' });
    await user.click(within(facts).getByRole('button', { name: '安装命令' }));
    const guide = await screen.findByRole('dialog', { name: 'Codex CLI · 安装指引' });
    fireEvent.change(await within(guide).findByLabelText('安装指引平台'), { target: { value: 'windows' } });
    expect(within(guide).getByLabelText('PowerShell 安装命令')).toHaveTextContent('npm.cmd install -g @openai/codex');
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Codex CLI · 安装指引' })).not.toBeInTheDocument());
    expect(screen.getByRole('combobox', { name: /^模型/ })).toHaveTextContent('research-model');
    expect(screen.getByLabelText(/助手名称/)).toHaveValue('研究助手草稿'); expect(add).not.toHaveBeenCalled();
    await user.click(within(screen.getByRole('region', { name: 'Codex CLI 的能力与检测结果' })).getByRole('button', { name: '安装命令' }));
    const reopened = screen.getByRole('dialog', { name: 'Codex CLI · 安装指引' });
    vi.mocked(props.api.agentRuntimes).mockResolvedValue(runtimeCatalog);
    await user.click(within(reopened).getByRole('button', { name: '重新检测' }));
    await waitFor(() => expect(props.api.agentRuntimes).toHaveBeenCalledWith({ refresh: true }));
    await user.click(within(reopened).getByRole('button', { name: /继续配置|返回配置/ }));
    expect(await screen.findByRole('radio', { name: /^Codex CLI/ })).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByRole('combobox', { name: /^模型/ })).toHaveTextContent('research-model');
    expect(screen.getByLabelText(/助手名称/)).toHaveValue('研究助手草稿');
    fireEvent.click(screen.getByRole('button', { name: '调整配置来源' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    expect(add.mock.calls[0][2]).toMatchObject({ runtime: 'codex', label: '研究助手草稿', model: 'research-model' });
    expect(save).not.toHaveBeenCalled(); expect(send).not.toHaveBeenCalled();
  });

  it('chooses a model during creation and keeps separate drafts when switching runtimes', async () => {
    const { add, save, send } = setup();
    await pickRuntime('Codex CLI');
    chooseCustomModel('codex-research-model');
    expect(screen.getByRole('combobox', { name: /^模型/ })).toHaveTextContent('codex-research-model');
    await pickRuntime('Claude Code');
    expect(screen.getByRole('combobox', { name: /^模型/ })).toHaveTextContent('默认模型');
    chooseCustomModel('claude-writing-model');
    await pickRuntime('Codex CLI');
    expect(screen.getByRole('combobox', { name: /^模型/ })).toHaveTextContent('codex-research-model');
    fireEvent.click(screen.getByRole('button', { name: '调整配置来源' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    expect(add.mock.calls[0][2]).toMatchObject({ runtime: 'codex', model: 'codex-research-model' });
    expect(screen.getByText(/codex-research-model/)).toBeVisible(); expect(save).not.toHaveBeenCalled(); expect(send).not.toHaveBeenCalled();
  });

  it('offers only saved same-runtime model choices and still allows the native default', async () => {
    const { add } = setup([{ ...instances[0], model: 'saved-codex-model' }, { ...instances[1], model: 'other-runtime-model' }]);
    fireEvent.click(screen.getByRole('button', { name: '添加新的助手' }));
    await pickRuntime('Codex CLI');
    openAdvanced();
    fireEvent.click(screen.getByRole('combobox', { name: /^模型/ }));
    expect(screen.queryByRole('option', { name: /other-runtime-model/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('option', { name: 'saved-codex-model' }));
    expect(screen.getByRole('combobox', { name: /^模型/ })).toHaveTextContent('saved-codex-model');
    fireEvent.click(screen.getByRole('combobox', { name: /^模型/ }));
    fireEvent.click(screen.getByRole('option', { name: /默认模型/ }));
    fireEvent.click(screen.getByRole('button', { name: '调整配置来源' }));
    await waitFor(() => expect(add).toHaveBeenCalled());
    expect(add.mock.calls[0][2].model).toBeNull();
  });

  it('allows an explicitly advertised session model choice without command-line model arguments', async () => {
    const catalog = { ...runtimeCatalog, items: runtimeCatalog.items.map(item => item.runtime === 'opencode' ? { ...item, model_arguments: false, model_selection: 'session_config' as const } : item) };
    const { props, add } = setup([], false, false, Promise.resolve(catalog));
    const opencode = catalog.items.find(item => item.runtime === 'opencode')!;
    vi.spyOn(props.api, 'instanceLaunch').mockResolvedValue(catalogLaunchView({ ...instances[0], runtime: 'opencode', model: 'provider/session-model' }, opencode, false));
    await pickRuntime('OpenCode');
    chooseCustomModel('provider/session-model');
    fireEvent.click(screen.getByRole('button', { name: '确认启动程序' }));
    await waitFor(() => expect(add).toHaveBeenCalledOnce());
    expect(add.mock.calls[0][2]).toMatchObject({ runtime: 'opencode', model: 'provider/session-model' });
  });

  it('keeps a fast-agent creation draft and its recovery hint specific to the selected runtime', async () => {
    const fast = runtimeOption({ runtime: 'fast-agent', display_name: 'fast-agent', model_arguments: true, model_selection: 'arguments', model_resume: 'preserve' });
    const { props, add, send } = setup([], false, false, Promise.resolve({ ...runtimeCatalog, items: [...runtimeCatalog.items, fast] }));
    vi.spyOn(props.api, 'instanceLaunch').mockResolvedValue(catalogLaunchView({ ...instances[0], runtime: 'fast-agent', model: 'provider/research' }, fast, false));
    await pickRuntime('fast-agent'); openAdvanced(); expect(screen.getByText(PRESERVED_MODEL_HINT)).toBeVisible();
    chooseCustomModel('provider/research');
    await pickRuntime('Codex CLI'); expect(screen.queryByText(PRESERVED_MODEL_HINT)).not.toBeInTheDocument();
    chooseCustomModel('codex/draft');
    await pickRuntime('fast-agent'); expect(screen.getByRole('combobox', { name: /^模型/ })).toHaveTextContent('provider/research'); expect(screen.getByText(PRESERVED_MODEL_HINT)).toBeVisible();
    expect(add).not.toHaveBeenCalled(); fireEvent.click(screen.getByRole('button', { name: '确认启动程序' }));
    await waitFor(() => expect(add).toHaveBeenCalledOnce()); expect(add.mock.calls[0][2]).toMatchObject({ runtime: 'fast-agent', model: 'provider/research' }); expect(send).not.toHaveBeenCalled();
  });

  it('does not add an unsupported model override or submit while the form is composing', async () => {
    const catalog = { ...runtimeCatalog, items: runtimeCatalog.items.map(item => item.runtime === 'codex' ? { ...item, model_arguments: false } : item) };
    const { add } = setup([], false, false, Promise.resolve(catalog));
    await pickRuntime('Codex CLI'); openAdvanced();
    expect(screen.getByText('此 Agent 当前使用 默认模型。')).toBeVisible();
    fireEvent.click(screen.getByRole('combobox', { name: /^模型/ }));
    expect(screen.queryByRole('button', { name: '自定义模型 ID' })).not.toBeInTheDocument();
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    await pickRuntime('Claude Code');
    const nameInput = screen.getByLabelText(/助手名称/);
    fireEvent.compositionStart(nameInput); fireEvent.change(nameInput, { target: { value: '正在输入' } });
    fireEvent.submit(screen.getByRole('button', { name: '开始对话' }).closest('form')!); expect(add).not.toHaveBeenCalled();
    fireEvent.compositionEnd(nameInput);
    await pickRuntime('Codex CLI');
    fireEvent.click(screen.getByRole('button', { name: '调整配置来源' })); await waitFor(() => expect(add).toHaveBeenCalled());
    expect(add.mock.calls[0][2]).toMatchObject({ runtime: 'codex', model: null });
  });

  it('leaves the entire setup flow when opening channel settings from its source step', async () => {
    const { props } = setup();
    await pickRuntime('Codex CLI');
    fireEvent.click(screen.getByRole('button', { name: '调整配置来源' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '管理渠道' })); expect(props.onClose).toHaveBeenCalledOnce();
  });

  it('shows a loading state instead of a partial list and registers nothing until a runtime is picked', async () => {
    let list: (value: typeof runtimeCatalog) => void = () => undefined;
    const { add } = setup([], false, false, new Promise(resolve => { list = resolve; }));
    const next = screen.getByRole('button', { name: '开始对话' });
    expect(screen.queryByRole('radiogroup', { name: '本机已就绪' })).not.toBeInTheDocument();
    expect(screen.getByRole('status')).toHaveTextContent('正在读取 Agent 目录与检测结果…');
    expect(next).toBeDisabled();
    await act(async () => list(runtimeCatalog));
    const ready = await screen.findByRole('radiogroup', { name: '本机已就绪' });
    for (const radio of within(ready).getAllByRole('radio')) expect(radio).toHaveAttribute('aria-checked', 'false');
    openAdvanced();
    expect(screen.getByLabelText(/助手名称/)).toHaveAttribute('placeholder', '主控');
    expect(next).toBeDisabled(); fireEvent.submit(next.closest('form')!); expect(add).not.toHaveBeenCalled();
    await pickRuntime('OpenCode'); expect(next).toBeEnabled();
    expect(screen.getByLabelText(/助手名称/)).toHaveAttribute('placeholder', 'OpenCode 主控');
  });

  it('starts directly without a handoff modal when selecting a configured coordinator on a coordinator-less project', async () => {
    const { props, select, previewCoordinator } = setup([instances[0]], true, true);
    selectAgent('主控', 'codex-one');
    await waitFor(() => expect(screen.getByText('使用已保存配置')).toBeVisible());
    expect(screen.getByLabelText('运行模式')).toHaveValue('automatic');
    fireEvent.click(screen.getByRole('button', { name: '开始对话' }));
    await waitFor(() => expect(props.onClose).toHaveBeenCalledOnce());
    expect(previewCoordinator).not.toHaveBeenCalled();
    expect(screen.queryByRole('dialog', { name: '确认主控交接' })).not.toBeInTheDocument();
    expect(select.mock.calls[0][1]).toMatchObject({ instance_id: 'codex-one', executor_ids: [], mode: 'automatic', expected_version: '1' });
    expect(props.onProgress).toHaveBeenCalledOnce();
  });

  it('enables a configured Claude Fine capability and displays the backend restriction instead of hardcoding a runtime ban', async () => {
    const { read, select, props } = setup([instances[1]], true, true);
    read.mockResolvedValue({ configured: true, selection: { runtime: 'claude', source: { kind: 'environment_only' } }, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: true, fine: true, summary_only: true, reason: '仅 API/bare 来源可用；全部工具执行前逐项确认，OAuth 来源不可用。' } });
    selectAgent('主控', instances[1].instance_id);
    expect(await screen.findByText('仅 API/bare 来源可用；全部工具执行前逐项确认，OAuth 来源不可用。')).toBeVisible();
    expect(screen.getByRole('option', { name: /精细 ·/ })).toBeEnabled();
    fireEvent.change(screen.getByLabelText('运行模式'), { target: { value: 'fine' } });
    expect(screen.getByText('精细模式在关键操作执行前逐项确认。')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '开始对话' }));
    await waitFor(() => expect(props.onClose).toHaveBeenCalledOnce());
    expect(select.mock.calls[0][1]).toMatchObject({ instance_id: 'claude-one', mode: 'fine' });
  });

  it.each(['claude', 'codex'] as const)('takes %s from an empty directory to a selected coordinator using default local source without an implicit model call', async runtime => {
    const { add, save, select, authorize, send, props } = setup();
    await pickRuntime(runtime === 'claude' ? 'Claude Code' : 'Codex CLI');
    expect(screen.getByText('默认沿用本机配置')).toBeVisible();
    expect(screen.getByLabelText('运行模式')).toHaveValue('automatic');
    expect(screen.getByText('自动模式在授权范围内自主推进，可随时暂停或停止。')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '开始对话' }));
    await waitFor(() => expect(props.onClose).toHaveBeenCalledOnce());
    expect(add.mock.calls[0][2]).toMatchObject({ runtime, model: null, label: runtime === 'claude' ? 'Claude Code 主控' : 'Codex 主控' });
    expect(save.mock.calls[0][2]).toMatchObject({ selection: { runtime, source: { kind: 'direct_local' } }, consent: { copy_configuration: false, copy_file_credentials: false } });
    expect(select.mock.calls[0][1]).toMatchObject({ instance_id: add.mock.calls[0][1], executor_ids: [], mode: 'automatic' });
    expect(authorize).not.toHaveBeenCalled();
    expect(props.onProgress).toHaveBeenLastCalledWith(expect.objectContaining({ coordinator: { instance_id: add.mock.calls[0][1], session_id: null } }));
    expect(send).not.toHaveBeenCalled();
  });

  it('reuses a configured instance without recopying credentials or forcing an executor', async () => {
    const { add, save, select, authorize, props } = setup([instances[0]], true, true);
    selectAgent('主控', instances[0].instance_id);
    await waitFor(() => expect(screen.getByText('使用已保存配置')).toBeVisible());
    fireEvent.click(screen.getByRole('button', { name: '开始对话' }));
    await waitFor(() => expect(props.onClose).toHaveBeenCalledOnce());
    expect(add).not.toHaveBeenCalled(); expect(save).not.toHaveBeenCalled(); expect(authorize).not.toHaveBeenCalled();
    expect(select.mock.calls[0][1].executor_ids).toEqual([]);
  });

  it('preserves the chosen instance when reading its source fails and permits a direct retry', async () => {
    const { read, select } = setup([instances[0]], true);
    read.mockRejectedValueOnce(new ApiError('network_error', '配置来源读取失败'));
    selectAgent('主控', instances[0].instance_id);
    expect(await screen.findByRole('alert')).toHaveTextContent('配置来源读取失败');
    fireEvent.click(screen.getByRole('button', { name: '重新读取配置' }));
    await waitFor(() => expect(screen.getByText('使用已保存配置')).toBeVisible());
    expect(screen.getByLabelText('运行模式')).toBeEnabled();
    expect(screen.getByLabelText('主控')).toHaveAttribute('data-value', instances[0].instance_id);
    expect(select).not.toHaveBeenCalled();
  });

  it('can adjust source for a newly registered instance and return without creating duplicates or opening stacked dialogs', async () => {
    const { add, props } = setup();
    await pickRuntime('Codex CLI');
    fireEvent.click(screen.getByRole('button', { name: '调整配置来源' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '返回' })).toBeEnabled());
    expect(screen.getAllByRole('dialog')).toHaveLength(1);
    fireEvent.click(screen.getByRole('button', { name: '返回' }));
    expect(screen.getByLabelText('主控')).toHaveAttribute('data-value', add.mock.calls[0][1]);
    fireEvent.click(screen.getByRole('button', { name: '添加新的助手' }));
    const next = screen.getByRole('button', { name: '开始对话' });
    expect(next).toBeDisabled(); fireEvent.submit(next.closest('form')!); expect(add).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('button', { name: '使用已有助手' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '调整配置来源' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '调整配置来源' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    expect(screen.getAllByRole('dialog')).toHaveLength(1); expect(add).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('button', { name: '其他配置来源' }));
    const source = screen.getByRole('radio', { name: /仅用进程环境/ });
    await waitFor(() => expect(source).toBeEnabled()); fireEvent.click(source);
    await waitFor(() => expect(source).toBeChecked());
    await waitFor(() => expect(screen.getByRole('button', { name: '使用此配置' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '使用此配置' }));
    await waitFor(() => expect(screen.getByLabelText('运行模式')).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '调整配置来源' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '返回' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '返回' }));
    await waitFor(() => expect(screen.getByLabelText('运行模式')).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '取消' }));
    expect(props.onClose).toHaveBeenCalledOnce(); expect(add).toHaveBeenCalledTimes(1);
  });

  it('freezes an uncertain instance registration and retries the identical command', async () => {
    const { add } = setup();
    add.mockRejectedValueOnce(new ApiError('network_error', '登记结果未确认'));
    await pickRuntime('Codex CLI');
    fireEvent.click(screen.getByRole('button', { name: '调整配置来源' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('登记结果未确认');
    expect(screen.getByRole('button', { name: '取消' })).toBeDisabled();
    expect(screen.getByLabelText('操作结果')).toHaveFocus();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(add).toHaveBeenCalledTimes(2));
    expect(add.mock.calls[1]).toEqual(add.mock.calls[0]);
  });

  it('creates a catalog (ACP) coordinator, confirms its executable and offers Automatic only', async () => {
    const { add, read, select, props } = setup();
    const option = runtimeCatalog.items.find(item => item.runtime === 'opencode')!;
    let confirmed = false;
    const launch = vi.spyOn(props.api, 'instanceLaunch').mockImplementation(async (_project, id) => catalogLaunchView({ ...instances[0], instance_id: id, runtime: 'opencode' }, option, confirmed));
    const confirm = vi.spyOn(props.api, 'saveInstanceLaunch').mockImplementation(async (_project, id, body) => { confirmed = true; return { ...instances[0], instance_id: id, runtime: 'opencode', version: String(Number(body.expected_version) + 1), availability: 'available' }; });
    read.mockImplementation(async () => ({ configured: confirmed, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: option.modes, kind: 'catalog' }));
    await screen.findByRole('radiogroup', { name: '本机已就绪' });
    fireEvent.click(screen.getByText(/未就绪 \/ 未安装/));
    const unready = screen.getByRole('list', { name: '未就绪或未安装的 Agent' });
    expect(within(unready).getByRole('button', { name: /^Step Code/ })).toBeDisabled();
    expect(within(unready).getByRole('button', { name: /^Tools-less ACP/ })).toBeDisabled();
    expect(screen.getByRole('radio', { name: /^Pi/ })).toBeEnabled();
    await pickRuntime('OpenCode');
    expect(screen.getByRole('radio', { name: /^OpenCode/ })).toHaveTextContent('实验性');
    openAdvanced(); expect(screen.getByPlaceholderText('OpenCode 主控')).toBeVisible();
    // A catalog instance names its confirmation as the launched program, not a native profile source.
    expect(screen.getByRole('button', { name: '确认启动程序' })).toBeEnabled();
    expect(screen.queryByRole('button', { name: '调整配置来源' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '确认启动程序' }));
    await waitFor(() => expect(add).toHaveBeenCalled()); expect(add.mock.calls[0][2]).toMatchObject({ runtime: 'opencode', model: null, label: 'OpenCode 主控' });
    expect(await screen.findByRole('dialog', { name: /启动确认/ })).toBeVisible(); await waitFor(() => expect(launch).toHaveBeenCalled());
    expect(await screen.findByText('C:\\Agents\\opencode.exe acp')).not.toBeVisible(); fireEvent.click(screen.getByText('技术详情')); expect(screen.getByText('C:\\Agents\\opencode.exe acp')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '确认启动程序' }));
    await waitFor(() => expect(confirm).toHaveBeenCalled()); expect(confirm.mock.calls[0][2]).toMatchObject({ executable: 'C:\\Agents\\opencode.exe', expected_version: '1' });
    await screen.findByRole('dialog', { name: '开始对话' }); expect(await screen.findByText('使用已保存配置')).toBeVisible();
    await waitFor(() => expect(screen.getByLabelText('运行模式')).toBeEnabled()); expect(screen.getByRole('option', { name: /精细 ·/ })).toBeDisabled();
    expect(screen.getByRole('button', { name: '确认启动程序' })).toBeEnabled(); expect(screen.queryByRole('button', { name: '调整配置来源' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '开始对话' }));
    await waitFor(() => expect(select).toHaveBeenCalled()); expect(select.mock.calls[0][1]).toMatchObject({ mode: 'automatic' });
  });

  it('lists only coordinator-capable instances and keeps a catalog choice that is not selectable from being created', async () => {
    const executorOnly: AgentInstance = { ...instances[0], instance_id: 'helper', label: '只执行', runtime: 'tools-less', runtime_label: 'Tools-less ACP', roles: ['executor'] };
    const { add } = setup([instances[0], executorOnly]);
    fireEvent.click(screen.getByRole('combobox', { name: '主控' }));
    expect(screen.queryByRole('option', { name: /只执行/ })).not.toBeInTheDocument();
    expect(screen.getByRole('option', { name: /分析实例.*Codex/ })).toBeVisible();
    fireEvent.keyDown(screen.getByRole('searchbox'), { key: 'Escape' });
    fireEvent.click(screen.getByRole('button', { name: '添加新的助手' }));
    await screen.findByRole('radiogroup', { name: '本机已就绪' });
    fireEvent.click(screen.getByText(/未就绪 \/ 未安装/));
    const unready = screen.getByRole('list', { name: '未就绪或未安装的 Agent' });
    expect(within(unready).getByRole('button', { name: /^Step Code/ })).toBeDisabled();
    expect(within(unready).getByRole('button', { name: /^Tools-less ACP/ })).toBeDisabled();
    openAdvanced(); fireEvent.change(screen.getByLabelText(/助手名称/), { target: { value: '我的主控' } });
    expect(screen.getByRole('button', { name: '开始对话' })).toBeDisabled();
    fireEvent.submit(screen.getByRole('button', { name: '开始对话' }).closest('form')!); expect(add).not.toHaveBeenCalled();
  });
});

describe('coordinator setup continuity', () => {
  it('keeps new assistant names and runtime-specific models while comparing an existing assistant', async () => {
    const b = setup([instances[0]], true, true);
    fireEvent.click(screen.getByRole('button', { name: '添加新的助手' }));
    await pickRuntime('Codex CLI'); chooseCustomModel('codex-draft');
    await pickRuntime('Claude Code'); chooseCustomModel('claude-draft');
    fireEvent.change(screen.getByLabelText(/助手名称/), { target: { value: '方法助手草稿' } });
    fireEvent.click(screen.getByRole('button', { name: '使用已有助手' }));
    selectAgent('主控', instances[0].instance_id);
    await waitFor(() => expect(screen.getByLabelText('运行模式')).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '继续填写新助手' }));
    expect(screen.getByRole('radio', { name: /^Claude Code/ })).toHaveAttribute('aria-checked', 'true');
    openAdvanced();
    expect(screen.getByRole('combobox', { name: /^模型/ })).toHaveTextContent('claude-draft');
    expect(screen.getByLabelText(/助手名称/)).toHaveValue('方法助手草稿');
    await pickRuntime('Codex CLI');
    expect(screen.getByRole('combobox', { name: /^模型/ })).toHaveTextContent('codex-draft');
    expect(screen.getByRole('button', { name: '开始对话' })).toBeEnabled();
    expect(b.add).not.toHaveBeenCalled(); expect(b.select).not.toHaveBeenCalled(); expect(b.authorize).not.toHaveBeenCalled(); expect(b.send).not.toHaveBeenCalled();
  });

  it.each(['missing', 'unsupported'] as const)('lets an existing %s instance reach its own configuration without selecting a coordinator', async availability => {
    const existing = { ...instances[0], availability, detail: '需要核对本机启动入口。' }; const b = setup([existing]);
    selectAgent('主控', existing.instance_id);
    expect(await screen.findByText('需要核对本机启动入口。')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '查看安装与配置' }));
    await screen.findByRole('dialog', { name: `${existing.label} · 配置来源` });
    await waitFor(() => expect(screen.getByRole('button', { name: '返回' })).toBeEnabled());
    expect(b.read).toHaveBeenCalledWith('project-research', existing.instance_id);
    fireEvent.click(screen.getByRole('button', { name: '返回' }));
    await waitFor(() => expect(screen.getByLabelText('主控')).toHaveAttribute('data-value', existing.instance_id));
    expect(b.add).not.toHaveBeenCalled(); expect(b.select).not.toHaveBeenCalled(); expect(b.authorize).not.toHaveBeenCalled(); expect(b.send).not.toHaveBeenCalled();
  });

  it('preserves explicit control-mode choices per instance and returns from source adjustment to selection', async () => {
    const b = setup(instances, true, true);
    b.read.mockResolvedValue({ configured: true, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: true, fine: true, summary_only: true, reason: null } });
    selectAgent('主控', instances[0].instance_id);
    await waitFor(() => expect(screen.getByText('使用已保存配置')).toBeVisible());
    expect(screen.getByLabelText('运行模式')).toHaveValue('fine');
    fireEvent.change(screen.getByLabelText('运行模式'), { target: { value: 'automatic' } });
    fireEvent.click(screen.getByRole('button', { name: '调整配置来源' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '返回' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '返回' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '调整配置来源' })).toHaveFocus());
    expect(screen.getByLabelText('运行模式')).toHaveValue('automatic');
    selectAgent('主控', instances[1].instance_id);
    await waitFor(() => expect(screen.getByText('使用已保存配置')).toBeVisible());
    expect(screen.getByLabelText('运行模式')).toHaveValue('fine');
    selectAgent('主控', instances[0].instance_id);
    await waitFor(() => expect(screen.getByText('使用已保存配置')).toBeVisible());
    expect(screen.getByLabelText('运行模式')).toHaveValue('automatic');
    expect(b.select).not.toHaveBeenCalled(); expect(b.save).not.toHaveBeenCalled();
  });

  it('can leave a pending profile read and ignores its late result after choosing another assistant', async () => {
    const b = setup(instances, true, true); let resolve!: (value: NativeProfileState) => void;
    const late = new Promise<NativeProfileState>(done => { resolve = done; }); b.read.mockReturnValueOnce(late);
    selectAgent('主控', instances[0].instance_id);
    expect(screen.getByLabelText('运行模式')).toBeDisabled();
    selectAgent('主控', instances[1].instance_id);
    await waitFor(() => expect(screen.getByText('使用已保存配置')).toBeVisible());
    expect(screen.getByLabelText('运行模式')).toBeEnabled();
    const fresh = await b.read.mock.results[1].value;
    await act(async () => resolve({ ...fresh, configured: false }));
    expect(screen.getByLabelText('主控')).toHaveAttribute('data-value', instances[1].instance_id);
    expect(screen.getByText('使用已保存配置')).toBeVisible(); expect(b.select).not.toHaveBeenCalled();
  });

  it('re-reads capabilities when the same instance is revised and never silently switches an explicit mode', async () => {
    const b = setup([instances[0]], true, true);
    selectAgent('主控', instances[0].instance_id);
    await waitFor(() => expect(screen.getByText('使用已保存配置')).toBeVisible());
    fireEvent.change(screen.getByLabelText('运行模式'), { target: { value: 'automatic' } });
    const old = await b.read.mock.results[0].value;
    b.read.mockResolvedValue({ ...old, capabilities: { automatic: false, fine: true, summary_only: true, reason: '此来源只支持精细模式。' } });
    const revised = { ...instances[0], version: '2', model: 'new-model' };
    b.rerender(<CoordinatorStart {...b.props} instances={[revised]}/>);
    await screen.findAllByText('此来源只支持精细模式。');
    expect(screen.getByLabelText('运行模式')).toHaveValue('automatic');
    expect(screen.getByRole('button', { name: '开始对话' })).toBeDisabled();
    fireEvent.change(screen.getByLabelText('运行模式'), { target: { value: 'fine' } });
    expect(screen.getByRole('button', { name: '开始对话' })).toBeEnabled();
    expect(b.select).not.toHaveBeenCalled();
  });

  it('retains mode and re-reads profile through reconnection and renewed authentication', async () => {
    const b = setup([instances[0]], true, true);
    selectAgent('主控', instances[0].instance_id);
    await waitFor(() => expect(screen.getByText('使用已保存配置')).toBeVisible());
    const previous = await b.read.mock.results[0].value;
    fireEvent.change(screen.getByLabelText('运行模式'), { target: { value: 'automatic' } });
    b.rerender(<CoordinatorStart {...b.props} connected={false}/>);
    expect(screen.getByRole('button', { name: '开始对话' })).toBeDisabled();
    const fresh = new ApiClient('new-key');
    vi.spyOn(fresh, 'agentRuntimes').mockResolvedValue(runtimeCatalog);
    vi.spyOn(fresh, 'agentRuntimeLogin').mockResolvedValue({ items: [] });
    const read = vi.spyOn(fresh, 'nativeProfile').mockResolvedValue(previous);
    b.rerender(<CoordinatorStart {...b.props} api={fresh}/>);
    await waitFor(() => expect(read).toHaveBeenCalledWith('project-research', instances[0].instance_id));
    await waitFor(() => expect(screen.getByText('使用已保存配置')).toBeVisible());
    expect(screen.getByLabelText('运行模式')).toHaveValue('automatic');
    expect(screen.getByRole('button', { name: '开始对话' })).toBeEnabled();
    expect(b.select).not.toHaveBeenCalled();
  });

  it('ignores a late old-client profile instead of using it for the new connection', async () => {
    const b = setup([instances[0]], true, true); let resolve!: (value: NativeProfileState) => void;
    b.read.mockReturnValueOnce(new Promise(done => { resolve = done; }));
    selectAgent('主控', instances[0].instance_id);
    const fresh = new ApiClient('new-key');
    vi.spyOn(fresh, 'agentRuntimes').mockResolvedValue(runtimeCatalog);
    vi.spyOn(fresh, 'agentRuntimeLogin').mockResolvedValue({ items: [] });
    const next: NativeProfileState = { configured: true, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: false, fine: true, summary_only: true, reason: '当前连接的精细能力' } };
    vi.spyOn(fresh, 'nativeProfile').mockResolvedValue(next);
    b.rerender(<CoordinatorStart {...b.props} api={fresh}/>);
    await screen.findByText('当前连接的精细能力');
    await act(async () => resolve({ ...next, configured: false, capabilities: { automatic: true, fine: false, summary_only: false, reason: '过时能力' } }));
    expect(screen.queryByText('过时能力')).not.toBeInTheDocument(); expect(screen.getByText('使用已保存配置')).toBeVisible();
    expect(screen.getByRole('option', { name: /自动 ·/ })).toBeDisabled(); expect(screen.getByRole('option', { name: /精细 ·/ })).toBeEnabled();
    expect(b.select).not.toHaveBeenCalled();
  });

  it('routes to configuration repair when detection changes to missing without a version change', async () => {
    const b = setup([instances[0]], true, true);
    selectAgent('主控', instances[0].instance_id);
    await waitFor(() => expect(screen.getByText('使用已保存配置')).toBeVisible());
    expect(screen.getByRole('button', { name: '开始对话' })).toBeEnabled();
    b.rerender(<CoordinatorStart {...b.props} instances={[{ ...instances[0], availability: 'missing' }]}/>);
    expect(screen.queryByRole('button', { name: '开始对话' })).not.toBeInTheDocument();
    const repair = screen.getByRole('button', { name: '查看安装与配置' });
    await waitFor(() => expect(repair).toBeEnabled());
    fireEvent.click(repair);
    await screen.findByRole('dialog', { name: instances[0].label + ' · 配置来源' });
    expect(b.add).not.toHaveBeenCalled(); expect(b.select).not.toHaveBeenCalled();
  });

  it('retries uncertain registration and coordinator selection with the renewed client after 401 token renewal', async () => {
    const first = new ApiClient('old');
    const renewed = new ApiClient('new');
    const snapshot = project();
    const profile: NativeProfileState = { configured: true, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: { source_root: 'D:\\native', global_config_file: null }, capabilities: { automatic: true, fine: false, summary_only: false, reason: null } };
    vi.spyOn(first, 'agentRuntimes').mockResolvedValue(runtimeCatalog);
    vi.spyOn(first, 'agentRuntimeLogin').mockResolvedValue({ items: [] });
    vi.spyOn(first, 'agentModels').mockResolvedValue({ runtime: runtimeCatalog.items[0], items: [], default_model: null, notices: [] });
    vi.spyOn(renewed, 'agentRuntimes').mockResolvedValue(runtimeCatalog);
    vi.spyOn(renewed, 'agentRuntimeLogin').mockResolvedValue({ items: [] });
    vi.spyOn(renewed, 'agentModels').mockResolvedValue({ runtime: runtimeCatalog.items[0], items: [], default_model: null, notices: [] });
    vi.spyOn(renewed, 'nativeProfile').mockResolvedValue(profile);
    vi.spyOn(renewed, 'previewNativeProfile').mockResolvedValue({ runtime: 'codex', source_root: 'D:\\native', private_native_root: 'D:\\private', files: [], notes: [], capabilities: profile.capabilities });
    const addBefore = vi.spyOn(first, 'saveInstance')
      .mockRejectedValueOnce(new ApiError('network_error', '登记结果未确认'))
      .mockRejectedValueOnce(new ApiError('authentication_required', '密钥失效', 401));
    const addAfter = vi.spyOn(renewed, 'saveInstance').mockImplementation(async (_project, id, body) => ({ ...instances[0], ...body, instance_id: id, version: '1', availability: 'available' }));
    const onReconnect = vi.fn();
    const baseProps = { project: snapshot, instances: [] as AgentInstance[], onClose: vi.fn(), onProgress: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined), onFailure: vi.fn() };
    const view = render(<LabLifecycleScope api={first} onReconnect={onReconnect}><CoordinatorStart {...baseProps} api={first} connected/></LabLifecycleScope>);
    await pickRuntime('Codex CLI');
    fireEvent.click(screen.getByRole('button', { name: '调整配置来源' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('登记结果未确认');
    view.rerender(<LabLifecycleScope api={first} onReconnect={onReconnect}><CoordinatorStart {...baseProps} api={first} connected={false}/></LabLifecycleScope>);
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await screen.findByLabelText('启动密钥');
    fireEvent.change(screen.getByLabelText('启动密钥'), { target: { value: 'new' } });
    fireEvent.click(screen.getByRole('button', { name: '更新连接密钥' }));
    expect(onReconnect).toHaveBeenCalledWith('new');
    view.rerender(<LabLifecycleScope api={renewed} onReconnect={onReconnect}><CoordinatorStart {...baseProps} api={renewed} connected/></LabLifecycleScope>);
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(addAfter).toHaveBeenCalledOnce());
    expect(addAfter.mock.calls[0]).toEqual(addBefore.mock.calls[0]);
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    view.unmount();

    const firstStart = new ApiClient('old-start');
    const renewedStart = new ApiClient('new-start');
    const selectedSnapshot = project({ version: '2', coordinator: { instance_id: instances[0].instance_id, session_id: null }, mode: 'automatic' });
    vi.spyOn(firstStart, 'agentRuntimes').mockResolvedValue(runtimeCatalog);
    vi.spyOn(firstStart, 'agentRuntimeLogin').mockResolvedValue({ items: [] });
    vi.spyOn(firstStart, 'instances').mockResolvedValue({ items: [instances[0]] });
    vi.spyOn(firstStart, 'nativeProfile').mockResolvedValue(profile);
    vi.spyOn(firstStart, 'project').mockResolvedValue(snapshot);
    const selectBefore = vi.spyOn(firstStart, 'selectCoordinator')
      .mockRejectedValueOnce(new ApiError('network_error', '提交结果未知'))
      .mockRejectedValueOnce(new ApiError('authentication_required', '密钥失效', 401));
    vi.spyOn(renewedStart, 'agentRuntimes').mockResolvedValue(runtimeCatalog);
    vi.spyOn(renewedStart, 'agentRuntimeLogin').mockResolvedValue({ items: [] });
    vi.spyOn(renewedStart, 'instances').mockResolvedValue({ items: [instances[0]] });
    vi.spyOn(renewedStart, 'nativeProfile').mockResolvedValue(profile);
    vi.spyOn(renewedStart, 'project').mockResolvedValue(snapshot);
    const selectAfter = vi.spyOn(renewedStart, 'selectCoordinator').mockResolvedValue(selectedSnapshot);
    const onClose = vi.fn();
    const onProgress = vi.fn();
    const startProps = { project: snapshot, instances: [instances[0]], onClose, onProgress, onRefresh: vi.fn().mockResolvedValue(undefined), onFailure: vi.fn() };
    const startView = render(<LabLifecycleScope api={firstStart} onReconnect={onReconnect}><CoordinatorStart {...startProps} api={firstStart} connected/></LabLifecycleScope>);
    selectAgent('主控', instances[0].instance_id);
    await waitFor(() => expect(screen.getByText('使用已保存配置')).toBeVisible());
    fireEvent.click(screen.getByRole('button', { name: '开始对话' }));
    await screen.findByText('提交结果未知');
    startView.rerender(<LabLifecycleScope api={firstStart} onReconnect={onReconnect}><CoordinatorStart {...startProps} api={firstStart} connected={false}/></LabLifecycleScope>);
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await screen.findByLabelText('启动密钥');
    fireEvent.change(screen.getByLabelText('启动密钥'), { target: { value: 'new-start' } });
    fireEvent.click(screen.getByRole('button', { name: '更新连接密钥' }));
    startView.rerender(<LabLifecycleScope api={renewedStart} onReconnect={onReconnect}><CoordinatorStart {...startProps} api={renewedStart} connected/></LabLifecycleScope>);
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(selectBefore.mock.calls[1]).toEqual(selectBefore.mock.calls[0]);
    expect(selectAfter.mock.calls[0]).toEqual(selectBefore.mock.calls[0]);
    expect(onProgress).toHaveBeenCalledWith(selectedSnapshot);
  });
});

describe('usage settings and mode descriptions', () => {
  it('opens AuthorizationDialog as optional usage settings without blocking with a setup stepper', () => {
    const api = new ApiClient('key'); const props = { api, connected: true, onClose: vi.fn(), onSaved: vi.fn(), onFailure: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined) };
    render(<AuthorizationDialog {...props} project={project({ mode: 'automatic' })}/>);
    expect(screen.queryByRole('list', { name: '开始对话的步骤' })).not.toBeInTheDocument();
    expect(screen.getByRole('dialog', { name: '用量设置' })).toBeVisible();
    expect(screen.getByText('默认不限轮次和费用。')).toBeVisible();
    expect(screen.getByRole('checkbox', { name: '设置轮次上限' })).not.toBeChecked();
  });
});

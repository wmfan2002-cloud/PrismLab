import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { instances, project, runtimeCatalog, runtimeOption } from '../test/chatFixtures';
import ChatAgentPicker from './ChatAgentPicker';
import ChatModelPicker, { configuredModelChoices } from './ChatModelPicker';
import ComposerSelectors from './ComposerSelectors';
import ChatComposer from './ChatComposer';
import type { NativeModelCatalog, NativeModelChoice } from './nativeModels';
import type { AgentInstance, NativeProfileState, ProjectSnapshot, RuntimeOption } from './types';
import { PRESERVED_MODEL_HINT } from './labels';

const people: AgentInstance[] = [
  { ...instances[1], instance_id: 'old', label: '研究统筹', availability: 'available', model: 'opus' },
  { ...instances[1], instance_id: 'next', label: '方法研究', availability: 'available', model: 'sonnet' },
  { ...instances[0], instance_id: 'code', label: '代码分析', availability: 'available', model: 'gpt-code' },
  { ...instances[0], instance_id: 'worker-only', label: '只做协作', roles: ['executor'], availability: 'available' },
  { ...instances[1], instance_id: 'missing', label: '离线助手', availability: 'missing' },
];
const profile: NativeProfileState = { configured: true, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: true, fine: true, summary_only: true, reason: null } };
const searchableClaudeModels: NativeModelChoice[] = [
  { id: 'haiku', label: 'haiku', source: 'native_alias', detail: 'Haiku' },
  { id: 'claude-3', label: 'claude-3', source: 'native_alias', detail: 'Claude 3' },
  { id: 'claude-4', label: 'claude-4', source: 'native_alias', detail: 'Claude 4' },
];
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }
function agent() {
  const api = new ApiClient('key');
  const currentProject = project({ version: '5', coordinator: { instance_id: 'old', session_id: 'lab-session' }, executor_ids: ['next', 'code'] });
  const nativeProfile = vi.spyOn(api, 'nativeProfile').mockResolvedValue(profile);
  const readProject = vi.spyOn(api, 'project').mockResolvedValue(currentProject);
  const enableRuntime = vi.spyOn(api, 'enableTeamRuntime').mockImplementation(async (_projectId, body) => ({
    instance: people.find(item => item.instance_id !== 'old' && item.runtime === body.runtime) ?? people[1],
    created: false,
    team: { project_id: 'project-research', items: [] },
  }));
  const save = vi.spyOn(api, 'selectCoordinator').mockImplementation(async (_projectId, body) => project({ version: '6', coordinator: { instance_id: body.instance_id ?? 'next', session_id: null }, executor_ids: body.executor_ids, mode: body.mode }));
  const props = { api, project: currentProject, instances: people, connected: true, onClose: vi.fn(), onSaved: vi.fn(), onCreate: vi.fn(), onConfigure: vi.fn(), onManage: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined), onFailure: vi.fn() };
  const view = render(<ChatAgentPicker {...props}/>); return { ...view, props, api, nativeProfile, readProject, enableRuntime, save };
}
function nativeCatalog(runtime: RuntimeOption, items: NativeModelChoice[] = []): NativeModelCatalog {
  return { runtime, items, default_model: null, notices: [] };
}
function model(instance = people[0], runtimeOverride?: RuntimeOption, items: NativeModelChoice[] = []) {
  const api = new ApiClient('key');
  const runtime = runtimeOverride ?? runtimeCatalog.items.find(item => item.runtime === instance.runtime) ?? runtimeCatalog.items[0];
  const catalog = vi.spyOn(api, 'agentModels').mockResolvedValue(nativeCatalog(runtime, items));
  const save = vi.spyOn(api, 'saveInstance').mockImplementation(async (_projectId, id, body) => ({ ...instance, instance_id: id, version: String(BigInt(body.expected_version) + 1n), model: body.model }));
  const props = { api, projectId: 'project-research', instance, instances: people, connected: true, onClose: vi.fn(), onSaved: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined), onFailure: vi.fn() };
  const view = render(<ChatModelPicker {...props}/>); return { ...view, props, api, catalog, save };
}

const option = (name: RegExp) => screen.getByRole('option', { name });
afterEach(() => localStorage.removeItem('prismlab:model-combinations:v1'));

it('Amp selects and saves a routing mode without implying an underlying model or resumability', async () => {
  const instance = { ...people[0], runtime: 'amp', model: null };
  const { save } = model(instance, runtimeOption({ runtime: 'amp', display_name: 'Amp', model_selection: 'session_config', exact_resume: false }));
  expect(screen.getByRole('dialog', { name: '选择运行档位' })).toBeVisible();
  expect(screen.getByRole('option', { name: /桥接默认档位/ })).toBeVisible();
  expect(screen.getByText(/底层模型由 Amp 决定/)).toBeVisible();
  fireEvent.click(await screen.findByRole('button', { name: '手动输入运行档位 ID' }));
  fireEvent.change(screen.getByRole('textbox', { name: '手动运行档位 ID' }), { target: { value: 'high' } });
  fireEvent.click(screen.getByRole('button', { name: '保存运行档位配置' }));
  await waitFor(() => expect(save).toHaveBeenCalledOnce()); expect(save.mock.calls[0][2]).toMatchObject({ runtime: 'amp', model: 'high' });
});

describe('main-chat direct assistant selection', () => {
  it('offers named instances, searches models and excludes executor-only profiles without probing everyone', () => {
    const { nativeProfile } = agent();
    expect(screen.getByRole('dialog', { name: '选择主控' })).toBeVisible(); expect(screen.getByRole('listbox')).toBeVisible();
    expect(option(/研究统筹/)).toHaveAttribute('aria-selected', 'true'); expect(within(option(/研究统筹/)).getByText('当前')).toBeVisible();
    expect(screen.queryByRole('option', { name: /只做协作/ })).not.toBeInTheDocument();
    expect(screen.queryByRole('option', { name: /离线助手/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '其他 Agent · 1' }));
    expect(option(/离线助手/)).not.toHaveAttribute('aria-disabled', 'true'); expect(option(/离线助手/)).toHaveTextContent('未安装 · 查看指引');
    expect(screen.queryByRole('button', { name: '预览交接' })).not.toBeInTheDocument(); expect(nativeProfile).not.toHaveBeenCalled();
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'SONNET' } }); expect(screen.getAllByRole('option')).toHaveLength(1);
  });
  it('clicking another assistant checks it once and switches immediately preserving the roster without a handoff modal', async () => {
    const { nativeProfile, readProject, save, props } = agent();
    const pending = deferred<ProjectSnapshot>(); save.mockReturnValueOnce(pending.promise);
    fireEvent.click(option(/方法研究/)); fireEvent.click(option(/方法研究/));
    await waitFor(() => expect(option(/方法研究/)).toHaveAttribute('aria-busy', 'true'));
    expect(screen.queryByRole('dialog', { name: '确认主控交接' })).not.toBeInTheDocument();
    expect(nativeProfile).toHaveBeenCalledTimes(1); expect(nativeProfile).toHaveBeenCalledWith('project-research', 'next');
    expect(readProject).toHaveBeenCalledTimes(1); expect(save).toHaveBeenCalledTimes(1);
    expect(save.mock.calls[0][1]).toMatchObject({ expected_version: '5', instance_id: 'next', executor_ids: ['next', 'code'], mode: 'fine' });
    await act(async () => pending.resolve(project({ version: '6', coordinator: { instance_id: 'next', session_id: null }, executor_ids: ['next', 'code'] })));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledOnce());
  });
  it.each(['missing', 'unsupported'] as const)('opens configuration for a %s assistant without attempting selection', availability => {
    const b = agent(); b.rerender(<ChatAgentPicker {...b.props} instances={people.map(item => item.instance_id === 'missing' ? { ...item, availability } : item)}/>);
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: '离线助手' } }); fireEvent.click(option(/离线助手/));
    expect(b.props.onConfigure).toHaveBeenCalledWith('missing'); expect(b.nativeProfile).not.toHaveBeenCalled(); expect(b.save).not.toHaveBeenCalled();
    b.rerender(<ChatAgentPicker {...b.props} connected={false}/>); fireEvent.click(option(/离线助手/)); expect(b.props.onConfigure).toHaveBeenCalledOnce();
  });
  it('saves directly in 1 click without passing a handoff preview payload', async () => {
    const { save, props } = agent();
    fireEvent.click(option(/方法研究/)); await waitFor(() => expect(props.onSaved).toHaveBeenCalled());
    expect(screen.queryByRole('dialog', { name: '确认主控交接' })).not.toBeInTheDocument();
    expect(save.mock.calls[0][1]).toMatchObject({ expected_version: '5', instance_id: 'next', executor_ids: ['next', 'code'], mode: 'fine' }); expect(save.mock.calls[0][1]).not.toHaveProperty('handoff');
  });
  it('shows lock reason and surfaces server rejection when coordinator changes are blocked', async () => {
    const { save, rerender, props } = agent();
    save.mockRejectedValueOnce(new ApiError('coordinator_locked', '先回答协作助手的问题', 409));
    rerender(<ChatAgentPicker {...props} project={{ ...props.project, available_actions: [], coordinator_lock_reason: '仍有待答问题。' }}/>);
    expect(screen.getByText('仍有待答问题')).toBeVisible();
    fireEvent.click(option(/方法研究/));
    expect(await screen.findByText('先回答协作助手的问题')).toBeVisible(); expect(props.onSaved).not.toHaveBeenCalled();
  });
  it('silently falls back to automatic mode when the selected assistant does not support fine mode', async () => {
    const { nativeProfile, save, props } = agent(); nativeProfile.mockResolvedValue({ ...profile, capabilities: { ...profile.capabilities, fine: false, reason: '只支持自动模式。' } });
    fireEvent.click(option(/代码分析/));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledOnce());
    expect(nativeProfile).toHaveBeenCalledTimes(1);
    expect(save.mock.calls[0][1]).toMatchObject({ instance_id: 'code', mode: 'automatic' });
    expect(props.onConfigure).not.toHaveBeenCalled();
  });
  it('locks out concurrent clicks while a profile check is in flight and auto-enables unconfigured profiles', async () => {
    const { nativeProfile, enableRuntime, save, props } = agent();
    const pending = deferred<NativeProfileState>();
    nativeProfile.mockReturnValueOnce(pending.promise).mockResolvedValueOnce(profile);
    fireEvent.click(option(/方法研究/)); fireEvent.click(option(/代码分析/));
    expect(option(/方法研究/)).toHaveAttribute('aria-selected', 'true');
    expect(option(/代码分析/)).toHaveAttribute('aria-disabled', 'true');
    await act(async () => pending.resolve({ ...profile, configured: false }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledOnce());
    expect(enableRuntime).toHaveBeenCalledTimes(1); expect(save).toHaveBeenCalledTimes(1);
    expect(save.mock.calls[0][1]).toMatchObject({ instance_id: 'next' });
  });
  it('retains selection after an uncertain switch failure and retries with the exact command', async () => {
    const { save, props } = agent(); save.mockRejectedValueOnce(new ApiError('network_error', '暂时不可读', 0));
    fireEvent.click(option(/方法研究/)); expect(await screen.findByRole('alert')).toHaveTextContent('暂时不可读');
    expect(option(/方法研究/)).toHaveAttribute('aria-selected', 'true');
    const original = save.mock.calls[0];
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledOnce());
    expect(save).toHaveBeenCalledTimes(2); expect(save.mock.calls[1]).toEqual(original);
  });
  it('closes on the current assistant without checks or writes, and routes footer links explicitly', () => {
    const { props, nativeProfile, save } = agent();
    fireEvent.click(screen.getByRole('button', { name: '添加 Agent' })); expect(props.onCreate).toHaveBeenCalledTimes(1);
    fireEvent.click(option(/研究统筹/)); expect(props.onClose).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('button', { name: /团队/ })); expect(props.onManage).toHaveBeenCalledTimes(1);
    expect(props.onClose).toHaveBeenCalledTimes(2);
    expect(nativeProfile).not.toHaveBeenCalled(); expect(save).not.toHaveBeenCalled();
  });
  it('moves through rows with arrow keys without choosing, and Enter chooses the focused row', async () => {
    const user = userEvent.setup(); const { nativeProfile, save, props } = agent(); const search = screen.getByRole('searchbox');
    expect(search).toHaveFocus();
    fireEvent.click(screen.getByRole('button', { name: '其他 Agent · 1' })); search.focus();
    await user.keyboard('{ArrowDown}'); expect(option(/研究统筹/)).toHaveFocus();
    await user.keyboard('{ArrowDown}'); expect(option(/方法研究/)).toHaveFocus();
    await user.keyboard('{End}'); expect(option(/离线助手/)).toHaveFocus();
    await user.keyboard('{ArrowDown}'); expect(option(/研究统筹/)).toHaveFocus();
    await user.keyboard('{ArrowUp}'); expect(search).toHaveFocus();
    await user.keyboard('{ArrowUp}'); expect(option(/离线助手/)).toHaveFocus();
    await user.keyboard('{Enter}'); expect(nativeProfile).not.toHaveBeenCalled(); expect(props.onConfigure).toHaveBeenCalledWith('missing');
    expect(option(/研究统筹/)).toHaveAttribute('aria-selected', 'true'); expect(save).not.toHaveBeenCalled();
    await user.keyboard('{Home}{ArrowDown}{Enter}');
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledOnce());
    expect(nativeProfile).toHaveBeenCalledWith('project-research', 'next'); expect(save.mock.calls[0][1]).toMatchObject({ instance_id: 'next' });
  });
  it('Enter in the search takes the first choosable match; without a query it only enters the list', async () => {
    const user = userEvent.setup(); const { nativeProfile, save, props } = agent(); const search = screen.getByRole('searchbox');
    await user.keyboard('{Enter}'); expect(option(/研究统筹/)).toHaveFocus(); expect(props.onClose).not.toHaveBeenCalled();
    search.focus(); fireEvent.change(search, { target: { value: 'GPT-CODE' } }); await user.keyboard('{Enter}');
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledOnce());
    expect(nativeProfile).toHaveBeenCalledWith('project-research', 'code'); expect(save.mock.calls[0][1]).toMatchObject({ instance_id: 'code' });
  });
  it('keeps a filtered-out selection explicit and clears the search without changing it', async () => {
    const { save } = agent(); save.mockRejectedValueOnce(new ApiError('invalid_state', '暂时无法切换', 400));
    fireEvent.click(option(/方法研究/)); await screen.findByText('暂时无法切换');
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'GPT-CODE' } });
    expect(screen.getByText('已选择：方法研究')).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '清除搜索' }));
    expect(option(/方法研究/)).toHaveAttribute('aria-selected', 'true'); expect(save).toHaveBeenCalledTimes(1);
  });
  it('does not let IME composition choose, move or dismiss the picker', () => {
    const { props, nativeProfile } = agent(); const search = screen.getByRole('searchbox');
    fireEvent.change(search, { target: { value: 'SONNET' } }); fireEvent.compositionStart(search);
    expect(fireEvent.keyDown(search, { key: 'Enter' })).toBe(false); fireEvent.keyDown(search, { key: 'Escape' }); fireEvent.keyDown(search, { key: 'ArrowDown' });
    expect(nativeProfile).not.toHaveBeenCalled(); expect(props.onClose).not.toHaveBeenCalled(); expect(search).toHaveFocus();
    fireEvent.compositionEnd(search); fireEvent.keyDown(search, { key: 'Escape', isComposing: true }); fireEvent.keyDown(search, { key: 'Escape', keyCode: 229 }); fireEvent.keyDown(search, { key: 'Enter', keyCode: 229 });
    expect(props.onClose).not.toHaveBeenCalled(); expect(nativeProfile).not.toHaveBeenCalled();
    fireEvent.keyDown(search, { key: 'Escape' }); expect(props.onClose).toHaveBeenCalledOnce();
  });
  it('allows local search offline but cannot choose another assistant', () => {
    const { props, rerender, nativeProfile, save } = agent(); rerender(<ChatAgentPicker {...props} connected={false}/>);
    const search = screen.getByRole('searchbox'); fireEvent.change(search, { target: { value: 'SONNET' } }); fireEvent.keyDown(search, { key: 'Enter' });
    expect(option(/方法研究/)).toHaveAttribute('aria-disabled', 'true'); fireEvent.click(option(/方法研究/));
    expect(screen.getByText('已选择：研究统筹')).toBeVisible(); expect(screen.getByRole('button', { name: '添加 Agent' })).toBeDisabled();
    expect(nativeProfile).not.toHaveBeenCalled(); expect(save).not.toHaveBeenCalled();
  });
});

describe('main-chat model configuration', () => {
  it('lists same-runtime saved models and saves a clicked one at once with the opening revision', async () => {
    const { save, props } = model(); await screen.findByRole('option', { name: /^sonnet/ });
    expect(configuredModelChoices(people[0], [...people, people[0]])).toEqual(['opus', 'sonnet']); expect(screen.queryByRole('option', { name: /gpt-code/ })).not.toBeInTheDocument();
    expect(screen.getByRole('option', { name: /^opus/ })).toHaveAttribute('aria-selected', 'true'); expect(screen.getByRole('option', { name: /^sonnet/ })).toHaveTextContent('方法研究 在用');
    expect(screen.getByText('保存不会打断当前轮次。')).toBeVisible();
    fireEvent.click(screen.getByRole('option', { name: /^sonnet/ })); await waitFor(() => expect(props.onSaved).toHaveBeenCalled());
    expect(save).toHaveBeenCalledTimes(1); expect(save).toHaveBeenCalledWith('project-research', 'old', { command_id: expect.any(String), expected_version: '1', label: '研究统筹', runtime: 'claude', model: 'sonnet' });
  });
  it('closes on the current model without writing', async () => {
    const { save, props } = model(); await screen.findByRole('option', { name: /^sonnet/ });
    fireEvent.click(screen.getByRole('option', { name: /^opus/ })); expect(props.onClose).toHaveBeenCalledTimes(1); expect(save).not.toHaveBeenCalled();
  });
  it('filters by the typed name and saves a trimmed custom name only after explicit confirmation', async () => {
    const { save, props } = model(people[0], undefined, searchableClaudeModels); const input = await screen.findByLabelText('模型名称');
    fireEvent.change(input, { target: { value: 'son' } }); expect(within(screen.getByRole('group', { name: '当前选择' })).getByRole('option', { name: /^opus/ })).toHaveAttribute('aria-selected', 'true'); expect(screen.getByRole('option', { name: /默认模型/ })).toBeVisible();
    fireEvent.change(input, { target: { value: ' custom/model-x ' } }); expect(screen.getByText(/没有匹配的已配置模型/)).toBeVisible(); expect(save).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '手动输入模型 ID' })); expect(screen.getByLabelText('手动模型 ID')).toHaveValue(' custom/model-x ');
    fireEvent.click(screen.getByRole('button', { name: '保存模型配置' })); await waitFor(() => expect(props.onSaved).toHaveBeenCalled());
    expect(save).toHaveBeenCalledWith('project-research', 'old', { command_id: expect.any(String), expected_version: '1', label: '研究统筹', runtime: 'claude', model: 'custom/model-x' });
  });
  it('shows the row busy while saving and keeps the picker from closing until the result arrives', async () => {
    const { save, props } = model(); const pending = deferred<AgentInstance>(); save.mockReturnValueOnce(pending.promise); await screen.findByRole('option', { name: /^sonnet/ });
    fireEvent.click(screen.getByRole('option', { name: /^sonnet/ }));
    expect(screen.getByRole('option', { name: /^sonnet/ })).toHaveAttribute('aria-busy', 'true'); expect(screen.getByText('正在保存模型配置…')).toBeVisible();
    expect(screen.getByRole('option', { name: /默认模型/ })).toHaveAttribute('aria-disabled', 'true'); fireEvent.click(screen.getByRole('option', { name: /默认模型/ }));
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' }); expect(props.onClose).not.toHaveBeenCalled(); expect(save).toHaveBeenCalledTimes(1);
    await act(async () => pending.resolve({ ...people[0], version: '2', model: 'sonnet' })); expect(props.onSaved).toHaveBeenCalledWith(expect.objectContaining({ model: 'sonnet', version: '2' }));
  });
  it('moves between rows with arrow keys and Enter saves the focused model', async () => {
    const user = userEvent.setup(); const { save, props } = model(people[0], undefined, searchableClaudeModels);
    const search = await screen.findByLabelText('模型名称'); search.focus();
    expect(search).toHaveFocus();
    await user.keyboard('{ArrowDown}'); expect(screen.getByRole('option', { name: /^opus/ })).toHaveFocus();
    await user.keyboard('{ArrowUp}'); expect(search).toHaveFocus();
    await user.keyboard('{ArrowDown}{ArrowDown}'); expect(screen.getByRole('option', { name: /默认模型/ })).toHaveFocus();
    await user.keyboard('{End}'); expect(screen.getByRole('option', { name: /^sonnet/ })).toHaveFocus();
    await user.keyboard('{Enter}'); await waitFor(() => expect(props.onSaved).toHaveBeenCalled()); expect(save.mock.calls[0][2].model).toBe('sonnet');
  });
  it('search Enter selects an actual match rather than writing the search fragment', async () => {
    const user = userEvent.setup(); const { save } = model(people[0], undefined, searchableClaudeModels);
    const search = await screen.findByLabelText('模型名称');
    await user.type(search, 'son{Enter}'); await waitFor(() => expect(save).toHaveBeenCalled()); expect(save.mock.calls[0][2].model).toBe('sonnet');
  });
  it.each(['ArrowDown', 'ArrowUp'])('search %s enters a matching model instead of the retained current choice', async key => {
    const user = userEvent.setup(); const { save, props } = model(people[0], undefined, searchableClaudeModels);
    const search = await screen.findByLabelText('模型名称');
    await user.type(search, 'son'); await user.keyboard(`{${key}}`);
    expect(screen.getByRole('option', { name: /^sonnet/ })).toHaveFocus();
    expect(screen.getByRole('option', { name: /^opus/ })).toHaveAttribute('aria-selected', 'true'); expect(props.onClose).not.toHaveBeenCalled();
    await user.keyboard('{Enter}'); await waitFor(() => expect(save).toHaveBeenCalledOnce()); expect(save.mock.calls[0][2].model).toBe('sonnet');
  });
  it('keeps search focus when arrow keys have no matching model to enter', async () => {
    const user = userEvent.setup(); const { save, props } = model(people[0], undefined, searchableClaudeModels);
    const search = await screen.findByLabelText('模型名称'); await user.type(search, 'missing-model');
    for (const key of ['ArrowDown', 'ArrowUp', 'Enter']) { await user.keyboard(`{${key}}`); expect(search).toHaveFocus(); }
    expect(save).not.toHaveBeenCalled(); expect(props.onClose).not.toHaveBeenCalled();
  });
  it('search Enter with no result does not write, and manual entry can be cancelled without changing the query', async () => {
    const user = userEvent.setup(); const { save, props } = model(people[0], undefined, searchableClaudeModels);
    const search = await screen.findByLabelText('模型名称');
    await user.type(search, 'typed-model{Enter}'); expect(save).not.toHaveBeenCalled(); expect(props.onClose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '手动输入模型 ID' })); expect(screen.getByLabelText('手动模型 ID')).toHaveFocus();
    fireEvent.change(screen.getByLabelText('手动模型 ID'), { target: { value: 'not-applied' } }); fireEvent.click(screen.getByRole('button', { name: '返回模型列表' }));
    expect(screen.getByLabelText('模型名称')).toHaveValue('typed-model'); expect(screen.getByLabelText('模型名称')).toHaveFocus(); expect(save).not.toHaveBeenCalled();
  });
  it('does not activate a search result during IME composition', async () => {
    const { save, props } = model(people[0], undefined, searchableClaudeModels); const search = await screen.findByLabelText('模型名称');
    search.focus(); fireEvent.change(search, { target: { value: 'son' } }); fireEvent.compositionStart(search);
    for (const key of ['Enter', 'ArrowDown', 'Escape']) fireEvent.keyDown(search, { key });
    expect(save).not.toHaveBeenCalled(); expect(props.onClose).not.toHaveBeenCalled(); expect(search).toHaveFocus();
    fireEvent.compositionEnd(search); fireEvent.keyDown(search, { key: 'Enter', keyCode: 229 }); expect(save).not.toHaveBeenCalled();
    fireEvent.keyDown(search, { key: 'Enter' }); await waitFor(() => expect(save).toHaveBeenCalled()); expect(save.mock.calls[0][2].model).toBe('sonnet');
  });
  it('Enter in explicit manual entry saves the typed custom ID', async () => {
    const user = userEvent.setup(); const { save } = model(); await screen.findByRole('option', { name: /^sonnet/ });
    fireEvent.click(screen.getByRole('button', { name: '手动输入模型 ID' })); await user.type(screen.getByLabelText('手动模型 ID'), 'typed-model{Enter}'); await waitFor(() => expect(save).toHaveBeenCalled()); expect(save.mock.calls[0][2].model).toBe('typed-model');
  });
  it('clears a model override without passing new source data or starting an Agent', async () => {
    const { api, save } = model(); const profileWrite = vi.spyOn(api, 'saveNativeProfile'); const send = vi.spyOn(api, 'sendMessage');
    await screen.findByRole('option', { name: /^sonnet/ }); fireEvent.click(screen.getByRole('option', { name: /默认模型/ }));
    await waitFor(() => expect(save).toHaveBeenCalled()); expect(save.mock.calls[0][2].model).toBeNull(); expect(profileWrite).not.toHaveBeenCalled(); expect(send).not.toHaveBeenCalled();
  });
  it('freezes the opening CAS revision and auto-retries once on version_conflict with the latest instance revision', async () => {
    const { api, save, props, rerender } = model(); const latest = { ...people[0], version: '4', model: 'other-model', label: '已更新名称' };
    const directory = vi.spyOn(api, 'instances').mockResolvedValue({ items: [latest] }); save.mockRejectedValueOnce(new ApiError('version_conflict', '配置已由其他操作更新', 409));
    fireEvent.click(screen.getByRole('button', { name: '手动输入模型 ID' }));
    fireEvent.change(screen.getByLabelText('手动模型 ID'), { target: { value: 'my-model' } }); rerender(<ChatModelPicker {...props} instance={latest}/>);
    fireEvent.click(screen.getByRole('button', { name: '保存模型配置' }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledOnce());
    expect(directory).toHaveBeenCalledTimes(1);
    expect(save).toHaveBeenCalledTimes(2);
    expect(save.mock.calls[0][2].expected_version).toBe('1');
    expect(save.mock.calls[1][2]).toMatchObject({ expected_version: '4', label: '已更新名称', model: 'my-model' });
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });
  it('keeps the exact uncertain write and uses a reconnected client without new command identity', async () => {
    const { save, props, rerender } = model(); save.mockRejectedValueOnce(new ApiError('network_error', '结果未知'));
    fireEvent.click(screen.getByRole('button', { name: '手动输入模型 ID' }));
    fireEvent.change(screen.getByLabelText('手动模型 ID'), { target: { value: 'replacement' } });
    fireEvent.click(screen.getByRole('button', { name: '保存模型配置' })); await screen.findByText('尚未确认请求结果');
    expect(screen.getByLabelText('手动模型 ID')).toBeDisabled(); expect(screen.getByRole('button', { name: '返回模型列表' })).toBeDisabled(); fireEvent.keyDown(document.body, { key: 'Escape' }); expect(props.onClose).not.toHaveBeenCalled();
    const replacement = new ApiClient('new-key'); vi.spyOn(replacement, 'agentModels').mockResolvedValue(nativeCatalog(runtimeCatalog.items[0])); const retry = vi.spyOn(replacement, 'saveInstance').mockResolvedValue({ ...people[0], version: '2', model: 'replacement' });
    rerender(<ChatModelPicker {...props} api={replacement}/>); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(props.onSaved).toHaveBeenCalled()); expect(retry.mock.calls[0]).toEqual(save.mock.calls[0]);
  });
  it('permits only clearing when the catalog recipe has no model arguments', async () => {
    const person = { ...people[0], runtime: 'custom', runtime_label: '本地自定义', model: 'old-override' };
    const { save } = model(person, runtimeOption({ runtime: 'custom', display_name: '本地自定义', model_arguments: false }), searchableClaudeModels);
    expect(await screen.findByText(/暂未接入此 Agent 的模型切换/)).toBeVisible();
    expect(screen.queryByRole('button', { name: '手动输入模型 ID' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('option', { name: /默认模型/ })); await waitFor(() => expect(save).toHaveBeenCalled()); expect(save.mock.calls[0][2].model).toBeNull();
  });
  it('saves a requested ACP model through explicit session configuration support without changing its source', async () => {
    const person = { ...people[0], runtime: 'opencode', runtime_label: 'OpenCode', model: null };
    const { api, save } = model(person, runtimeOption({ runtime: 'opencode', display_name: 'OpenCode', model_arguments: false, model_selection: 'session_config' }));
    const send = vi.spyOn(api, 'sendMessage'); const profileWrite = vi.spyOn(api, 'saveNativeProfile');
    fireEvent.click(await screen.findByRole('button', { name: '手动输入模型 ID' }));
    fireEvent.change(screen.getByLabelText('手动模型 ID'), { target: { value: 'provider/chosen' } });
    fireEvent.submit(screen.getByLabelText('手动模型 ID').closest('form')!);
    await waitFor(() => expect(save).toHaveBeenCalledOnce()); expect(save.mock.calls[0][2]).toMatchObject({ runtime: 'opencode', model: 'provider/chosen' });
    expect(profileWrite).not.toHaveBeenCalled(); expect(send).not.toHaveBeenCalled();
  });
  it('shows fast-agent recovery consequences before saving a new model without starting a session', async () => {
    const person = { ...people[0], runtime: 'fast-agent', runtime_label: 'fast-agent', model: 'provider/old' };
    const { api, save } = model(person, runtimeOption({ runtime: 'fast-agent', display_name: 'fast-agent', model_arguments: true, model_resume: 'preserve' }));
    const send = vi.spyOn(api, 'sendMessage'); const profileWrite = vi.spyOn(api, 'saveNativeProfile');
    expect(await screen.findByText(PRESERVED_MODEL_HINT)).toBeVisible();
    expect(screen.queryByText('保存不会打断当前轮次。')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '手动输入模型 ID' }));
    fireEvent.change(screen.getByLabelText('手动模型 ID'), { target: { value: 'provider/next' } });
    expect(screen.getByRole('button', { name: '保存模型配置' })).toBeEnabled(); expect(save).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '保存模型配置' })); await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0][2]).toMatchObject({ expected_version: person.version, runtime: 'fast-agent', model: 'provider/next' });
    expect(profileWrite).not.toHaveBeenCalled(); expect(send).not.toHaveBeenCalled();
  });
  it.each([undefined, null])('keeps other runtimes and old services free of a preserved-model requirement when the policy is %s', async model_resume => {
    const person = { ...people[0], runtime: 'opencode', runtime_label: 'OpenCode', model: null };
    const { save } = model(person, runtimeOption({ runtime: 'opencode', display_name: 'OpenCode', model_selection: 'session_config', model_resume }));
    fireEvent.click(await screen.findByRole('button', { name: '手动输入模型 ID' }));
    expect(screen.queryByText(PRESERVED_MODEL_HINT)).not.toBeInTheDocument();
    expect(screen.getByText('保存不会打断当前轮次。')).toBeVisible();
    fireEvent.change(screen.getByLabelText('手动模型 ID'), { target: { value: 'provider/chosen' } });
    fireEvent.click(screen.getByRole('button', { name: '保存模型配置' })); await waitFor(() => expect(save).toHaveBeenCalledOnce()); expect(save.mock.calls[0][2].model).toBe('provider/chosen');
  });
  it('does not save during IME composition or when disconnected', async () => {
    const { save, props, rerender } = model(); fireEvent.click(screen.getByRole('button', { name: '手动输入模型 ID' })); const input = screen.getByLabelText('手动模型 ID'); fireEvent.change(input, { target: { value: 'next-model' } });
    fireEvent.compositionStart(input); fireEvent.submit(input.closest('form')!); expect(fireEvent.keyDown(input, { key: 'Enter' })).toBe(false); expect(save).not.toHaveBeenCalled(); fireEvent.compositionEnd(input);
    rerender(<ChatModelPicker {...props} connected={false}/>); fireEvent.submit(input.closest('form')!);
    expect(save).not.toHaveBeenCalled(); expect(screen.getByRole('button', { name: '保存模型配置' })).toBeDisabled();
  });
  it('keeps selectors non-submitting and labels pending configuration instead of claiming a live model', () => {
    const send = vi.fn(); const onAgent = vi.fn(); const onModel = vi.fn();
    render(<ChatComposer value="继续讨论" onChange={vi.fn()} onSend={send} onStop={vi.fn()} canSend canStop={false} selectors={<ComposerSelectors instance={people[0]} disabled={false} pendingModel onAgent={onAgent} onModel={onModel}/>}/>);
    fireEvent.click(screen.getByRole('button', { name: '选择主控（当前 研究统筹）' }));
    fireEvent.click(screen.getByRole('button', { name: '选择模型配置（当前 opus）' }));
    expect(onAgent).toHaveBeenCalled(); expect(onModel).toHaveBeenCalled(); expect(send).not.toHaveBeenCalled();
    expect(screen.getByRole('button', { name: '选择模型配置（当前 opus）' })).toHaveAttribute('title', '模型：opus'); expect(screen.getByText('待重启')).toBeVisible();
  });
  it('keeps the readable short model and full identity when favoriting the current choice', async () => {
    const fullModel = 'qa-provider/gpt-research-very-long-model-name';
    model({ ...people[0], model: fullModel });
    const configured = await screen.findByRole('option', { name: new RegExp(`^${fullModel}`) });
    expect(within(configured).getByText('GPT research very long model name')).toHaveAttribute('title', fullModel);
    fireEvent.click(screen.getByRole('button', { name: `收藏 ${fullModel} 配置组合` }));
    const favorite = within(screen.getByRole('group', { name: '当前选择' })).getByRole('option', { name: new RegExp(`^${fullModel}`) });
    expect(within(favorite).getByText('GPT research very long model name')).toHaveAttribute('title', fullModel);
    expect(favorite).toHaveAttribute('aria-selected', 'true'); expect(favorite).not.toHaveAttribute('aria-disabled', 'true'); expect(screen.getByRole('button', { name: `取消收藏 ${fullModel} 配置组合` })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.queryByRole('group', { name: '收藏组合' })).not.toBeInTheDocument();
  });
  it('lets a remembered model be reused without claiming its historical source was reapplied', async () => {
    const currentSource = { key: 'native:old:direct_local', label: '原生配置', evidence: 'last_run' as const };
    const state = model(); state.rerender(<ChatModelPicker {...state.props} source={currentSource}/>);
    await screen.findByRole('option', { name: /^sonnet/ });
    fireEvent.click(screen.getByRole('button', { name: '收藏 sonnet 配置组合' }));
    const favorites = screen.getByRole('group', { name: '收藏组合' }); expect(favorites).toHaveTextContent('上次运行来源 · 原生配置 · 思考 沿用原生'); expect(state.save).not.toHaveBeenCalled();
    const sameLaunch = within(favorites).getByRole('option', { name: /^sonnet/ }); expect(sameLaunch).not.toHaveAttribute('aria-disabled', 'true'); expect(sameLaunch).toHaveAttribute('title', 'claude · 上次运行来源 · 原生配置 · 思考 沿用原生');
    state.rerender(<ChatModelPicker {...state.props} source={{ key: 'native:old:private_profile', label: '实例原生配置', evidence: 'last_run' }}/>);
    const previous = within(screen.getByRole('group', { name: '收藏组合' })).getByRole('option', { name: /^sonnet/ });
    expect(previous).not.toHaveAttribute('aria-disabled', 'true'); expect(previous).toHaveAttribute('title', 'claude · 上次运行来源 · 原生配置 · 思考 沿用原生'); fireEvent.click(previous);
    await waitFor(() => expect(state.save).toHaveBeenCalledTimes(1)); expect(state.save.mock.calls[0][2]).toEqual({ command_id: expect.any(String), expected_version: '1', label: '研究统筹', runtime: 'claude', model: 'sonnet' });
  });
  it('keeps the current favorite selected and reachable with ArrowDown and Enter after deduplication', async () => {
    const user = userEvent.setup(); const state = model(people[0], undefined, searchableClaudeModels); await screen.findByRole('option', { name: /^opus/ });
    fireEvent.click(screen.getByRole('button', { name: '收藏 opus 配置组合' }));
    const favorite = within(screen.getByRole('group', { name: '当前选择' })).getByRole('option', { name: /^opus/ });
    expect(favorite).toHaveAttribute('aria-selected', 'true'); expect(screen.getAllByRole('option').filter(item => item.getAttribute('aria-selected') === 'true')).toEqual([favorite]);
    expect(screen.getAllByRole('option')[0]).toBe(favorite); expect(screen.queryByRole('group', { name: '收藏组合' })).not.toBeInTheDocument();
    screen.getByLabelText('模型名称').focus(); await user.keyboard('{ArrowDown}{Enter}'); expect(favorite).toHaveFocus(); expect(state.props.onClose).toHaveBeenCalledOnce(); expect(state.save).not.toHaveBeenCalled();
  });
  it('keeps the current choice during search and clears the query without saving or losing input focus', async () => {
    const state = model(people[0], undefined, searchableClaudeModels); const input = await screen.findByLabelText('模型名称');
    fireEvent.change(input, { target: { value: 'missing-model' } });
    expect(within(screen.getByRole('group', { name: '当前选择' })).getByRole('option')).toHaveAttribute('aria-selected', 'true');
    fireEvent.click(screen.getByRole('button', { name: '清除搜索' }));
    expect(input).toHaveValue(''); expect(input).toHaveFocus(); expect(screen.getByRole('option', { name: /^sonnet/ })).toBeVisible(); expect(state.save).not.toHaveBeenCalled();
  });
  it('shows concrete configured_model directly in picker rows and composer selector when explicit model is null', async () => {
    const withConfigured: AgentInstance = { ...people[0], model: null, configured_model: 'claude-sonnet-4-5' };
    model(withConfigured);
    const currentOpt = await screen.findByRole('option', { name: /claude-sonnet-4-5.*本机默认/ });
    expect(currentOpt).toHaveAttribute('aria-selected', 'true');
    render(<ComposerSelectors instance={withConfigured} disabled={false} onAgent={vi.fn()} onModel={vi.fn()}/>);
    expect(screen.getByRole('button', { name: '选择模型配置（当前 Claude sonnet 4 5）' })).toHaveAttribute('title', '模型：claude-sonnet-4-5');
  });
});

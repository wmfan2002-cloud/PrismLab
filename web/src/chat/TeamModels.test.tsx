import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { instances, project, runtimeCatalog } from '../test/chatFixtures';
import AgentSetup from './AgentSetup';
import type { AgentInstance } from './types';

const team: AgentInstance[] = [
  { ...instances[0], model: 'provider/original' },
  { ...instances[0], instance_id: 'codex-two', label: '第二位 Codex', model: 'provider/research' },
  { ...instances[1], model: 'claude-only-model' },
];
const modelTrigger = () => screen.getByRole('combobox', { name: /^模型/ });
function chooseCustomModel(modelId: string) {
  fireEvent.click(modelTrigger());
  const picker = screen.getByRole('dialog', { name: '选择模型' });
  fireEvent.click(within(picker).getByRole('button', { name: '自定义模型 ID' }));
  const custom = screen.getByRole('dialog', { name: '自定义模型' });
  fireEvent.change(within(custom).getByLabelText('模型 ID'), { target: { value: modelId } });
  fireEvent.click(within(custom).getByRole('button', { name: '采用此模型' }));
}
async function setup(people = team) {
  const api = new ApiClient('key'); vi.spyOn(api, 'agentRuntimes').mockResolvedValue(runtimeCatalog);
  vi.spyOn(api, 'agentModels').mockImplementation(async (_project, runtime) => ({
    runtime: runtimeCatalog.items.find(item => item.runtime === runtime) ?? runtimeCatalog.items[1],
    items: [], default_model: null, notices: [],
  }));
  vi.spyOn(api, 'nativeProfile').mockResolvedValue({ configured: true, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: true, fine: false, summary_only: false, reason: null } });
  const save = vi.spyOn(api, 'saveInstance').mockImplementation(async (_project, id, body) => ({ ...people.find(item => item.instance_id === id)!, ...body, version: String(Number(body.expected_version) + 1) }));
  const select = vi.spyOn(api, 'selectCoordinator');
  const props = { api, project: project({ mode: 'automatic', coordinator: { instance_id: people[0].instance_id, session_id: null }, executor_ids: [people[1].instance_id] }), instances: people, connected: true, onClose: vi.fn(), onSaved: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined), onFailure: vi.fn() };
  const view = render(<AgentSetup {...props}/>);
  await waitFor(() => expect(screen.getAllByRole('button', { name: '修改模型 分析实例' })[0]).toBeEnabled());
  fireEvent.click(screen.getAllByRole('button', { name: '修改模型 分析实例' })[0]);
  return { ...view, props, save, select };
}

describe('team model choice and concurrent edits', () => {
  it('offers only same-runtime saved models and leaves selection as a draft until explicitly saved', async () => {
    const { save, select } = await setup();
    fireEvent.click(modelTrigger());
    const picker = screen.getByRole('dialog', { name: '选择模型' });
    const list = within(picker).getByRole('listbox', { name: '可选模型' });
    expect(within(list).getAllByRole('option')).toHaveLength(3);
    expect(within(list).queryByText('claude-only-model')).not.toBeInTheDocument();
    fireEvent.click(within(list).getByRole('option', { name: 'provider/research' }));
    expect(modelTrigger()).toHaveTextContent('provider/research'); expect(save).not.toHaveBeenCalled(); expect(select).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '保存模型' })); await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0]).toEqual([project().project_id, 'codex-one', expect.objectContaining({ expected_version: '1', model: 'provider/research' })]);
  });
  it('blocks a changed instance until review and retains the draft across an inactive settings trip', async () => {
    const { save, props, rerender } = await setup(); chooseCustomModel('my/draft');
    const newer = { ...team[0], version: '2', label: '已更新名称', model: 'other/saved' }; const changed = { ...props, instances: [newer, ...team.slice(1)] };
    rerender(<AgentSetup {...changed}/>); expect(modelTrigger()).toHaveTextContent('my/draft');
    const review = screen.getByRole('region', { name: '核对已更新的实例' }); expect(review).toHaveTextContent('other/saved'); expect(review).toHaveTextContent('my/draft');
    expect(screen.getByRole('button', { name: '保存模型' })).toBeDisabled();
    fireEvent.keyDown(modelTrigger(), { key: 'Enter', ctrlKey: true }); expect(save).not.toHaveBeenCalled();
    rerender(<AgentSetup {...changed} active={false}/>); rerender(<AgentSetup {...changed}/>);
    expect(modelTrigger()).toHaveTextContent('my/draft'); expect(screen.getByRole('button', { name: '保存模型' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '保留草稿' }));
    expect(screen.getByText('已更新名称', { selector: '.team-model-heading strong' })).toBeVisible();
    expect(modelTrigger()).toHaveTextContent('my/draft'); expect(save).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '保存模型' })); await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0][2]).toMatchObject({ expected_version: '2', label: '已更新名称', model: 'my/draft' });
  });
  it('can adopt the current saved value without issuing a write or discarding the roster', async () => {
    const { save, props, rerender } = await setup(); chooseCustomModel('my/draft');
    rerender(<AgentSetup {...props} instances={[{ ...team[0], version: '3', model: 'new/saved' }, ...team.slice(1)]}/>);
    fireEvent.click(screen.getByRole('button', { name: '改用已保存值' })); expect(modelTrigger()).toHaveTextContent('new/saved');
    expect(screen.getByRole('button', { name: '保存模型' })).toBeDisabled();
    expect(screen.getByRole('switch', { name: '启用协作助手 第二位 Codex' })).toBeChecked(); expect(save).not.toHaveBeenCalled();
  });
  it('preserves the exact uncertain request even if polling reveals a newer version', async () => {
    const { save, props, rerender } = await setup(); save.mockRejectedValueOnce(new ApiError('network_error', '保存结果未知'));
    chooseCustomModel('my/draft'); fireEvent.click(screen.getByRole('button', { name: '保存模型' })); await screen.findByText('保存结果未知');
    rerender(<AgentSetup {...props} instances={[{ ...team[0], version: '2', model: 'new/saved' }, ...team.slice(1)]}/>);
    expect(screen.getByRole('button', { name: '保留草稿' })).toBeDisabled(); expect(modelTrigger()).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(save).toHaveBeenCalledTimes(2)); expect(save.mock.calls[1]).toEqual(save.mock.calls[0]);
  });
  it('keeps a definite conflict blocked and requires explicit adoption after reloading', async () => {
    const { save, props, rerender } = await setup(); save.mockRejectedValueOnce(new ApiError('version_conflict', '实例版本已变化', 409));
    chooseCustomModel('my/draft'); fireEvent.click(screen.getByRole('button', { name: '保存模型' })); await screen.findByText('实例版本已变化');
    fireEvent.keyDown(modelTrigger(), { key: 'Enter', ctrlKey: true }); expect(save).toHaveBeenCalledOnce(); expect(screen.getByRole('button', { name: '保存模型' })).toBeDisabled();
    props.onRefresh.mockImplementation(async () => { rerender(<AgentSetup {...props} instances={[{ ...team[0], version: '2', model: 'new/saved' }, ...team.slice(1)]}/>); });
    fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' })); await waitFor(() => expect(props.onRefresh).toHaveBeenCalledOnce());
    expect(screen.getByRole('button', { name: '保存模型' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '保留草稿' })); fireEvent.click(screen.getByRole('button', { name: '保存模型' }));
    await waitFor(() => expect(save).toHaveBeenCalledTimes(2)); expect(save.mock.calls[1][2].expected_version).toBe('2'); expect(save.mock.calls[1][2].command_id).not.toBe(save.mock.calls[0][2].command_id);
  });
  it('allows clearing an old unsupported model but no new override, and blocks edits offline', async () => {
    const people = [{ ...team[0], runtime: 'opencode', model: 'old/override' }, ...team.slice(1)];
    const { save, props, rerender } = await setup(people);
    expect(screen.getByText('此 Agent 当前使用 默认模型；打开选择可清除已有覆盖值。')).toBeVisible();
    fireEvent.click(modelTrigger());
    const picker = screen.getByRole('dialog', { name: '选择模型' });
    expect(within(picker).queryByRole('button', { name: '自定义模型 ID' })).not.toBeInTheDocument();
    fireEvent.click(within(picker).getByRole('option', { name: /默认模型/ }));
    expect(modelTrigger()).toHaveTextContent('默认模型');
    rerender(<AgentSetup {...props} connected={false}/>); expect(screen.getByRole('button', { name: '保存模型' })).toBeDisabled();
    rerender(<AgentSetup {...props}/>); fireEvent.click(screen.getByRole('button', { name: '保存模型' })); await waitFor(() => expect(save).toHaveBeenCalledOnce()); expect(save.mock.calls[0][2].model).toBeNull();
  });
});

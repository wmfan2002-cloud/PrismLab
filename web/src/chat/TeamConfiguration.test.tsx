import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { instances, project, runtimeCatalog } from '../test/chatFixtures';
import AgentSetup from './AgentSetup';
import type { AgentInstance, NativeProfileState } from './types';

const profile: NativeProfileState = { configured: true, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: true, fine: false, summary_only: false, reason: null } };
const team: AgentInstance[] = Array.from({ length: 6 }, (_, index) => ({ ...instances[0], instance_id: `member-${index}`, label: `研究助手 ${index}`, model: `model-${index}`, availability: 'available' }));
const autoMode = () => screen.getByRole('radio', { name: /^自动/ });
function chooseCustomModel(modelId: string) {
  fireEvent.click(screen.getByRole('combobox', { name: /^模型/ }));
  const picker = screen.getByRole('dialog', { name: '选择模型' });
  fireEvent.click(within(picker).getByRole('button', { name: '自定义模型 ID' }));
  const custom = screen.getByRole('dialog', { name: '自定义模型' });
  fireEvent.change(within(custom).getByLabelText('模型 ID'), { target: { value: modelId } });
  fireEvent.click(within(custom).getByRole('button', { name: '采用此模型' }));
}
function setup() {
  const api = new ApiClient('key'); vi.spyOn(api, 'agentRuntimes').mockResolvedValue(runtimeCatalog);
  vi.spyOn(api, 'agentModels').mockResolvedValue({ runtime: runtimeCatalog.items[1], items: [], default_model: null, notices: [] });
  const read = vi.spyOn(api, 'nativeProfile').mockResolvedValue(profile);
  vi.spyOn(api, 'previewNativeProfile').mockResolvedValue({ runtime: 'codex', source_root: 'D:\\native', private_native_root: 'D:\\private', files: [], notes: [], capabilities: profile.capabilities });
  const save = vi.spyOn(api, 'saveInstance').mockImplementation(async (_project, id, body) => ({ ...team.find(item => item.instance_id === id)!, ...body, version: '2' }));
  const props = { api, project: project({ mode: 'automatic', coordinator: { instance_id: team[0].instance_id, session_id: null }, executor_ids: [team[1].instance_id] }), instances: team, connected: true, onClose: vi.fn(), onSaved: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined), onFailure: vi.fn() };
  return { ...render(<AgentSetup {...props}/>), props, read, save };
}
describe('team configuration hierarchy and continuity', () => {
  it('keeps team choices visible while configuration can be searched by model and cleared', async () => {
    const { save } = setup(); await waitFor(() => expect(autoMode()).toBeEnabled());
    expect(screen.getByRole('switch', { name: '启用协作助手 研究助手 1' })).toBeChecked();
    expect(screen.getByRole('button', { name: '添加助手' })).toBeVisible();
    const roster = screen.getByRole('group', { name: '执行者' });
    expect(within(roster).getByRole('button', { name: '修改模型 研究助手 0' })).toBeVisible();
    const search = screen.getByRole('searchbox', { name: '搜索协作助手' });
    fireEvent.change(search, { target: { value: 'model-4' } });
    expect(within(roster).getByText('研究助手 4')).toBeVisible(); expect(within(roster).queryByText('研究助手 1')).not.toBeInTheDocument();
    expect(within(roster).getByRole('status')).toHaveTextContent('已选 1 位 · 匹配 1 位');
    fireEvent.change(search, { target: { value: 'no-match' } });
    expect(screen.getByText('没有匹配的执行者。')).toBeVisible();
    fireEvent.change(search, { target: { value: '' } });
    expect(within(roster).getAllByRole('switch')).toHaveLength(6);
    expect(screen.getByRole('switch', { name: '启用协作助手 研究助手 1' })).toBeChecked(); expect(save).not.toHaveBeenCalled();
  });
  it('preserves a model draft when configuration is inactive or the search changes, then saves the exact instance', async () => {
    const { props, rerender, save } = setup(); await waitFor(() => expect(autoMode()).toBeEnabled());
    fireEvent.click(screen.getByRole('switch', { name: '启用协作助手 研究助手 2' }));
    expect(screen.getByRole('button', { name: '保存协作选择' })).toBeEnabled();
    const roster = screen.getByRole('group', { name: '执行者' });
    const edit = within(roster).getByRole('button', { name: '修改模型 研究助手 0' });
    edit.focus(); fireEvent.click(edit);
    expect(screen.getByRole('button', { name: '保存协作选择' })).toBeDisabled();
    chooseCustomModel('provider/retained-draft');
    rerender(<AgentSetup {...props} active={false}/>);
    rerender(<AgentSetup {...props}/>);
    expect(screen.getByRole('combobox', { name: /^模型/ })).toHaveTextContent('provider/retained-draft');
    const search = screen.getByRole('searchbox', { name: '搜索协作助手' });
    fireEvent.change(search, { target: { value: 'model-5' } });
    expect(screen.getByRole('combobox', { name: /^模型/ })).toHaveTextContent('provider/retained-draft');
    expect(within(roster).getByRole('button', { name: '修改模型 研究助手 5' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '保存模型' }));
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0]).toEqual([project().project_id, 'member-0', expect.objectContaining({ expected_version: '1', model: 'provider/retained-draft' })]);
    await waitFor(() => expect(search).toHaveFocus());
    expect(screen.getByRole('button', { name: '保存协作选择' })).toBeEnabled();
    fireEvent.change(search, { target: { value: '' } });
    expect(screen.getByRole('switch', { name: '启用协作助手 研究助手 1' })).toBeChecked();
  });
  it('does not reread every profile for ordinary parent polling, but reloads after a version change and after returning', async () => {
    const { props, read, rerender } = setup(); await waitFor(() => expect(read).toHaveBeenCalledTimes(6));
    rerender(<AgentSetup {...props} instances={team.map(item => ({ ...item }))} onFailure={vi.fn()}/>);
    await act(async () => undefined); expect(read).toHaveBeenCalledTimes(6);
    const updated = team.map((item, index) => index ? item : { ...item, version: '2' });
    rerender(<AgentSetup {...props} instances={updated}/>);
    await waitFor(() => expect(read).toHaveBeenCalledTimes(7));
    const later = updated.map((item, index) => index === 1 ? { ...item, version: '2' } : item);
    rerender(<AgentSetup {...props} instances={later} active={false}/>); await act(async () => undefined); expect(read).toHaveBeenCalledTimes(7);
    rerender(<AgentSetup {...props} instances={later}/>); await waitFor(() => expect(read).toHaveBeenCalledTimes(8));
  });
  it('rechecks source readiness when installation availability changes without an instance revision', async () => {
    const { props, read, rerender } = setup(); await waitFor(() => expect(read).toHaveBeenCalledTimes(6));
    read.mockResolvedValue({ ...profile, configured: false });
    rerender(<AgentSetup {...props} instances={team.map((item, index) => index ? item : { ...item, availability: 'missing' })}/>);
    await waitFor(() => expect(read).toHaveBeenCalledTimes(7));
    await waitFor(() => expect(screen.getByText(/研究助手 0 的配置待处理。/)).toBeVisible());
    expect(screen.getAllByText('需要配置').length).toBeGreaterThan(0);
  });
  it('keeps the mode action visible and lets the user expand the complete runtime explanation', async () => {
    const { props, read, rerender } = setup(); await waitFor(() => expect(autoMode()).toBeEnabled());
    read.mockResolvedValue({ ...profile, capabilities: { ...profile.capabilities, reason: '原生能力的完整说明与限制' } });
    rerender(<AgentSetup {...props} instances={team.map((item, index) => index ? item : { ...item, version: '2' })}/>);
    const reason = await screen.findByText('原生能力的完整说明与限制'); expect(reason).not.toBeVisible();
    expect(screen.getByRole('radiogroup', { name: '运行模式' })).toBeVisible();
    fireEvent.click(screen.getByText('模式支持说明', { selector: 'summary' })); expect(reason).toBeVisible();
  });
  it('shows unknown configuration during loading and supports a failed capability read without changing the team', async () => {
    const { props, read, rerender } = setup(); await waitFor(() => expect(autoMode()).toBeEnabled());
    let finish!: (value: NativeProfileState) => void;
    read.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    rerender(<AgentSetup {...props} instances={team.map((item, index) => index ? item : { ...item, version: '2' })}/>);
    expect(screen.getByText('正在读取所选助手配置…')).toBeVisible(); expect(autoMode()).toBeDisabled();
    expect(screen.queryByText(/这些助手不支持/)).not.toBeInTheDocument();
    await act(async () => finish(profile)); await waitFor(() => expect(autoMode()).toBeEnabled());
    read.mockRejectedValueOnce(new ApiError('busy', '暂时无法核对', 503));
    rerender(<AgentSetup {...props} instances={team.map((item, index) => index ? item : { ...item, version: '3' })}/>);
    await screen.findByText('配置读取失败');
    expect(autoMode()).toBeDisabled(); expect(screen.getByRole('button', { name: '保存协作选择' })).toBeDisabled();
    fireEvent.click(screen.getAllByRole('button', { name: '重新读取 研究助手 0 的配置' })[0]);
    await waitFor(() => expect(autoMode()).toBeEnabled());
    expect(screen.getByRole('switch', { name: '启用协作助手 研究助手 1' })).toBeChecked(); expect(props.onSaved).not.toHaveBeenCalled();
  });
  it('opens the exact member source from the roster and returns to the same filtered choice and focused action', async () => {
    const { props, save } = setup(); await waitFor(() => expect(autoMode()).toBeEnabled());
    const search = screen.getByRole('searchbox', { name: '搜索协作助手' }); fireEvent.change(search, { target: { value: 'model-1' } });
    const configure = screen.getByRole('button', { name: '配置协作助手 研究助手 1' }); configure.focus(); fireEvent.click(configure);
    const source = await screen.findByRole('dialog', { name: '研究助手 1 · 配置来源' }); expect(screen.getAllByRole('dialog')).toHaveLength(1);
    fireEvent.click(within(source).getByRole('button', { name: '返回' }));
    await waitFor(() => expect(configure).toHaveFocus()); expect(search).toHaveValue('model-1');
    const roster = screen.getByRole('group', { name: '执行者' });
    expect(within(roster).getAllByRole('switch')).toHaveLength(1); expect(within(roster).getByRole('switch')).toBeChecked();
    expect(save).not.toHaveBeenCalled(); expect(props.onSaved).not.toHaveBeenCalled();
  });
  it('can inspect and configure members when roster editing is locked, but blocks configuration offline', async () => {
    const { props, rerender } = setup(); await waitFor(() => expect(autoMode()).toBeEnabled());
    const locked = { ...props.project, available_actions: [], roster_lock_reason: '当前名单等待输入处理' };
    rerender(<AgentSetup {...props} project={locked}/>);
    expect(screen.getByRole('switch', { name: '启用协作助手 研究助手 1' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '配置协作助手 研究助手 1' }));
    const source = await screen.findByRole('dialog', { name: '研究助手 1 · 配置来源' }); fireEvent.click(within(source).getByRole('button', { name: '返回' }));
    expect(screen.getByRole('switch', { name: '启用协作助手 研究助手 1' })).toBeChecked(); expect(props.onSaved).not.toHaveBeenCalled();
    rerender(<AgentSetup {...props} project={locked} connected={false}/>);
    expect(screen.getByRole('button', { name: '配置协作助手 研究助手 1' })).toBeDisabled(); expect(screen.getByRole('button', { name: '配置主控 研究助手 0' })).toBeDisabled();
  });
});

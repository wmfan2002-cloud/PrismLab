import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { project } from '../test/chatFixtures';
import { AuthorizationDialog } from './AgentSetup';

function setup() {
  const api = new ApiClient('key'); const original = project({ version: '4' });
  const save = vi.spyOn(api, 'authorize').mockResolvedValue({ ...original, version: '5' });
  const read = vi.spyOn(api, 'project').mockResolvedValue({ ...original, version: '6', authorization: { ...original.authorization, max_turns: 30, used_turns: 2 } });
  const props = { api, project: original, connected: true, onClose: vi.fn(), onSaved: vi.fn(), onFailure: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined) };
  return { ...render(<AuthorizationDialog {...props}/>), props, save, read };
}
function approve() {
  fireEvent.click(screen.getByRole('checkbox', { name: '使用已有配置' }));
  fireEvent.click(screen.getByRole('checkbox', { name: '启用 Agent' }));
  fireEvent.click(screen.getByRole('checkbox', { name: '设置轮次上限' }));
  fireEvent.change(screen.getByLabelText('轮次上限'), { target: { value: '20' } });
}
describe('authorization draft revision review', () => {
  it('requires explicit review when polling changes the project instead of silently using its latest revision', async () => {
    const { props, rerender, save } = setup(); approve(); const next = { ...props.project, version: '6', mode: 'automatic' as const, authorization: { ...props.project.authorization, max_turns: 30, used_turns: 2 } };
    rerender(<AuthorizationDialog {...props} project={next}/>);
    expect(screen.getByRole('button', { name: '保存对话设置' })).toBeDisabled(); expect(screen.getByRole('region', { name: '核对当前设置' })).toHaveTextContent('2 / 30');
    fireEvent.submit(screen.getByRole('button', { name: '保存对话设置' }).closest('form')!); expect(save).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '保留我的填写' })); expect(screen.getByLabelText('轮次上限')).toHaveValue(20);
    fireEvent.click(screen.getByRole('button', { name: '保存对话设置' })); await waitFor(() => expect(save).toHaveBeenCalledOnce()); expect(save.mock.calls[0][1]).toMatchObject({ expected_version: '6', max_turns: 20, allow_native_config: true, allow_model_calls: true });
  });
  it('loads current facts after a conflict and keeps approval blocked until they are adopted', async () => {
    const { save, props, rerender } = setup(); save.mockRejectedValueOnce(new ApiError('version_conflict', '授权已修改', 409)); approve(); fireEvent.click(screen.getByRole('button', { name: '保存对话设置' })); await screen.findByRole('alert');
    const refreshed = { ...props.project, version: '6', authorization: { ...props.project.authorization, max_turns: 30, used_turns: 2 } };
    props.onRefresh.mockImplementationOnce(async () => { rerender(<AuthorizationDialog {...props} project={refreshed}/>); });
    fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' })); await screen.findByRole('region', { name: '核对当前设置' }); expect(props.onRefresh).toHaveBeenCalledOnce();
    expect(screen.getByRole('button', { name: '保存对话设置' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '保留我的填写' }));
    fireEvent.click(screen.getByRole('button', { name: '保存对话设置' })); await waitFor(() => expect(save).toHaveBeenCalledTimes(2)); expect(save.mock.calls[1][1].expected_version).toBe('6'); expect(save.mock.calls[1][1].max_turns).toBe(20);
  });
  it('retains the exact unknown request even when the project gets a newer revision', async () => {
    const { save, props, rerender } = setup(); save.mockRejectedValueOnce(new ApiError('network_error', '授权保存结果未知')); approve(); fireEvent.click(screen.getByRole('button', { name: '保存对话设置' })); await screen.findByRole('alert');
    rerender(<AuthorizationDialog {...props} project={{ ...props.project, version: '8', authorization: { ...props.project.authorization, max_turns: 30, used_turns: 2 } }}/>);
    expect(within(screen.getByRole('region', { name: '核对当前设置' })).getByRole('button')).toBeDisabled(); expect(screen.getByRole('button', { name: '取消' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(save).toHaveBeenCalledTimes(2)); expect(save.mock.calls[1]).toEqual(save.mock.calls[0]);
  });
  it.each(['0', '-1', '1.5', '10001'])('blocks invalid native-turn limit %s before creating a command', value => {
    const { save } = setup(); fireEvent.click(screen.getByRole('checkbox', { name: '设置轮次上限' }));
    fireEvent.change(screen.getByLabelText('轮次上限'), { target: { value } });
    expect(screen.getByRole('button', { name: '保存对话设置' })).toBeDisabled(); fireEvent.submit(screen.getByRole('button', { name: '保存对话设置' }).closest('form')!); expect(save).not.toHaveBeenCalled();
  });
  it('keeps the reviewed snapshot when continuing conflict review before the parent refreshes project', async () => {
    const { props, save } = setup();
    save.mockRejectedValueOnce(new ApiError('version_conflict', '授权已修改', 409));
    approve();
    fireEvent.click(screen.getByRole('button', { name: '保存对话设置' }));
    await screen.findByRole('alert');
    fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' }));
    const review = await screen.findByRole('region', { name: '核对当前设置' });
    expect(review).toHaveTextContent('2 / 30');
    fireEvent.click(screen.getByRole('button', { name: '保留我的填写' }));
    expect(screen.queryByRole('region', { name: '核对当前设置' })).not.toBeInTheDocument();
    const submit = screen.getByRole('button', { name: '保存对话设置' });
    expect(submit).toBeEnabled();
    save.mockResolvedValueOnce({ ...props.project, version: '7', authorization: { native_config: true, model_calls: true, max_turns: 20, used_turns: 2 } });
    fireEvent.click(submit);
    await waitFor(() => expect(save).toHaveBeenCalledTimes(2));
    expect(save.mock.calls[1][1]).toMatchObject({ expected_version: '6', max_turns: 20 });
    expect(screen.queryByRole('region', { name: '核对当前设置' })).not.toBeInTheDocument();
    expect(screen.getByLabelText('轮次上限')).toHaveValue(20);
  });
});

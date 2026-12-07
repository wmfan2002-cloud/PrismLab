import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError, type TaskDetail } from '../api';
import { project } from '../test/chatFixtures';
import { governedTask } from './testSupport';
import DispatchAccessDialog from './DispatchAccessDialog';
import { dispatchBlockerMessage, hasDispatchAccessBlocker } from './dispatchBlockers';
import type { ProjectSnapshot } from '../chat/types';

function setup(initial: ProjectSnapshot = project({ project_id: 'p', version: '4', conversation_id: 'team-one', conversation_name: '研究组', status: 'paused', available_actions: ['authorize', 'resume'] }), task: TaskDetail = governedTask(), failRead = false) {
  const api = new ApiClient('key'); vi.spyOn(api, 'forProject').mockReturnValue(api);
  const read = vi.spyOn(api, 'project').mockResolvedValue(initial); vi.spyOn(api, 'task').mockResolvedValue(task);
  if (failRead) read.mockRejectedValueOnce(new ApiError('network_error', '读取中断'));
  const authorize = vi.spyOn(api, 'authorize').mockResolvedValue({ ...initial, version: '5', authorization: { ...initial.authorization, native_config: true, model_calls: true, max_turns: 20 } });
  const control = vi.spyOn(api, 'controlProject').mockResolvedValue({ ...initial, version: '6', status: 'idle', available_actions: ['authorize', 'pause'] });
  const close = vi.fn(); const failure = vi.fn(); render(<DispatchAccessDialog api={api} projectId="p" taskId={task.id} connected onClose={close} onFailure={failure}/>);
  return { api, read, authorize, control, close, failure, initial };
}
async function ready() { await waitFor(() => expect(screen.getByRole('button', { name: '调整授权与额度' })).toBeEnabled()); }

describe('dispatch authorization and resumption', () => {
  it('saves explicit authorization without resuming, then resumes the same scope only on a separate action', async () => {
    const { authorize, control, close } = setup(); await ready(); expect(control).not.toHaveBeenCalled(); expect(authorize).not.toHaveBeenCalled();
    expect(screen.getByText('已用 0 轮 · 不限轮次')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '调整授权与额度' })); expect(screen.getAllByRole('dialog')).toHaveLength(1);
    expect(screen.getByRole('checkbox', { name: /启用 Agent/ })).not.toBeChecked();
    fireEvent.click(screen.getByRole('checkbox', { name: /使用已有配置/ })); fireEvent.click(screen.getByRole('checkbox', { name: /启用 Agent/ })); fireEvent.click(screen.getByRole('checkbox', { name: /设置轮次上限/ })); fireEvent.change(screen.getByLabelText('轮次上限'), { target: { value: '20' } });
    fireEvent.click(screen.getByRole('button', { name: '保存对话设置' })); await screen.findByRole('dialog', { name: '授权与推进状态' });
    expect(authorize.mock.calls[0][1]).toMatchObject({ expected_version: '4', allow_native_config: true, allow_model_calls: true, max_turns: 20 }); expect(control).not.toHaveBeenCalled();
    expect(screen.getByText('此对话已暂停。保存授权后仍保持暂停。')).toBeVisible(); expect(screen.getByText(/已有的排队工作也可继续/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '恢复此对话推进' })); await screen.findByText(/此对话已恢复推进/);
    expect(control.mock.calls[0]).toEqual(['p', { command_id: expect.any(String), expected_version: '5', action: 'resume', scope: { kind: 'project' } }]); expect(close).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '返回派发' })); expect(close).toHaveBeenCalledOnce();
  });
  it('freezes an unknown resume request and retries its exact command without returning to dispatch', async () => {
    const { control, close } = setup(); control.mockRejectedValueOnce(new ApiError('network_error', '恢复结果未知')); await ready();
    fireEvent.click(screen.getByRole('button', { name: '恢复此对话推进' })); await screen.findByRole('alert'); expect(screen.getByRole('button', { name: '调整授权与额度' })).toBeDisabled(); expect(screen.getByRole('button', { name: '返回派发' })).toBeDisabled();
    fireEvent.keyDown(document, { key: 'Escape' }); expect(close).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(control).toHaveBeenCalledTimes(2)); expect(control.mock.calls[1]).toEqual(control.mock.calls[0]);
  });
  it('requires explicit current-state review after a resume conflict and never automatically retries it', async () => {
    const { control, read, initial } = setup(); control.mockRejectedValueOnce(new ApiError('version_conflict', '状态已变化', 409)); await ready();
    fireEvent.click(screen.getByRole('button', { name: '恢复此对话推进' })); await screen.findByRole('alert'); read.mockResolvedValue({ ...initial, version: '9' });
    fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' })); await screen.findByText('当前推进状态 · v9'); expect(screen.getByRole('button', { name: '恢复此对话推进' })).toBeDisabled(); expect(control).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: '按当前状态继续' })); fireEvent.click(screen.getByRole('button', { name: '恢复此对话推进' }));
    await waitFor(() => expect(control).toHaveBeenCalledTimes(2)); expect(control.mock.calls[1][1].expected_version).toBe('9');
  });
  it('keeps resumption blocked during coordinator handoff and names a task pause separately', async () => {
    setup(project({ status: 'paused', handoff_pending: true, available_actions: ['authorize', 'resume'] }), governedTask({ control: 'paused' })); await ready();
    expect(screen.getByText('此任务已暂停')).toBeVisible(); expect(screen.getByText(/恢复对话不会解除此任务/)).toBeVisible(); expect(screen.getByText(/先恢复原交接/)).toBeVisible(); expect(screen.getByRole('button', { name: '恢复项目推进' })).toBeDisabled();
  });
  it('retries a failed initial read without exposing stale actionable state', async () => {
    const { read, failure, control, authorize } = setup(undefined, undefined, true); await screen.findByRole('alert');
    expect(screen.queryByRole('button', { name: '调整授权与额度' })).not.toBeInTheDocument(); expect(failure).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: '重新读取状态' })); await ready(); expect(read).toHaveBeenCalledTimes(2); expect(control).not.toHaveBeenCalled(); expect(authorize).not.toHaveBeenCalled();
  });
  it('keeps unknown server blockers intact and only offers access actions for related conditions', () => {
    expect(dispatchBlockerMessage({ code: 'paused_or_cancelled', message: '当前状态不允许' })).toContain('任务或对话');
    expect(dispatchBlockerMessage({ code: 'run_in_progress', message: '当前状态不允许' })).toContain('未结束');
    expect(dispatchBlockerMessage({ code: 'vendor-specific', message: '原始诊断' })).toBe('原始诊断');
    expect(dispatchBlockerMessage({ code: 'constructor', message: '未知诊断' })).toBe('未知诊断');
    expect(hasDispatchAccessBlocker([{ code: 'budget_usage_unknown' }])).toBe(true); expect(hasDispatchAccessBlocker([{ code: 'dependency_unsatisfied' }])).toBe(false);
  });
});

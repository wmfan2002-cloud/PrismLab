import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { project } from '../test/chatFixtures';
import SessionRecoveryDialog from './SessionRecoveryDialog';
import type { RecoveryItem } from './types';

const item: RecoveryItem = { session_id: 'session-one', instance_id: 'codex-one', role: 'executor', task_id: 'task-one', run_id: 'run-one', revision: 2, can_resume: true, can_end: true, can_start_new: false, reason: '旧进程退出结果待核对' };
function setup(target = item) {
  const api = new ApiClient('key'); const snapshot = project({ status: 'paused', recovery_items: [target] }); const recover = vi.spyOn(api, 'recoverSession').mockResolvedValue(snapshot);
  const props = { api, project: snapshot, item: target, connected: true, onClose: vi.fn(), onSaved: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined), onFailure: vi.fn() };
  return { ...render(<SessionRecoveryDialog {...props}/>), props, recover };
}
describe('per-session recovery decisions', () => {
  it.each([
    ['resume_original', '恢复原会话'],
    ['confirm_ended', '结束此运行'],
  ] as const)('sends %s directly for the exact worker session without manual checklists', async (action, buttonName) => {
    const { recover, props } = setup();
    expect(screen.queryByRole('checkbox')).not.toBeInTheDocument();
    expect(screen.queryByRole('textbox')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: buttonName }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalled());
    expect(recover.mock.calls[0]).toEqual(['project-research', { command_id: expect.any(String), expected_version: '1', session_id: 'session-one', action, process_stopped: true, effects_checked: true, reason: '继续会话' }]);
  });
  it('allows explicitly notifying the coordinator when ending an executor run', async () => {
    const { recover, props } = setup();
    fireEvent.click(screen.getByRole('button', { name: '结束并通知主控' }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalled());
    expect(recover.mock.calls[0]).toEqual([
      'project-research',
      {
        command_id: expect.any(String),
        expected_version: '1',
        session_id: 'session-one',
        action: 'confirm_ended',
        process_stopped: true,
        effects_checked: true,
        reason: '继续会话',
        notify_coordinator: true,
      },
    ]);
  });
  it('makes a new same-instance coordinator session an explicit separate choice', async () => {
    const { recover } = setup({ ...item, role: 'coordinator', task_id: null, run_id: null, can_resume: false, can_end: false, can_start_new: true });
    expect(screen.queryByRole('button', { name: '恢复原会话' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '结束此运行' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '新建会话继续' }));
    await waitFor(() => expect(recover).toHaveBeenCalled());
    expect(recover.mock.calls[0][1]).toMatchObject({ session_id: 'session-one', action: 'new_coordinator_session', process_stopped: true, effects_checked: true });
  });
  it('hides a stale capability and preserves an uncertain recovery request for exact retry', async () => {
    const { recover, props, rerender } = setup();
    rerender(<SessionRecoveryDialog {...props} project={{ ...props.project, recovery_items: [{ ...item, can_resume: false }] }}/>);
    expect(screen.queryByRole('button', { name: '恢复原会话' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '结束此运行' })).toBeEnabled();
    rerender(<SessionRecoveryDialog {...props}/>); recover.mockRejectedValueOnce(new ApiError('network_error', '未确认'));
    fireEvent.click(screen.getByRole('button', { name: '恢复原会话' })); await screen.findByRole('alert');
    expect(screen.getByRole('button', { name: '恢复原会话' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '结束此运行' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '返回' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '关闭对话框' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(recover).toHaveBeenCalledTimes(2)); expect(recover.mock.calls[0]).toEqual(recover.mock.calls[1]);
  });
});

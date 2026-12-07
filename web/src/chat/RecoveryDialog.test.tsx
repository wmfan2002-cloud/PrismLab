import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { project } from '../test/chatFixtures';
import RecoveryDialog, { RecoveryNotice, recoveryBlockedReason } from './RecoveryDialog';
import type { ProjectSnapshot } from './types';

function recoverable(overrides: Partial<ProjectSnapshot> = {}): ProjectSnapshot {
  return project({ status: 'needs_attention', coordinator: { instance_id: 'codex-one', session_id: 'lab-original' }, mode: 'automatic',
    authorization: { native_config: true, model_calls: true, max_turns: 10, used_turns: 3 }, available_actions: ['recover', 'authorize'],
    recovery: { session_id: 'lab-original', reason: '上一次原生输入的写入结果未知。', available: true }, ...overrides });
}
function setup(snapshot = recoverable()) {
  const api = new ApiClient('key'); const recover = vi.spyOn(api, 'recoverProject').mockResolvedValue(project({ recovery: null, version: '2' }));
  const props = { api, project: snapshot, coordinatorLabel: '分析实例', connected: true, onClose: vi.fn(), onSaved: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined), onFailure: vi.fn(), onAuthorize: vi.fn() };
  return { ...render(<RecoveryDialog {...props}/>), props, recover };
}

describe('explicit recovery of an owned coordinator session', () => {
  it('does not add a recovery step to a normal project', () => {
    render(<RecoveryNotice project={project()} connected disabled={false} onOpen={vi.fn()}/>);
    expect(screen.queryByLabelText('主控原生会话恢复')).not.toBeInTheDocument();
  });
  it.each([
    { name: 'disconnected', snapshot: recoverable(), connected: false, reason: '连接中断，请读取最新项目状态后再核对恢复。' },
    { name: 'unavailable identity or live process', snapshot: recoverable({ recovery: { session_id: 'lab-original', reason: '原进程仍由 Lab 管理。', available: false } }), reason: '原进程仍由 Lab 管理。' },
    { name: 'missing configuration authorization', snapshot: recoverable({ authorization: { native_config: false, model_calls: true, used_turns: 3, max_turns: 10 } }), reason: 'Agent 使用已关闭，请先在用量设置中开启。' },
    { name: 'missing model authorization', snapshot: recoverable({ authorization: { native_config: true, model_calls: false, used_turns: 3, max_turns: 10 } }), reason: 'Agent 使用已关闭，请先在用量设置中开启。' },
    { name: 'exhausted budget', snapshot: recoverable({ authorization: { native_config: true, model_calls: true, used_turns: 10, max_turns: 10 } }), reason: '已达到你设置的轮次上限，请先调整用量设置。' },
    { name: 'forbidden action', snapshot: recoverable({ available_actions: ['authorize'] }), reason: '当前状态不允许恢复，请刷新后再试。' },
  ])('allows inspection but blocks execution when $name', ({ snapshot, connected = true, reason }) => {
    const open = vi.fn(); const notice = render(<RecoveryNotice project={snapshot} connected={connected} disabled={false} onOpen={open}/>);
    expect(recoveryBlockedReason(snapshot, connected)).toBe(reason); expect(screen.queryByText(reason)).not.toBeInTheDocument(); expect(screen.getByText(snapshot.recovery?.available ? '上次运行已中断，可恢复原生会话继续。' : '原生会话暂时无法自动恢复。')).toBeVisible();
    const inspect = screen.getByRole('button', { name: '查看恢复要求' });
    if (connected) { expect(inspect).toBeEnabled(); fireEvent.click(inspect); expect(open).toHaveBeenCalledOnce(); }
    else { expect(inspect).toBeDisabled(); fireEvent.click(inspect); expect(open).not.toHaveBeenCalled(); }
    notice.unmount();
    const { rerender, props, recover } = setup(snapshot); rerender(<RecoveryDialog {...props} connected={connected}/>);
    expect(screen.getByText(reason)).toBeVisible(); expect(screen.getByRole('button', { name: '恢复并继续' })).toBeDisabled();
    expect(screen.queryByRole('checkbox')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '恢复并继续' })); expect(recover).not.toHaveBeenCalled();
  });
  it('keeps the chat notice short and places the full cause and authorization route inside the dialog', () => {
    const reason = '上次主控进程或输入处理结果尚未核对。确认原进程已停止并核对副作用后，可恢复登记的原会话；旧输入不会重发。';
    const snapshot = recoverable({ recovery: { session_id: 'lab-original', reason, available: true }, authorization: { native_config: false, model_calls: false, max_turns: 0, used_turns: 0 } });
    const notice = render(<RecoveryNotice project={snapshot} connected disabled={false} onOpen={vi.fn()}/>);
    expect(screen.getByText('主控原生会话待恢复')).toBeVisible(); expect(screen.queryByText(reason)).not.toBeInTheDocument(); expect(screen.queryByText(/Agent 使用已关闭/)).not.toBeInTheDocument(); notice.unmount();
    const { props, recover } = setup(snapshot); expect(screen.getByText(reason)).toBeVisible(); expect(screen.getByText('Agent 使用已关闭，请先在用量设置中开启。')).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '用量设置' }));
    expect(props.onAuthorize).toHaveBeenCalledOnce(); expect(recover).not.toHaveBeenCalled();
  });
  it('supports one-click recovery directly from the notice when api and onSaved are provided', async () => {
    const api = new ApiClient('key'); const saved = project({ recovery: null, version: '2' });
    const recover = vi.spyOn(api, 'recoverProject').mockResolvedValue(saved);
    const onOpen = vi.fn(); const onSaved = vi.fn();
    render(<RecoveryNotice project={recoverable()} connected disabled={false} onOpen={onOpen} api={api} onSaved={onSaved} onFailure={vi.fn()}/>);
    fireEvent.click(screen.getByRole('button', { name: '详情' })); expect(onOpen).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: '一键恢复并继续' }));
    await waitFor(() => expect(onSaved).toHaveBeenCalledWith(saved));
    expect(recover.mock.calls[0]).toEqual(['project-research', { command_id: expect.stringMatching(/^command-/), expected_version: '1', session_id: 'lab-original', confirm_process_stopped: true, acknowledge_uncertain_effects: true }]);
  });
  it('uses only the registered original session and recovers directly without manual checklists', async () => {
    const { props, recover } = setup(recoverable({ status: 'paused' }));
    expect(screen.queryByRole('textbox')).not.toBeInTheDocument(); expect(screen.queryByRole('checkbox')).not.toBeInTheDocument();
    expect(screen.getByText(/旧输入不会重发/)).toBeVisible();
    const confirm = screen.getByRole('button', { name: '恢复并继续' }); expect(confirm).toBeEnabled();
    fireEvent.click(confirm);
    await waitFor(() => expect(props.onSaved).toHaveBeenCalled()); expect(recover.mock.calls[0]).toEqual(['project-research', { command_id: expect.stringMatching(/^command-/), expected_version: '1', session_id: 'lab-original', confirm_process_stopped: true, acknowledge_uncertain_effects: true }]);
    fireEvent.click(screen.getByRole('button', { name: '返回' })); expect(props.onClose).toHaveBeenCalled();
  });
  it('blocks recovery when disconnected, cleared, or pointed at a changed session', () => {
    const { rerender, props, recover } = setup();
    rerender(<RecoveryDialog {...props} connected={false}/>); expect(screen.getByRole('button', { name: '恢复并继续' })).toBeDisabled();
    rerender(<RecoveryDialog {...props} project={recoverable({ recovery: null })}/>); expect(screen.getByText('此对话已不需要恢复，请关闭后查看最新状态。')).toBeVisible(); expect(screen.getByRole('button', { name: '恢复并继续' })).toBeDisabled();
    rerender(<RecoveryDialog {...props} project={recoverable({ recovery: { session_id: 'different-session', reason: '不同会话', available: true } })}/>); expect(screen.getByText('待恢复的原生会话已变化，请关闭后重新核对。')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '恢复并继续' })); expect(recover).not.toHaveBeenCalled();
  });
  it('requires explicit conflict review before retrying with the refreshed revision', async () => {
    const { rerender, props, recover } = setup(); recover.mockRejectedValueOnce(new ApiError('version_conflict', '状态已变化', 409)); fireEvent.click(screen.getByRole('button', { name: '恢复并继续' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('状态已变化'); expect(screen.getByRole('button', { name: '恢复并继续' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' })); await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument()); expect(props.onRefresh).toHaveBeenCalled();
    rerender(<RecoveryDialog {...props} project={recoverable({ version: '2' })}/>); fireEvent.click(screen.getByRole('button', { name: '恢复并继续' })); await waitFor(() => expect(props.onSaved).toHaveBeenCalled());
    expect(recover.mock.calls[1][1].expected_version).toBe('2'); expect(recover.mock.calls[1][1].command_id).not.toBe(recover.mock.calls[0][1].command_id);
  });
  it('keeps an uncertain recovery frozen and retries the identical command through refreshed authentication', async () => {
    const { rerender, props, recover } = setup(); recover.mockRejectedValueOnce(new ApiError('network_error', '连接中断')); fireEvent.click(screen.getByRole('button', { name: '恢复并继续' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('尚未确认请求结果'); expect(screen.getByRole('button', { name: '返回' })).toBeDisabled(); expect(screen.getByRole('button', { name: '恢复并继续' })).toBeDisabled();
    const expired = new ApiClient('expired'); const denied = vi.spyOn(expired, 'recoverProject').mockRejectedValue(new ApiError('authentication_required', '密钥失效', 401));
    rerender(<RecoveryDialog {...props} api={expired}/>); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('密钥失效'));
    rerender(<RecoveryDialog {...props} api={expired} connected={false}/>); expect(screen.getByRole('button', { name: '重试原请求' })).toBeDisabled(); expect(screen.getByRole('button', { name: '返回' })).toBeDisabled();
    const fresh = new ApiClient('fresh'); const retried = vi.spyOn(fresh, 'recoverProject').mockResolvedValue(project({ version: '2' }));
    rerender(<RecoveryDialog {...props} api={fresh} project={recoverable({ recovery: null, version: '2' })}/>); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(props.onSaved).toHaveBeenCalled());
    expect(denied.mock.calls[0]).toEqual(recover.mock.calls[0]); expect(retried.mock.calls[0]).toEqual(recover.mock.calls[0]); expect(recover).toHaveBeenCalledTimes(1);
  });
});

import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import SideEffectDialog from './SideEffectDialog';
import AuthorizationRevokeDialog from './AuthorizationRevokeDialog';
import { RunGovernanceFacts, currentRetryCheck } from './ExecutionFacts';
import { authorization, effectCheck, endedRun, governedTask, selection } from './testSupport';

describe('run side-effect recovery', () => {
  it.each(['running', 'superseded'] as const)('cannot declare a %s Run safe for the next retry', state => {
    const api = new ApiClient('key'); const record = vi.spyOn(api, 'recordRunSideEffectCheck'); const old = endedRun();
    render(<SideEffectDialog api={api} task={governedTask({ runs: state === 'running' ? [endedRun({ exit: null })] : [old, endedRun({ id: 'new-run' })] })} runId="run-old" connected onClose={vi.fn()} onSaved={vi.fn()} onFailure={vi.fn()}/>);
    fireEvent.change(screen.getByLabelText('核对结论'), { target: { value: 'safe_to_retry' } }); fireEvent.change(screen.getByLabelText('核对依据'), { target: { value: '记录依据' } }); expect(screen.getByRole('button', { name: '保存核对记录' })).toBeDisabled(); expect(record).not.toHaveBeenCalled();
  });
  it('records unresolved effects without claiming delivery or creating another Run', async () => {
    const api = new ApiClient('key'); const current = governedTask({ runs: [endedRun()] }); const check = effectCheck({ conclusion: 'needs_reconciliation' });
    const record = vi.spyOn(api, 'recordRunSideEffectCheck').mockResolvedValue({ command_id: 'c', committed_version: '13', check, task: current }); const dispatch = vi.spyOn(api, 'dispatchByRule');
    render(<SideEffectDialog api={api} task={current} runId="run-old" connected onClose={vi.fn()} onSaved={vi.fn()} onFailure={vi.fn()}/>);
    fireEvent.change(screen.getByLabelText('核对结论'), { target: { value: 'needs_reconciliation' } }); fireEvent.change(screen.getByLabelText('核对依据'), { target: { value: '仍有外部请求需要确认' } }); fireEvent.click(screen.getByRole('button', { name: '保存核对记录' }));
    await waitFor(() => expect(record).toHaveBeenCalledOnce()); expect(record.mock.calls[0][2]).toMatchObject({ conclusion: 'needs_reconciliation', observed_terminal_state: 'failed' }); expect(record.mock.calls[0][2]).not.toHaveProperty('checker'); expect(dispatch).not.toHaveBeenCalled();
  });
  it('retries the original check command and requires new state review after conflict', async () => {
    const api = new ApiClient('key'); const current = governedTask({ runs: [endedRun()] }); const record = vi.spyOn(api, 'recordRunSideEffectCheck').mockRejectedValueOnce(new ApiError('network_error', '结果未知')).mockRejectedValueOnce(new ApiError('version_conflict', '运行记录变化', 409)).mockResolvedValue({ command_id: 'c', committed_version: '19', check: effectCheck(), task: current });
    vi.spyOn(api, 'task').mockResolvedValue(governedTask({ version: '18', runs: [endedRun({ exit: null })] }));
    render(<SideEffectDialog api={api} task={current} runId="run-old" connected onClose={vi.fn()} onSaved={vi.fn()} onFailure={vi.fn()}/>);
    fireEvent.change(screen.getByLabelText('核对结论'), { target: { value: 'safe_to_retry' } }); fireEvent.change(screen.getByLabelText('核对依据'), { target: { value: '检查过的内容' } }); fireEvent.click(screen.getByRole('button', { name: '保存核对记录' })); await screen.findByRole('alert'); expect(screen.getByLabelText('核对依据')).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await screen.findByText('运行记录变化'); expect(record.mock.calls[1]).toEqual(record.mock.calls[0]); fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' })); await screen.findByText('当前运行记录 · 任务版本 18');
    fireEvent.click(screen.getByRole('button', { name: '保留当前编辑' })); expect(screen.getByLabelText('核对依据')).toHaveValue('检查过的内容'); expect(screen.getByRole('button', { name: '保存核对记录' })).toBeDisabled(); expect(record).toHaveBeenCalledTimes(2);
  });
  it('shows frozen retry reason, input uncertainty and actor without turning it into success', () => {
    const check = effectCheck({ observed_state: { ...effectCheck().observed_state, unconfirmed_inputs: [{ message_id: 4, attempt: 2, state: 'indeterminate' }] } });
    const run = endedRun({ id: 'retry-run', reason: { kind: 'retry', after: 'run-old', reason: '原运行已退出，补充证据' }, dispatch_selection: selection(), side_effect_checks: [check] });
    render(<RunGovernanceFacts task={governedTask({ runs: [endedRun(), run] })} run={run}/>); expect(screen.getByText(/接续第 1 次运行/)).toBeVisible(); expect(screen.getByText('原运行已退出，补充证据')).toBeVisible();
    fireEvent.click(screen.getByText('本次冻结的分工与配置')); expect(screen.getByText(/实例 v7/)).toBeVisible(); fireEvent.click(screen.getByText('副作用核对记录（1）')); expect(screen.getByText('核对者：用户')).toBeVisible(); fireEvent.click(screen.getByText('核对时仍未确认的输入（1）')); expect(screen.getByText('输入 4 · 尝试 2 · indeterminate')).toBeVisible();
  });
  it('matches all observable Run state and uses only the newest check', () => {
    expect(currentRetryCheck(undefined)).toBeNull(); expect(currentRetryCheck(endedRun({ side_effect_checks: [effectCheck()] }))?.check_id).toBe('checked-old');
    for (const override of [{ started: false }, { delivered: false }, { dispatched_revision: 2 }, { adopted_revisions: [] }, { withdrawal: { command_id: 'w', reason: '撤回' } }]) expect(currentRetryCheck(endedRun({ side_effect_checks: [effectCheck()], ...override }))).toBeNull();
    expect(currentRetryCheck(endedRun({ side_effect_checks: [effectCheck(), effectCheck({ check_id: 'new', conclusion: 'needs_reconciliation' })] }))).toBeNull();
  });
});

describe('frozen authorization withdrawal', () => {
  it('preserves the exact revocation on an uncertain result', async () => {
    const api = new ApiClient('key'); const current = governedTask({ governed_authorizations: [authorization()] }); const revoke = vi.spyOn(api, 'revokeGovernedAuthorization').mockRejectedValueOnce(new ApiError('network_error', '撤回结果未知')).mockResolvedValue({ command_id: 'r', committed_version: '13', task: current });
    render(<AuthorizationRevokeDialog api={api} task={current} connected onClose={vi.fn()} onSaved={vi.fn()} onFailure={vi.fn()}/>); fireEvent.change(screen.getByLabelText('撤回原因'), { target: { value: '新配置需要确认' } }); fireEvent.click(screen.getByRole('button', { name: '确认撤回' })); await screen.findByRole('alert'); expect(screen.getByLabelText('待撤回授权')).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(revoke).toHaveBeenCalledTimes(2)); expect(revoke.mock.calls[1]).toEqual(revoke.mock.calls[0]);
  });
  it('does not revoke an authorization already consumed after a CAS conflict', async () => {
    const api = new ApiClient('key'); const current = governedTask({ governed_authorizations: [authorization()] }); const revoke = vi.spyOn(api, 'revokeGovernedAuthorization').mockRejectedValueOnce(new ApiError('version_conflict', '已发生派发', 409));
    vi.spyOn(api, 'task').mockResolvedValue(governedTask({ version: '16', governed_authorizations: [authorization({ consumed_by: 'new-run' })] }));
    render(<AuthorizationRevokeDialog api={api} task={current} connected onClose={vi.fn()} onSaved={vi.fn()} onFailure={vi.fn()}/>); fireEvent.change(screen.getByLabelText('撤回原因'), { target: { value: '改派' } }); fireEvent.click(screen.getByRole('button', { name: '确认撤回' })); await screen.findByRole('alert');
    fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' })); await screen.findByText(/已派发，不可撤回/); fireEvent.click(screen.getByRole('button', { name: '保留当前编辑' })); expect(screen.getByRole('button', { name: '确认撤回' })).toBeDisabled(); expect(revoke).toHaveBeenCalledOnce();
  });
});

import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi, type MockInstance } from 'vitest';
import { ApiClient, ApiError, type TaskDetail } from '../api';
import { instances } from '../test/chatFixtures';
import { LabLifecycleScope } from '../LabLifecycle';
import GovernedDispatchDialog from './GovernedDispatchDialog';
import { authorization, effectCheck, endedRun, governedTask, policyState, preview, selection } from './testSupport';
import { selectAgent } from '../test/agentSelect';

function setup(current: TaskDetail = governedTask(), beforeRender?: (spies: {
  readPreview: MockInstance<ApiClient['dispatchRulePreview']>;
  readTask: MockInstance<ApiClient['task']>;
}) => void) {
  const api = new ApiClient('key'); vi.spyOn(api, 'forProject').mockReturnValue(api); vi.spyOn(api, 'instances').mockResolvedValue({ items: instances });
  const readPreview = vi.spyOn(api, 'dispatchRulePreview').mockResolvedValue(preview());
  const dispatch = vi.spyOn(api, 'dispatchByRule').mockResolvedValue({ command_id: 'c', committed_version: '13', run_id: 'new-run', task: governedTask({ version: '13' }) });
  const legacy = vi.spyOn(api, 'dispatchTask'); const changePolicy = vi.spyOn(api, 'setTaskExecutionPolicy');
  const readTask = vi.spyOn(api, 'task').mockResolvedValue(current); const readChecks = vi.spyOn(api, 'runSideEffectChecks').mockResolvedValue({ items: [effectCheck()] });
  beforeRender?.({ readPreview, readTask });
  const saved = vi.fn(); const governanceSaved = vi.fn(); const close = vi.fn();
  render(<GovernedDispatchDialog api={api} projectId="research" task={current} connected onClose={close} onSaved={saved} onGovernanceSaved={governanceSaved} onFailure={vi.fn()}/>);
  return { api, readPreview, dispatch, legacy, changePolicy, readTask, readChecks, saved, governanceSaved, close };
}
async function awaitPreview() { await screen.findByRole('region', { name: '本次派发预览' }); }
function reason(label: '派发说明' | '重试原因' = '派发说明') { fireEvent.change(screen.getByLabelText(label), { target: { value: '按已核对的要求继续' } }); }

describe('governed task dispatch', () => {
  it('shows server-selected candidates and the complete selection before explicit fine-mode approval', async () => {
    let resolvePreview!: (value: ReturnType<typeof preview>) => void;
    const { readPreview, dispatch, legacy } = setup(governedTask(), ({ readPreview }) => { readPreview.mockImplementationOnce(() => new Promise(done => { resolvePreview = done; })); });
    expect(readPreview).toHaveBeenCalledOnce(); expect(screen.getByRole('button', { name: '批准本次选择并派发' })).toBeDisabled();
    await act(async () => resolvePreview(preview()));
    await awaitPreview(); expect(screen.getByText('获准的第一位可用备选')).toBeVisible(); expect(screen.getByText(/实例 v7/)).toBeVisible(); expect(screen.getByText(/chosen-model/)).toBeVisible(); expect(screen.getByText('内置工具：Read、Edit')).toBeVisible(); expect(screen.getByText('3 轮')).toBeVisible(); expect(screen.getByText('30 轮')).toBeVisible();
    expect(dispatch).not.toHaveBeenCalled(); reason(); fireEvent.click(screen.getByRole('button', { name: '批准本次选择并派发' })); await waitFor(() => expect(dispatch).toHaveBeenCalledOnce());
    expect(readPreview).toHaveBeenCalledWith('task-one', { revision: 1 }); expect(dispatch.mock.calls[0]).toEqual(['task-one', { command_id: expect.any(String), expected_version: '12', revision: 1, reason: '按已核对的要求继续', expected_selection: selection() }]); expect(legacy).not.toHaveBeenCalled();
  });
  it('makes a one-off user choice without rewriting the task rule or automatic candidate set', async () => {
    const { readPreview, dispatch, changePolicy } = setup(); const chosen = selection({ rule_ref: null, skipped_candidates: [], instance: { instance_id: 'codex-one', version: '9', label: '分析实例', runtime: 'codex' }, mode: 'automatic' });
    await awaitPreview();
    readPreview.mockResolvedValue(preview({ selection: chosen, candidates: [{ instance_id: 'codex-one', status: 'selected', reason: '用户本次指定' }] }));
    fireEvent.click(screen.getByLabelText('本次指定助手')); fireEvent.click(screen.getByRole('combobox', { name: '本次协作助手' })); await screen.findByRole('option', { name: /分析实例/ }); selectAgent('本次协作助手', 'codex-one');
    await screen.findByText('用户本次指定'); reason(); fireEvent.click(screen.getByRole('button', { name: '批准本次选择并派发' })); await waitFor(() => expect(dispatch).toHaveBeenCalled());
    expect(readPreview).toHaveBeenLastCalledWith('task-one', { revision: 1, instance_id: 'codex-one' }); expect(dispatch.mock.calls[0][1].expected_selection).toEqual(chosen); expect(changePolicy).not.toHaveBeenCalled();
  });
  it('clears a displayed preview after changing the dispatch route instead of silently reusing it', async () => {
    const { dispatch, readPreview } = setup(); await awaitPreview(); reason(); fireEvent.click(screen.getByLabelText('本次指定助手'));
    expect(screen.queryByRole('region', { name: '本次派发预览' })).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '批准本次选择并派发' })).toBeDisabled(); expect(dispatch).not.toHaveBeenCalled(); expect(readPreview).toHaveBeenCalledOnce();
  });
  it.each(['common_blocked', 'needs_check', 'no_candidate'] as const)('does not pick another agent when server selection is %s', async status => {
    const { readPreview, dispatch } = setup(governedTask(), ({ readPreview }) => { readPreview.mockResolvedValue(preview({ status, selection: null, blockers: [{ code: 'blocked', message: status === 'needs_check' ? '首选检查失败，可用性未知' : '当前共同条件阻断派发' }], candidates: [{ instance_id: 'codex-one', status: 'needs_check', reason: '不能据此选择备选' }] })); });
    await awaitPreview(); reason(); expect(screen.getByRole('button', { name: '批准本次选择并派发' })).toBeDisabled(); expect(screen.getByText('不能据此选择备选')).toBeVisible(); expect(readPreview).toHaveBeenCalledOnce(); expect(dispatch).not.toHaveBeenCalled();
  });
  it('keeps a failed preview recoverable without submitting a partial choice', async () => {
    const { readPreview, dispatch } = setup(governedTask(), ({ readPreview }) => { readPreview.mockRejectedValueOnce(new ApiError('network_error', '预览读取失败')); });
    await screen.findByRole('alert');
    expect(screen.getByRole('button', { name: '批准本次选择并派发' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试核对' })); await awaitPreview(); expect(dispatch).not.toHaveBeenCalled(); expect(readPreview).toHaveBeenCalledTimes(2);
  });
  it('retries an uncertain dispatch with the identical command and frozen selection', async () => {
    const { readPreview, dispatch, close } = setup(); dispatch.mockRejectedValueOnce(new ApiError('network_error', '结果未知')); await awaitPreview(); reason(); fireEvent.click(screen.getByRole('button', { name: '批准本次选择并派发' })); await screen.findByRole('alert');
    expect(screen.getByLabelText('本次指定助手')).toBeDisabled(); expect(screen.getByLabelText('派发说明')).toBeDisabled(); expect(screen.getByRole('button', { name: '重新核对' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '执行设置' })).toBeDisabled();
    fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' }); expect(close).not.toHaveBeenCalled(); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(dispatch).toHaveBeenCalledTimes(2)); expect(dispatch.mock.calls[1]).toEqual(dispatch.mock.calls[0]); expect(readPreview).toHaveBeenCalledOnce();
  });
  it('loads and compares current task state after conflict then requires a fresh preview and confirmation', async () => {
    const { readPreview, readTask, dispatch } = setup(); dispatch.mockRejectedValueOnce(new ApiError('version_conflict', '任务已经变化', 409)); await awaitPreview(); reason(); fireEvent.click(screen.getByRole('button', { name: '批准本次选择并派发' })); await screen.findByRole('alert');
    expect(screen.getByRole('button', { name: '执行设置' })).toBeDisabled();
    readTask.mockResolvedValue(governedTask({ version: '19' })); fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' })); await screen.findByText('当前任务 · r1 · 版本 19'); expect(screen.getByRole('button', { name: '批准本次选择并派发' })).toBeDisabled();
    const fresh = selection({ instance: { ...selection().instance, version: '11' } });
    let resolveFresh!: (value: ReturnType<typeof preview>) => void; readPreview.mockImplementationOnce(() => new Promise(done => { resolveFresh = done; }));
    fireEvent.click(screen.getByRole('button', { name: '保留当前编辑' })); expect(screen.getByLabelText('派发说明')).toHaveValue('按已核对的要求继续'); expect(screen.getByRole('button', { name: '批准本次选择并派发' })).toBeDisabled();
    await act(async () => resolveFresh(preview({ expected_version: '19', selection: fresh }))); await screen.findByText(/实例 v11/);
    fireEvent.click(screen.getByRole('button', { name: '批准本次选择并派发' })); await waitFor(() => expect(dispatch).toHaveBeenCalledTimes(2)); expect(dispatch.mock.calls[1][1]).toMatchObject({ expected_version: '19', expected_selection: fresh }); expect(dispatch.mock.calls[1][1].command_id).not.toEqual(dispatch.mock.calls[0][1].command_id);
  });
  it('does not approve a preview for newer task or policy facts without first reviewing the current record', async () => {
    const { dispatch } = setup(governedTask(), ({ readPreview, readTask }) => { readPreview.mockResolvedValue(preview({ expected_version: '18' })); readTask.mockResolvedValue(governedTask({ version: '18' })); });
    await awaitPreview(); reason(); expect(screen.getByText(/任务或策略版本已变化/)).toBeVisible(); expect(screen.getByRole('button', { name: '批准本次选择并派发' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '执行设置' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' })); await screen.findByText('当前任务 · r1 · 版本 18'); fireEvent.click(screen.getByRole('button', { name: '保留当前编辑' }));
    await awaitPreview(); await waitFor(() => expect(screen.getByRole('button', { name: '批准本次选择并派发' })).toBeEnabled()); fireEvent.click(screen.getByRole('button', { name: '批准本次选择并派发' })); await waitFor(() => expect(dispatch).toHaveBeenCalled()); expect(dispatch.mock.calls[0][1].expected_version).toBe('18');
  });
  it('records an ended Run check first, then binds a manually approved retry even when automatic allowance is zero', async () => {
    const old = endedRun(); const { api, dispatch, readPreview, governanceSaved, saved } = setup(governedTask({ runs: [old], run_count: 1, execution_policy: policyState({ used_retries: 2 }) }));
    const nextTask = governedTask({ version: '13', runs: [{ ...old, side_effect_checks: [effectCheck()] }], run_count: 1, execution_policy: policyState({ used_retries: 2 }) });
    const record = vi.spyOn(api, 'recordRunSideEffectCheck').mockResolvedValue({ command_id: 'check', committed_version: '13', check: effectCheck(), task: nextTask });
    await awaitPreview();
    fireEvent.click(screen.getByRole('button', { name: '核对上次运行影响' })); const dialog = screen.getByRole('dialog', { name: '核对上次运行影响' });
    readPreview.mockResolvedValue(preview({ expected_version: '13' }));
    fireEvent.change(within(dialog).getByLabelText('核对结论'), { target: { value: 'safe_to_retry' } }); fireEvent.change(within(dialog).getByLabelText('核对依据'), { target: { value: ' 已检查全部文件\n外部操作已处理 ' } }); fireEvent.click(within(dialog).getByRole('button', { name: '保存核对记录' }));
    await waitFor(() => expect(governanceSaved).toHaveBeenCalledWith(expect.anything(), 'side_effect_check')); expect(saved).not.toHaveBeenCalled(); expect(record.mock.calls[0]).toEqual(['task-one', 'run-old', { command_id: expect.any(String), expected_version: '12', check_id: expect.any(String), observed_terminal_state: 'failed', conclusion: 'safe_to_retry', evidence: ['已检查全部文件', '外部操作已处理'] }]);
    await awaitPreview(); reason('重试原因'); expect(screen.getByRole('button', { name: '批准本次选择并派发' })).toBeEnabled(); fireEvent.click(screen.getByRole('button', { name: '批准本次选择并派发' })); await waitFor(() => expect(dispatch).toHaveBeenCalled()); expect(dispatch.mock.calls[0][1]).toMatchObject({ expected_version: '13', side_effect_check_id: 'checked-old' });
  });
  it.each(['live', 'different_run', 'changed_state', 'needs_reconciliation'] as const)('does not reuse a previous safe check when %s', async variant => {
    const old = endedRun({ side_effect_checks: [effectCheck(variant === 'different_run' ? { run_id: 'some-other-run' } : variant === 'needs_reconciliation' ? { conclusion: 'needs_reconciliation' } : {})], ...(variant === 'live' ? { exit: null } : variant === 'changed_state' ? { adopted_revisions: [1, 2] } : {}) });
    const { dispatch } = setup(governedTask({ runs: [old], run_count: 1 })); await awaitPreview(); reason('重试原因'); expect(screen.getByRole('button', { name: '批准本次选择并派发' })).toBeDisabled(); expect(dispatch).not.toHaveBeenCalled();
  });
  it('withdraws only the exact unconsumed authorization and then returns to a new preview', async () => {
    const { api, readPreview, dispatch, governanceSaved } = setup(governedTask({ governed_authorizations: [authorization()] })); const next = governedTask({ version: '13', governed_authorizations: [authorization({ revoked: { command_id: 'r', reason: '重新选择' } })] });
    const revoke = vi.spyOn(api, 'revokeGovernedAuthorization').mockResolvedValue({ command_id: 'r', committed_version: '13', task: next });
    expect(screen.getByRole('button', { name: '执行设置' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '重新核对' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '撤回未派发授权' })); const dialog = screen.getByRole('dialog', { name: '撤回未派发授权' });
    let resolveFresh!: (value: ReturnType<typeof preview>) => void; readPreview.mockImplementationOnce(() => new Promise(done => { resolveFresh = done; }));
    fireEvent.change(within(dialog).getByLabelText('撤回原因'), { target: { value: '当前实例配置已更新' } }); fireEvent.click(within(dialog).getByRole('button', { name: '确认撤回' }));
    await waitFor(() => expect(governanceSaved).toHaveBeenCalledWith(expect.anything(), 'authorization_revoke')); expect(revoke.mock.calls[0]).toEqual(['task-one', 'grant-stale', { command_id: expect.any(String), expected_version: '12', reason: '当前实例配置已更新' }]);
    expect(screen.getByRole('button', { name: '批准本次选择并派发' })).toBeDisabled();
    await act(async () => resolveFresh(preview({ expected_version: '13' }))); await awaitPreview();
    expect(screen.getByRole('button', { name: '重新核对' })).toBeEnabled(); expect(dispatch).not.toHaveBeenCalled();
    expect(screen.getByRole('button', { name: '执行设置' })).toBeEnabled();
  });
  it('preserves the exact governed command after an unknown result and a launch-key renewal', async () => {
    const first = new ApiClient('expired'); const next = new ApiClient('renewed'); for (const api of [first, next]) { vi.spyOn(api, 'forProject').mockReturnValue(api); vi.spyOn(api, 'instances').mockResolvedValue({ items: instances }); }
    vi.spyOn(first, 'dispatchRulePreview').mockResolvedValue(preview()); const before = vi.spyOn(first, 'dispatchByRule').mockRejectedValueOnce(new ApiError('network_error', '未知')).mockRejectedValueOnce(new ApiError('authentication_required', '密钥失效', 401)); const after = vi.spyOn(next, 'dispatchByRule').mockResolvedValue({ command_id: 'c', committed_version: '13', run_id: 'new', task: governedTask() });
    const saved = vi.fn(); const reconnect = vi.fn(); const content = (api: ApiClient, connected: boolean) => <LabLifecycleScope api={api} onReconnect={reconnect}><GovernedDispatchDialog api={api} projectId="research" task={governedTask()} connected={connected} onClose={vi.fn()} onSaved={saved} onGovernanceSaved={vi.fn()} onFailure={vi.fn()}/></LabLifecycleScope>;
    const view = render(content(first, true)); await awaitPreview(); reason(); fireEvent.click(screen.getByRole('button', { name: '批准本次选择并派发' })); await screen.findByRole('alert'); view.rerender(content(first, false)); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await screen.findByLabelText('启动密钥'); fireEvent.change(screen.getByLabelText('启动密钥'), { target: { value: 'renewed' } }); fireEvent.click(screen.getByRole('button', { name: '更新连接密钥' })); expect(reconnect).toHaveBeenCalledWith('renewed');
    view.rerender(content(next, true)); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(saved).toHaveBeenCalledOnce()); expect(after.mock.calls[0]).toEqual(before.mock.calls[0]);
  });
});

import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError, type TaskDetail } from '../api';
import TaskExecution from '../TaskExecution';
import { instances } from '../test/chatFixtures';
import { selectAgent } from '../test/agentSelect';
import { governedTask, policyState, preview, rule, selection } from './testSupport';

function setup(current: TaskDetail = governedTask()) {
  const api = new ApiClient('key'); vi.spyOn(api, 'forProject').mockReturnValue(api);
  vi.spyOn(api, 'instances').mockResolvedValue({ items: instances });
  vi.spyOn(api, 'dispatchRules').mockResolvedValue({ items: [rule()] });
  const readPolicy = vi.spyOn(api, 'taskExecutionPolicy').mockResolvedValue(current.execution_policy!);
  const readPreview = vi.spyOn(api, 'dispatchRulePreview').mockResolvedValue(preview({ expected_version: current.version, policy: current.execution_policy?.policy }));
  const nextPolicy = policyState({ policy: { ...current.execution_policy!.policy!, version: '4', per_run_max_turns: 5 } });
  const next = governedTask({ version: '13', execution_policy: nextPolicy });
  const response = { command_id: 'policy-change', committed_version: next.version, policy: nextPolicy.policy!, task: next };
  const savePolicy = vi.spyOn(api, 'setTaskExecutionPolicy').mockResolvedValue(response);
  const dispatch = vi.spyOn(api, 'dispatchByRule').mockResolvedValue({ command_id: 'dispatch', committed_version: '14', run_id: 'new-run', task: governedTask({ version: '14' }) });
  const saved = vi.fn(); const governanceSaved = vi.fn();
  const content = (connected: boolean) => <TaskExecution api={api} projectId="research" task={current} connected={connected} onSaved={saved} onGovernanceSaved={governanceSaved} onFailure={vi.fn()}/>;
  const view = render(content(true)); fireEvent.click(screen.getByRole('button', { name: '派发当前修订' }));
  return { api, readPolicy, readPreview, savePolicy, dispatch, saved, governanceSaved, response, next, view, content };
}
function dispatchDialog() { return screen.getByRole('dialog', { name: '预览并派发当前修订' }); }
async function awaitPreview() { await screen.findByRole('region', { name: '本次派发预览' }); }
async function chooseAssistant() {
  fireEvent.click(screen.getByLabelText('本次指定助手'));
  await waitFor(() => { selectAgent('本次协作助手', 'codex-one'); });
  fireEvent.change(screen.getByLabelText('派发说明'), { target: { value: '保留这次分工与核对说明' } });
}
async function openSettings() {
  const opener = within(dispatchDialog()).getByRole('button', { name: '执行设置' });
  await waitFor(() => expect(opener).toBeEnabled());
  opener.focus(); fireEvent.click(opener);
  const dialog = screen.getByRole('dialog', { name: '执行设置' });
  await waitFor(() => expect(within(dialog).getByLabelText('任务工具来源')).toBeEnabled());
  expect(screen.getAllByRole('dialog')).toHaveLength(1);
  return { dialog, opener };
}
function advanced(dialog: HTMLElement) { fireEvent.click(within(dialog).getByText('高级执行设置', { selector: 'strong' })); }

describe('execution settings within task dispatch', () => {
  it('cancels back to the same assistant, reason, preview and opener without closing the dispatch flow', async () => {
    const { savePolicy, dispatch, readPreview: previewRequest } = setup(); await chooseAssistant(); await awaitPreview();
    const callsBeforeSettings = previewRequest.mock.calls.length;
    const { dialog, opener } = await openSettings(); advanced(dialog);
    const retries = within(dialog).getByLabelText(/自动重试上限/); retries.focus(); fireEvent.change(retries, { target: { value: '2' } });
    fireEvent.keyDown(retries, { key: 'Escape' }); await waitFor(() => expect(opener).toHaveFocus());
    expect(screen.getAllByRole('dialog')).toHaveLength(1); expect(screen.getByLabelText('本次指定助手')).toBeChecked();
    expect(screen.getByRole('combobox', { name: '本次协作助手' })).toHaveTextContent('分析实例');
    expect(screen.getByLabelText('派发说明')).toHaveValue('保留这次分工与核对说明');
    expect(screen.getByRole('region', { name: '本次派发预览' })).toBeVisible();
    expect(screen.getByRole('button', { name: '批准本次选择并派发' })).toBeEnabled();
    expect(previewRequest).toHaveBeenCalledTimes(callsBeforeSettings); expect(savePolicy).not.toHaveBeenCalled(); expect(dispatch).not.toHaveBeenCalled();
  });

  it('updates the owning task action while retaining the draft and requiring a fresh preview and explicit dispatch', async () => {
    const { savePolicy, dispatch, governanceSaved, saved, response, readPreview: previewRequest } = setup(); await chooseAssistant(); await awaitPreview();
    const callsBeforeSave = previewRequest.mock.calls.length;
    const { dialog, opener } = await openSettings(); advanced(dialog);
    fireEvent.change(within(dialog).getByLabelText(/每次运行的输入轮次上限/), { target: { value: '5' } });
    const fresh = selection({ policy_version: '4', rule_ref: null, per_run_max_turns: 5, instance: { ...selection().instance, instance_id: 'codex-one' } });
    let resolveFresh!: (value: ReturnType<typeof preview>) => void;
    previewRequest.mockImplementationOnce(() => new Promise(done => { resolveFresh = done; }));
    fireEvent.click(within(dialog).getByRole('button', { name: '保存执行设置' }));
    await waitFor(() => expect(governanceSaved).toHaveBeenCalledWith(response, 'policy'));
    expect(savePolicy.mock.calls[0][1]).toMatchObject({ expected_version: '12', expected_policy_version: '3', policy: { per_run_max_turns: 5 } });
    expect(screen.getByLabelText('派发说明')).toHaveValue('保留这次分工与核对说明');
    expect(screen.getByRole('combobox', { name: '本次协作助手' })).toHaveTextContent('分析实例');
    expect(screen.queryByRole('region', { name: '本次派发预览' })).not.toBeInTheDocument();
    expect(screen.getByRole('status')).toHaveTextContent('正在核对…');
    expect(screen.getByRole('button', { name: '批准本次选择并派发' })).toBeDisabled();
    expect(dispatch).not.toHaveBeenCalled(); expect(saved).not.toHaveBeenCalled(); expect(previewRequest).toHaveBeenCalledTimes(callsBeforeSave + 1);
    expect(previewRequest).toHaveBeenLastCalledWith('task-one', { revision: 1, instance_id: 'codex-one' });
    await act(async () => resolveFresh(preview({ expected_version: '13', policy: response.policy, selection: fresh })));
    await awaitPreview(); await waitFor(() => expect(opener).toHaveFocus());
    fireEvent.click(screen.getByRole('button', { name: '批准本次选择并派发' }));
    await waitFor(() => expect(saved).toHaveBeenCalledWith(expect.anything(), 'dispatch'));
    expect(dispatch.mock.calls[0][1]).toMatchObject({ expected_version: '13', expected_selection: fresh, reason: '保留这次分工与核对说明' });
  });

  it('removes a rule binding without choosing a new assistant or losing a previous explicit choice', async () => {
    const { savePolicy, response, readPreview: previewRequest } = setup(); await chooseAssistant(); fireEvent.click(screen.getByLabelText('按任务规则')); await awaitPreview();
    const { dialog } = await openSettings(); advanced(dialog); fireEvent.change(within(dialog).getByLabelText('任务派工规则'), { target: { value: '' } });
    const policy = { ...response.policy, rule_ref: null };
    savePolicy.mockResolvedValue({ ...response, policy, task: { ...response.task, execution_policy: policyState({ policy }) } });
    let resolveFresh!: (value: ReturnType<typeof preview>) => void; previewRequest.mockImplementationOnce(() => new Promise(done => { resolveFresh = done; }));
    fireEvent.click(within(dialog).getByRole('button', { name: '保存执行设置' })); await screen.findByRole('dialog', { name: '预览并派发当前修订' });
    expect(screen.getByLabelText('本次指定助手')).toBeChecked(); expect(screen.getByLabelText('按任务规则')).toBeDisabled();
    expect(screen.getByRole('combobox', { name: '本次协作助手' })).toHaveTextContent('分析实例');
    expect(screen.getByLabelText('派发说明')).toHaveValue('保留这次分工与核对说明');
    expect(screen.queryByRole('region', { name: '本次派发预览' })).not.toBeInTheDocument();
    expect(savePolicy.mock.calls[0][1].policy.rule_ref).toBeNull();
    await act(async () => resolveFresh(preview({ expected_version: '13', policy })));
  });

  it('requires an explicit assistant when the rule is removed before any manual selection', async () => {
    const { savePolicy, response, dispatch } = setup(); const { dialog } = await openSettings(); advanced(dialog);
    fireEvent.change(within(dialog).getByLabelText('任务派工规则'), { target: { value: '' } });
    const policy = { ...response.policy, rule_ref: null };
    savePolicy.mockResolvedValue({ ...response, policy, task: { ...response.task, execution_policy: policyState({ policy }) } });
    fireEvent.click(within(dialog).getByRole('button', { name: '保存执行设置' })); await screen.findByRole('dialog', { name: '预览并派发当前修订' });
    expect(screen.getByRole('combobox', { name: '本次协作助手' })).toHaveAttribute('data-value', '');
    expect(screen.getByRole('button', { name: '重新核对' })).toBeDisabled(); expect(dispatch).not.toHaveBeenCalled();
  });

  it('does not let a failed dispatch bypass state reconciliation through the settings entry', async () => {
    const { dispatch, savePolicy } = setup(); dispatch.mockRejectedValueOnce(new ApiError('conflict', '当前任务不可派发', 409));
    await chooseAssistant(); await awaitPreview(); fireEvent.click(screen.getByRole('button', { name: '批准本次选择并派发' })); await screen.findByRole('alert');
    expect(within(dispatchDialog()).getByRole('button', { name: '执行设置' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '载入最新状态并重新核对' })).toBeEnabled(); expect(savePolicy).not.toHaveBeenCalled();
  });

  it.each(['rule', 'explicit'] as const)('uses a newly bound rule only when the user selected %s dispatch', async choice => {
    const current = governedTask(choice === 'explicit' ? { execution_policy: policyState({ policy: { ...policyState().policy!, rule_ref: null } }) } : {});
    const { api, response, savePolicy, readPreview: previewRequest } = setup(current);
    if (choice === 'explicit') { await chooseAssistant(); await awaitPreview(); } else { await awaitPreview(); }
    const changedRule = rule({ version: '5' }); vi.mocked(api.dispatchRules).mockResolvedValue({ items: [changedRule] });
    const { dialog } = await openSettings(); advanced(dialog);
    const ruleRef = { rule_id: 'analysis-rule', version: '5' };
    fireEvent.change(within(dialog).getByLabelText('任务派工规则'), { target: { value: JSON.stringify(ruleRef) } });
    const policy = { ...response.policy, rule_ref: ruleRef };
    savePolicy.mockResolvedValue({ ...response, policy, task: { ...response.task, execution_policy: policyState({ policy }) } });
    const callsBeforeSave = previewRequest.mock.calls.length;
    fireEvent.click(within(dialog).getByRole('button', { name: '保存执行设置' })); await screen.findByRole('dialog', { name: '预览并派发当前修订' });
    expect(screen.getByLabelText(choice === 'rule' ? '按任务规则' : '本次指定助手')).toBeChecked();
    await waitFor(() => expect(previewRequest).toHaveBeenCalledTimes(callsBeforeSave + 1));
    await awaitPreview(); expect(previewRequest).toHaveBeenLastCalledWith('task-one', { revision: 1, ...(choice === 'explicit' ? { instance_id: 'codex-one' } : {}) });
  });

  it('returns from rule editing to the unsaved policy, keeping only one dialog visible and preserving the pinned preview on policy cancellation', async () => {
    const { api, savePolicy } = setup(); await awaitPreview(); const { dialog, opener } = await openSettings(); advanced(dialog);
    fireEvent.change(within(dialog).getByLabelText(/自动重试上限/), { target: { value: '2' } });
    const edit = within(dialog).getByRole('button', { name: '编辑规则' }); edit.focus(); fireEvent.click(edit);
    expect(screen.getAllByRole('dialog')).toHaveLength(1);
    const ruleDialog = screen.getByRole('dialog', { name: '编辑派工规则' }); fireEvent.keyDown(ruleDialog, { key: 'Escape' });
    await waitFor(() => expect(edit).toHaveFocus()); expect(screen.getAllByRole('dialog')).toHaveLength(1);
    expect(screen.getByLabelText(/自动重试上限/)).toHaveValue(2);
    const saveRule = vi.spyOn(api, 'saveDispatchRule').mockResolvedValue(rule({ version: '5' }));
    fireEvent.click(edit); fireEvent.click(screen.getByRole('button', { name: '保存并选用' }));
    await waitFor(() => expect(saveRule).toHaveBeenCalledOnce()); await waitFor(() => expect(edit).toHaveFocus());
    expect(screen.getByLabelText('任务派工规则')).toHaveValue(JSON.stringify({ rule_id: 'analysis-rule', version: '5' }));
    expect(screen.getByLabelText(/自动重试上限/)).toHaveValue(2); expect(savePolicy).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: '返回' })); await waitFor(() => expect(opener).toHaveFocus());
    expect(screen.getByRole('region', { name: '本次派发预览' })).toBeVisible(); expect(screen.getByText(/使用已保存的规则 v4/)).toBeVisible();
  });

  it('keeps an unknown policy save inside settings and retries the exact request before invalidating dispatch preview', async () => {
    const { savePolicy, governanceSaved, dispatch, readPreview: previewRequest, response } = setup(); await awaitPreview();
    savePolicy.mockRejectedValueOnce(new ApiError('network_error', '设置保存结果未知'));
    const { dialog, opener } = await openSettings(); fireEvent.click(within(dialog).getByRole('button', { name: '保存执行设置' })); await screen.findByRole('alert');
    expect(screen.getByRole('button', { name: '返回' })).toBeDisabled(); fireEvent.keyDown(dialog, { key: 'Escape' });
    expect(screen.getAllByRole('dialog')).toHaveLength(1); expect(dialog).toBeVisible(); expect(dispatch).not.toHaveBeenCalled();
    let resolveFresh!: (value: ReturnType<typeof preview>) => void; previewRequest.mockImplementationOnce(() => new Promise(done => { resolveFresh = done; }));
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(governanceSaved).toHaveBeenCalledOnce());
    expect(savePolicy.mock.calls[1]).toEqual(savePolicy.mock.calls[0]);
    expect(screen.queryByRole('region', { name: '本次派发预览' })).not.toBeInTheDocument();
    await act(async () => resolveFresh(preview({ expected_version: '13', policy: response.policy })));
    await awaitPreview(); await waitFor(() => expect(opener).toHaveFocus());
  });

  it('blocks settings during a preview and while disconnected without discarding the dispatch draft', async () => {
    const { readPreview: previewRequest, view, content } = setup(); await chooseAssistant(); await awaitPreview();
    let resolve!: (value: ReturnType<typeof preview>) => void; previewRequest.mockImplementationOnce(() => new Promise(done => { resolve = done; }));
    fireEvent.click(screen.getByRole('button', { name: '重新核对' })); expect(within(dispatchDialog()).getByRole('button', { name: '执行设置' })).toBeDisabled();
    await act(async () => resolve(preview())); await awaitPreview();
    view.rerender(content(false)); expect(within(dispatchDialog()).getByRole('button', { name: '执行设置' })).toBeDisabled();
    view.rerender(content(true)); await waitFor(() => expect(within(dispatchDialog()).getByRole('button', { name: '执行设置' })).toBeEnabled());
    expect(screen.getByLabelText('派发说明')).toHaveValue('保留这次分工与核对说明');
  });

  it('returns focus into dispatch when the connection drops while editing settings', async () => {
    const { view, content, savePolicy } = setup(); await chooseAssistant(); const { dialog } = await openSettings();
    view.rerender(content(false)); expect(within(dialog).getByRole('button', { name: '保存执行设置' })).toBeDisabled();
    fireEvent.click(within(dialog).getByRole('button', { name: '返回' })); await waitFor(() => expect(dispatchDialog()).toHaveFocus());
    expect(within(dispatchDialog()).getByRole('button', { name: '执行设置' })).toBeDisabled();
    expect(screen.getByLabelText('派发说明')).toHaveValue('保留这次分工与核对说明'); expect(savePolicy).not.toHaveBeenCalled();
  });
});

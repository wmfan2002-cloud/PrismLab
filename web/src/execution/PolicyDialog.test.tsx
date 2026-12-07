import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError, type TaskDetail } from '../api';
import TaskExecution from '../TaskExecution';
import { instances } from '../test/chatFixtures';
import { task } from '../test/fixtures';
import PolicyDialog from './PolicyDialog';
import { authorization, governedTask, policyState, rule } from './testSupport';
import { selectAgent } from '../test/agentSelect';

function setup(current: TaskDetail = governedTask()) {
  const api = new ApiClient('key'); vi.spyOn(api, 'forProject').mockReturnValue(api);
  const readPolicy = vi.spyOn(api, 'taskExecutionPolicy').mockResolvedValue(current.execution_policy ?? { policy: null, used_retries: 0, remaining_retries: 0 });
  const readRules = vi.spyOn(api, 'dispatchRules').mockResolvedValue({ items: [rule()] }); vi.spyOn(api, 'instances').mockResolvedValue({ items: instances });
  const readTask = vi.spyOn(api, 'task').mockResolvedValue(current);
  const save = vi.spyOn(api, 'setTaskExecutionPolicy').mockResolvedValue({ command_id: 'p', committed_version: '13', policy: policyState().policy!, task: governedTask({ version: '13' }) });
  const onSaved = vi.fn(); const onFailure = vi.fn();
  render(<PolicyDialog api={api} projectId="research" task={current} connected onClose={vi.fn()} onSaved={onSaved} onFailure={onFailure}/>);
  return { api, readPolicy, readRules, readTask, save, onSaved, onFailure };
}
async function ready() { await waitFor(() => expect(screen.getByLabelText('任务工具来源')).toBeEnabled()); fireEvent.click(screen.getByText('高级执行设置', { selector: 'strong' })); }

describe('conversation dispatch policy editor', () => {
  it('saves all exact selected versions even when search hides a selected resource', async () => {
    const { api, save } = setup(task());
    vi.spyOn(api, 'resources').mockResolvedValue({ items: [
      { resource_id: 'review', version: '2', updated_at_ms: 1, definition: { kind: 'skill', name: '证据复核', description: '核对来源', files: [{ path: 'SKILL.md', byte_length: 30 }], native_format_verified: false } },
      { resource_id: 'papers', version: '4', updated_at_ms: 1, definition: { kind: 'mcp', name: '论文检索', description: '文献对照', transport: 'http', url: 'https://papers.invalid/mcp', command: null, args: [], env: {}, headers: {} } },
    ] });
    await ready(); fireEvent.change(screen.getByLabelText('任务工具来源'), { target: { value: 'inherit_plus_pinned' } });
    fireEvent.click(await screen.findByRole('checkbox', { name: /证据复核/ })); fireEvent.click(screen.getByRole('checkbox', { name: /论文检索/ }));
    fireEvent.change(screen.getByLabelText('查找附加资源'), { target: { value: '文献' } });
    expect(screen.getByText('已选 2 项 · 显示 1 项')).toBeVisible(); expect(save).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '保存执行设置' })); await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0][1].policy.tools).toEqual({ kind: 'inherit_plus_pinned', resources: [{ resource_id: 'review', version: '2', kind: 'skill' }, { resource_id: 'papers', version: '4', kind: 'mcp' }] });
  });
  it('keeps resource choices first and preserves unsaved advanced values across disclosure changes', async () => {
    const { save } = setup(task()); await waitFor(() => expect(screen.getByLabelText('任务工具来源')).toBeEnabled());
    const disclosure = screen.getByText('高级执行设置', { selector: 'strong' }).closest('details')!;
    expect(disclosure).not.toHaveAttribute('open'); expect(disclosure).toHaveTextContent('手动指定助手 · 不自动重试 · 沿用对话轮次预算');
    fireEvent.click(disclosure.querySelector('summary')!);
    fireEvent.change(screen.getByLabelText(/自动重试上限/), { target: { value: '2' } });
    fireEvent.change(screen.getByLabelText(/每次运行的输入轮次上限/), { target: { value: '6' } });
    fireEvent.click(disclosure.querySelector('summary')!);
    expect(disclosure).not.toHaveAttribute('open'); expect(disclosure.querySelector('summary')).toHaveTextContent('重试上限 2 次 · 每次 6 轮');
    expect(disclosure.querySelector('summary')).toHaveTextContent('未保存'); expect(save).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '保存执行设置' }));
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0][1].policy).toMatchObject({ authorized_retry_limit: 2, per_run_max_turns: 6 });
  });
  it('saves exact pinned-resource intent without dispatch and blocks an empty selection', async () => {
    const { api, save } = setup(task());
    vi.spyOn(api, 'resources').mockResolvedValue({ items: [{ resource_id: 'review', version: '7', updated_at_ms: 1, definition: { kind: 'skill', name: '证据复核', description: '', files: [{ path: 'SKILL.md', byte_length: 30 }], native_format_verified: false } }] });
    const dispatch = vi.spyOn(api, 'dispatchByRule'); await ready();
    fireEvent.change(screen.getByLabelText('任务工具来源'), { target: { value: 'inherit_plus_pinned' } });
    expect(screen.getByRole('button', { name: '保存执行设置' })).toBeDisabled();
    fireEvent.click(await screen.findByRole('checkbox', { name: /证据复核/ }));
    fireEvent.click(screen.getByRole('button', { name: '保存执行设置' })); await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0][1].policy.tools).toEqual({ kind: 'inherit_plus_pinned', resources: [{ resource_id: 'review', version: '7', kind: 'skill' }] });
    expect(dispatch).not.toHaveBeenCalled();
  });
  it('keeps an invalid hidden allowance discoverable even when pinned tools are selected', async () => {
    const { api, save } = setup(task());
    vi.spyOn(api, 'resources').mockResolvedValue({ items: [{ resource_id: 'review', version: '7', updated_at_ms: 1, definition: { kind: 'skill', name: '证据复核', description: '', files: [{ path: 'SKILL.md', byte_length: 30 }], native_format_verified: false } }] });
    await ready(); fireEvent.change(screen.getByLabelText('任务工具来源'), { target: { value: 'inherit_plus_pinned' } });
    fireEvent.click(await screen.findByRole('checkbox', { name: /证据复核/ }));
    fireEvent.change(screen.getByLabelText(/自动重试上限/), { target: { value: '-1' } });
    fireEvent.click(screen.getByText('高级执行设置', { selector: 'strong' }));
    expect(screen.getByRole('button', { name: '保存执行设置' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '展开修改' })); expect(screen.getByLabelText(/自动重试上限/)).toBeVisible();
    fireEvent.change(screen.getByLabelText(/自动重试上限/), { target: { value: '0' } });
    fireEvent.click(screen.getByRole('button', { name: '保存执行设置' })); await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0][1].policy.tools).toEqual({ kind: 'inherit_plus_pinned', resources: [{ resource_id: 'review', version: '7', kind: 'skill' }] });
  });
  it('enables an ordinary task with retry default zero and both CAS versions without requiring a template', async () => {
    const { save } = setup(task({ version: '9007199254740993' })); await ready();
    expect(screen.getByLabelText(/自动重试上限/)).toHaveValue(0); expect(screen.getByLabelText(/每次运行的输入轮次上限/)).toHaveValue(null);
    fireEvent.change(screen.getByLabelText('任务派工规则'), { target: { value: JSON.stringify({ rule_id: 'analysis-rule', version: '4' }) } });
    fireEvent.click(screen.getByRole('button', { name: '保存执行设置' })); await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0]).toEqual(['task-one', { command_id: expect.any(String), expected_version: '9007199254740993', expected_policy_version: '0', policy: { rule_ref: { rule_id: 'analysis-rule', version: '4' }, authorized_retry_limit: 0, per_run_max_turns: null } }]);
  });
  it('allows bounded authorization without a rule and keeps historical retry usage visible', async () => {
    const { save } = setup(governedTask({ execution_policy: policyState({ used_retries: 2, remaining_retries: 0 }) })); await ready();
    expect(screen.getByText(/历史重试 2 次/)).toBeVisible(); fireEvent.change(screen.getByLabelText('任务派工规则'), { target: { value: '' } });
    fireEvent.change(screen.getByLabelText(/自动重试上限/), { target: { value: '4' } }); fireEvent.change(screen.getByLabelText(/每次运行的输入轮次上限/), { target: { value: '6' } });
    fireEvent.click(screen.getByRole('button', { name: '保存执行设置' })); await waitFor(() => expect(save).toHaveBeenCalled());
    expect(save.mock.calls[0][1]).toMatchObject({ expected_policy_version: '3', policy: { rule_ref: null, authorized_retry_limit: 4, per_run_max_turns: 6 } });
  });
  it('keeps exact historical rule references when the registry has a newer version', async () => {
    const { save } = setup(governedTask({ execution_policy: policyState({ policy: { ...policyState().policy!, rule_ref: { rule_id: 'analysis-rule', version: '2' } } }) })); await ready();
    expect(screen.getByRole('option', { name: '已绑定规则 · v2（历史版本）' })).toBeInTheDocument(); expect(screen.getByLabelText('任务派工规则')).toHaveValue(JSON.stringify({ rule_id: 'analysis-rule', version: '2' }));
    fireEvent.click(screen.getByRole('button', { name: '保存执行设置' })); await waitFor(() => expect(save).toHaveBeenCalled()); expect(save.mock.calls[0][1].policy.rule_ref?.version).toBe('2');
  });
  it.each(['', '-1', '1.5', '10001'])('rejects invalid retry allowance %j before submitting', async value => {
    const { save } = setup(); await ready(); fireEvent.change(screen.getByLabelText(/自动重试上限/), { target: { value } });
    expect(screen.getByRole('button', { name: '保存执行设置' })).toBeDisabled(); expect(save).not.toHaveBeenCalled();
  });
  it('retains the original request after an uncertain save instead of rebuilding policy input', async () => {
    const { save, onSaved } = setup(); save.mockRejectedValueOnce(new ApiError('network_error', '保存结果未知')); await ready();
    fireEvent.change(screen.getByLabelText(/自动重试上限/), { target: { value: '2' } }); fireEvent.click(screen.getByRole('button', { name: '保存执行设置' })); await screen.findByRole('alert');
    expect(screen.getByLabelText('任务派工规则')).toBeDisabled(); expect(screen.getByRole('button', { name: '关闭对话框' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(onSaved).toHaveBeenCalledOnce()); expect(save.mock.calls[1]).toEqual(save.mock.calls[0]);
  });
  it('requires current policy comparison after CAS conflict and preserves the user draft', async () => {
    const { save, readTask, readPolicy } = setup(); save.mockRejectedValueOnce(new ApiError('version_conflict', '设置已被修改', 409)); await ready();
    fireEvent.change(screen.getByLabelText(/自动重试上限/), { target: { value: '4' } }); fireEvent.click(screen.getByRole('button', { name: '保存执行设置' })); await screen.findByRole('alert');
    readTask.mockResolvedValue(governedTask({ version: '18' })); readPolicy.mockResolvedValue(policyState({ policy: { ...policyState().policy!, version: '8', authorized_retry_limit: 2 }, used_retries: 1, remaining_retries: 1 }));
    fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' })); await screen.findByText('当前已保存设置 · 任务版本 18'); expect(screen.getByRole('button', { name: '保存执行设置' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '保留当前编辑' })); expect(screen.getByLabelText(/自动重试上限/)).toHaveValue(4); fireEvent.click(screen.getByRole('button', { name: '保存执行设置' }));
    await waitFor(() => expect(save).toHaveBeenCalledTimes(2)); expect(save.mock.calls[1][1]).toMatchObject({ expected_version: '18', expected_policy_version: '8', policy: { authorized_retry_limit: 4 } });
  });
  it('blocks policy changes until an unconsumed frozen authorization is withdrawn', async () => {
    const { save } = setup(governedTask({ governed_authorizations: [authorization()] })); await ready(); expect(screen.getByText(/还有未消费的冻结派发授权/)).toBeVisible(); expect(screen.getByRole('button', { name: '保存执行设置' })).toBeDisabled(); expect(save).not.toHaveBeenCalled();
  });
  it('retries a failed initial read and distinguishes saving policy from dispatching a Run', async () => {
    const api = new ApiClient('key'); vi.spyOn(api, 'forProject').mockReturnValue(api); const read = vi.spyOn(api, 'taskExecutionPolicy').mockRejectedValueOnce(new ApiError('network_error', '读取失败')).mockResolvedValue({ policy: null, used_retries: 0, remaining_retries: 0 });
    vi.spyOn(api, 'dispatchRules').mockResolvedValue({ items: [] }); vi.spyOn(api, 'instances').mockResolvedValue({ items: instances }); vi.spyOn(api, 'setTaskExecutionPolicy').mockResolvedValue({ command_id: 'c', committed_version: '13', policy: policyState().policy!, task: governedTask({ version: '13' }) });
    const dispatched = vi.fn(); const updated = vi.fn(); render(<TaskExecution api={api} projectId="research" task={task({ execution_actions: ['dispatch'], execution_policy: { policy: null, used_retries: 0, remaining_retries: 0 } })} connected onSaved={dispatched} onGovernanceSaved={updated} onFailure={vi.fn()}/>);
    fireEvent.click(screen.getByRole('button', { name: '执行设置' })); await screen.findByRole('alert'); fireEvent.click(screen.getByRole('button', { name: '重新读取' })); await ready();
    fireEvent.click(screen.getByRole('button', { name: '保存执行设置' })); await waitFor(() => expect(updated).toHaveBeenCalledWith(expect.anything(), 'policy')); expect(dispatched).not.toHaveBeenCalled(); expect(read).toHaveBeenCalledTimes(2);
  });
  it('opens a versioned rule editor without closing the policy editor and chooses the saved version explicitly', async () => {
    const { api } = setup(); const saveRule = vi.spyOn(api, 'saveDispatchRule').mockResolvedValue(rule({ rule_id: 'new-rule', version: '1', definition: { ...rule().definition, name: '新规则' } })); await ready();
    fireEvent.click(screen.getByRole('button', { name: '新建派工规则' })); const dialog = screen.getByRole('dialog', { name: '新建派工规则' });
    fireEvent.change(within(dialog).getByLabelText('规则名称'), { target: { value: '新规则' } }); selectAgent('首选助手', 'codex-one');
    fireEvent.click(within(dialog).getByRole('button', { name: '保存并选用' })); await waitFor(() => expect(saveRule).toHaveBeenCalled()); expect(screen.getByRole('dialog', { name: '执行设置' })).toBeVisible();
    expect(screen.getByLabelText('任务派工规则')).toHaveValue(JSON.stringify({ rule_id: 'new-rule', version: '1' }));
  });
});

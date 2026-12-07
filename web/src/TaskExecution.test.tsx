import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError, saveToken, type Run, type TaskDetail } from './api';
import TaskExecution from './TaskExecution';
import TaskWorkbench from './TaskWorkbench';
import { instances, project } from './test/chatFixtures';
import { requirements, task } from './test/fixtures';
import { customization, executionPreview } from './test/customizationFixtures';
import { governedTask, preview as dispatchRulePreview } from './execution/testSupport';
import { selectAgent } from './test/agentSelect';

function setup(current: TaskDetail = task({ execution_actions: ['dispatch'] })) {
  const api = new ApiClient('key'); vi.spyOn(api, 'forProject').mockReturnValue(api);
  const snapshot = project({ coordinator: null, executor_ids: ['codex-one'], mode: 'automatic', authorization: { native_config: true, model_calls: true, max_turns: 10, used_turns: 0 } });
  const readProject = vi.spyOn(api, 'project').mockResolvedValue(snapshot); vi.spyOn(api, 'instances').mockResolvedValue({ items: instances.map(item => ({ ...item, availability: 'available' })) });
  const profile = vi.spyOn(api, 'nativeProfile').mockResolvedValue({ configured: true, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: true, fine: false, summary_only: false, reason: '精细模式未支持' } });
  const readTask = vi.spyOn(api, 'task').mockResolvedValue(current);
  const dispatch = vi.spyOn(api, 'dispatchTask').mockResolvedValue({ command_id: 'c', committed_version: '2', run_id: 'new-run', task: { ...current, version: '2' } });
  const review = vi.spyOn(api, 'reviewTask').mockResolvedValue({ command_id: 'c', committed_version: '2', task: { ...current, version: '2' } });
  const deliver = vi.spyOn(api, 'deliverRevision').mockResolvedValue({ command_id: 'c', committed_version: '2', run_id: 'run-one', task: { ...current, version: '2' } });
  const saved = vi.fn(); const failed = vi.fn(); render(<TaskExecution api={api} projectId="p" task={current} connected onSaved={saved} onFailure={failed}/>);
  return { api, snapshot, readProject, profile, readTask, dispatch, review, deliver, saved, failed };
}
async function dispatchForm() {
  fireEvent.click(screen.getByRole('button', { name: '派发当前修订' })); await waitFor(() => expect(screen.getByRole('combobox', { name: '本次协作助手' })).toBeEnabled());
  selectAgent('本次协作助手', 'codex-one'); fireEvent.change(screen.getByLabelText('派发说明'), { target: { value: '按修订继续同一任务' } });
}
function reviewTask() {
  return task({ status: 'awaiting_review', execution_actions: ['review'], current_review_candidate_id: 'submission-one', current_acceptance_id: null, reviews: [], submissions: [{ id: 'submission-one', run_id: 'run-one', revision: 1, summary: '结果已提交', artifacts: ['report.md'], checks: ['核查材料'], remaining_work: ['还需扩大样本'] }] });
}
const running: Run = { id: 'run-one', instance_id: 'codex-one', dispatched_revision: 1, authorized_revisions: [1], delivered_revisions: [1], pending_revision_authorizations: [], adopted_revisions: [1], delivered: true, started: true, exit: null, review_closed: false };
function revisedTask(overrides: Partial<TaskDetail> = {}) {
  const previous = task().current_revision; const next = { ...previous, number: 2, reason: '补充证据要求', requirements: { ...requirements, goal: '补充当前任务的新证据' } };
  return task({ status: 'pending_execution', current_revision: next, revisions: [previous, next], runs: [running], run_count: 1, execution_actions: ['deliver_revision'], ...overrides });
}
async function revisionForm() {
  fireEvent.click(screen.getByRole('button', { name: '发送新修订给当前协作助手' })); await waitFor(() => expect(screen.getByLabelText('接收新修订的运行')).toBeEnabled());
  fireEvent.change(screen.getByLabelText('接收新修订的运行'), { target: { value: 'run-one' } }); fireEvent.change(screen.getByLabelText('发送修订的原因'), { target: { value: '原运行继续处理新增证据' } });
}
describe('task execution and user review', () => {
  it('shows a scoped result-review entry without adding dispatch or governance controls', () => {
    render(<TaskExecution api={new ApiClient('k')} projectId="p" task={task({ execution_actions: ['dispatch', 'review', 'deliver_revision'], execution_policy: null })} actions={['review']} showGovernance={false} connected={false} onSaved={vi.fn()} onFailure={vi.fn()}/>);
    expect(screen.getByRole('button', { name: '验收当前提交' })).toBeDisabled(); expect(screen.queryByRole('button', { name: '派发当前修订' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '发送新修订给当前协作助手' })).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '执行设置' })).not.toBeInTheDocument();
  });
  it('does not add new prerequisites to old services or to a new-service task with no enabled policy', async () => {
    const current = task({ execution_actions: ['dispatch'], execution_policy: { policy: null, used_retries: 0, remaining_retries: 0 } });
    const { api, dispatch } = setup(current); const policy = vi.spyOn(api, 'taskExecutionPolicy'); const governedPreview = vi.spyOn(api, 'dispatchRulePreview');
    expect(screen.getByRole('button', { name: '执行设置' })).toBeVisible(); await dispatchForm(); await waitFor(() => expect(screen.getByRole('button', { name: '批准并派发当前修订' })).toBeEnabled()); fireEvent.click(screen.getByRole('button', { name: '批准并派发当前修订' }));
    await waitFor(() => expect(dispatch).toHaveBeenCalled()); expect(dispatch.mock.calls[0][1]).not.toHaveProperty('expected_selection'); expect(policy).not.toHaveBeenCalled(); expect(governedPreview).not.toHaveBeenCalled();
  });
  it('hides policy configuration when an older service does not project governance support', () => {
    setup(); expect(screen.queryByRole('button', { name: '执行设置' })).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '派发当前修订' })).toBeVisible();
  });
  it('routes a policy-enabled ordinary task to explicit governed preview and preserves the action callback', async () => {
    const { api, dispatch, saved } = setup(governedTask()); const preview = vi.spyOn(api, 'dispatchRulePreview').mockResolvedValue(dispatchRulePreview()); const governed = vi.spyOn(api, 'dispatchByRule').mockResolvedValue({ command_id: 'g', committed_version: '13', run_id: 'new-run', task: governedTask({ version: '13' }) });
    fireEvent.click(screen.getByRole('button', { name: '派发当前修订' })); expect(screen.getByRole('dialog', { name: '预览并派发当前修订' })).toBeVisible(); await screen.findByRole('region', { name: '本次派发预览' }); fireEvent.change(screen.getByLabelText('派发说明'), { target: { value: '批准当前选择' } }); fireEvent.click(screen.getByRole('button', { name: '批准本次选择并派发' }));
    await waitFor(() => expect(saved).toHaveBeenCalledWith(expect.anything(), 'dispatch')); expect(governed).toHaveBeenCalledOnce(); expect(preview).toHaveBeenCalledOnce(); expect(dispatch).not.toHaveBeenCalled();
  });
  it('shows submitted checks, artifacts and adopted-revision facts before the existing three-way review', async () => {
    setup({ ...reviewTask(), runs: [{ ...running, exit: 'succeeded' }] }); fireEvent.click(screen.getByRole('button', { name: '验收当前提交' }));
    const facts = await screen.findByRole('region', { name: '提交检查与产物' }); expect(within(facts).getByText('核查材料')).toBeVisible(); expect(within(facts).getByText('report.md')).toBeVisible(); fireEvent.click(screen.getByText('本提交对应运行的送达与采用记录')); expect(screen.getByText('实际采用修订')).toBeVisible();
    expect(within(screen.getByLabelText('验收结果')).getAllByRole('option').map(item => (item as HTMLOptionElement).value)).toEqual(['accepted', 'needs_evidence', 'rework']);
  });
  it('requires a Plan task preview and submits its exact configuration expectation without changing old tasks', async () => {
    const { api, dispatch } = setup(task({ execution_actions: ['dispatch'], customization: customization({ dependencies: [] }) })); const preview = vi.spyOn(api, 'executionPreview').mockResolvedValue(executionPreview()); await dispatchForm();
    await waitFor(() => expect(screen.getByRole('button', { name: '批准并派发当前修订' })).toBeEnabled()); expect(screen.getByRole('region', { name: '本次派发配置预览' })).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '批准并派发当前修订' })); await waitFor(() => expect(dispatch).toHaveBeenCalled()); expect(preview).toHaveBeenCalledWith('task-one', 'codex-one', 1); expect(dispatch.mock.calls[0][1].expected_configuration).toEqual({ instance_version: '1', mode: 'automatic' });
  });
  it('shows dependency or unsupported selection blockers and does not authorize a configured dispatch', async () => {
    const { api, dispatch } = setup(task({ execution_actions: ['dispatch'], customization: customization() })); vi.spyOn(api, 'executionPreview').mockResolvedValue(executionPreview({ available: false, blockers: [{ code: 'dependency_unsatisfied', message: '上游修订 r2 尚未验收' }, { code: 'unsupported_configuration', message: '当前模式不支持所选工具' }] })); await dispatchForm(); await screen.findByText('当前模式不支持所选工具'); expect(screen.getByRole('button', { name: '批准并派发当前修订' })).toBeDisabled(); expect(dispatch).not.toHaveBeenCalled();
  });
  it('requires explicit re-preview after configuration changes and preserves the dispatch reason', async () => {
    const { api, dispatch } = setup(task({ execution_actions: ['dispatch'], customization: customization({ dependencies: [] }) })); const preview = vi.spyOn(api, 'executionPreview').mockResolvedValue(executionPreview()); dispatch.mockRejectedValueOnce(new ApiError('configuration_changed', '实例配置已变化', 409)); await dispatchForm(); await waitFor(() => expect(screen.getByRole('button', { name: '批准并派发当前修订' })).toBeEnabled()); fireEvent.click(screen.getByRole('button', { name: '批准并派发当前修订' })); await screen.findByRole('alert'); expect(screen.getByRole('button', { name: '批准并派发当前修订' })).toBeDisabled();
    preview.mockResolvedValue(executionPreview({ expected_configuration: { instance_version: '7', mode: 'automatic' } })); fireEvent.click(screen.getByRole('button', { name: '重新预览当前配置与依赖' })); await waitFor(() => expect(screen.getByRole('button', { name: '批准并派发当前修订' })).toBeEnabled()); expect(screen.getByLabelText('派发说明')).toHaveValue('按修订继续同一任务'); fireEvent.click(screen.getByRole('button', { name: '批准并派发当前修订' })); await waitFor(() => expect(dispatch).toHaveBeenCalledTimes(2)); expect(dispatch.mock.calls[1][1].expected_configuration).toEqual({ instance_version: '7', mode: 'automatic' });
  });
  it('retries an uncertain Plan dispatch with its frozen configuration, not a new preview or command', async () => {
    const { api, dispatch } = setup(task({ execution_actions: ['dispatch'], customization: customization({ dependencies: [] }) })); const preview = vi.spyOn(api, 'executionPreview').mockResolvedValue(executionPreview()); dispatch.mockRejectedValueOnce(new ApiError('network_error', '未知')); await dispatchForm(); await waitFor(() => expect(screen.getByRole('button', { name: '批准并派发当前修订' })).toBeEnabled()); fireEvent.click(screen.getByRole('button', { name: '批准并派发当前修订' })); await screen.findByRole('alert'); const reads = preview.mock.calls.length; preview.mockResolvedValue(executionPreview({ expected_configuration: { instance_version: '99', mode: 'fine' } })); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(dispatch).toHaveBeenCalledTimes(2)); expect(dispatch.mock.calls[1]).toEqual(dispatch.mock.calls[0]); expect(preview).toHaveBeenCalledTimes(reads);
  });
  it('exposes formal same-Run delivery immediately after saving a revision and reports only queued authorization', async () => {
    let current = task({ status: 'running', runs: [running], run_count: 1, execution_actions: [] }); const snapshot = project({ project_id: 'p' });
    vi.spyOn(ApiClient.prototype, 'project').mockResolvedValue(snapshot); vi.spyOn(ApiClient.prototype, 'tasks').mockImplementation(async () => ({ items: [current], next_after: null })); vi.spyOn(ApiClient.prototype, 'task').mockImplementation(async () => current);
    vi.spyOn(ApiClient.prototype, 'instances').mockResolvedValue({ items: instances });
    const revise = vi.spyOn(ApiClient.prototype, 'command').mockImplementation(async () => { current = revisedTask({ version: '2' }); return { command_id: 'revise', committed_version: '2', task: current }; });
    const deliver = vi.spyOn(ApiClient.prototype, 'deliverRevision').mockImplementation(async () => { current = revisedTask({ version: '3', execution_actions: [], runs: [{ ...running, authorized_revisions: [1, 2], pending_revision_authorizations: [2] }] }); return { command_id: 'deliver', committed_version: '3', run_id: running.id, task: current }; });
    const sendMessage = vi.spyOn(ApiClient.prototype, 'sendWorkerMessage'); const dispatch = vi.spyOn(ApiClient.prototype, 'dispatchTask');
    saveToken('key'); render(<TaskWorkbench projectId="p"/>); fireEvent.click(await screen.findByRole('button', { name: /比较检索方法的证据质量/ })); fireEvent.click(await screen.findByRole('button', { name: '修订要求' }));
    fireEvent.change(screen.getByLabelText(/目标/), { target: { value: '补充当前任务的新证据' } }); fireEvent.change(screen.getByLabelText('修订原因'), { target: { value: '补充证据要求' } }); fireEvent.click(screen.getByRole('button', { name: '保存新修订' }));
    expect(await screen.findByText('新修订 r2 已保存')).toBeVisible(); await revisionForm(); fireEvent.click(screen.getByRole('button', { name: '授权并排队发送新修订' }));
    expect(await screen.findByText('新修订已授权并排队，送达与采用状态见运行记录')).toBeVisible(); expect(revise).toHaveBeenCalledOnce(); expect(deliver.mock.calls[0]).toEqual(['task-one', { command_id: expect.any(String), expected_version: '2', revision: 2, run_id: 'run-one', reason: '原运行继续处理新增证据' }]);
    fireEvent.click(screen.getByRole('tab', { name: '运行' })); expect(screen.getByText('已授权修订').nextElementSibling).toHaveTextContent('r1、r2'); expect(screen.getByText('原生输入确认').nextElementSibling).toHaveTextContent(/^r1$/); expect(screen.getByText('实际采用修订').nextElementSibling).toHaveTextContent(/^r1$/);
    expect(dispatch).not.toHaveBeenCalled(); expect(sendMessage).not.toHaveBeenCalled();
  });
  it('selects only an open Run behind the current revision without a pending authorization, while allowing consumed historical grants', async () => {
    const current = revisedTask({ runs: [{ ...running, authorized_revisions: [1, 2], delivered_revisions: [1, 2] }, { ...running, id: 'withdrawn', withdrawal: { command_id: 'handoff', reason: '主控交接撤回未开工派发' } }, { ...running, id: 'ended', exit: 'succeeded' }, { ...running, id: 'closed', review_closed: true }, { ...running, id: 'adopted', adopted_revisions: [2, 1] }, { ...running, id: 'pending', pending_revision_authorizations: [2] }, { ...running, id: 'original', dispatched_revision: 2, adopted_revisions: [] }] });
    const { deliver } = setup(current); await revisionForm(); const choices = within(screen.getByLabelText('接收新修订的运行')).getAllByRole('option'); expect(choices.map(item => (item as HTMLOptionElement).value)).toEqual(['', 'run-one']);
    expect(screen.getByText(/不停止正在执行的旧轮/)).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '授权并排队发送新修订' })); await waitFor(() => expect(deliver).toHaveBeenCalledOnce()); expect(deliver.mock.calls[0][1]).toMatchObject({ revision: 2, run_id: 'run-one' });
  });
  it('does not synthesize revision delivery eligibility when the server exposes no action or every Run is ineligible', async () => {
    const { unmount } = render(<TaskExecution api={new ApiClient('key')} projectId="p" task={revisedTask({ execution_actions: [] })} connected onSaved={vi.fn()} onFailure={vi.fn()}/>);
    expect(screen.queryByRole('button', { name: '发送新修订给当前协作助手' })).not.toBeInTheDocument(); unmount();
    const { deliver } = setup(revisedTask({ runs: [{ ...running, pending_revision_authorizations: [2] }] })); fireEvent.click(screen.getByRole('button', { name: '发送新修订给当前协作助手' })); expect(await screen.findByText(/当前没有可接收此修订的运行/)).toBeVisible(); expect(screen.getByRole('button', { name: '授权并排队发送新修订' })).toBeDisabled(); expect(deliver).not.toHaveBeenCalled();
  });
  it('freezes the exact revision-delivery request after an uncertain result and retries with the same command identity', async () => {
    const { deliver, saved } = setup(revisedTask()); deliver.mockRejectedValueOnce(new ApiError('network_error', '投递结果未知')); await revisionForm(); fireEvent.click(screen.getByRole('button', { name: '授权并排队发送新修订' }));
    await screen.findByRole('alert'); expect(screen.getByLabelText('接收新修订的运行')).toBeDisabled(); expect(screen.getByLabelText('发送修订的原因')).toBeDisabled(); expect(saved).not.toHaveBeenCalled(); fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(saved).toHaveBeenCalled()); expect(deliver.mock.calls[1]).toEqual(deliver.mock.calls[0]); expect(saved.mock.calls[0][1]).toBe('deliver_revision');
  });
  it('preserves the reason on a revision conflict but stops resubmission after the selected Run gains a pending grant', async () => {
    const { deliver, readTask } = setup(revisedTask()); deliver.mockRejectedValueOnce(new ApiError('version_conflict', '任务已变化', 409)); readTask.mockResolvedValue(revisedTask({ version: '8', execution_actions: [], runs: [{ ...running, authorized_revisions: [1, 2], pending_revision_authorizations: [2] }] }));
    await revisionForm(); fireEvent.click(screen.getByRole('button', { name: '授权并排队发送新修订' })); await screen.findByRole('alert'); fireEvent.click(screen.getByRole('button', { name: '载入最新版本' })); fireEvent.click(await screen.findByRole('button', { name: '保留当前编辑' }));
    expect(screen.getByLabelText('发送修订的原因')).toHaveValue('原运行继续处理新增证据'); expect(screen.getByLabelText('接收新修订的运行')).toHaveValue(''); expect(screen.getByRole('button', { name: '授权并排队发送新修订' })).toBeDisabled(); expect(deliver).toHaveBeenCalledOnce();
  });
  it('connects the project task-management entry to same-task dispatch and visible saved feedback', async () => {
    const current = task({ execution_actions: ['dispatch'] }); const snapshot = project({ project_id: 'p', executor_ids: ['codex-one'], mode: 'automatic', authorization: { native_config: true, model_calls: true, max_turns: 10, used_turns: 0 } });
    vi.spyOn(ApiClient.prototype, 'project').mockResolvedValue(snapshot); vi.spyOn(ApiClient.prototype, 'tasks').mockResolvedValue({ items: [current], next_after: null }); vi.spyOn(ApiClient.prototype, 'task').mockResolvedValue(current);
    vi.spyOn(ApiClient.prototype, 'instances').mockResolvedValue({ items: instances.map(item => ({ ...item, availability: 'available' })) }); vi.spyOn(ApiClient.prototype, 'nativeProfile').mockResolvedValue({ configured: true, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: true, fine: false, summary_only: false, reason: null } });
    const dispatch = vi.spyOn(ApiClient.prototype, 'dispatchTask').mockResolvedValue({ command_id: 'dispatch', committed_version: '2', run_id: 'new-run', task: { ...current, version: '2', status: 'pending_execution', execution_actions: [] } });
    saveToken('key'); render(<TaskWorkbench projectId="p"/>); fireEvent.click(await screen.findByRole('button', { name: /比较检索方法的证据质量/ })); await screen.findByRole('button', { name: '派发当前修订' }); await dispatchForm();
    await waitFor(() => expect(screen.getByRole('button', { name: '批准并派发当前修订' })).toBeEnabled()); fireEvent.click(screen.getByRole('button', { name: '批准并派发当前修订' }));
    expect(await screen.findByText('当前修订已派发')).toBeVisible(); expect(dispatch.mock.calls[0][0]).toBe('task-one'); expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });
  it('dispatches the existing task revision without requiring a coordinator or creating another task', async () => {
    const revision = { number: 2, reason: '新证据', requirements: { ...requirements, goal: '继续当前任务' } };
    const { dispatch, saved } = setup(task({ current_revision: revision, revisions: [task().current_revision, revision], execution_actions: ['dispatch'] }));
    await dispatchForm(); await waitFor(() => expect(screen.getByRole('button', { name: '批准并派发当前修订' })).toBeEnabled()); fireEvent.click(screen.getByRole('button', { name: '批准并派发当前修订' }));
    await waitFor(() => expect(saved).toHaveBeenCalled()); expect(dispatch.mock.calls[0]).toEqual(['task-one', { command_id: expect.any(String), expected_version: '1', revision: 2, instance_id: 'codex-one', reason: '按修订继续同一任务' }]);
  });
  it('allows an explicit user choice outside the Agent dispatch allowlist without rewriting that allowlist', async () => {
    const { api, readProject, snapshot, dispatch } = setup(); readProject.mockResolvedValue({ ...snapshot, executor_ids: [] });
    const configure = vi.spyOn(api, 'selectCoordinator');
    fireEvent.click(screen.getByRole('button', { name: '派发当前修订' })); await waitFor(() => expect(screen.getByRole('combobox', { name: '本次协作助手' })).toBeEnabled());
    selectAgent('本次协作助手', 'claude-one'); fireEvent.change(screen.getByLabelText('派发说明'), { target: { value: '本次由用户直接选择' } });
    await waitFor(() => expect(screen.getByRole('button', { name: '批准并派发当前修订' })).toBeEnabled()); fireEvent.click(screen.getByRole('button', { name: '批准并派发当前修订' }));
    await waitFor(() => expect(dispatch).toHaveBeenCalled()); expect(dispatch.mock.calls[0][1]).toMatchObject({ instance_id: 'claude-one', reason: '本次由用户直接选择' }); expect(configure).not.toHaveBeenCalled();
  });
  it('keeps dispatch blocked until the selected profile is configured and supports the chosen mode', async () => {
    const { profile, dispatch } = setup(); profile.mockResolvedValue({ configured: false, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: true, fine: false, summary_only: false, reason: null } });
    await dispatchForm(); expect(await screen.findByText('先为该协作助手登记原生配置来源。')).toBeVisible(); expect(screen.getByRole('button', { name: '批准并派发当前修订' })).toBeDisabled(); expect(dispatch).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '配置执行实例' })); expect(await screen.findByRole('dialog', { name: '团队与模式' })).toBeVisible();
  });
  it('offers explicit project authorization rather than silently enabling model calls', async () => {
    const { api, readProject, snapshot, dispatch } = setup(); readProject.mockResolvedValue({ ...snapshot, authorization: { native_config: false, model_calls: false, max_turns: 0, used_turns: 0 } });
    const authorize = vi.spyOn(api, 'authorize').mockImplementation(async () => { readProject.mockResolvedValue(snapshot); return snapshot; });
    await dispatchForm(); expect(await screen.findByText('派发前需要项目的配置使用与模型调用授权。')).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '授权与推进状态' }));
    fireEvent.click(await screen.findByRole('button', { name: '调整授权与额度' }));
    expect(screen.getByRole('checkbox', { name: /启用 Agent/ })).not.toBeChecked(); expect(dispatch).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('checkbox', { name: /使用已有配置/ })); fireEvent.click(screen.getByRole('checkbox', { name: /启用 Agent/ })); fireEvent.click(screen.getByRole('button', { name: '保存对话设置' }));
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '用量设置' })).not.toBeInTheDocument()); expect(authorize).toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '返回派发' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '批准并派发当前修订' })).toBeEnabled()); expect(dispatch).not.toHaveBeenCalled();
  });
  it('returns from executor configuration without losing the dispatch reason', async () => {
    const { api, snapshot, readProject } = setup(); vi.spyOn(api, 'selectCoordinator').mockImplementation(async (_project, body) => { const next = { ...snapshot, coordinator: null, executor_ids: body.executor_ids, mode: body.mode }; readProject.mockResolvedValue(next); return next; });
    await dispatchForm(); fireEvent.click(screen.getByRole('button', { name: '配置执行实例' })); const dialog = await screen.findByRole('dialog', { name: '团队与模式' });
    fireEvent.click(within(dialog).getByRole('switch', { name: '启用协作助手 审查实例' }));
    await waitFor(() => expect(within(dialog).getByRole('button', { name: '保存协作选择' })).toBeEnabled()); fireEvent.click(within(dialog).getByRole('button', { name: '保存协作选择' }));
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '团队与模式' })).not.toBeInTheDocument()); expect(screen.getByLabelText('派发说明')).toHaveValue('按修订继续同一任务');
  });
  it('recovers a failed initial project read without discarding dispatch inputs', async () => {
    const { readProject, failed, dispatch } = setup(); readProject.mockRejectedValueOnce(new ApiError('network_error', '项目读取中断'));
    fireEvent.click(screen.getByRole('button', { name: '派发当前修订' })); await screen.findByRole('alert'); fireEvent.change(screen.getByLabelText('派发说明'), { target: { value: '保留原因' } });
    expect(dispatch).not.toHaveBeenCalled(); fireEvent.click(screen.getByRole('button', { name: '重新读取' })); await waitFor(() => expect(screen.getByRole('combobox', { name: '本次协作助手' })).toBeEnabled()); fireEvent.click(screen.getByRole('combobox', { name: '本次协作助手' })); expect(screen.getByRole('option', { name: /分析实例/ })).toBeVisible(); fireEvent.keyDown(screen.getByRole('searchbox'), { key: 'Escape' }); expect(screen.getByLabelText('派发说明')).toHaveValue('保留原因'); expect(failed).toHaveBeenCalledTimes(1);
  });
  it('preserves the dispatch form across a task-version conflict and adopts the explicitly reviewed latest task', async () => {
    const { dispatch, readTask } = setup(); dispatch.mockRejectedValueOnce(new ApiError('version_conflict', '任务已更新', 409));
    const revision = { ...task().current_revision, number: 2, requirements: { ...requirements, goal: '新的任务要求' } }; readTask.mockResolvedValue(task({ version: '7', current_revision: revision, revisions: [revision], execution_actions: ['dispatch'] }));
    await dispatchForm(); await waitFor(() => expect(screen.getByRole('button', { name: '批准并派发当前修订' })).toBeEnabled()); fireEvent.click(screen.getByRole('button', { name: '批准并派发当前修订' }));
    await screen.findByRole('alert'); expect(screen.getByLabelText('派发说明')).toHaveValue('按修订继续同一任务'); fireEvent.click(screen.getByRole('button', { name: '载入最新版本' })); await screen.findByText('新的任务要求');
    fireEvent.click(screen.getByRole('button', { name: '保留当前编辑' })); fireEvent.click(screen.getByRole('button', { name: '批准并派发当前修订' })); await waitFor(() => expect(dispatch).toHaveBeenCalledTimes(2));
    expect(dispatch.mock.calls[1][1]).toMatchObject({ expected_version: '7', revision: 2, reason: '按修订继续同一任务' });
  });
  it('requires a supported conclusion for every criterion before accepting the selected submission', async () => {
    const { review, saved } = setup(reviewTask()); fireEvent.click(screen.getByRole('button', { name: '验收当前提交' })); await screen.findByText('还需扩大样本');
    fireEvent.change(screen.getByLabelText('验收说明'), { target: { value: '逐项核对完成' } }); fireEvent.click(screen.getByRole('button', { name: '保存验收结论' }));
    expect(screen.getByLabelText('标准 1 的结论')).toHaveFocus(); expect(review).not.toHaveBeenCalled();
    for (const index of [1, 2]) { fireEvent.change(screen.getByLabelText(`标准 ${index} 的结论`), { target: { value: 'satisfied' } }); fireEvent.change(screen.getByLabelText(`标准 ${index} 的依据`), { target: { value: `report.md 第${index}节` } }); }
    await waitFor(() => expect(screen.getByRole('button', { name: '保存验收结论' })).toBeEnabled()); fireEvent.click(screen.getByRole('button', { name: '保存验收结论' })); await waitFor(() => expect(saved).toHaveBeenCalled());
    expect(review.mock.calls[0]).toEqual(['task-one', { command_id: expect.any(String), expected_version: '1', revision: 1, submission_id: 'submission-one', outcome: 'accepted', rationale: '逐项核对完成', assessments: [0, 1].map(index => ({ criterion_index: index, verdict: 'satisfied', evidence: [{ source: 'user_confirmation', detail: `report.md 第${index + 1}节` }] })) }]);
  });
  it.each(['needs_evidence', 'rework'] as const)('records %s without manufacturing acceptance evidence', async outcome => {
    const { review } = setup(reviewTask()); fireEvent.click(screen.getByRole('button', { name: '验收当前提交' })); await screen.findByRole('button', { name: '保存验收结论' });
    fireEvent.change(screen.getByLabelText('验收结果'), { target: { value: outcome } }); fireEvent.change(screen.getByLabelText('验收说明'), { target: { value: '证据尚不足' } }); await waitFor(() => expect(screen.getByRole('button', { name: '保存验收结论' })).toBeEnabled()); fireEvent.click(screen.getByRole('button', { name: '保存验收结论' }));
    await waitFor(() => expect(review).toHaveBeenCalled()); expect(review.mock.calls[0][1]).toMatchObject({ outcome, assessments: [] });
  });
});

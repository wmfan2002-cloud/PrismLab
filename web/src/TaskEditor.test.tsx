import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError, type CommandResponse } from './api';
import TaskEditor, { type EditorMode } from './TaskEditor';
import { requirements, task } from './test/fixtures';
import { LabActivityContext } from './labActivity';

function setup(mode: EditorMode = { kind: 'create' }) {
  const api = new ApiClient('test');
  const response: CommandResponse = { command_id: 'c', committed_version: '2', task: task({ version: '2' }) };
  const create = vi.spyOn(api, 'create').mockResolvedValue(response);
  const command = vi.spyOn(api, 'command').mockResolvedValue(response);
  const getTask = vi.spyOn(api, 'task').mockResolvedValue(response.task);
  const props = { mode, api, connected: true, authenticationRequired: false, onSaved: vi.fn(), onClose: vi.fn(), onFailure: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined), onReconnect: vi.fn() };
  const view = render(<TaskEditor {...props}/>);
  return { ...view, api, props, create, command, getTask, response };
}
function fill() {
  fireEvent.change(screen.getByLabelText(/^目标/), { target: { value: '  新的研究目标  ' } });
  fireEvent.change(screen.getByLabelText(/^工作范围/), { target: { value: '明确范围' } });
  fireEvent.change(screen.getByLabelText(/^交付内容/), { target: { value: '第一份报告\n\n 第二份报告 ' } });
  fireEvent.change(screen.getByLabelText(/^完成标准/), { target: { value: '有来源\n可复查' } });
}
function toggleRules() { fireEvent.click(screen.getByText('精细模式的工具规则')); }

describe('task mutation forms', () => {
  it('saves scoped edits and directory-bound tests as a proposal without dispatching', async () => {
    const { create, props } = setup(); fill(); toggleRules();
    fireEvent.change(screen.getByLabelText(/^可直接编辑的路径/), { target: { value: 'src\nreports\n' } });
    expect(screen.getByLabelText(/^可直接编辑的路径/)).toHaveValue('src\nreports\n');
    fireEvent.click(screen.getByRole('button', { name: '添加测试命令' }));
    fireEvent.change(screen.getByLabelText('测试 1 的目录'), { target: { value: 'tests' } });
    fireEvent.change(screen.getByLabelText('测试 1 的命令'), { target: { value: 'cargo test --offline' } });
    expect(create).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '创建任务' }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalled());
    expect(create.mock.calls[0][0].requirements.fine_rules).toEqual({ mode: 'task_approved', edit_roots: ['src', 'reports'], test_commands: [{ directory: 'tests', command: 'cargo test --offline' }] });
  });
  it('supports all-ask and keeps that choice in an uncertain retry', async () => {
    const { create, props } = setup(); fill(); toggleRules();
    create.mockRejectedValueOnce(new ApiError('network_error', 'unknown'));
    fireEvent.change(screen.getByLabelText('审批方式'), { target: { value: 'all_ask' } });
    expect(screen.queryByRole('button', { name: '添加测试命令' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '创建任务' }));
    await screen.findByRole('alert'); expect(screen.getByLabelText('审批方式')).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalled());
    expect(create.mock.calls[0][0].requirements.fine_rules).toEqual({ mode: 'all_ask' });
    expect(create.mock.calls[1][0]).toEqual(create.mock.calls[0][0]);
  });
  it('creates with four real requirements, normalized lines and unique IDs', async () => {
    const { create, props } = setup(); fill();
    fireEvent.click(screen.getByRole('button', { name: '创建任务' }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledTimes(1));
    expect(create).toHaveBeenCalledWith({ command_id: expect.stringMatching(/^command-/), task_id: expect.stringMatching(/^task-/), requirements: { goal: '新的研究目标', work_scope: '明确范围', deliverables: ['第一份报告', '第二份报告'], acceptance_criteria: ['有来源', '可复查'], fine_rules: { mode: 'task_approved', edit_roots: ['.'], test_commands: [] } } });
  });
  it('loads a preset into a form without creating anything', () => {
    const { create, props } = setup({ kind: 'create', preset: requirements });
    expect(screen.getByLabelText(/^目标/)).toHaveValue(requirements.goal); expect(create).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '返回' })); expect(props.onClose).toHaveBeenCalled();
  });
  it('revises using the exact base revision and durable version', async () => {
    const { command, props } = setup({ kind: 'revise', task: task({ version: '18446744073709551614' }) });
    fireEvent.change(screen.getByLabelText('修订原因'), { target: { value: '增加对照方法' } });
    fireEvent.change(screen.getByLabelText(/^目标/), { target: { value: '新的目标' } });
    fireEvent.click(screen.getByRole('button', { name: '保存新修订' }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalled());
    expect(command).toHaveBeenCalledWith('task-one', { command_id: expect.any(String), expected_version: '18446744073709551614', action: { type: 'revise', expected_revision: 1, reason: '增加对照方法', requirements: { ...requirements, goal: '新的目标', fine_rules: { mode: 'all_ask' } } } });
  });
  it.each(['pause', 'cancel', 'resume', 'reopen'] as const)('sends only the %s control decision', async action => {
    const current = task({ available_actions: [action] }); const { command, props } = setup({ kind: 'control', task: current, action });
    if (action !== 'resume') fireEvent.change(screen.getByLabelText('操作原因'), { target: { value: '用户决定' } });
    if (action === 'reopen') fireEvent.change(screen.getByLabelText('重新打开到'), { target: { value: 'review' } });
    const names = { pause: '暂停任务', cancel: '取消任务', resume: '恢复任务', reopen: '重新打开任务' };
    fireEvent.click(screen.getByRole('button', { name: names[action] }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalled());
    expect(command.mock.calls[0][1].action).toEqual(action === 'resume' ? { type: action } : action === 'reopen' ? { type: action, destination: 'review', reason: '用户决定' } : { type: action, reason: '用户决定' });
    expect(screen.queryByRole('button', { name: '标记完成' })).not.toBeInTheDocument();
  });
  it('rejects empty logical requirements and whitespace reasons locally', async () => {
    const { create, unmount } = setup();
    fireEvent.submit(screen.getByRole('dialog').querySelector('form')!);
    expect(await screen.findByText('请填写任务目标。')).toBeVisible(); expect(screen.getByLabelText(/^目标/)).toHaveFocus(); expect(create).not.toHaveBeenCalled();
    unmount(); const { command } = setup({ kind: 'control', action: 'pause', task: task() });
    fireEvent.change(screen.getByLabelText('操作原因'), { target: { value: '   ' } });
    fireEvent.submit(screen.getByRole('dialog').querySelector('form')!);
    expect(await screen.findByText('请说明这次变更的原因。')).toBeVisible(); expect(screen.getByLabelText('操作原因')).toHaveFocus(); expect(command).not.toHaveBeenCalled();
  });
  it('preserves a failed draft and explicitly reviews a new version before using it', async () => {
    const { command, getTask } = setup({ kind: 'revise', task: task() });
    command.mockRejectedValueOnce(new ApiError('version_conflict', 'conflict', 409));
    const latest = task({ version: '7', current_revision: { number: 2, reason: '另一个页面', requirements: { ...requirements, goal: '服务器最新目标' } } }); getTask.mockResolvedValue(latest);
    fireEvent.change(screen.getByLabelText(/^目标/), { target: { value: '我的草稿' } }); fireEvent.change(screen.getByLabelText('修订原因'), { target: { value: '我的原因' } });
    fireEvent.click(screen.getByRole('button', { name: '保存新修订' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('其他页面'); expect(screen.getByLabelText(/^目标/)).toHaveValue('我的草稿');
    expect(screen.getByRole('button', { name: '保存新修订' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: /载入最新版本/ }));
    expect(await screen.findByText('服务器最新目标')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '保留当前编辑' }));
    expect(screen.getByLabelText(/^目标/)).toHaveValue('我的草稿'); fireEvent.click(screen.getByRole('button', { name: '保存新修订' }));
    await waitFor(() => expect(command).toHaveBeenCalledTimes(2));
    expect(command.mock.calls[1][1]).toMatchObject({ expected_version: '7', action: { expected_revision: 2, requirements: { goal: '我的草稿' } } });
    expect(command.mock.calls[1][1].command_id).not.toBe(command.mock.calls[0][1].command_id);
  });
  it('keeps new-state restrictions visible instead of silently accepting a conflict', async () => {
    const { command, getTask } = setup({ kind: 'control', action: 'pause', task: task() });
    command.mockRejectedValueOnce(new ApiError('invalid_transition', 'conflict', 409)); getTask.mockResolvedValue(task({ status: 'cancelled', available_actions: [] }));
    fireEvent.change(screen.getByLabelText('操作原因'), { target: { value: '原因' } }); fireEvent.click(screen.getByRole('button', { name: '暂停任务' }));
    fireEvent.click(await screen.findByRole('button', { name: /载入最新版本/ }));
    expect(await screen.findByText(/最新状态不再允许此操作，你的输入仍保留/)).toBeVisible(); expect(screen.queryByText('保留当前编辑')).not.toBeInTheDocument();
  });
  it('locks an ambiguous request and retries the identical payload even across reauthentication', async () => {
    const user = userEvent.setup(); const { create, props, rerender } = setup();
    create.mockRejectedValueOnce(new ApiError('network_error', 'network')).mockRejectedValueOnce(new ApiError('authentication_required', 'auth', 401));
    fill(); fireEvent.click(screen.getByRole('button', { name: '创建任务' }));
    expect(await screen.findByText('尚未确认是否保存成功')).toBeVisible(); expect(screen.getByLabelText(/^目标/)).toBeDisabled();
    await user.keyboard('{Escape}'); expect(props.onClose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(create).toHaveBeenCalledTimes(2));
    rerender(<TaskEditor {...props} connected={false} authenticationRequired/>);
    fireEvent.change(screen.getByLabelText('启动密钥'), { target: { value: 'new-key' } }); fireEvent.click(screen.getByRole('button', { name: '连接' }));
    expect(props.onReconnect).toHaveBeenCalledWith('new-key'); expect(screen.getByLabelText(/^目标/)).toBeDisabled();
    rerender(<TaskEditor {...props}/>); fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalled());
    expect(create.mock.calls[1][0]).toEqual(create.mock.calls[0][0]); expect(create.mock.calls[2][0]).toEqual(create.mock.calls[0][0]);
  });
  it('keeps offline edits and offers connection checks without submitting', () => {
    const { props, rerender, create } = setup(); fill(); rerender(<TaskEditor {...props} connected={false}/>);
    expect(screen.getByRole('button', { name: '创建任务' })).toBeDisabled(); expect(screen.getByLabelText(/^目标/)).toHaveValue('  新的研究目标  ');
    fireEvent.click(screen.getByRole('button', { name: '重新检查连接' })); expect(props.onRefresh).toHaveBeenCalled();
    fireEvent.submit(screen.getByRole('dialog').querySelector('form')!); expect(create).not.toHaveBeenCalled();
  });
  it('reports a failed latest-version read and retains the draft', async () => {
    const { command, getTask, props } = setup({ kind: 'revise', task: task() });
    command.mockRejectedValue(new ApiError('version_conflict', 'conflict', 409)); getTask.mockRejectedValue(new ApiError('network_error', '掉线'));
    fireEvent.change(screen.getByLabelText('修订原因'), { target: { value: '原因' } }); fireEvent.click(screen.getByRole('button', { name: '保存新修订' }));
    fireEvent.click(await screen.findByRole('button', { name: /载入最新版本/ }));
    expect(await screen.findByText('掉线')).toBeVisible(); expect(props.onFailure).toHaveBeenCalledTimes(2); expect(screen.getByLabelText('修订原因')).toHaveValue('原因');
  });
  it('prevents unsupported actions based on available_actions', () => {
    const { command } = setup({ kind: 'control', action: 'resume', task: task({ available_actions: [] }) });
    expect(within(screen.getByRole('dialog')).getByRole('button', { name: '恢复任务' })).toBeDisabled();
    fireEvent.submit(screen.getByRole('dialog').querySelector('form')!); expect(command).not.toHaveBeenCalled();
  });
  it('starts with a readable rules summary and preserves custom fields when collapsed', async () => {
    const { create, props } = setup(); fill();
    const disclosure = screen.getByText('精细模式的工具规则').closest('details')!;
    expect(disclosure).not.toHaveAttribute('open');
    expect(within(disclosure).getByText('按任务规则批准 · 编辑：整个工作区 · 测试逐项确认')).toBeVisible();
    toggleRules();
    fireEvent.change(screen.getByLabelText(/^可直接编辑的路径/), { target: { value: ' src\n reports ' } });
    fireEvent.click(screen.getByRole('button', { name: '添加测试命令' }));
    fireEvent.change(screen.getByLabelText('测试 1 的命令'), { target: { value: 'npm test' } });
    toggleRules();
    expect(disclosure).not.toHaveAttribute('open');
    expect(within(disclosure).getByText('按任务规则批准 · 编辑：src、reports · 测试 1 条')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '创建任务' }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalled());
    expect(create.mock.calls[0][0].requirements.fine_rules).toEqual({ mode: 'task_approved', edit_roots: ['src', 'reports'], test_commands: [{ directory: '.', command: 'npm test' }] });
  });
  it.each([
    ['目标', '请填写任务目标。'], ['工作范围', '请说明工作范围与边界。'],
    ['交付内容', '请填写至少一项交付内容，每行一项。'], ['完成标准', '请填写至少一项可检查的完成标准，每行一项。'],
  ])('locates a blank %s and clears its error after editing', async (label, message) => {
    const { create } = setup(); fill();
    const input = screen.getByLabelText(new RegExp(`^${label}`));
    fireEvent.change(input, { target: { value: '  \n  ' } });
    fireEvent.click(screen.getByRole('button', { name: '创建任务' }));
    expect(await screen.findByRole('alert')).toHaveTextContent(message);
    expect(input).toHaveFocus(); expect(input).toHaveAttribute('aria-invalid', 'true'); expect(input).toHaveAccessibleDescription(message);
    expect(create).not.toHaveBeenCalled();
    fireEvent.change(input, { target: { value: '已填写' } });
    expect(input).not.toHaveAttribute('aria-invalid'); expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });
  it('checks the length of a preset even with browser validation disabled', async () => {
    const { create } = setup({ kind: 'create', preset: { ...requirements, goal: 'a'.repeat(16001) } });
    fireEvent.click(screen.getByRole('button', { name: '创建任务' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('此项最多填写 16000 个字符。');
    expect(screen.getByLabelText(/^目标/)).toHaveFocus(); expect(create).not.toHaveBeenCalled();
  });
  it.each([
    ['edit_roots', '可直接编辑的路径', { mode: 'task_approved', edit_roots: ['../outside'], test_commands: [] }],
    ['test-directory-0', '测试 1 的目录', { mode: 'task_approved', edit_roots: [], test_commands: [{ directory: '', command: 'npm test' }] }],
    ['test-command-0', '测试 1 的命令', { mode: 'task_approved', edit_roots: [], test_commands: [{ directory: '.', command: '' }] }],
  ] as const)('reveals and focuses %s in collapsed fine rules', async (_field, label, rules) => {
    const { create } = setup({ kind: 'create', preset: { ...requirements, fine_rules: JSON.parse(JSON.stringify(rules)) } });
    const disclosure = screen.getByText('精细模式的工具规则').closest('details')!;
    expect(disclosure).not.toHaveAttribute('open');
    fireEvent.click(screen.getByRole('button', { name: '创建任务' }));
    await screen.findByRole('alert'); expect(disclosure).toHaveAttribute('open');
    const input = screen.getByLabelText(new RegExp(`^${label}`));
    expect(input).toHaveFocus(); expect(input).toHaveAttribute('aria-invalid', 'true'); expect(input).toHaveAccessibleDescription();
    expect(create).not.toHaveBeenCalled();
    fireEvent.change(input, { target: { value: label === '测试 1 的命令' ? 'npm test' : '.' } });
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '创建任务' }));
    await waitFor(() => expect(create).toHaveBeenCalledOnce());
  });
  it('keeps legacy revision rules all-ask and locates the required revision reason', async () => {
    const { command } = setup({ kind: 'revise', task: task() });
    expect(screen.getByText('全部工具逐项确认')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '保存新修订' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('请说明这次变更的原因。');
    expect(screen.getByLabelText('修订原因')).toHaveFocus(); expect(command).not.toHaveBeenCalled();
  });
  it('blocks submissions after the workspace changes and keeps the draft', () => {
    const { props, rerender, create } = setup(); fill(); rerender(<TaskEditor {...props} workspaceChanged/>);
    expect(screen.getByRole('button', { name: '创建任务' })).toBeDisabled();
    fireEvent.submit(screen.getByRole('dialog').querySelector('form')!); expect(create).not.toHaveBeenCalled();
    expect(screen.getByLabelText(/^目标/)).toHaveValue('  新的研究目标  ');
  });
  it('blocks even an uncertain retry when the Lab is shutting down', async () => {
    const { props, rerender, create } = setup();
    const activity = { active: true, openExit: vi.fn(), work: vi.fn() };
    // Keep the provider in place so switching activity does not remount the form.
    rerender(<LabActivityContext.Provider value={activity}><TaskEditor {...props}/></LabActivityContext.Provider>);
    fill(); create.mockRejectedValueOnce(new ApiError('network_error', 'unknown'));
    fireEvent.click(screen.getByRole('button', { name: '创建任务' })); await screen.findByText('尚未确认是否保存成功');
    rerender(<LabActivityContext.Provider value={{ ...activity, active: false }}><TaskEditor {...props}/></LabActivityContext.Provider>);
    expect(screen.getByRole('button', { name: '重试原请求' })).toBeDisabled();
    fireEvent.submit(screen.getByRole('dialog').querySelector('form')!); expect(create).toHaveBeenCalledOnce();
  });
});

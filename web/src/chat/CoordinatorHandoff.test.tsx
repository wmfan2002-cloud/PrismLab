import { useState } from 'react';
import { act, fireEvent, render, renderHook, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { LabLifecycleScope } from '../LabLifecycle';
import { instances, project } from '../test/chatFixtures';
import { coordinatorPreview } from '../test/projectEntryFixtures';
import AgentSetup from './AgentSetup';
import CoordinatorHandoff, { HandoffPreviewContent, useCoordinatorSelection } from './CoordinatorHandoff';
import { useCommand, type CommandState } from './useCommand';
import type { CoordinatorPreview, ProjectSnapshot } from './types';
import { selectAgent } from '../test/agentSelect';

const people = [
  { ...instances[1], instance_id: 'old', label: '原主控', availability: 'available' as const },
  { ...instances[1], instance_id: 'next', label: '新主控', version: '2', availability: 'available' as const },
];

function setup(initial: Partial<ProjectSnapshot> = {}) {
  const api = new ApiClient('key');
  const snapshot = project({ version: '5', coordinator: { instance_id: 'old', session_id: 'old-session' }, ...initial });
  vi.spyOn(api, 'nativeProfile').mockResolvedValue({ configured: true, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: true, fine: true, summary_only: true, reason: null } });
  const preview = vi.spyOn(api, 'previewCoordinator').mockResolvedValue(coordinatorPreview());
  const readProject = vi.spyOn(api, 'project').mockResolvedValue({ ...snapshot, version: '6' });
  const save = vi.spyOn(api, 'selectCoordinator').mockImplementation(async (_project, body) => ({ ...snapshot, version: String(Number(body.expected_version) + 1), coordinator: body.instance_id ? { instance_id: body.instance_id, session_id: null } : null, executor_ids: body.executor_ids, mode: body.mode }));
  const send = vi.spyOn(api, 'sendMessage');
  const props = { api, project: snapshot, instances: people, connected: true, onClose: vi.fn(), onSaved: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined), onFailure: vi.fn() };
  const view = render(<AgentSetup {...props}/>);
  return { ...view, api, props, preview, readProject, save, send };
}

function idleCommand(overrides: Partial<CommandState> = {}): CommandState {
  return { execute: vi.fn(), retry: vi.fn(), clear: vi.fn(), busy: false, error: null, uncertain: false, locked: false, conflict: false, ...overrides };
}

function renderHandoffDialog(preview: CoordinatorPreview, options: { initialNote?: string; command?: Partial<CommandState>; canLeaveForRecovery?: boolean; connected?: boolean } = {}) {
  const confirm = vi.fn(); const back = vi.fn(); const reread = vi.fn(); const leaveForRecovery = vi.fn();
  const command = idleCommand(options.command);
  function Harness() {
    const [note, setNote] = useState(options.initialNote ?? '');
    const selection: ReturnType<typeof useCoordinatorSelection> = {
      reading: false, readError: '', preview, note, noteValid: new TextEncoder().encode(note).length <= 16384, setNote,
      prepare: vi.fn(), reread, confirm, canLeaveForRecovery: options.canLeaveForRecovery ?? false, leaveForRecovery, back,
    };
    return <CoordinatorHandoff selection={selection} instances={people} command={command} connected={options.connected ?? true}/>;
  }
  return { ...render(<Harness/>), confirm, back, reread, leaveForRecovery, command };
}

describe('direct zero-modal coordinator switching and roster controls', () => {
  it('switches the coordinator directly in one save without opening a handoff modal or sending messages', async () => {
    const { preview, save, send, props } = setup();
    selectAgent('主控', 'next');
    const submit = screen.getByRole('button', { name: '保存协作选择' });
    await waitFor(() => expect(submit).toBeEnabled());
    fireEvent.click(submit);
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledOnce());
    expect(preview).not.toHaveBeenCalled();
    expect(screen.queryByRole('dialog', { name: '确认主控交接' })).not.toBeInTheDocument();
    expect(save.mock.calls[0][1]).toEqual({ command_id: expect.any(String), expected_version: '5', instance_id: 'next', executor_ids: [], mode: 'fine' });
    expect(send).not.toHaveBeenCalled();
  });

  it('saves a new coordinator together with control mode and selected executors', async () => {
    const { preview, save } = setup();
    selectAgent('主控', 'next');
    await waitFor(() => expect(screen.getByRole('radio', { name: /^自动/ })).toBeEnabled());
    fireEvent.click(screen.getByRole('radio', { name: /^自动/ }));
    fireEvent.click(screen.getByRole('switch', { name: '启用协作助手 原主控' }));
    fireEvent.click(screen.getByRole('switch', { name: '启用协作助手 新主控' }));
    fireEvent.click(screen.getByRole('button', { name: '保存协作选择' }));
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(preview).not.toHaveBeenCalled();
    expect(save.mock.calls[0][1]).toMatchObject({ instance_id: 'next', mode: 'automatic', executor_ids: ['old', 'next'] });
  });

  it('supports removing the coordinator while keeping Automatic mode choosable for direct user operation', async () => {
    const { save } = setup();
    selectAgent('主控', '');
    await waitFor(() => expect(screen.getByRole('radio', { name: /^自动/ })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '保存协作选择' }));
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0][1]).toMatchObject({ instance_id: null, executor_ids: [], mode: 'fine' });
  });

  it('keeps save disabled until dirty and saves same-instance changes without preview or handoff', async () => {
    const { preview, save } = setup();
    const button = screen.getByRole('button', { name: '保存协作选择' });
    await waitFor(() => expect(screen.getByRole('radio', { name: /^自动/ })).toBeEnabled());
    expect(button).toBeDisabled();
    fireEvent.click(screen.getByRole('radio', { name: /^自动/ }));
    await waitFor(() => expect(button).toBeEnabled());
    fireEvent.click(button);
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(preview).not.toHaveBeenCalled();
    expect(save.mock.calls[0][1]).toMatchObject({ instance_id: 'old', executor_ids: [], mode: 'automatic' });
    expect(save.mock.calls[0][1].handoff).toBeUndefined();
  });

  it('lets the same coordinator change only its executors while unfinished work keeps mode locked', async () => {
    // R4 F7: a stopped turn or a failed executor run leaves only finished deliveries behind.
    const { preview, save } = setup({ available_actions: ['edit_executors'], coordinator_lock_reason: '此任务已进入执行或存在未核对的执行边界，尚未完成或取消。', roster_lock_reason: null });
    const button = screen.getByRole('button', { name: '保存协作选择' });
    const executor = screen.getByRole('switch', { name: '启用协作助手 新主控' });
    await waitFor(() => expect(executor).toBeEnabled());
    expect(button).toBeDisabled();
    expect(screen.getByRole('radio', { name: /^自动/ })).toBeDisabled();
    expect(screen.getByRole('radio', { name: /^精细/ })).toBeDisabled();
    expect(within(screen.getByRole('radiogroup', { name: '运行模式' })).getByText('此任务已进入执行或存在未核对的执行边界，尚未完成或取消。')).toBeVisible();
    fireEvent.click(executor);
    await waitFor(() => expect(button).toBeEnabled());
    fireEvent.click(button);
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0][1]).toEqual({ command_id: expect.any(String), expected_version: '5', instance_id: 'old', executor_ids: ['next'], mode: 'fine' });
    expect(preview).not.toHaveBeenCalled();
  });

  it('keeps the executors locked and says why while input still waits for the coordinator', async () => {
    const reason = '原主控仍有尚未处理的用户输入或反馈。';
    const { save } = setup({ available_actions: [], coordinator_lock_reason: reason, roster_lock_reason: reason });
    const executor = screen.getByRole('switch', { name: '启用协作助手 新主控' });
    expect(executor).toBeDisabled();
    expect(within(screen.getByRole('group', { name: '执行者' })).getByText(reason)).toBeVisible();
    expect(screen.getByRole('button', { name: '保存协作选择' })).toBeDisabled();
    fireEvent.click(executor);
    expect(save).not.toHaveBeenCalled();
  });

  it('preserves the chosen coordinator through a version conflict and saves with the refreshed revision', async () => {
    const { save, readProject } = setup();
    save.mockRejectedValueOnce(new ApiError('version_conflict', '任务已经修订', 409));
    selectAgent('主控', 'next');
    await waitFor(() => expect(screen.getByRole('button', { name: '保存协作选择' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '保存协作选择' }));
    await screen.findByText('任务已经修订');
    expect(screen.getByRole('button', { name: '保存协作选择' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' }));
    await waitFor(() => expect(readProject).toHaveBeenCalledOnce());
    await waitFor(() => expect(screen.getByRole('button', { name: '保存协作选择' })).toBeEnabled());
    expect(screen.getByLabelText('主控')).toHaveAttribute('data-value', 'next');
    fireEvent.click(screen.getByRole('button', { name: '保存协作选择' }));
    await waitFor(() => expect(save).toHaveBeenCalledTimes(2));
    expect(save.mock.calls[1][1]).toMatchObject({ expected_version: '6', instance_id: 'next' });
    expect(save.mock.calls[1][1].command_id).not.toBe(save.mock.calls[0][1].command_id);
  });

  it('freezes an uncertain switch and retries the exact same command without creating a duplicate', async () => {
    const { save, props } = setup();
    save.mockRejectedValueOnce(new ApiError('network_error', '交接结果未知'));
    selectAgent('主控', 'next');
    await waitFor(() => expect(screen.getByRole('button', { name: '保存协作选择' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '保存协作选择' }));
    await screen.findByText('交接结果未知');
    expect(screen.getByLabelText('主控')).toBeDisabled();
    expect(screen.getByRole('button', { name: '返回' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '关闭对话框' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledOnce());
    expect(save).toHaveBeenCalledTimes(2);
    expect(save.mock.calls[1]).toEqual(save.mock.calls[0]);
  });

  it('retries an uncertain coordinator switch and refresh-prepared switch using the renewed client after 401', async () => {
    const first = new ApiClient('old');
    const renewed = new ApiClient('new');
    const snapshot = project({ version: '5', coordinator: { instance_id: 'old', session_id: 'old-session' } });
    const nextProject = { ...snapshot, version: '6', coordinator: { instance_id: 'next', session_id: null } };
    vi.spyOn(first, 'nativeProfile').mockResolvedValue({ configured: true, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: true, fine: true, summary_only: true, reason: null } });
    vi.spyOn(renewed, 'nativeProfile').mockResolvedValue({ configured: true, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: true, fine: true, summary_only: true, reason: null } });
    const before = vi.spyOn(first, 'selectCoordinator')
      .mockRejectedValueOnce(new ApiError('network_error', '交接结果未知'))
      .mockRejectedValueOnce(new ApiError('authentication_required', '密钥失效', 401));
    const after = vi.spyOn(renewed, 'selectCoordinator').mockResolvedValue(nextProject);
    const onSaved = vi.fn();
    const view = render(
      <LabLifecycleScope api={first}>
        <AgentSetup api={first} project={snapshot} instances={people} connected onClose={vi.fn()} onSaved={onSaved} onRefresh={vi.fn().mockResolvedValue(undefined)} onFailure={vi.fn()}/>
      </LabLifecycleScope>,
    );
    selectAgent('主控', 'next');
    await waitFor(() => expect(screen.getByRole('button', { name: '保存协作选择' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '保存协作选择' }));
    await screen.findByText('交接结果未知');
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await screen.findByText('密钥失效');
    view.rerender(
      <LabLifecycleScope api={renewed}>
        <AgentSetup api={renewed} project={snapshot} instances={people} connected onClose={vi.fn()} onSaved={onSaved} onRefresh={vi.fn().mockResolvedValue(undefined)} onFailure={vi.fn()}/>
      </LabLifecycleScope>,
    );
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(onSaved).toHaveBeenCalledWith(nextProject));
    expect(before.mock.calls[1]).toEqual(before.mock.calls[0]);
    expect(after.mock.calls[0]).toEqual(before.mock.calls[0]);

    const hookFirst = new ApiClient('old-refresh');
    const hookRenewed = new ApiClient('new-refresh');
    const refreshProject = vi.spyOn(hookFirst, 'project').mockResolvedValue({ ...snapshot, version: '8' });
    const hookBefore = vi.spyOn(hookFirst, 'selectCoordinator')
      .mockRejectedValueOnce(new ApiError('network_error', '连接中断'))
      .mockRejectedValueOnce(new ApiError('authentication_required', '密钥失效', 401));
    const hookRenewedProject = vi.spyOn(hookRenewed, 'project');
    const hookAfter = vi.spyOn(hookRenewed, 'selectCoordinator').mockResolvedValue({ ...nextProject, version: '9' });
    const hookSaved = vi.fn();
    const { result, rerender } = renderHook(
      ({ client }) => {
        const command = useCommand(vi.fn());
        const selection = useCoordinatorSelection({ api: client, project: snapshot, connected: true, command, onSaved: hookSaved, onFailure: vi.fn(), onLeaveForRecovery: vi.fn() });
        return { command, selection };
      },
      { initialProps: { client: hookFirst } },
    );
    act(() => { result.current.selection.prepare({ instance_id: 'next', executor_ids: [], mode: 'fine' }, { refresh: true }); });
    await waitFor(() => expect(result.current.command.uncertain).toBe(true));
    await act(async () => { await result.current.command.retry(); });
    expect(result.current.command.error?.status).toBe(401);
    rerender({ client: hookRenewed });
    await act(async () => { await result.current.command.retry(); });
    expect(refreshProject).toHaveBeenCalledOnce();
    expect(hookRenewedProject).not.toHaveBeenCalled();
    expect(hookBefore.mock.calls[1]).toEqual(hookBefore.mock.calls[0]);
    expect(hookAfter.mock.calls[0]).toEqual(hookBefore.mock.calls[0]);
    expect(hookSaved).toHaveBeenCalledWith({ ...nextProject, version: '9' });
  });
});

describe('handoff preview and recovery presentation', () => {
  it('renders transferable task effects, preserved tasks, selection summary and note input', () => {
    const preview = coordinatorPreview({ mode: 'automatic', executor_ids: ['old', 'next'] });
    const { confirm } = renderHandoffDialog(preview);
    expect(screen.getByRole('dialog', { name: '确认主控交接' })).toBeVisible();
    expect(screen.getByText('控制模式：自动模式 · 执行者：原主控、新主控')).toBeVisible();
    expect(screen.getByText('尚未开工的核查')).toBeVisible();
    expect(screen.getByText(/撤回尚未使用的授权/)).toBeVisible();
    expect(screen.getByText(/撤回尚未开工的派发/)).toBeVisible();
    fireEvent.click(screen.getByText('另有 1 项任务保留原归属'));
    expect(screen.getByText(/已完成的材料整理 · r1/)).toBeVisible();
    expect(screen.getByText(preview.summary)).not.toBeVisible();
    fireEvent.click(screen.getByText('系统生成的完整交接记录'));
    expect(screen.getByText(preview.summary)).toBeVisible();
    expect(within(screen.getByText('系统生成的完整交接记录').closest('details')!).queryByRole('textbox')).not.toBeInTheDocument();
    fireEvent.change(screen.getByRole('textbox', { name: /交接补充/ }), { target: { value: '先核查新的资料来源' } });
    fireEvent.click(screen.getByRole('button', { name: '确认更换主控' }));
    expect(confirm).toHaveBeenCalledOnce();
  });

  it.each(['task_in_progress', 'pending_question', 'pending_approval', 'unresolved_execution'] as const)('exposes %s blockers with technical details and blocks confirmation', code => {
    const preview = coordinatorPreview({ blockers: [{ code, task_id: 'unstarted', run_id: 'busy-run', detail: '该工作尚未结束，请先核对' }] });
    const { confirm, reread } = renderHandoffDialog(preview);
    expect(screen.getByText('该工作尚未结束，请先核对')).toBeVisible();
    expect(screen.getAllByText('尚未开工的核查').length).toBeGreaterThan(0);
    expect(screen.getByText('busy-run')).not.toBeVisible();
    fireEvent.click(screen.getByText('busy-run').closest('details')!.querySelector('summary')!);
    expect(screen.getByText('busy-run')).toBeVisible();
    expect(screen.getByRole('button', { name: '确认更换主控' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重新预览' }));
    expect(reread).toHaveBeenCalledOnce();
    expect(confirm).not.toHaveBeenCalled();
  });

  it('rejects a handoff note exceeding 16 KiB and formats direct user mode cleanly', () => {
    const preview = coordinatorPreview({ to: null, tasks: [], summary: '改由用户直接派发与验收。' });
    const { confirm } = renderHandoffDialog(preview);
    expect(screen.getByText('不设主控 · 用户直接操作')).toBeVisible();
    fireEvent.change(screen.getByRole('textbox', { name: /交接补充/ }), { target: { value: '中'.repeat(5500) } });
    expect(screen.getByRole('button', { name: '确认更换主控' })).toBeDisabled();
    expect(screen.getByRole('alert')).toHaveTextContent('16 KiB');
    expect(confirm).not.toHaveBeenCalled();
  });

  it('offers leaving to inspect the old session only when handoff recovery is persisted', () => {
    const preview = coordinatorPreview();
    const first = renderHandoffDialog(preview, { command: { locked: true, uncertain: true, error: new ApiError('storage_error', '恢复记录写入回执未知', 500) }, canLeaveForRecovery: false });
    expect(screen.queryByRole('button', { name: '核对原生会话' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '关闭对话框' })).toBeDisabled();
    first.unmount();

    const second = renderHandoffDialog(preview, { command: { locked: true, uncertain: true, error: new ApiError('storage_error', '恢复记录写入回执未知', 500) }, canLeaveForRecovery: true });
    expect(screen.getByRole('button', { name: '确认更换主控' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '核对原生会话' }));
    expect(second.leaveForRecovery).toHaveBeenCalledOnce();
  });

  it('renders HandoffPreviewContent standalone with no-executor summary', () => {
    render(<HandoffPreviewContent preview={coordinatorPreview()} instances={people} note="补充说明" onNoteChange={vi.fn()} disabled/>);
    expect(screen.getByText('控制模式：精细模式 · 执行者：未选择')).toBeVisible();
    expect(screen.getByRole('textbox', { name: /交接补充/ })).toHaveValue('补充说明');
    expect(screen.getByRole('textbox', { name: /交接补充/ })).toBeDisabled();
  });
});

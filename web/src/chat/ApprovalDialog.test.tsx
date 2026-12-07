import { useState } from 'react';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { LabLifecycleScope } from '../LabLifecycle';
import { instances, project } from '../test/chatFixtures';
import { executionPreview, plan } from '../test/customizationFixtures';
import { requirements } from '../test/fixtures';
import { preview as dispatchPreview, selection } from '../execution/testSupport';
import ApprovalDialog from './ApprovalDialog';
import type { Approval, ProjectSnapshot } from './types';

function approval(overrides: Partial<Approval> = {}): Approval {
  return { id: 'approval-configured', task_id: 'task-one', instance_id: 'claude-one', kind: 'dispatch', summary: '派发本次证据核查', allow_available: true, deny_available: true,
    requirements, proposed_configuration: { instance_version: '1', mode: 'fine' }, execution_state: 'awaiting_confirmation',
    execution_preview: executionPreview({ instance_id: 'claude-one', expected_configuration: { instance_version: '1', mode: 'fine' }, model: { kind: 'explicit', source: 'task', id: 'approved-model' }, tools: { strategy: 'claude_fine_restricted', builtin_tools: ['Read'], external_mcp: 'disabled', skills: 'disabled', selection_supported: true } }), ...overrides };
}
function governedApproval(overrides: Partial<Approval> = {}): Approval { return approval({ execution_preview: null, proposed_configuration: null, dispatch_preview: dispatchPreview(), proposed_selection: selection(), ...overrides }); }
function Harness({ api, record, pending = record, connected = true, onSaved = vi.fn(), onClose = vi.fn(), onTaskManagement = vi.fn(), onReconnect = vi.fn() }: {
  api: ApiClient; record: Approval; pending?: Approval | null; connected?: boolean; onSaved?: (project: ProjectSnapshot) => void;
  onClose?: () => void; onTaskManagement?: (id: string) => void; onReconnect?: (token: string) => void;
}) {
  const [latest, setLatest] = useState<ProjectSnapshot | null>(null);
  return <LabLifecycleScope api={api} onReconnect={onReconnect}><ApprovalDialog api={api} project={latest ?? project({ pending_approvals: pending ? [pending] : [] })} approval={record} instances={instances} connected={connected} onClose={onClose} onSaved={onSaved} onSnapshot={setLatest} onFailure={vi.fn()} onTaskManagement={onTaskManagement}/></LabLifecycleScope>;
}

describe('configured coordinator approval', () => {
  it.each(['configured', 'dispatch', 'revision'])('only retries the original saved %s denial after a page reload', async kind => {
    const api = new ApiClient('key'); const decide = vi.spyOn(api, 'decide').mockResolvedValue(project());
    const record = approval({ ...(kind === 'configured' ? {} : { kind, execution_preview: null, proposed_configuration: null }), recorded_decision: 'deny', allow_available: false });
    render(<Harness api={api} record={record}/>);
    expect(screen.getByText('拒绝已保存。重试仅补送原拒绝通知，不会批准或执行此请求。')).toBeVisible();
    expect(screen.getByRole('button', { name: '批准此请求' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试原拒绝' }));
    await waitFor(() => expect(decide).toHaveBeenCalledWith('project-research', record.id, { command_id: expect.any(String), decision: 'deny' }));
  });
  it('shows ordinary task rules and approves without inventing a template configuration', async () => {
    const api = new ApiClient('key'); const decide = vi.spyOn(api, 'decide').mockResolvedValue(project());
    const record = approval({ execution_preview: null, proposed_configuration: null, requirements: { ...requirements, fine_rules: { mode: 'task_approved', edit_roots: ['src'], test_commands: [{ directory: 'tests', command: 'cargo test --offline' }] } } });
    render(<Harness api={api} record={record}/>);
    expect(screen.getByText('精细工具规则')).toBeVisible(); expect(screen.getByText('cargo test --offline')).toBeVisible();
    expect(screen.queryByRole('region', { name: '本次派发配置预览' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '批准此请求' }));
    await waitFor(() => expect(decide).toHaveBeenCalledWith('project-research', record.id, { command_id: expect.any(String), decision: 'allow' }));
  });
  it('shows rules for a same-Run revision and cannot deny its committed authorization', () => {
    const record = approval({ kind: 'revision', execution_preview: null, proposed_configuration: null, execution_state: 'authorization_committed', deny_available: false, requirements: { ...requirements, fine_rules: { mode: 'all_ask' } } });
    render(<Harness api={new ApiClient('key')} record={record}/>);
    expect(screen.getByText('所有工具逐项确认。')).toBeVisible();
    expect(screen.getByRole('button', { name: '拒绝' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '继续派发' })).toBeEnabled();
  });
  it('auto-syncs safe configuration refreshes through polling and requires an explicit review when commitment changes', async () => {
    const api = new ApiClient('key'); const record = approval();
    const refreshed = approval({ execution_preview: executionPreview({ instance_id: 'claude-one', expected_configuration: { instance_version: '2', mode: 'automatic' }, model: { kind: 'explicit', id: 'new-model', source: 'instance' } }) });
    const changed = approval({ summary: '派发修改后的证据核查', execution_preview: executionPreview({ instance_id: 'claude-one', expected_configuration: { instance_version: '3', mode: 'automatic' }, model: { kind: 'explicit', id: 'changed-model', source: 'instance' } }) });
    const decide = vi.spyOn(api, 'decide').mockResolvedValue(project()); vi.spyOn(api, 'project').mockResolvedValue(project({ version: '3', pending_approvals: [changed] }));
    const view = render(<Harness api={api} record={record}/>); expect(screen.getByText(/实例 v1 · 精细模式/)).toBeVisible(); expect(screen.getByText(/approved-model/)).toBeVisible(); expect(screen.getByText('内置工具：Read')).toBeVisible(); expect(screen.getByText(/本次运行：最多 3 轮/)).toBeVisible();
    view.rerender(<Harness api={api} record={record} pending={refreshed}/>);
    expect(await screen.findByText(/实例 v2 · 自动模式/)).toBeVisible(); expect(screen.getByText(/new-model/)).toBeVisible(); expect(screen.getByRole('button', { name: '批准此请求' })).toBeEnabled();
    view.rerender(<Harness api={api} record={record} pending={changed}/>); expect(screen.getByRole('button', { name: '批准此请求' })).toBeDisabled(); expect(screen.getByText(/new-model/)).toBeVisible(); expect(screen.queryByText(/changed-model/)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重新预览' })); expect(await screen.findByText(/实例 v3 · 自动模式/)).toBeVisible(); expect(screen.getByText(/changed-model/)).toBeVisible();
    // The text commits before the passive effect transfers focus. Wait for
    // that accessibility behavior, not only for its preceding DOM update.
    await waitFor(() => expect(screen.getByRole('region', { name: '本次派发配置预览' }).parentElement).toHaveFocus());
    fireEvent.click(screen.getByRole('button', { name: '批准此请求' })); await waitFor(() => expect(decide).toHaveBeenCalledWith('project-research', record.id, { command_id: expect.any(String), decision: 'allow', expected_configuration: { instance_version: '3', mode: 'automatic' } }));
  });
  it('focuses only the completed explicit review and does not steal focus on a later poll', async () => {
    const api = new ApiClient('key'); const record = approval();
    const changed = approval({ summary: '派发本次证据核查（修订 2）', execution_preview: executionPreview({ instance_id: 'claude-one', expected_configuration: { instance_version: '2', mode: 'automatic' } }) });
    const newer = approval({ summary: '派发本次证据核查（修订 3）', execution_preview: executionPreview({ instance_id: 'claude-one', expected_configuration: { instance_version: '3', mode: 'automatic' } }) });
    let resolve!: (snapshot: ProjectSnapshot) => void;
    const response = new Promise<ProjectSnapshot>(done => { resolve = done; });
    const read = vi.spyOn(api, 'project').mockReturnValue(response);
    const onSnapshot = vi.fn(); const noop = vi.fn();
    const dialog = (pending: Approval) => <LabLifecycleScope api={api}><ApprovalDialog api={api} project={project({ pending_approvals: [pending] })} approval={record} instances={instances} connected onClose={noop} onSaved={noop} onSnapshot={onSnapshot} onFailure={noop} onTaskManagement={noop}/></LabLifecycleScope>;
    const view = render(dialog(changed));
    expect(screen.getByRole('button', { name: '关闭对话框' })).toHaveFocus();
    const preview = screen.getByRole('region', { name: '本次派发配置预览' }).parentElement!;
    const review = screen.getByRole('button', { name: '重新预览' });
    review.focus(); fireEvent.click(review);
    expect(screen.getByRole('button', { name: '正在读取…' })).toBeDisabled();
    expect(preview).not.toHaveFocus(); expect(screen.getByText(/实例 v1 · 精细模式/)).toBeVisible();
    const snapshot = project({ version: '2', pending_approvals: [changed] });
    await act(async () => { resolve(snapshot); await response; });
    expect(onSnapshot).toHaveBeenCalledWith(snapshot);
    expect(screen.getByText(/实例 v2 · 自动模式/)).toBeVisible(); expect(preview).toHaveFocus();
    const deny = screen.getByRole('button', { name: '拒绝' }); deny.focus();
    view.rerender(dialog(newer));
    expect(deny).toHaveFocus(); expect(screen.getByText(/实例 v2 · 自动模式/)).toBeVisible();
    expect(screen.queryByText(/实例 v3 · 自动模式/)).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '批准此请求' })).toBeDisabled(); expect(read).toHaveBeenCalledTimes(1);
  });
  it('retains a configuration conflict through failed reads, then confirms a newly viewed configuration with a new command', async () => {
    const api = new ApiClient('key'); const record = approval(); const changed = approval({ summary: '派发变更后的证据核查', execution_preview: { ...record.execution_preview!, expected_configuration: { instance_version: '4', mode: 'fine' } } });
    const decide = vi.spyOn(api, 'decide').mockRejectedValueOnce(new ApiError('configuration_changed', '实例配置已改变', 409)).mockResolvedValue(project());
    vi.spyOn(api, 'project')
      .mockResolvedValueOnce(project({ version: '4', pending_approvals: [changed] }))
      .mockRejectedValueOnce(new ApiError('network_error', '预览读取失败'))
      .mockResolvedValue(project({ version: '4', pending_approvals: [changed] }));
    render(<Harness api={api} record={record}/>); fireEvent.click(screen.getByRole('button', { name: '批准此请求' })); await screen.findByText('实例配置已改变'); expect(screen.getByRole('button', { name: '批准此请求' })).toBeDisabled(); expect(screen.getByRole('button', { name: '拒绝' })).toBeEnabled();
    fireEvent.click(screen.getByRole('button', { name: '重新预览' })); await screen.findByText('预览没有载入，请重试。'); expect(screen.getByRole('button', { name: '批准此请求' })).toBeDisabled(); expect(screen.getByText(/实例 v1 · 精细模式/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '重新预览' })); await screen.findByText(/实例 v4 · 精细模式/); fireEvent.click(screen.getByRole('button', { name: '批准此请求' })); await waitFor(() => expect(decide).toHaveBeenCalledTimes(2));
    expect(decide.mock.calls[1][2]).toMatchObject({ expected_configuration: { instance_version: '4', mode: 'fine' } }); expect(decide.mock.calls[1][2].command_id).not.toBe(decide.mock.calls[0][2].command_id);
  });
  it('retries the exact unknown approval after authentication renewal even when a newer configuration is observed', async () => {
    const api = new ApiClient('old'); const renewed = new ApiClient('new'); const record = approval(); const changed = approval({ execution_preview: { ...record.execution_preview!, expected_configuration: { instance_version: '7', mode: 'fine' } } });
    const before = vi.spyOn(api, 'decide').mockRejectedValueOnce(new ApiError('network_error', '结果未知')).mockRejectedValueOnce(new ApiError('authentication_required', '密钥失效', 401)); const after = vi.spyOn(renewed, 'decide').mockResolvedValue(project()); const saved = vi.fn(); const reconnect = vi.fn(); const close = vi.fn();
    const view = render(<Harness api={api} record={record} onSaved={saved} onReconnect={reconnect} onClose={close}/>); fireEvent.click(screen.getByRole('button', { name: '批准此请求' })); await screen.findByText('尚未确认请求结果'); expect(screen.getByRole('button', { name: '关闭对话框' })).toBeDisabled(); fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' }); expect(close).not.toHaveBeenCalled();
    view.rerender(<Harness api={api} record={record} pending={changed} connected={false} onSaved={saved} onReconnect={reconnect}/>); expect(screen.getByRole('button', { name: '重新预览' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await screen.findByLabelText('启动密钥'); fireEvent.change(screen.getByLabelText('启动密钥'), { target: { value: 'new' } }); fireEvent.click(screen.getByRole('button', { name: '更新连接密钥' })); expect(reconnect).toHaveBeenCalledWith('new');
    view.rerender(<Harness api={renewed} record={record} pending={null} onSaved={saved} onReconnect={reconnect}/>); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(saved).toHaveBeenCalled()); expect(before.mock.calls[1]).toEqual(before.mock.calls[0]); expect(after.mock.calls[0]).toEqual(before.mock.calls[0]);
  });
  it.each(['missing_preview', 'missing_requirements', 'blocked'])('keeps %s configuration non-executable while allowing an explicit denial', async kind => {
    const record = approval(kind === 'missing_preview' ? { execution_preview: null } : kind === 'missing_requirements' ? { requirements: null } : { execution_preview: executionPreview({ available: false, blockers: [{ code: 'dependency_unsatisfied', message: '上游尚未验收' }] }) });
    const api = new ApiClient('key'); const decide = vi.spyOn(api, 'decide').mockResolvedValue(project()); render(<Harness api={api} record={record}/>); expect(screen.getByRole('button', { name: '批准此请求' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '拒绝' })); await waitFor(() => expect(decide).toHaveBeenCalled()); expect(decide.mock.calls[0][2]).toEqual({ command_id: expect.any(String), decision: 'deny' });
  });
  it('shows each preview blocker once without removing authorization guidance or approval guards', () => {
    const blockers = [{ code: 'authorization_required', message: '需明确授权沿用原生配置及调用模型后才能启动' }, { code: 'project_paused', message: '项目已暂停，请先恢复推进' }];
    const record = approval({ execution_preview: executionPreview({ available: false, blockers }), allow_available: false }); render(<Harness api={new ApiClient('key')} record={record}/>);
    for (const blocker of blockers) expect(screen.getAllByText(blocker.message)).toHaveLength(1);
    expect(screen.getByRole('button', { name: '批准此请求' })).toBeDisabled(); expect(screen.getByRole('button', { name: '拒绝' })).toBeEnabled(); expect(screen.getByRole('button', { name: '重新预览' })).toBeEnabled();
  });
  it('explains an already committed authorization, blocks false denial and continues only the original grant', async () => {
    const api = new ApiClient('key'); const record = approval({ execution_state: 'authorization_committed', deny_available: false }); const decide = vi.spyOn(api, 'decide').mockResolvedValue(project()); const manage = vi.fn(); render(<Harness api={api} record={record} onTaskManagement={manage}/>);
    expect(screen.getByText('此请求的授权已生效，派发尚待完成')).toBeVisible(); expect(screen.getByRole('button', { name: '拒绝' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '查看任务' })); expect(manage).toHaveBeenCalledWith('task-one'); fireEvent.click(screen.getByRole('button', { name: '继续派发' })); await waitFor(() => expect(decide).toHaveBeenCalled()); expect(decide.mock.calls[0][2].expected_configuration).toEqual(record.execution_preview!.expected_configuration);
  });
  it('shows a long Lab tool request field by field in a scrollable region, and only denial beyond the bounded size', () => {
    // A native Lab tool approval: no task configuration, the service summary is the whole display.
    const rationale = '核对了每项证据。\n'.repeat(120);
    const long = approval({ kind: 'mcp__prismlab__lab_review', summary: `评审提交（mcp__prismlab__lab_review）\n结论：accepted\n理由：${rationale}逐项评估：（无）`, requirements: undefined, proposed_configuration: undefined, execution_state: undefined, execution_preview: undefined });
    const view = render(<Harness api={new ApiClient('key')} record={long}/>);
    const region = screen.getByRole('region', { name: '请求内容' });
    expect(region).toHaveClass('approval-summary'); expect(region).toHaveAttribute('tabindex', '0');
    expect(region.textContent).toBe(long.summary); expect(screen.getByRole('button', { name: '批准此请求' })).toBeEnabled(); view.unmount();
    const oversized = approval({ ...long, summary: 'mcp__prismlab__lab_review：请求参数共 20000 字节，超过 Lab 工具审批的 16 KiB 完整展示上限，无法完整展示，只能拒绝。请要求 Agent 精简或拆分后重新请求。', allow_available: false });
    render(<Harness api={new ApiClient('key')} record={oversized}/>);
    expect(screen.getByRole('region', { name: '请求内容' })).toHaveTextContent('超过 Lab 工具审批的 16 KiB 完整展示上限');
    expect(screen.getByRole('button', { name: '批准此请求' })).toBeDisabled(); expect(screen.getByRole('button', { name: '拒绝' })).toBeEnabled();
  });
  it('stops when refreshed state no longer contains the pending request', async () => {
    const api = new ApiClient('key'); const record = approval({ execution_preview: null }); vi.spyOn(api, 'project').mockResolvedValue(project()); const decide = vi.spyOn(api, 'decide'); const close = vi.fn(); render(<Harness api={api} record={record} onClose={close}/>);
    fireEvent.click(screen.getByRole('button', { name: '重新预览' })); await screen.findByText('此请求已不再等待批准，请关闭并查看最新状态。'); expect(screen.getByRole('button', { name: '拒绝' })).toBeDisabled(); expect(screen.getByRole('button', { name: '批准此请求' })).toBeDisabled(); expect(decide).not.toHaveBeenCalled(); fireEvent.click(screen.getByRole('button', { name: '关闭对话框' })); expect(close).toHaveBeenCalled();
  });
});

describe('governed coordinator approval', () => {
  it('displays the exact rule selection, model, tools and skipped candidates and sends the complete selection', async () => {
    const api = new ApiClient('key'); const decide = vi.spyOn(api, 'decide').mockResolvedValue(project()); const record = governedApproval();
    render(<Harness api={api} record={record}/>); expect(screen.getByRole('region', { name: '本次派发预览' })).toBeVisible(); expect(screen.getByText(/chosen-model/)).toBeVisible(); expect(screen.getByText('内置工具：Read、Edit')).toBeVisible(); expect(screen.getByText(/任务策略 v3 · 规则 v4/)).toBeVisible(); expect(screen.getByText('获准的第一位可用备选')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '批准此请求' })); await waitFor(() => expect(decide).toHaveBeenCalledOnce());
    expect(decide.mock.calls[0]).toEqual(['project-research', record.id, { command_id: expect.any(String), decision: 'allow', expected_selection: selection() }]);
  });
  it.each(['missing_preview', 'missing_selection', 'different_selection', 'missing_requirements', 'common_blocked', 'needs_check'] as const)('keeps %s governance unapproved while allowing denial', async kind => {
    const change: Partial<Approval> = kind === 'missing_preview' ? { dispatch_preview: null }
      : kind === 'missing_selection' ? { proposed_selection: null }
      : kind === 'different_selection' ? { proposed_selection: selection({ policy_version: '8' }) }
      : kind === 'missing_requirements' ? { requirements: null }
      : { dispatch_preview: dispatchPreview({ status: kind, blockers: [{ code: 'blocked', message: '服务端尚未确认可执行' }] }) };
    const api = new ApiClient('key'); const decide = vi.spyOn(api, 'decide').mockResolvedValue(project()); render(<Harness api={api} record={governedApproval(change)}/>);
    expect(screen.getByRole('button', { name: '批准此请求' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '拒绝' })); await waitFor(() => expect(decide).toHaveBeenCalled()); expect(decide.mock.calls[0][2]).toEqual({ command_id: expect.any(String), decision: 'deny' });
  });
  it('does not replace a frozen proposal on a poll; explicit refresh explains why a new proposal is required', async () => {
    const api = new ApiClient('key'); const record = governedApproval(); const blocked = governedApproval({ allow_available: false, dispatch_preview: dispatchPreview({ status: 'common_blocked', blockers: [{ code: 'configuration_changed', message: '规则或助手配置已变化，原选择不再有效' }] }) });
    const decide = vi.spyOn(api, 'decide').mockResolvedValue(project()); vi.spyOn(api, 'project').mockResolvedValue(project({ pending_approvals: [blocked] }));
    const view = render(<Harness api={api} record={record}/>); view.rerender(<Harness api={api} record={record} pending={blocked}/>); expect(screen.getByRole('button', { name: '批准此请求' })).toBeDisabled(); expect(screen.getByText(/chosen-model/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '重新预览' })); await screen.findByText(/原选择已失效/); expect(screen.getByRole('button', { name: '批准此请求' })).toBeDisabled(); expect(screen.getAllByText('规则或助手配置已变化，原选择不再有效')).toHaveLength(1);
    fireEvent.click(screen.getByRole('button', { name: '拒绝' })); await waitFor(() => expect(decide).toHaveBeenCalled()); expect(decide.mock.calls[0][2].decision).toBe('deny');
  });
  it('compares full selection details, not only the instance version, before another confirmation', async () => {
    const api = new ApiClient('key'); const record = governedApproval(); const nextSelection = selection({ tools: { ...selection().tools, builtin_tools: ['Read'] } });
    const changed = governedApproval({ dispatch_preview: dispatchPreview({ selection: nextSelection }), proposed_selection: nextSelection }); const view = render(<Harness api={api} record={record}/>);
    view.rerender(<Harness api={api} record={record} pending={changed}/>); expect(screen.getByRole('button', { name: '批准此请求' })).toBeDisabled(); expect(screen.getByText('内置工具：Read、Edit')).toBeVisible();
  });
  it('holds the full original governed approval through an ambiguous result and authentication renewal', async () => {
    const first = new ApiClient('old'); const next = new ApiClient('new'); const record = governedApproval();
    const before = vi.spyOn(first, 'decide').mockRejectedValueOnce(new ApiError('network_error', '结果未知')).mockRejectedValueOnce(new ApiError('authentication_required', '密钥失效', 401)); const after = vi.spyOn(next, 'decide').mockResolvedValue(project()); const saved = vi.fn(); const reconnect = vi.fn();
    const view = render(<Harness api={first} record={record} onSaved={saved} onReconnect={reconnect}/>); fireEvent.click(screen.getByRole('button', { name: '批准此请求' })); await screen.findByRole('alert');
    view.rerender(<Harness api={first} record={record} connected={false} onSaved={saved} onReconnect={reconnect}/>); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await screen.findByLabelText('启动密钥'); fireEvent.change(screen.getByLabelText('启动密钥'), { target: { value: 'new' } }); fireEvent.click(screen.getByRole('button', { name: '更新连接密钥' })); expect(reconnect).toHaveBeenCalledWith('new');
    view.rerender(<Harness api={next} record={record} pending={null} onSaved={saved} onReconnect={reconnect}/>); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(saved).toHaveBeenCalled()); expect(after.mock.calls[0]).toEqual(before.mock.calls[0]); expect(after.mock.calls[0][2].expected_selection).toEqual(selection());
  });
  it('continues only a committed frozen selection and directs replacement to exact authorization withdrawal', async () => {
    const api = new ApiClient('key'); const decide = vi.spyOn(api, 'decide').mockResolvedValue(project()); const manage = vi.fn(); const record = governedApproval({ execution_state: 'authorization_committed', deny_available: false });
    render(<Harness api={api} record={record} onTaskManagement={manage}/>); expect(screen.getByText(/任务管理撤回这次授权/)).toBeVisible(); expect(screen.getByRole('button', { name: '拒绝' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '查看任务' })); expect(manage).toHaveBeenCalledWith('task-one');
    fireEvent.click(screen.getByRole('button', { name: '继续派发' })); await waitFor(() => expect(decide).toHaveBeenCalled()); expect(decide.mock.calls[0][2].expected_selection).toEqual(record.proposed_selection);
  });
});

describe('approval keyboard guard', () => {
  it('swallows the Enter that lands on the approve button the moment the dialog opens', () => {
    const api = new ApiClient('key'); const decide = vi.spyOn(api, 'decide').mockResolvedValue(project());
    render(<Harness api={api} record={approval()}/>);
    const approve = screen.getByRole('button', { name: '批准此请求' });
    expect(fireEvent.keyDown(approve, { key: 'Enter' })).toBe(false);
    expect(decide).not.toHaveBeenCalled();
    expect(screen.getByRole('status')).toHaveTextContent('按键已忽略，请核对后再批准。');
  });
  it('keeps treating a held Enter as one stray press after the guard window, while a click still approves', async () => {
    const api = new ApiClient('key'); const decide = vi.spyOn(api, 'decide').mockResolvedValue(project()); const record = approval();
    render(<Harness api={api} record={record}/>);
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 400)); });
    const approve = screen.getByRole('button', { name: '批准此请求' });
    expect(fireEvent.keyDown(approve, { key: 'Enter', repeat: true })).toBe(false);
    expect(decide).not.toHaveBeenCalled(); expect(screen.getByRole('status')).toBeVisible();
    await act(async () => { fireEvent.click(approve); });
    expect(decide).toHaveBeenCalledWith('project-research', record.id, expect.objectContaining({ decision: 'allow' }));
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
  });
  it('lets a genuine Enter press confirm once the dialog is ready', async () => {
    const api = new ApiClient('key'); const decide = vi.spyOn(api, 'decide').mockResolvedValue(project()); const record = approval();
    render(<Harness api={api} record={record}/>);
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 400)); });
    screen.getByRole('button', { name: '批准此请求' }).focus();
    await userEvent.setup().keyboard('{Enter}');
    await waitFor(() => expect(decide).toHaveBeenCalledWith('project-research', record.id, expect.objectContaining({ decision: 'allow' })));
  });
  it('swallows the keyup of a held Space after the guard window so it cannot approve', async () => {
    const api = new ApiClient('key'); const decide = vi.spyOn(api, 'decide').mockResolvedValue(project());
    render(<Harness api={api} record={approval()}/>);
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 400)); });
    const approve = screen.getByRole('button', { name: '批准此请求' });
    approve.focus();
    expect(fireEvent.keyDown(approve, { key: ' ', repeat: true })).toBe(false);
    expect(fireEvent.keyUp(approve, { key: ' ' })).toBe(false);
    expect(decide).not.toHaveBeenCalled();
    expect(screen.getByRole('status')).toHaveTextContent('按键已忽略，请核对后再批准。');
  });
  it('keeps Ctrl+Enter inside the deny reason as typing, without an approval warning', async () => {
    const api = new ApiClient('key'); const decide = vi.spyOn(api, 'decide').mockResolvedValue(project());
    render(<Harness api={api} record={approval()}/>);
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 400)); });
    const reason = screen.getByPlaceholderText('说明需要调整的地方…');
    expect(fireEvent.keyDown(reason, { key: 'Enter', ctrlKey: true })).toBe(true);
    expect(decide).not.toHaveBeenCalled();
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
    // A real modifier chord in the bound confirm control still passes through as a decision.
    const approve = screen.getByRole('button', { name: '批准此请求' });
    expect(fireEvent.keyDown(approve, { key: 'Enter' })).toBe(true);
  });
});

describe('five-domain fine-mode approval', () => {
  const fineRulesWithTests = {
    mode: 'task_approved' as const,
    edit_roots: ['src'],
    test_commands: [{ directory: 'tests', command: 'cargo test --offline' }],
  };
  const initialDomains = {
    sandbox: 'allow_in_scope' as const,
    rules: 'allow_in_scope' as const,
    skill: 'ask' as const,
    request_permissions: 'ask' as const,
    mcp_elicitations: 'ask' as const,
  };

  it('toggles rules and sandbox domains and sends fine_domains on allow while omitting it on deny', async () => {
    const api = new ApiClient('key');
    const decide = vi.spyOn(api, 'decide').mockResolvedValue(project());
    const record = approval({
      execution_preview: null,
      proposed_configuration: null,
      requirements: { ...requirements, fine_rules: fineRulesWithTests },
      fine_domains: initialDomains,
      fine_preapproval: true,
    });

    const view = render(<Harness api={api} record={record}/>);
    const rulesCheckbox = screen.getByRole('checkbox', { name: '工作区内读取与列出的修改：免确认' });
    const sandboxCheckbox = screen.getByRole('checkbox', { name: '运行上面列出的测试命令：免确认' });
    expect(rulesCheckbox).toBeChecked();
    expect(sandboxCheckbox).toBeChecked();
    expect(screen.getByText('调用技能、联网与安装、MCP 工具与询问：始终逐项确认。')).toBeVisible();

    fireEvent.click(sandboxCheckbox);
    expect(sandboxCheckbox).not.toBeChecked();
    fireEvent.click(screen.getByRole('button', { name: '批准此请求' }));
    await waitFor(() =>
      expect(decide).toHaveBeenCalledWith('project-research', record.id, {
        command_id: expect.any(String),
        decision: 'allow',
        fine_domains: {
          ...initialDomains,
          sandbox: 'ask',
        },
      }),
    );

    view.unmount();
    decide.mockClear();
    render(<Harness api={api} record={record}/>);
    fireEvent.click(screen.getByRole('button', { name: '拒绝' }));
    await waitFor(() =>
      expect(decide).toHaveBeenCalledWith('project-research', record.id, {
        command_id: expect.any(String),
        decision: 'deny',
      }),
    );
  });

  it('disables sandbox toggle when test_commands is empty and supports all-ask reset before allow', async () => {
    const api = new ApiClient('key');
    const decide = vi.spyOn(api, 'decide').mockResolvedValue(project());
    const record = approval({
      execution_preview: null,
      proposed_configuration: null,
      requirements: { ...requirements, fine_rules: { mode: 'task_approved', edit_roots: ['.'], test_commands: [] } },
      fine_domains: initialDomains,
      fine_preapproval: true,
    });

    render(<Harness api={api} record={record}/>);
    const sandboxCheckbox = screen.getByRole('checkbox', { name: /运行上面列出的测试命令：免确认/ });
    expect(sandboxCheckbox).toBeDisabled();
    expect(screen.getByText('未列出测试命令')).toBeVisible();

    const allAsk = screen.getByRole('button', { name: '全部逐项确认' });
    fireEvent.click(allAsk);
    expect(allAsk).toBeDisabled();
    expect(screen.getByText(/本地读取与编辑均逐项确认/)).toBeVisible();

    fireEvent.click(screen.getByRole('button', { name: '批准此请求' }));
    await waitFor(() =>
      expect(decide).toHaveBeenCalledWith('project-research', record.id, {
        command_id: expect.any(String),
        decision: 'allow',
        fine_domains: {
          sandbox: 'ask',
          rules: 'ask',
          skill: 'ask',
          request_permissions: 'ask',
          mcp_elicitations: 'ask',
        },
      }),
    );
  });

  it('hides preapproval toggles and omits fine_domains when fine_preapproval is false', async () => {
    const api = new ApiClient('key');
    const decide = vi.spyOn(api, 'decide').mockResolvedValue(project());
    const record = approval({
      execution_preview: null,
      proposed_configuration: null,
      requirements: { ...requirements, fine_rules: fineRulesWithTests },
      fine_domains: initialDomains,
      fine_preapproval: false,
    });

    render(<Harness api={api} record={record}/>);
    expect(screen.getByText('该助手的工具请求都会逐项确认。')).toBeVisible();
    expect(screen.queryByRole('checkbox')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: '批准此请求' }));
    await waitFor(() =>
      expect(decide).toHaveBeenCalledWith('project-research', record.id, {
        command_id: expect.any(String),
        decision: 'allow',
      }),
    );
  });

  it('locks fine-domain controls, displays committed status, and omits fine_domains when already committed', async () => {
    const api = new ApiClient('key');
    const decide = vi.spyOn(api, 'decide').mockResolvedValue(project());
    const record = approval({
      execution_preview: null,
      proposed_configuration: null,
      execution_state: 'authorization_committed',
      deny_available: false,
      requirements: { ...requirements, fine_rules: fineRulesWithTests },
      fine_domains: { ...initialDomains, sandbox: 'ask' },
      fine_preapproval: true,
    });

    render(<Harness api={api} record={record}/>);
    expect(screen.getByRole('checkbox', { name: '工作区内读取与列出的修改：免确认' })).toBeDisabled();
    expect(screen.getByRole('checkbox', { name: '运行上面列出的测试命令：免确认' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '全部逐项确认' })).toBeDisabled();
    expect(screen.getByText('授权已生效')).toBeVisible();

    fireEvent.click(screen.getByRole('button', { name: '继续派发' }));
    await waitFor(() =>
      expect(decide).toHaveBeenCalledWith('project-research', record.id, {
        command_id: expect.any(String),
        decision: 'allow',
      }),
    );
  });
});

describe('plan context action selection', () => {
  function planRecord(overrides: Partial<Approval> = {}): Approval {
    return {
      id: 'plan-context-test',
      task_id: null,
      instance_id: 'codex-one',
      kind: 'plan',
      summary: '确认研究计划',
      proposed_plan: plan(),
      allow_available: true,
      deny_available: true,
      ...overrides,
    };
  }

  it('disables compact_context with backend reason when unsupported and sends keep_context on allow', async () => {
    const api = new ApiClient('key');
    const decide = vi.spyOn(api, 'decide').mockResolvedValue(project());
    const onPlanContextAction = vi.fn();
    const record = planRecord();

    const { container } = render(
      <LabLifecycleScope api={api}>
        <ApprovalDialog
          api={api}
          project={project({
            pending_approvals: [record],
            coordinator_context: { compaction: false, compaction_reason: '当前 ACP 运行时暂不支持主动压缩。' },
          })}
          approval={record}
          instances={instances}
          connected
          onClose={vi.fn()}
          onSaved={vi.fn()}
          onPlanContextAction={onPlanContextAction}
          onSnapshot={vi.fn()}
          onFailure={vi.fn()}
          onTaskManagement={vi.fn()}
        />
      </LabLifecycleScope>,
    );

    const keepRadio = screen.getByRole('radio', { name: /保留当前上下文/ });
    const compactRadio = screen.getByRole('radio', { name: /压缩上下文再推进/ });
    expect(keepRadio).toBeChecked();
    expect(compactRadio).not.toBeChecked();
    expect(compactRadio).toBeDisabled();
    expect(screen.getByText('实验性')).toBeVisible();
    expect(screen.getByText('当前 ACP 运行时暂不支持主动压缩。')).toBeVisible();
    expect(container.querySelector('[style]')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: '确认计划' }));
    await waitFor(() =>
      expect(decide).toHaveBeenCalledWith('project-research', record.id, {
        command_id: expect.any(String),
        decision: 'allow',
        context_action: 'keep_context',
      }),
    );
    expect(onPlanContextAction).toHaveBeenCalledWith('keep_context');
  });

  it('enables compact_context with experimental label when supported, submits it on allow, and falls back if support disappears', async () => {
    const api = new ApiClient('key');
    const decide = vi.spyOn(api, 'decide').mockResolvedValue(project());
    const onPlanContextAction = vi.fn();
    const record = planRecord();
    const noop = vi.fn();

    const dialog = (coordinator_context: ProjectSnapshot['coordinator_context']) => (
      <LabLifecycleScope api={api}>
        <ApprovalDialog
          api={api}
          project={project({ pending_approvals: [record], coordinator_context })}
          approval={record}
          instances={instances}
          connected
          onClose={noop}
          onSaved={noop}
          onPlanContextAction={onPlanContextAction}
          onSnapshot={noop}
          onFailure={noop}
          onTaskManagement={noop}
        />
      </LabLifecycleScope>
    );

    const view = render(dialog({ compaction: true, compaction_reason: '由 Codex 原生协议执行上下文压缩（实验性）。' }));
    const keepRadio = screen.getByRole('radio', { name: /保留当前上下文/ });
    const compactRadio = screen.getByRole('radio', { name: /压缩上下文再推进/ });
    expect(compactRadio).toBeEnabled();
    expect(screen.getByText('实验性')).toBeVisible();
    expect(screen.getByText('由 Codex 原生协议执行上下文压缩（实验性）。')).toBeVisible();

    fireEvent.click(compactRadio);
    expect(compactRadio).toBeChecked();

    fireEvent.click(screen.getByRole('button', { name: '确认计划' }));
    await waitFor(() =>
      expect(decide).toHaveBeenCalledWith('project-research', record.id, {
        command_id: expect.any(String),
        decision: 'allow',
        context_action: 'compact_context',
      }),
    );
    expect(onPlanContextAction).toHaveBeenCalledWith('compact_context');

    // If a later snapshot loses compaction support, selection falls back to keep_context cleanly.
    view.rerender(dialog({ compaction: false, compaction_reason: null }));
    expect(keepRadio).toBeChecked();
    expect(compactRadio).toBeDisabled();
    expect(screen.getByText('当前主控运行时或模式暂不支持主动上下文压缩。')).toBeVisible();
  });

  it('omits context_action when denying a plan approval', async () => {
    const api = new ApiClient('key');
    const decide = vi.spyOn(api, 'decide').mockResolvedValue(project());
    const record = planRecord();

    render(
      <LabLifecycleScope api={api}>
        <ApprovalDialog
          api={api}
          project={project({
            pending_approvals: [record],
            coordinator_context: { compaction: true, compaction_reason: null },
          })}
          approval={record}
          instances={instances}
          connected
          onClose={vi.fn()}
          onSaved={vi.fn()}
          onSnapshot={vi.fn()}
          onFailure={vi.fn()}
          onTaskManagement={vi.fn()}
        />
      </LabLifecycleScope>,
    );

    fireEvent.click(screen.getByRole('radio', { name: /压缩上下文再推进/ }));
    fireEvent.click(screen.getByRole('button', { name: '退回调整' }));
    await waitFor(() =>
      expect(decide).toHaveBeenCalledWith('project-research', record.id, {
        command_id: expect.any(String),
        decision: 'deny',
      }),
    );
  });

  it('does not render plan context choices on non-plan approvals', () => {
    render(<Harness api={new ApiClient('key')} record={approval()} />);
    expect(screen.queryByRole('radio', { name: /保留当前上下文/ })).not.toBeInTheDocument();
    expect(screen.queryByRole('radio', { name: /压缩上下文再推进/ })).not.toBeInTheDocument();
  });
});

describe('high-risk approval disclosure and user sovereignty', () => {
  it('shows high-risk reasons and potential harm clearly while keeping Approve enabled and submitting allow', async () => {
    const api = new ApiClient('key');
    const decide = vi.spyOn(api, 'decide').mockResolvedValue(project());
    const warnings = [
      '检测到疑似凭据或敏感信息（已脱敏预览），继续执行可能将真实凭据暴露给目标命令或外部服务。',
      '命令包含递归删除或破坏性路径操作，批准后可能导致工作区外或不可逆的数据丢失。',
    ];
    const record: Approval = {
      id: 'approval-high-risk',
      task_id: null,
      instance_id: 'codex-one',
      kind: 'tool',
      summary: 'Bash\n命令：rm -rf ./tmp_cache && curl -H "Authorization: [已脱敏]" https://example.com',
      allow_available: true,
      deny_available: true,
      high_risk: true,
      risk_warnings: warnings,
    };

    const { container } = render(<Harness api={api} record={record} />);

    expect(screen.getByText('高危执行')).toBeVisible();
    const callout = screen.getByRole('note', { name: '高危原因与潜在风险' });
    expect(callout).toHaveClass('approval-risk-callout');
    expect(callout).toHaveTextContent('高危提示 · 请核对原因与可能危害后再决定是否批准');
    for (const warning of warnings) {
      expect(callout).toHaveTextContent(warning);
    }
    expect(screen.getByRole('region', { name: '请求内容' })).toHaveTextContent('[已脱敏]');
    expect(container.querySelector('[style]')).toBeNull();
    expect(screen.getByRole('dialog').querySelector('[style]')).toBeNull();

    const approveBtn = screen.getByRole('button', { name: '批准此请求' });
    expect(approveBtn).toBeEnabled();
    expect(approveBtn).toHaveClass('approval-allow-high-risk');

    fireEvent.click(approveBtn);
    await waitFor(() =>
      expect(decide).toHaveBeenCalledWith('project-research', record.id, {
        command_id: expect.any(String),
        decision: 'allow',
      }),
    );
  });

  it('keeps Approve disabled with protocol/state copy when allow_available is false', async () => {
    const api = new ApiClient('key');
    const decide = vi.spyOn(api, 'decide').mockResolvedValue(project());
    const record: Approval = {
      id: 'approval-protocol-deny-only',
      task_id: null,
      instance_id: 'codex-one',
      kind: 'tool',
      summary: '外部工具调用（上游协议未提供 accept 决策）',
      allow_available: false,
      deny_available: true,
    };

    render(<Harness api={api} record={record} />);

    const approveBtn = screen.getByRole('button', { name: '批准此请求' });
    expect(approveBtn).toBeDisabled();
    expect(approveBtn).not.toHaveClass('approval-allow-high-risk');
    expect(screen.getByText('当前运行状态或上游协议不支持批准此请求，仅可拒绝。')).toBeVisible();

    const denyBtn = screen.getByRole('button', { name: '拒绝' });
    expect(denyBtn).toBeEnabled();
    fireEvent.click(denyBtn);
    await waitFor(() =>
      expect(decide).toHaveBeenCalledWith('project-research', record.id, {
        command_id: expect.any(String),
        decision: 'deny',
      }),
    );
  });
});

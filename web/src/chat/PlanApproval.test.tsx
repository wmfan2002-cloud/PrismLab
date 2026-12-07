import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { instances, project } from '../test/chatFixtures';
import { plan } from '../test/customizationFixtures';
import ApprovalDialog from './ApprovalDialog';
import type { Approval, ProjectSnapshot } from './types';

function setup(overrides: Partial<Approval> = {}, projectOverrides: Partial<ProjectSnapshot> = {}) {
  const api = new ApiClient('key'); const decide = vi.spyOn(api, 'decide').mockResolvedValue(project());
  const approval: Approval = { id: 'plan-proposal', instance_id: 'codex-one', task_id: null, kind: 'plan', summary: '确认安排', proposed_plan: plan(), allow_available: true, deny_available: true, ...overrides };
  const props = { api, project: project({ pending_approvals: [approval], ...projectOverrides }), approval, instances, connected: true, onClose: vi.fn(), onSaved: vi.fn(), onSnapshot: vi.fn(), onFailure: vi.fn(), onTaskManagement: vi.fn() };
  return { api, decide, approval, props };
}

describe('plan confirmation before task dispatch', () => {
  it('shows the full frozen plan and records its approval with keep_context by default', async () => {
    const b = setup(); render(<ApprovalDialog {...b.props}/>);
    expect(screen.getByRole('dialog', { name: '确认工作计划' })).toBeVisible();
    expect(screen.getByText('整理材料')).toBeVisible(); expect(screen.getByText(/等待验收：整理材料/)).toBeVisible();
    fireEvent.click(screen.getAllByText('完整要求与配置', { selector: 'summary' })[0]);
    expect(screen.getByText('必须由用户验收', { exact: false })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '确认计划' }));
    await waitFor(() => expect(b.decide).toHaveBeenCalledWith('project-research', b.approval.id, { command_id: expect.any(String), decision: 'allow', context_action: 'keep_context' }));
  });
  it('submits compact_context when coordinator compaction is supported', async () => {
    const b = setup({}, { coordinator_context: { compaction: true, compaction_reason: null } });
    render(<ApprovalDialog {...b.props}/>);
    const compactRadio = screen.getByRole('radio', { name: /压缩上下文再推进/ });
    expect(compactRadio).toBeEnabled();
    fireEvent.click(compactRadio);
    fireEvent.click(screen.getByRole('button', { name: '确认计划' }));
    await waitFor(() => expect(b.decide).toHaveBeenCalledWith('project-research', b.approval.id, { command_id: expect.any(String), decision: 'allow', context_action: 'compact_context' }));
  });
  it('keeps the shown version fixed and blocks stale plan approval while allowing return for adjustment without context_action', async () => {
    const b = setup(); const view = render(<ApprovalDialog {...b.props}/>);
    view.rerender(<ApprovalDialog {...b.props} project={project({ pending_approvals: [{ ...b.approval, allow_available: false, plan_blocker: '计划已修改，请拒绝旧请求，再按新版本确认。' }] })}/>);
    expect(screen.getByRole('button', { name: '确认计划' })).toBeDisabled();
    expect(screen.getByText(/v1 · 2 项任务/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '退回调整' }));
    await waitFor(() => expect(b.decide).toHaveBeenCalledWith('project-research', b.approval.id, { command_id: expect.any(String), decision: 'deny' }));
  });
  it('preserves the exact approval request after a lost response', async () => {
    const b = setup(); b.decide.mockRejectedValueOnce(new ApiError('network_error', '未知结果'));
    render(<ApprovalDialog {...b.props}/>); fireEvent.click(screen.getByRole('button', { name: '确认计划' }));
    await screen.findByText('未知结果'); fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(b.decide).toHaveBeenCalledTimes(2)); expect(b.decide.mock.calls[1]).toEqual(b.decide.mock.calls[0]);
  });
  it('requires a complete plan and never substitutes its summary for missing content', () => {
    const b = setup({ proposed_plan: null }); render(<ApprovalDialog {...b.props}/>);
    expect(screen.getByRole('button', { name: '确认计划' })).toBeDisabled();
    expect(screen.getByText(/尚未读到完整计划/)).toBeVisible();
  });
  it('offers receipt recovery after task creation instead of a second task generation or denial', async () => {
    const b = setup({ plan_tasks_created: true, deny_available: false }); render(<ApprovalDialog {...b.props}/>);
    expect(screen.getByRole('button', { name: '退回调整' })).toBeDisabled();
    expect(screen.getByText('计划和任务已保存，继续仅补送原确认结果。')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '补送确认结果' }));
    await waitFor(() => expect(b.decide).toHaveBeenCalledWith('project-research', b.approval.id, { command_id: expect.any(String), decision: 'allow', context_action: 'keep_context' }));
  });
});

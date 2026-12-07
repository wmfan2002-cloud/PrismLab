import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { instances, project, worker } from '../test/chatFixtures';
import { projectAttentionCount, unlistedCoordinatorRecovery } from '../progress/presentation';
import type { ProjectSnapshot, QuestionRecord, RecoveryItem } from './types';
import PendingAttention from './PendingAttention';

const question: QuestionRecord = { id: 'q1', task_id: worker.task_id, run_id: worker.run_id, instance_id: 'codex-one', revision: 1, question: '使用哪个基线？', answer: null, answered_by: null, dependent_work: null, answers: [] };
const recovery: RecoveryItem = { session_id: 's1', instance_id: 'claude-one', role: 'executor', task_id: worker.task_id, run_id: worker.run_id, revision: 1, reason: '进程结束结果未确认', can_resume: true, can_end: true, can_start_new: false };
const nonActionableRecovery: RecoveryItem = { ...recovery, session_id: 's-readonly', can_resume: false, can_end: false, can_start_new: false, reason: '仅供观察的旧记录' };
const actionableHandoff: NonNullable<ProjectSnapshot['handoff_recovery']> = { command_id: 'cmd-handoff', expected_version: '1', instance_id: 'claude-one', executor_ids: [], mode: 'fine' };
function mixed() {
  return project({
    pending_questions: [question, { ...question, id: 'q2', task_id: null, question: '采用哪个统计口径？' }],
    question_history: [question, { ...question, id: 'delivery', answer: '保持同一数据划分', native: { input: { kind: 'input', placeholder: null }, cancelled: false, response_delivery: 'not_queued' } }],
    pending_approvals: [
      { id: 'a1', instance_id: 'claude-one', task_id: worker.task_id, kind: 'Bash', summary: 'pytest --exact-target', recorded_decision: 'deny' },
      { id: 'a2', instance_id: 'codex-one', task_id: null, kind: 'dispatch', summary: '已授权派发', execution_state: 'authorization_committed' },
    ],
    recovery_items: [recovery, nonActionableRecovery],
    handoff_pending: true,
    handoff_recovery: actionableHandoff,
  });
}
function setup(snapshot = mixed()) {
  const props = { project: snapshot, workers: [worker], instances, disabled: false, request: 0, onQuestion: vi.fn(), onApproval: vi.fn(), onRecovery: vi.fn(), onCoordinatorRecovery: vi.fn(), onHandoff: vi.fn() };
  const view = render(<PendingAttention {...props}/>); return { ...view, props };
}
function rows() { return [...screen.getByRole('region', { name: '待处理事项' }).querySelectorAll<HTMLButtonElement>('[data-attention-id]')]; }
function filter(label: string) { fireEvent.click(within(screen.getByRole('group', { name: '筛选待处理事项' })).getByRole('button', { name: new RegExp(`^${label} `) })); }

describe('pending attention list', () => {
  it('counts only actionable categories, excludes closed/stale/non-actionable records and exposes exact targets', () => {
    const snapshot = mixed(); snapshot.pending_questions.push({ ...question, id: 'closed', closed_reason: '已结束' });
    const { props } = setup(snapshot); expect(rows()).toHaveLength(projectAttentionCount(snapshot, [worker])); expect(rows()).toHaveLength(6);
    expect(screen.getByRole('heading', { name: '待处理事项 6' })).toBeVisible();
    const q = rows().find(item => item.dataset.attentionId === 'question-q1')!; expect(q).toHaveTextContent('分析实例 · 比较方法 · 要求 r1'); fireEvent.click(q); expect(props.onQuestion).toHaveBeenCalledWith('q1');
    expect(rows().find(item => item.dataset.attentionId === 'delivery-delivery')).toBeUndefined();
    expect(rows().find(item => item.dataset.attentionId === 'recovery-s-readonly')).toBeUndefined();
    const approval = rows().find(item => item.dataset.attentionId === 'approval-a1')!; expect(approval).toHaveTextContent('拒绝通知待重试'); expect(approval.querySelector('.attention-item-scope')).toHaveTextContent(/^审查实例$/); fireEvent.click(approval); expect(props.onApproval.mock.calls[0][0]).toBe(snapshot.pending_approvals[0]);
    fireEvent.click(screen.getByText('查看其余 2 项'));
    expect(rows().find(item => item.dataset.attentionId === 'approval-a2')).toHaveTextContent('已批准 · 派发待确认');
    fireEvent.click(rows().find(item => item.dataset.attentionId === 'recovery-s1')!); expect(props.onRecovery.mock.calls[0][0]).toBe(recovery);
    fireEvent.click(rows().find(item => item.dataset.attentionId === 'handoff')!); expect(props.onHandoff).toHaveBeenCalledOnce();
    expect(projectAttentionCount(project({ handoff_pending: true, handoff_recovery: null, recovery_items: [nonActionableRecovery], question_history: snapshot.question_history }))).toBe(0);
  });
  it('filters by kind and searches full request content and task/assistant context', () => {
    setup(); filter('审批'); expect(rows()).toHaveLength(2);
    const search = screen.getByRole('searchbox', { name: '搜索待处理事项' });
    fireEvent.change(search, { target: { value: 'PYTEST 审查实例' } }); expect(rows()).toHaveLength(1); expect(rows()[0].dataset.attentionId).toBe('approval-a1');
    fireEvent.change(search, { target: { value: '不存在的内容' } }); expect(rows()).toHaveLength(0); expect(screen.getByText('没有符合当前筛选的事项。')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '清空待处理搜索' })); expect(search).toHaveFocus(); expect(rows()).toHaveLength(2);
    fireEvent.click(screen.getByRole('button', { name: '查看全部事项' })); fireEvent.change(search, { target: { value: '统计口径' } }); expect(rows()).toHaveLength(1); expect(rows()[0].dataset.attentionId).toBe('question-q2');
  });
  it('keeps every item reachable and searches items beyond the initial four', () => {
    setup(); expect(screen.getAllByRole('button', { name: /需要你的答复|拒绝通知待重试|已批准 · 派发待确认/ })).toHaveLength(4);
    expect(rows().find(item => item.dataset.attentionId === 'recovery-s1')).not.toBeVisible();
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: '进程结束' } }); expect(screen.getByRole('button', { name: /执行者运行待核对/ })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '查看全部事项' })); fireEvent.click(screen.getByText('查看其余 2 项'));
    expect(screen.getByRole('button', { name: /执行者运行待核对/ })).toBeVisible(); fireEvent.click(screen.getByText('收起其余 2 项'));
    expect(rows().find(item => item.dataset.attentionId === 'recovery-s1')).not.toBeVisible();
  });
  it('retains a filter across snapshots and reports an empty result after the last matching item is handled', () => {
    const { props, rerender } = setup(); filter('审批'); rerender(<PendingAttention {...props} project={{ ...props.project, pending_approvals: [] }}/>);
    expect(screen.getByText('没有符合当前筛选的事项。')).toBeVisible(); expect(screen.getByRole('button', { name: '审批 0' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('heading', { name: '待处理事项 4' })).toBeVisible();
  });
  it('keeps the search control stable when background processing reduces the number of items', () => {
    const { props, rerender } = setup(); const search = screen.getByRole('searchbox'); search.focus();
    rerender(<PendingAttention {...props} project={project({ pending_questions: [question] })}/>); expect(search).toHaveFocus(); expect(search).toBeInTheDocument();
  });
  it('an explicit pending shortcut resets a stale filter and search without performing any action', () => {
    const { props, rerender } = setup(); filter('恢复'); fireEvent.change(screen.getByRole('searchbox'), { target: { value: '不存在' } });
    rerender(<PendingAttention {...props} request={1}/>); expect(screen.getByRole('searchbox')).toHaveValue(''); expect(rows()).toHaveLength(6);
    for (const action of [props.onQuestion, props.onApproval, props.onRecovery, props.onCoordinatorRecovery, props.onHandoff]) expect(action).not.toHaveBeenCalled();
  });
  it('keeps browsing available while disconnected or locked but disables every action', () => {
    const { props, rerender } = setup(); rerender(<PendingAttention {...props} disabled/>); filter('问题'); expect(rows()).toHaveLength(2); expect(rows().every(item => item.disabled)).toBe(true);
    fireEvent.click(rows()[0]); expect(props.onQuestion).not.toHaveBeenCalled();
  });
  it('keeps sparse lists compact and shows a clear empty state after explicitly opening attention', () => {
    const { props, rerender } = setup(project({ pending_questions: [question] })); expect(screen.queryByRole('searchbox')).not.toBeInTheDocument();
    rerender(<PendingAttention {...props} project={project()} request={1}/>); expect(screen.getByRole('heading', { name: '待处理事项 0' })).toBeVisible(); expect(screen.getByText('当前没有待处理事项。')).toBeVisible();
  });
  it('includes the coordinator-only recovery and deduplicates it by exact session identity', () => {
    const snapshot = project({ coordinator: { instance_id: 'codex-one', session_id: 'coordinator' }, recovery: { session_id: 'coordinator', reason: '旧会话待核对', available: true }, recovery_items: [recovery] });
    const { props, rerender } = setup(snapshot); expect(projectAttentionCount(snapshot)).toBe(2); expect(unlistedCoordinatorRecovery(snapshot)).toBe(snapshot.recovery);
    fireEvent.click(screen.getByRole('button', { name: /主控原生会话待恢复/ })); expect(props.onCoordinatorRecovery).toHaveBeenCalledOnce();
    const duplicate: ProjectSnapshot = { ...snapshot, recovery_items: [recovery, { ...recovery, role: 'coordinator', session_id: 'coordinator', instance_id: 'codex-one', task_id: null, run_id: null, revision: null }] };
    rerender(<PendingAttention {...props} project={duplicate}/>); expect(projectAttentionCount(duplicate)).toBe(2); expect(unlistedCoordinatorRecovery(duplicate)).toBeNull(); expect(rows()).toHaveLength(2); expect(screen.queryByRole('button', { name: /主控原生会话待恢复/ })).not.toBeInTheDocument();
  });
  it('keeps distinct recovery targets with the same labels and reasons separately reachable', () => {
    const second = { ...recovery, session_id: 's2', task_id: 'missing-task', run_id: 'other-run', revision: 2 };
    const { props } = setup(project({ recovery_items: [recovery, second] })); expect(rows()).toHaveLength(2);
    expect(rows()[1]).toHaveTextContent('任务名称未载入 · 要求 r2'); fireEvent.click(rows()[1]); expect(props.onRecovery.mock.calls[0][0]).toBe(second);
  });
});

import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { instances, project, worker } from '../test/chatFixtures';
import { runActivity } from '../test/feedFixtures';
import { runKey } from './feed/feedStore';
import type { ProjectSnapshot, QuestionRecord, WorkerCard } from './types';
import CollaborationPanel from './CollaborationPanel';

const completed: WorkerCard = { ...worker, status: 'completed', control: 'active', exit: 'succeeded', turn_state: 'completed', submitted: true, material_count: 2, artifacts: ['notes.md'], summary: '一段已经保存在运行记录中的完整报告', current_revision: 2, revision: 2 };
const question: QuestionRecord = { id: 'question', task_id: completed.task_id, run_id: completed.run_id, instance_id: completed.instance_id!, revision: 2, question: '这份补充资料还要保留吗？', answer: null, answered_by: null, answers: [], dependent_work: null };
function setup(workers = [completed], snapshot = project(), showAll = true) {
  const props = {
    project: snapshot, instances, workers, runs: {}, initializing: false, connected: true, locked: false, controlLocked: false,
    onOpenQuestion: vi.fn(), onOpenApproval: vi.fn(), onOpenRecovery: vi.fn(), onOpenCoordinatorRecovery: vi.fn(), onOpenHandoffRecovery: vi.fn(),
    onOpenWorker: vi.fn(), onOpenOutputs: vi.fn(), onTaskManagement: vi.fn(), onSetup: vi.fn(), onAuthorization: vi.fn(), onStopProject: vi.fn(),
  };
  const view = render(<CollaborationPanel {...props}/>);
  if (showAll) fireEvent.click(filters().getByRole('button', { name: `全部 ${workers.length}` }));
  return { props, ...view };
}
function filters() { return within(screen.getByRole('group', { name: '筛选任务' })); }
function tasks() { return within(screen.getByRole('region', { name: '任务与运行' })); }
function card() { return tasks().getByRole('article'); }

describe('task cards below the full plan', () => {
  it('defaults to current work and keeps completed and cancelled records reachable without showing them twice', () => {
    const cancelled = { ...completed, task_id: 'cancelled', current_goal: '已取消的工作', status: 'cancelled', control: 'cancelled' as const };
    const pending = { ...completed, task_id: 'pending', current_goal: '待验收的报告', status: 'awaiting_review' };
    const queued = { ...completed, task_id: 'queued', current_goal: '待执行的工作', status: 'pending_execution', run_id: null };
    setup([completed, cancelled, pending, queued], project(), false);
    expect(filters().getByRole('button', { name: '当前 2' })).toHaveAttribute('aria-pressed', 'true');
    expect(tasks().getAllByRole('article')).toHaveLength(2); expect(tasks().queryByRole('heading', { name: completed.current_goal })).not.toBeInTheDocument();
    expect(tasks().getByRole('heading', { name: pending.current_goal })).toBeVisible(); expect(tasks().getByRole('heading', { name: queued.current_goal })).toBeVisible();
    fireEvent.click(filters().getByRole('button', { name: '已完成 1' })); expect(card()).toHaveClass('compact');
    fireEvent.click(filters().getByRole('button', { name: '全部 4' })); expect(tasks().getAllByRole('article')).toHaveLength(4); expect(tasks().getByRole('heading', { name: cancelled.current_goal })).toBeVisible();
  });
  it('condenses settled work when explicitly viewing all tasks', () => {
    const b = setup(); expect(filters().getByRole('button', { name: '全部 1' })).toHaveAttribute('aria-pressed', 'true');
    expect(card()).toHaveClass('compact'); expect(within(card()).getByRole('heading', { name: completed.current_goal })).toHaveAttribute('title', completed.current_goal);
    expect(within(card()).getByText('已完成')).toBeVisible(); expect(within(card()).getByText('分析实例')).toBeVisible(); expect(within(card()).getByText('r2')).toBeVisible();
    const entry = card().querySelector('.collaboration-card-trigger')!;
    expect(entry).not.toHaveTextContent(completed.summary!); expect(card().querySelector('.collaboration-card-peek')).toHaveAttribute('aria-hidden', 'true');
    expect(within(card()).queryByText('Codex')).not.toBeInTheDocument();
    expect(entry).toHaveAttribute('aria-haspopup', 'dialog'); expect(entry).not.toHaveAttribute('aria-expanded');
    fireEvent.click(entry); expect(b.props.onOpenWorker).toHaveBeenCalledWith(completed);
  });
  it('opens only registered outputs of the exact run without also opening the task', () => {
    const b = setup(); const output = within(card()).getByRole('button', { name: `查看运行成果：${completed.current_goal}` });
    expect(output.closest('.collaboration-card-trigger')).toBeNull(); expect(output).toHaveTextContent('查看成果');
    fireEvent.click(output); expect(b.props.onOpenOutputs).toHaveBeenCalledWith(completed.task_id, completed.run_id); expect(b.props.onOpenWorker).not.toHaveBeenCalled();
    b.rerender(<CollaborationPanel {...b.props} workers={[{ ...completed, material_count: 0 }]}/>);
    expect(within(card()).getByRole('button', { name: `查看运行成果：${completed.current_goal}` })).toBeVisible();
    b.rerender(<CollaborationPanel {...b.props} workers={[{ ...completed, material_count: 0, artifacts: [] }]}/>);
    expect(tasks().queryByRole('button', { name: /^查看运行成果：/ })).not.toBeInTheDocument();
    b.rerender(<CollaborationPanel {...b.props} workers={[{ ...completed, run_id: null }]}/>);
    expect(tasks().queryByRole('button', { name: /^查看运行成果：/ })).not.toBeInTheDocument();
  });
  it.each(['awaiting_review', 'pending_execution', 'awaiting_authorization', 'needs_attention', 'running', 'paused'])('keeps %s work expanded even with a saved successful run', status => {
    setup([{ ...completed, status }]); expect(card()).not.toHaveClass('compact');
  });
  it.each(['planned', 'writing', 'accepted', 'running', 'reconcile', 'abandoned', 'failed', 'interrupted'] as const)('keeps a completed task expanded while its own latest turn is %s', turn_state => {
    setup([{ ...completed, turn_state }]); expect(card()).not.toHaveClass('compact');
  });
  it('retains live feed activity when completion precedes native run closure', () => {
    const b = setup([completed], project(), false); const running = { ...runActivity, task_id: completed.task_id, run_id: completed.run_id!, turn_state: 'running' as const, seen_rev: '1' };
    expect(tasks().queryByRole('article')).not.toBeInTheDocument();
    b.rerender(<CollaborationPanel {...b.props} runs={{ [runKey(completed.task_id, completed.run_id!)]: running }}/>);
    expect(card()).not.toHaveClass('compact'); expect(card().querySelector('.collaboration-peek-trace')).toHaveTextContent('pytest tests/test_retrieval.py -k recall');
    expect(within(card().querySelector<HTMLElement>('.collaboration-card-trigger')!).getByText(completed.summary!)).toBeVisible();
    b.rerender(<CollaborationPanel {...b.props} workers={[{ ...completed, exit: null }]}/>); expect(card()).not.toHaveClass('compact');
  });
  it.each([
    { pending_questions: [question] },
    { question_history: [{ ...question, answer: '保留', native: { input: { kind: 'input' as const, placeholder: null }, cancelled: false, response_delivery: 'not_queued' as const } }] },
    { pending_approvals: [{ id: 'approval', task_id: completed.task_id, instance_id: completed.instance_id!, kind: 'tool', summary: '核对请求' }] },
    { recovery_items: [{ session_id: 'session', instance_id: completed.instance_id!, role: 'executor' as const, task_id: completed.task_id, run_id: completed.run_id, revision: 2, reason: '退出结果需核对', can_resume: true, can_end: false, can_start_new: false }] },
  ] satisfies Partial<ProjectSnapshot>[])('keeps outstanding actions visible for an otherwise completed task: %j', changes => {
    setup([completed], project(changes), false); expect(card()).not.toHaveClass('compact');
    expect(filters().getByRole('button', { name: '当前 1' })).toHaveAttribute('aria-pressed', 'true');
    fireEvent.click(filters().getByRole('button', { name: '需关注 1' })); expect(card()).not.toHaveClass('compact');
  });
  it('does not treat resolved questions or another task’s recovery as blockers for condensed results', () => {
    const other = { ...question, id: 'other-question', task_id: 'other-task' };
    setup([completed], project({ pending_questions: [{ ...question, closed_reason: '关闭' }, other], question_history: [{ ...question, answer: '已答复', native: { input: { kind: 'input', placeholder: null }, cancelled: false, response_delivery: 'resolved' } }] }));
    expect(card()).toHaveClass('compact'); expect(filters().getByRole('button', { name: '需关注' })).toBeVisible();
  });
  it('expands again after reopening and keeps revised requirements separate from old run results', () => {
    const b = setup(); const revision = { ...completed, current_revision: 3, current_goal: '扩充后的当前目标' };
    b.rerender(<CollaborationPanel {...b.props} workers={[revision]}/>);
    expect(card()).not.toHaveClass('compact'); expect(within(card()).getByText('r3')).toHaveAttribute('title', '当前要求 r3');
    expect(card()).toHaveTextContent('要求已更新，旧要求的结果已保留。'); expect(card()).toHaveTextContent(revision.current_goal);
    b.rerender(<CollaborationPanel {...b.props} workers={[{ ...completed, status: 'pending_execution' }]}/>); expect(card()).not.toHaveClass('compact');
  });
  it('condenses a cancelled task only after its run settles, keeping it reachable through all', () => {
    const cancelled = { ...completed, status: 'cancelled', control: 'cancelled' as const };
    const b = setup([cancelled]); expect(card()).toHaveClass('compact'); expect(card()).toHaveTextContent('已取消');
    fireEvent.click(filters().getByRole('button', { name: '已完成' })); expect(tasks().queryByRole('article')).not.toBeInTheDocument();
    fireEvent.click(filters().getByRole('button', { name: '全部 1' })); expect(card()).toHaveClass('compact');
    b.rerender(<CollaborationPanel {...b.props} workers={[{ ...cancelled, exit: null }]}/>); expect(card()).not.toHaveClass('compact');
  });
  it('retains an explicit filter on refresh, disables navigation when locked, and permits read-only browsing offline', () => {
    const b = setup(); fireEvent.click(filters().getByRole('button', { name: '已完成 1' }));
    b.rerender(<CollaborationPanel {...b.props} locked/>); expect(filters().getByRole('button', { name: '已完成 1' })).toHaveAttribute('aria-pressed', 'true');
    expect(card().querySelector('.collaboration-card-trigger')).toBeDisabled(); expect(tasks().getByRole('button', { name: /^查看运行成果：/ })).toBeDisabled();
    b.rerender(<CollaborationPanel {...b.props} connected={false}/>); fireEvent.click(card().querySelector('.collaboration-card-trigger')!); expect(b.props.onOpenWorker).toHaveBeenCalledWith(completed);
  });
  it('moves settled work out of current without changing the filter and brings reopened work back', () => {
    const active = { ...completed, status: 'awaiting_review' };
    const b = setup([active], project(), false); expect(filters().getByRole('button', { name: '当前 1' })).toHaveAttribute('aria-pressed', 'true');
    b.rerender(<CollaborationPanel {...b.props} workers={[completed]}/>);
    expect(tasks().queryByRole('article')).not.toBeInTheDocument(); expect(tasks().getByText('当前没有未完成或待处理的任务。')).toBeVisible();
    expect(filters().getByRole('button', { name: '当前' })).toHaveAttribute('aria-pressed', 'true');
    b.rerender(<CollaborationPanel {...b.props} workers={[{ ...completed, status: 'pending_execution' }]}/>);
    expect(card()).not.toHaveClass('compact'); expect(filters().getByRole('button', { name: '当前 1' })).toHaveAttribute('aria-pressed', 'true');
  });
  it('retains terminal tasks with unresolved delivery while excluding a different historical run', () => {
    const b = setup([completed], project(), false);
    const older = { ...runActivity, run_id: 'old-run', task_id: completed.task_id, turn_state: 'running' as const, seen_rev: '1' };
    b.rerender(<CollaborationPanel {...b.props} runs={{ [runKey(completed.task_id, 'old-run')]: older }}/>);
    expect(tasks().queryByRole('article')).not.toBeInTheDocument();
    for (const state of ['planned', 'writing', 'accepted', 'running', 'reconcile', 'abandoned'] as const) {
      b.rerender(<CollaborationPanel {...b.props} workers={[{ ...completed, turn_state: state }]}/>);
      expect(card()).not.toHaveClass('compact'); expect(filters().getByRole('button', { name: '当前 1' })).toHaveAttribute('aria-pressed', 'true');
    }
  });
});

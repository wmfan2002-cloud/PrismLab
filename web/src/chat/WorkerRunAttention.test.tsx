import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { project } from '../test/chatFixtures';
import { activity, feedMessage, feedResponse } from '../test/feedFixtures';
import { applyFeed, emptyFeed } from './feed/feedStore';
import type { QuestionRecord } from './types';
import WorkerRunAttention, { workerRunAttention } from './WorkerRunAttention';

const question = (id: string, run = 'run-one'): QuestionRecord => ({ id, task_id: 'task-one', run_id: run, instance_id: 'worker', revision: 1, dependent_work: null, question: `问题 ${id}`, answer: null, answered_by: null, answers: [] });
const notice = activity({ task_id: 'task-one', run_id: 'run-one', approval_id: 'approve-one', status: 'awaiting_approval' });
const approval = { id: 'approve-one', task_id: 'task-one', instance_id: 'worker', kind: 'native_tool', summary: '需要读取材料' };

describe('exact-run attention', () => {
  it('takes questions from the exact run and approvals from linked pending activities, never just a task match', () => {
    const current = question('current'); const other = question('other', 'older-run');
    const snapshot = project({ question_history: [current, other], pending_questions: [current, other], pending_approvals: [approval, { ...approval, id: 'foreign' }] });
    const feed = applyFeed(emptyFeed, feedResponse({ activities: [notice, { ...notice, id: 'old', run_id: 'older-run', approval_id: 'foreign' }] }));
    expect(workerRunAttention(snapshot, feed, 'task-one', 'run-one')).toEqual({ questions: [current], approvals: [approval] });
    expect(workerRunAttention(snapshot, feed, 'another-task', 'run-one')).toEqual({ questions: [], approvals: [] });
  });
  it('accepts a scoped question message while history catches up, but removes resolved and stale approvals', () => {
    const current = question('current'); const snapshot = project({ pending_questions: [current], pending_approvals: [] });
    const feed = applyFeed(emptyFeed, feedResponse({ messages: [feedMessage({ id: current.id, kind: 'question', task_id: current.task_id, run_id: current.run_id })], activities: [notice] }));
    expect(workerRunAttention(snapshot, feed, 'task-one', 'run-one')).toEqual({ questions: [current], approvals: [] });
    snapshot.pending_questions = [{ ...current, answer: 'answered' }]; expect(workerRunAttention(snapshot, feed, 'task-one', 'run-one').questions).toEqual([]);
  });
  it('opens the existing question and approval consumers, with unavailable actions disabled', () => {
    const current = question('current'); const onQuestion = vi.fn(); const onApproval = vi.fn();
    const props = { project: project({ question_history: [current], pending_questions: [current], pending_approvals: [approval] }), feed: applyFeed(emptyFeed, feedResponse({ activities: [notice] })), taskId: 'task-one', runId: 'run-one', onQuestion, onApproval };
    const { rerender } = render(<WorkerRunAttention {...props} disabled={false}/>);
    fireEvent.click(screen.getByRole('button', { name: '代答' })); fireEvent.click(screen.getByRole('button', { name: '查看并决定' }));
    expect(onQuestion).toHaveBeenCalledWith('current'); expect(onApproval).toHaveBeenCalledWith('approve-one');
    rerender(<WorkerRunAttention {...props} disabled/>); expect(screen.getByRole('button', { name: '代答' })).toBeDisabled(); expect(screen.getByRole('button', { name: '查看并决定' })).toBeDisabled();
    rerender(<WorkerRunAttention {...props} runId="older-run" disabled={false}/>); expect(screen.queryByRole('region', { name: '此运行待处理事项' })).not.toBeInTheDocument();
  });
});

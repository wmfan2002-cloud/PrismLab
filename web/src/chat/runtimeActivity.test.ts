import { describe, expect, it } from 'vitest';
import { project, worker } from '../test/chatFixtures';
import { turnView } from '../test/feedFixtures';
import type { QuestionRecord, WorkerCard } from './types';
import { canObserveCoordinator, canObserveWorker, QUIET_AFTER_MS, quietDuration, runtimeWaitReason } from './runtimeActivity';
import { coordinatorStatus } from './workerState';

const now = 1_000_000;
const actor = { instance_id: worker.instance_id!, task_id: worker.task_id, run_id: worker.run_id! };
const question = (overrides: Partial<QuestionRecord> = {}): QuestionRecord => ({
  id: 'q-one', ...actor, revision: 1, dependent_work: null, question: '请补充实验参数', answer: null, answered_by: null, answers: [], ...overrides,
});
const selected = () => project({ coordinator: { instance_id: 'codex-one', session_id: 'session-one' } });

describe('native activity display policy', () => {
  it('uses the observation time, with a two-minute display threshold', () => {
    expect(quietDuration('running', now - QUIET_AFTER_MS + 1, now)).toBeNull();
    expect(quietDuration('running', now - QUIET_AFTER_MS, now)).toBe(QUIET_AFTER_MS);
    expect(quietDuration('running', now, now + 10 * QUIET_AFTER_MS)).toBe(10 * QUIET_AFTER_MS);
  });
  it.each(['planned', 'writing', 'accepted', 'completed', 'failed', 'interrupted', 'reconcile', 'abandoned', null, undefined] as const)('does not call %s an inactive running turn', state => {
    expect(quietDuration(state, now - QUIET_AFTER_MS, now)).toBeNull();
  });
  it('does not guess when a server omits the observation time or the clock has moved back', () => {
    for (const time of [null, undefined, Number.NaN, Number.POSITIVE_INFINITY, now + 1]) expect(quietDuration('running', time, now)).toBeNull();
  });
  it('keeps answer waits bound to their instance, task and run', () => {
    const own = question();
    const snapshot = project({ pending_questions: [own], question_history: [own] });
    expect(runtimeWaitReason(snapshot, actor)).toBe('question');
    expect(runtimeWaitReason(snapshot, { ...actor, run_id: 'another-run' })).toBeNull();
    expect(runtimeWaitReason(snapshot, { ...actor, instance_id: 'another-instance' })).toBeNull();
    expect(runtimeWaitReason(snapshot, { instance_id: 'codex-one', task_id: null })).toBeNull();
    expect(runtimeWaitReason(project({ pending_questions: [own] }), actor)).toBe('question');
    expect(runtimeWaitReason(project({ pending_questions: [{ ...own, answer: '已回答' }] }), actor)).toBeNull();
    expect(runtimeWaitReason(project({ pending_questions: [{ ...own, closed_reason: '已关闭' }] }), actor)).toBeNull();
  });
  it('also suppresses a native question whose saved answer still needs delivery', () => {
    const answered = question({ answer: 'A', native: { input: { kind: 'select', options: ['A'] }, response_delivery: 'not_queued', cancelled: false } });
    expect(runtimeWaitReason(project({ question_history: [answered] }), actor)).toBe('question');
    expect(runtimeWaitReason(project({ question_history: [{ ...answered, native: { ...answered.native!, response_delivery: 'resolved' } }] }), actor)).toBeNull();
    expect(runtimeWaitReason(project({ question_history: [{ ...answered, closed_reason: 'stopped' }] }), actor)).toBeNull();
  });
  it('recognizes only the matching execution approval', () => {
    const approval = { id: 'a-one', instance_id: actor.instance_id, task_id: actor.task_id, kind: 'tool', summary: '读取材料' };
    expect(runtimeWaitReason(project({ pending_approvals: [approval] }), actor)).toBe('approval');
    expect(runtimeWaitReason(project({ pending_approvals: [{ ...approval, task_id: 'another-task' }] }), actor)).toBeNull();
  });
  it('does not turn another executor’s question into a stopped coordinator', () => {
    const snapshot = { ...selected(), pending_questions: [question()], question_history: [question()] };
    expect(canObserveCoordinator(snapshot)).toBe(true);
    expect(coordinatorStatus(snapshot, [], turnView({ state: 'running' }))).toBe('正在运行');
    const approval = { id: 'a-main', task_id: null, instance_id: 'codex-one', kind: 'tool', summary: '工具许可' };
    expect(coordinatorStatus({ ...snapshot, pending_approvals: [approval] }, [], turnView({ state: 'running' }))).toBe('等待执行审批');
    expect(canObserveCoordinator({ ...snapshot, pending_approvals: [approval] })).toBe(false);
  });
  it('respects coordinator pause, recovery, process and question facts', () => {
    expect(canObserveCoordinator(project())).toBe(false);
    expect(canObserveCoordinator({ ...selected(), status: 'paused' })).toBe(false);
    expect(canObserveCoordinator({ ...selected(), status: 'needs_attention' })).toBe(false);
    expect(canObserveCoordinator({ ...selected(), handoff_pending: true })).toBe(false);
    expect(canObserveCoordinator({ ...selected(), recovery: { session_id: 'session-one', available: true, reason: '未确认' } })).toBe(false);
    expect(canObserveCoordinator({ ...selected(), coordinator_process: { state: 'stopping', session_id: 'session-one', native_confirmed: true, reason: null } })).toBe(false);
    expect(canObserveCoordinator({ ...selected(), coordinator_process: { state: 'running', session_id: 'session-one', native_confirmed: true, reason: null } })).toBe(true);
    expect(canObserveCoordinator({ ...selected(), pending_questions: [{ id: 'q-main', task_id: null, question: '请决定', answer: null }] })).toBe(false);
  });
  it('observes a live worker but not task control, completion or intervention states', () => {
    expect(canObserveWorker(project(), worker)).toBe(true);
    const blocked: Partial<WorkerCard>[] = [
      { instance_id: null }, { run_id: null }, { started: false }, { exit: 'succeeded' }, { control: 'paused' }, { control: 'cancelled' },
      { pending_question: '请回答' }, { submitted: true }, { withdrawal: { command_id: 'cancel', reason: '未开工撤回' } },
      { turn_state: 'completed' }, { status: 'needs_attention' }, { status: 'pending_execution' }, { status: 'awaiting_authorization' },
    ];
    for (const patch of blocked) expect(canObserveWorker(project(), { ...worker, ...patch })).toBe(false);
    expect(canObserveWorker(project({ status: 'paused' }), worker)).toBe(false);
    expect(canObserveWorker(project({ pending_questions: [question()], question_history: [question()] }), worker)).toBe(false);
    const recovery = { ...actor, session_id: 'session-worker', role: 'executor' as const, revision: 1, can_resume: true, can_end: true, can_start_new: false, reason: '待核对' };
    expect(canObserveWorker(project({ recovery_items: [recovery] }), worker)).toBe(false);
    expect(canObserveWorker(project({ recovery_items: [{ ...recovery, run_id: 'other-run' }] }), worker)).toBe(true);
  });
});

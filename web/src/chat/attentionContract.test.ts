import { describe, expect, it } from 'vitest';
import { project, worker } from '../test/chatFixtures';
import {
  attentionContextFromSnapshot,
  createGenerationFence,
  evaluateWorkerAttention,
  sortWorkersNeedingYouFirst,
  type AttentionContext,
} from './attentionContract';
import type { WorkerCard } from './types';

const alone: AttentionContext = { coordinatorActive: false };
const led: AttentionContext = { coordinatorActive: true };
const card = (overrides: Partial<WorkerCard> = {}): WorkerCard => ({ ...worker, ...overrides });

describe('evaluateWorkerAttention · 交给主控的新闻', () => {
  it('常规完成回到主控，不进入用户提醒', () => {
    expect(evaluateWorkerAttention(card({ status: 'completed' }), led))
      .toEqual({ lane: 'coordinator_only', reason: null, needsUser: false });
  });

  it('没有活动主控时，完成即收尾', () => {
    expect(evaluateWorkerAttention(card({ status: 'completed' }), alone).lane).toBe('settled');
  });

  it('主控可代为验收的结果不催用户', () => {
    expect(evaluateWorkerAttention(card({ status: 'awaiting_review' }), led).lane).toBe('coordinator_only');
  });

  it('执行者提问默认等主控回答', () => {
    expect(evaluateWorkerAttention(card({ pending_question: '用哪组参数？' }), led).lane).toBe('coordinator_only');
  });
});

describe('evaluateWorkerAttention · 需要用户', () => {
  it('待授权排在最前', () => {
    expect(evaluateWorkerAttention(card({ status: 'awaiting_authorization' }), led))
      .toEqual({ lane: 'needs_user', reason: 'approval', needsUser: true });
  });

  it('对话中的待批项按任务归属命中原任务', () => {
    const context: AttentionContext = { coordinatorActive: true, pendingApprovals: [{ task_id: 'task-one' }] };
    expect(evaluateWorkerAttention(card(), context).reason).toBe('approval');
    expect(evaluateWorkerAttention(card({ task_id: 'task-two' }), context).lane).not.toBe('needs_user');
  });

  it('没有主控时，执行者提问由用户回答', () => {
    expect(evaluateWorkerAttention(card({ pending_question: '用哪组参数？' }), alone).reason).toBe('question');
  });

  it('用户提问按服务阶段进入待答复', () => {
    const workerCard = card({
      stage: { stage: 'needs_user', reason: 'user_question', waiting_on: 'user', attempts: 1 },
    });
    expect(evaluateWorkerAttention(workerCard, led)).toEqual({ lane: 'needs_user', reason: 'question', needsUser: true });
  });

  it('要求用户验收的结果必须置顶', () => {
    expect(evaluateWorkerAttention(card({ status: 'awaiting_review', review_policy: 'user_required' }), led).reason)
      .toBe('review');
  });

  it('没有主控可代为验收时，提交结果归用户', () => {
    expect(evaluateWorkerAttention(card({ status: 'awaiting_review' }), alone).reason).toBe('review');
  });

  it('失败与启动失败都需要用户看见', () => {
    expect(evaluateWorkerAttention(card({ status: 'failed' }), led).reason).toBe('failure');
    expect(evaluateWorkerAttention(card({
      startup_failure: { attempt_id: 'attempt-1', code: 'spawn_failed' },
    }), led).reason).toBe('failure');
  });

  it('自动续连中的上游失败不算失败', () => {
    const retrying = card({
      turn_state: 'failed',
      auto_retry: { attempt: 1, max: 3, category: 'upstream_transient', due_ms: null, sent: true, tools_ran: true, held: null },
    });
    expect(evaluateWorkerAttention(retrying, led).lane).toBe('working');
  });

  it('待核对的副作用需要用户处理', () => {
    expect(evaluateWorkerAttention(card({ status: 'needs_reconciliation' }), led).reason).toBe('reconciliation');
    expect(evaluateWorkerAttention(card({
      stop_state: { state: 'reconcile', session_id: 'session-1', attempt_id: 'attempt-1', turn_id: null },
    }), led).reason).toBe('reconciliation');
  });

  it('用户暂停的任务不在跑道上催办', () => {
    expect(evaluateWorkerAttention(card({ control: 'paused' }), led).lane).toBe('settled');
    expect(evaluateWorkerAttention(card({ stage: { stage: 'paused', waiting_on: 'user', attempts: 1 } }), led).lane)
      .toBe('settled');
  });

  it('无主控且直接归属用户的提交结果只有用户能接收', () => {
    const direct = card({ submitted: true, status: 'pending_execution', coordinator_id: null });
    expect(evaluateWorkerAttention(direct, alone).reason).toBe('user_owned');
    expect(evaluateWorkerAttention(direct, led).lane).toBe('queued');
  });
});

describe('evaluateWorkerAttention · 运行与排队', () => {
  it('跑着原生轮次就是运行中', () => {
    expect(evaluateWorkerAttention(card({ turn_state: 'running' }), led).lane).toBe('working');
  });

  it('停止中的任务仍在运行车道', () => {
    const stopping = card({
      stop_state: { state: 'stopping', session_id: 'session-1', attempt_id: 'attempt-1', turn_id: null },
    });
    expect(evaluateWorkerAttention(stopping, led).lane).toBe('working');
  });

  it('未开始与等待依赖都在排队车道', () => {
    expect(evaluateWorkerAttention(card({ status: 'pending_execution', started: false }), led).lane).toBe('queued');
    expect(evaluateWorkerAttention(card({
      status: 'pending_execution',
      stage: { stage: 'waiting_dependency', waiting_on: 'dependency', attempts: 0 },
    }), led).lane).toBe('queued');
  });

  it('取消、中断与回收都收尾', () => {
    expect(evaluateWorkerAttention(card({ status: 'cancelled' }), led).lane).toBe('settled');
    expect(evaluateWorkerAttention(card({ withdrawal: { command_id: 'command-1', reason: '用户取消' } }), led).lane)
      .toBe('settled');
    expect(evaluateWorkerAttention(card({ turn_state: 'interrupted' }), led).lane).toBe('settled');
  });
});

describe('sortWorkersNeedingYouFirst', () => {
  const ordered = () => [
    card({ task_id: 'settled', status: 'cancelled' }),
    card({ task_id: 'coordinator', status: 'completed' }),
    card({ task_id: 'queued', status: 'pending_execution', started: false }),
    card({ task_id: 'working', turn_state: 'running' }),
    card({ task_id: 'review', status: 'awaiting_review', review_policy: 'user_required' }),
    card({ task_id: 'failure', status: 'failed' }),
    card({
      task_id: 'question',
      stage: { stage: 'needs_user', reason: 'user_question', waiting_on: 'user', attempts: 1 },
    }),
    card({ task_id: 'approval', status: 'awaiting_authorization' }),
  ];

  it('待用户原因之间按审批、答复、失败、验收排序，其余车道随后', () => {
    expect(sortWorkersNeedingYouFirst(ordered(), led).map(item => item.task_id)).toEqual([
      'approval', 'question', 'failure', 'review', 'working', 'queued', 'coordinator', 'settled',
    ]);
  });

  it('同组保持输入顺序且不修改输入数组', () => {
    const workers = [
      card({ task_id: 'approval-a', status: 'awaiting_authorization' }),
      card({ task_id: 'settled-a', status: 'cancelled' }),
      card({ task_id: 'approval-b', status: 'awaiting_authorization' }),
      card({ task_id: 'settled-b', status: 'cancelled' }),
      card({ task_id: 'working', turn_state: 'running' }),
    ];
    const before = workers.map(item => item.task_id);
    expect(sortWorkersNeedingYouFirst(workers, led).map(item => item.task_id)).toEqual([
      'approval-a', 'approval-b', 'working', 'settled-a', 'settled-b',
    ]);
    expect(workers.map(item => item.task_id)).toEqual(before);
  });

  it('反复排序得到相同结果', () => {
    const workers = ordered();
    const once = sortWorkersNeedingYouFirst(workers, led).map(item => item.task_id);
    expect(sortWorkersNeedingYouFirst(workers, led).map(item => item.task_id)).toEqual(once);
  });
});

describe('attentionContextFromSnapshot', () => {
  it('登记主控且无需恢复时才算活动主控', () => {
    const coordinator = { instance_id: 'codex-one', session_id: null };
    expect(attentionContextFromSnapshot(project({ coordinator })).coordinatorActive).toBe(true);
    expect(attentionContextFromSnapshot(project({
      coordinator,
      recovery: { session_id: 'session-1', reason: '进程中断', available: true },
    })).coordinatorActive).toBe(false);
    expect(attentionContextFromSnapshot(project()).coordinatorActive).toBe(false);
  });

  it('把待批与待答事实一并带上', () => {
    const context = attentionContextFromSnapshot(project({
      pending_approvals: [{ id: 'approval-1', task_id: 'task-one', instance_id: 'codex-one', kind: 'tool', summary: '执行命令' }],
      pending_questions: [{ id: 'question-1', task_id: 'task-one', question: '继续吗？', answer: null }],
    }));
    expect(context.pendingApprovals).toHaveLength(1);
    expect(context.pendingQuestions).toHaveLength(1);
  });
});

describe('createGenerationFence', () => {
  it('同一代次内签发单调递增的序号', () => {
    const fence = createGenerationFence();
    const first = fence.issueToken();
    const second = fence.issueToken();
    expect(first.generation).toBe(fence.generation);
    expect(second.generation).toBe(fence.generation);
    expect(second.serial).toBe(first.serial + 1);
  });

  it('接受新回包后拒绝迟到的旧回包', () => {
    const fence = createGenerationFence();
    const first = fence.issueToken();
    const second = fence.issueToken();
    expect(fence.accept(second)).toBe(true);
    expect(fence.latestAcceptedSerial).toBe(second.serial);
    expect(fence.accept(first)).toBe(false);
    expect(fence.latestAcceptedSerial).toBe(second.serial);
  });

  it('已签发但晚于已接受序号的回包仍有效', () => {
    const fence = createGenerationFence();
    const first = fence.issueToken();
    const later = fence.issueToken();
    expect(fence.accept(first)).toBe(true);
    expect(fence.isCurrent(later)).toBe(true);
    expect(fence.accept(later)).toBe(true);
  });

  it('前进代次立即作废所有在途请求', () => {
    const fence = createGenerationFence();
    const stale = fence.issueToken();
    const generation = fence.advanceGeneration();
    expect(generation).toBeGreaterThan(stale.generation);
    expect(fence.isCurrent(stale)).toBe(false);
    expect(fence.accept(stale)).toBe(false);
    expect(fence.latestAcceptedSerial).toBe(0);
  });

  it('新代次从序号 1 重新签发并接受', () => {
    const fence = createGenerationFence();
    fence.issueToken();
    fence.accept(fence.issueToken());
    const generation = fence.advanceGeneration();
    const fresh = fence.issueToken();
    expect(fresh).toEqual({ generation, serial: 1 });
    expect(fence.accept(fresh)).toBe(true);
  });
});

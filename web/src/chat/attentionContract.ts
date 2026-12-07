/**
 * 协作注意力契约：一条执行者消息是给用户看的，还是给主控看的，以及多条车道该按什么顺序阅读。
 *
 * 有活动主控时，执行者的常规完成、主控可代为验收的结果，以及等待主控答复的提问都属于
 * `coordinator_only`，不弹用户级红点；审批、用户自己的提问、失败、待核对与必须由用户验收的
 * 结果进入 `needs_user`。同一次切换主控或重跑 Run 产生的迟到异步回包，用
 * `createGenerationFence()` 的代际 + 序号双栅栏丢弃。
 */
import { workerStartupFailure } from '../execution/startupFailure';
import { workerHasRunningTurn } from './collaborationTasks';
import type { ProjectSnapshot, WorkerCard } from './types';

export type WorkerAttentionLane = 'needs_user' | 'coordinator_only' | 'working' | 'queued' | 'settled';

/** 需要用户的原因，按阅读优先级排列（见 `NEEDS_USER_RANK`）。 */
export type NeedsUserReason =
  | 'approval'
  | 'question'
  | 'failure'
  | 'reconciliation'
  | 'review'
  | 'user_action'
  | 'user_owned';

export type WorkerAttention = {
  lane: WorkerAttentionLane;
  /** 仅 `needs_user` 有原因；其余车道为 null。 */
  reason: NeedsUserReason | null;
  /** 这条消息是否应进入用户的全局提醒（红点／待办）。 */
  needsUser: boolean;
};

export type AttentionQuestionRef = {
  task_id: string | null;
  /** 有 Run 归属的执行者提问默认由主控回答；任务级提问直接面向用户。 */
  run_id?: string | null;
  answer: string | null;
  closed_reason?: string | null;
};

export type AttentionContext = {
  /** 此对话登记了主控且没有待恢复状态：执行者的常规结果会回到主控。 */
  coordinatorActive: boolean;
  pendingApprovals?: readonly { task_id: string | null }[];
  pendingQuestions?: readonly AttentionQuestionRef[];
};

/** 用对话快照构造上下文；恢复中的对话不把主控当作可接收结果的活动主控。 */
export function attentionContextFromSnapshot(project: ProjectSnapshot): AttentionContext {
  return {
    coordinatorActive: Boolean(project.coordinator) && !project.recovery,
    pendingApprovals: project.pending_approvals,
    pendingQuestions: project.pending_questions,
  };
}

const NEEDS_USER_RANK: Record<NeedsUserReason, number> = {
  approval: 0,
  question: 1,
  failure: 2,
  reconciliation: 3,
  review: 4,
  user_action: 5,
  user_owned: 6,
};

const LANE_RANK: Record<WorkerAttentionLane, number> = {
  needs_user: 0,
  working: 1,
  queued: 2,
  coordinator_only: 3,
  settled: 4,
};

function isRetrying(worker: WorkerCard): boolean {
  return Boolean(worker.auto_retry || worker.native_retry);
}

function isCompleted(worker: WorkerCard): boolean {
  return worker.status === 'completed' || worker.stage?.stage === 'done';
}

function isCancelled(worker: WorkerCard): boolean {
  return worker.control === 'cancelled'
    || worker.status === 'cancelled'
    || worker.status === 'withdrawn'
    || Boolean(worker.withdrawal);
}

function isFailed(worker: WorkerCard): boolean {
  if (isCompleted(worker) || isCancelled(worker)) return false;
  return worker.stage?.stage === 'failed'
    || worker.status === 'failed'
    || Boolean(workerStartupFailure(worker))
    || (!isRetrying(worker) && (worker.turn_state === 'failed' || worker.exit === 'failed'));
}

function isInterrupted(worker: WorkerCard): boolean {
  return !isCompleted(worker)
    && !isCancelled(worker)
    && !isFailed(worker)
    && !isRetrying(worker)
    && (worker.turn_state === 'interrupted' || worker.exit === 'interrupted');
}

function hasPendingApproval(worker: WorkerCard, context: AttentionContext): boolean {
  return worker.status === 'awaiting_authorization'
    || worker.status === 'awaiting_approval'
    || (context.pendingApprovals ?? []).some(item => item.task_id === worker.task_id);
}

function hasOpenQuestion(worker: WorkerCard, context: AttentionContext): boolean {
  return Boolean(worker.pending_question)
    || worker.status === 'awaiting_user'
    || worker.stage?.stage === 'executor_question'
    || (context.pendingQuestions ?? []).some(
      item => item.task_id === worker.task_id && !item.answer && !item.closed_reason,
    );
}

function isRunBound(value: string | null | undefined): boolean {
  return typeof value === 'string' && value.length > 0;
}

/**
 * 提问是否等用户回答。服务推导的阶段优先：`waiting_on: 'user'` 即用户是下一行动人。
 * 没有阶段信息时，执行者的 Run 级提问默认由活动主控回答，任务级提问直接归用户。
 */
function questionNeedsUser(worker: WorkerCard, context: AttentionContext): boolean {
  if (!hasOpenQuestion(worker, context)) return false;
  if (worker.stage) return worker.stage.waiting_on === 'user';
  if (worker.pending_question) return !context.coordinatorActive;
  return (context.pendingQuestions ?? []).some(item =>
    item.task_id === worker.task_id
    && !item.answer
    && !item.closed_reason
    && !(context.coordinatorActive && isRunBound(item.run_id)));
}

/** 已交给主控、不该弹给用户的等待：执行者提问与主控验收。 */
function waitsOnCoordinator(worker: WorkerCard, context: AttentionContext): boolean {
  if (!context.coordinatorActive) return false;
  if (worker.stage?.waiting_on === 'user') return false;
  return Boolean(worker.pending_question)
    || worker.stage?.stage === 'executor_question'
    || worker.stage?.stage === 'needs_review'
    || worker.status === 'awaiting_review';
}

function needsReconciliation(worker: WorkerCard): boolean {
  return worker.status === 'needs_reconciliation'
    || worker.stage?.stage === 'needs_reconciliation'
    || worker.stop_state?.state === 'reconcile'
    || worker.turn_state === 'reconcile';
}

function reviewNeedsUser(worker: WorkerCard, context: AttentionContext): boolean {
  const awaitingReview = worker.status === 'awaiting_review' || worker.stage?.stage === 'needs_review';
  if (!awaitingReview) return false;
  return worker.review_policy === 'user_required'
    || worker.stage?.waiting_on === 'user'
    || !context.coordinatorActive;
}

/** 服务已判定需要用户、但本地没有更具体事实时的兜底。 */
function needsGenericUserAction(worker: WorkerCard): boolean {
  if (worker.stage) return worker.stage.waiting_on === 'user';
  return worker.status === 'needs_attention';
}

/** 直接由用户拥有的任务没有活动主控时，已提交的结果没有别的接收者。 */
function isUnownedSubmission(worker: WorkerCard, context: AttentionContext): boolean {
  return Boolean(worker.submitted)
    && worker.status !== 'completed'
    && !worker.coordinator_id
    && !context.coordinatorActive;
}

/** 服务报告的 `needs_user` 阶段已带原因，用它决定同组内的阅读顺序。 */
function stageNeedsUserReason(worker: WorkerCard): NeedsUserReason | null {
  if (worker.stage?.stage !== 'needs_user') return null;
  switch (worker.stage.reason) {
    case 'approval':
    case 'declined':
      return 'approval';
    case 'user_question':
      return 'question';
    case 'recovery':
      return 'reconciliation';
    case 'user_review':
      return 'review';
    default:
      return 'user_action';
  }
}

function firstNeedsUserReason(worker: WorkerCard, context: AttentionContext): NeedsUserReason | null {
  // 用户主动暂停优先：暂停的任务不在跑道上催办，恢复与否仍由用户决定。
  if (isPaused(worker)) return null;
  const staged = stageNeedsUserReason(worker);
  if (staged) return staged;
  if (hasPendingApproval(worker, context)) return 'approval';
  if (questionNeedsUser(worker, context)) return 'question';
  if (isFailed(worker)) return 'failure';
  if (needsReconciliation(worker)) return 'reconciliation';
  if (reviewNeedsUser(worker, context)) return 'review';
  if (needsGenericUserAction(worker)) return 'user_action';
  if (isUnownedSubmission(worker, context)) return 'user_owned';
  return null;
}

function isPaused(worker: WorkerCard): boolean {
  return worker.control === 'paused' || worker.status === 'paused' || worker.stage?.stage === 'paused';
}

function isStopping(worker: WorkerCard): boolean {
  return Boolean(worker.stop_state) || worker.stage?.stage === 'stopping';
}

function isWorking(worker: WorkerCard): boolean {
  return workerHasRunningTurn(worker)
    || (worker.stage?.stage === 'working' && (worker.started || worker.turn_state === 'running'))
    || (worker.status === 'running' && worker.started && !worker.exit && !worker.queue_reason)
    || Boolean(worker.auto_retry?.sent)
    || worker.native_retry?.phase === 'retrying';
}

function lane(lane: WorkerAttentionLane): WorkerAttention {
  return { lane, reason: null, needsUser: false };
}

/**
 * 判断一条执行者消息的去向。
 *
 * 已结束的任务先归位：完成交给主控或收尾，取消／中断收尾。其余按用户是否需要行动排序，
 * `needs_user` 优先于运行中与排队；等待主控答复或验收的执行者归 `coordinator_only`，
 * 不进入用户的全局提醒。
 */
export function evaluateWorkerAttention(worker: WorkerCard, context: AttentionContext): WorkerAttention {
  if (isCompleted(worker)) return lane(context.coordinatorActive ? 'coordinator_only' : 'settled');
  if (isCancelled(worker)) return lane('settled');

  const reason = firstNeedsUserReason(worker, context);
  if (reason) return { lane: 'needs_user', reason, needsUser: true };

  if (isInterrupted(worker)) return lane('settled');
  if (isPaused(worker) || worker.session_parked) return lane('settled');
  if (waitsOnCoordinator(worker, context)) return lane('coordinator_only');
  if (isStopping(worker) || isWorking(worker)) return lane('working');
  return lane('queued');
}

/**
 * 稳定的注意力排序：待用户（审批 > 待答复 > 失败 > 待核对 > 待验收 > 其他用户动作 > 无人接收的结果）
 * → 运行中 → 排队中 → 主控新闻 → 已结束。同组保持输入顺序，输入数组不被修改。
 */
export function sortWorkersNeedingYouFirst<T extends WorkerCard>(
  workers: readonly T[],
  context: AttentionContext,
): T[] {
  return workers
    .map((worker, index) => ({ worker, index, attention: evaluateWorkerAttention(worker, context) }))
    .sort((left, right) => {
      const laneOrder = LANE_RANK[left.attention.lane] - LANE_RANK[right.attention.lane];
      if (laneOrder !== 0) return laneOrder;
      const reasonOrder = (left.attention.reason ? NEEDS_USER_RANK[left.attention.reason] : 0)
        - (right.attention.reason ? NEEDS_USER_RANK[right.attention.reason] : 0);
      return reasonOrder !== 0 ? reasonOrder : left.index - right.index;
    })
    .map(item => item.worker);
}

export type GenerationToken = { readonly generation: number; readonly serial: number };

export type GenerationFence = {
  /** 当前代次；切换对话、主控或重跑 Run 时前进。 */
  readonly generation: number;
  /** 当前代次已接受的最大序号；同代次更小的回包都是迟到或乱序。 */
  readonly latestAcceptedSerial: number;
  /** 使此前所有在途请求失效，返回新代次。 */
  advanceGeneration(): number;
  /** 在当前代次签发单调递增的序号。 */
  issueToken(): GenerationToken;
  isCurrent(token: GenerationToken): boolean;
  /** 原子地核对并推进已接受序号；过期或乱序返回 false。 */
  accept(token: GenerationToken): boolean;
};

/**
 * `generation + serial` 双栅栏：代次处理“整体切换”，序号处理“同一次切换内的乱序回包”。
 * 只有当前代次且不早于已接受序号的回包能落地；签发序号在代次内单调递增。
 */
export function createGenerationFence(): GenerationFence {
  let generation = 1;
  let issuedSerial = 0;
  let acceptedSerial = 0;

  const isCurrent = (token: GenerationToken) =>
    token.generation === generation && token.serial >= acceptedSerial;

  return {
    get generation() {
      return generation;
    },
    get latestAcceptedSerial() {
      return acceptedSerial;
    },
    advanceGeneration() {
      generation += 1;
      issuedSerial = 0;
      acceptedSerial = 0;
      return generation;
    },
    issueToken() {
      issuedSerial += 1;
      return { generation, serial: issuedSerial };
    },
    isCurrent,
    accept(token) {
      if (!isCurrent(token)) return false;
      acceptedSerial = token.serial;
      return true;
    },
  };
}

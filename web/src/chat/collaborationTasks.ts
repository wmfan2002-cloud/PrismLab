import { projectQuestions, unlistedCoordinatorRecovery, waitsForCoordinator } from '../progress/presentation';
import { runKey, type FeedState } from './feed/feedStore';
import type { TurnState } from './feed/types';
import { instanceRuntimeLabel } from './labels';
import type { AgentInstance, ProjectSnapshot, TaskStageName, TaskStageView, WorkerCard } from './types';
import { workerState, type WorkerState } from './workerState';
import { startupFailureSummary, workerStartupFailure } from '../execution/startupFailure';

export type CollaborationFilter = 'current' | 'all' | 'attention' | 'completed';

/** A positive native-turn fact, not a prediction that the task is ready to dispatch. */
export function workerHasRunningTurn(worker: WorkerCard, state: TurnState | null | undefined = worker.turn_state) {
  return !!worker.run_id && state === 'running' && !worker.exit && !worker.withdrawal && worker.control === 'active'
    && !workerStartupFailure(worker) && !worker.stop_state && !worker.session_parked && worker.native_retry?.phase !== 'waiting'
    && !worker.pending_question && !['completed', 'cancelled', 'awaiting_review', 'awaiting_authorization', 'pending_execution', 'needs_attention', 'paused', 'withdrawn'].includes(worker.status);
}

/** 验收候选与回流回执须属于当前 Task／Run／提交，旧修订的返回不能冒充当前结果。 */
export function currentResultReturn(worker: WorkerCard) {
  const receipt = worker.result_return;
  return receipt && worker.submitted && receipt.run_id === worker.run_id && receipt.submission_id === worker.submission_id
    && receipt.revision === worker.submission_revision && receipt.revision === worker.current_revision ? receipt : null;
}

export function collaborationTasks(project: ProjectSnapshot, workers: WorkerCard[], runs: FeedState['runs'], instances: AgentInstance[]) {
  const { unanswered, delivery } = projectQuestions(project);
  return workers.map((worker, index) => {
    const originalState = workerState(worker); const run = worker.run_id ? runs[runKey(worker.task_id, worker.run_id)] : undefined;
    const startup = workerStartupFailure(worker);
    const instance = instances.find(item => item.instance_id === worker.instance_id);
    const approval = project.pending_approvals.some(item => item.task_id === worker.task_id);
    const ownsRun = (item: { task_id: string | null; run_id?: string | null }) => item.task_id === worker.task_id && (!item.run_id || item.run_id === worker.run_id);
    const recovery = project.recovery_items.some(ownsRun);
    const answerDelivery = delivery.some(ownsRun);
    const openQuestions = unanswered.filter(item => ownsRun(project.question_history.find(record => record.id === item.id) ?? item));
    const userQuestion = openQuestions.some(item => !waitsForCoordinator(project, item));
    const question = !!worker.pending_question || answerDelivery || openQuestions.length > 0;
    const receipt = currentResultReturn(worker);
    const returnedToCoordinator = !!receipt?.recipient && receipt.recipient === project.coordinator?.instance_id
      && ['accepted', 'processed'].includes(receipt.delivery);
    const awaitingReview = worker.status === 'awaiting_review';
    const userReview = awaitingReview && (worker.review_policy === 'user_required' || !project.coordinator);
    const resultCurrent = worker.submitted && worker.submission_revision === worker.current_revision;
    // 服务报告阶段时以它为准（与主控任务板一致）；答复投递失败只有页面知道，仍由页面判断。
    const staged = worker.stage && !answerDelivery && !worker.stop_state ? stageState(worker, worker.stage, originalState, !!project.coordinator) : null;
    const terminal = worker.status === 'completed' || worker.status === 'cancelled' || worker.control === 'cancelled';
    const attention = !!worker.stop_state || (!terminal && !!startup) || (worker.stage
      ? ATTENTION_STAGES.has(worker.stage.stage) || worker.stage.waiting_on === 'user' || answerDelivery
      : originalState.tone === 'amber' || awaitingReview || approval || recovery || question);
    const pendingRun = [worker.turn_state, run?.turn_state].some(value => value && ['planned', 'writing', 'accepted', 'running', 'reconcile', 'abandoned'].includes(value)) || !!worker.run_id && !worker.exit && !worker.withdrawal;
    const current = !terminal || attention || pendingRun;
    const running = workerHasRunningTurn(worker, run?.turn_state ?? worker.turn_state) && !approval && !recovery && !question;
    const historical = worker.revision !== worker.current_revision;
    const turnNeedsDetail = [worker.turn_state, run?.turn_state].some(value => value && value !== 'completed');
    const unstarted = !worker.run_id && worker.control === 'active' && ['pending_execution', 'awaiting_authorization'].includes(worker.status) && !approval && !recovery && !question;
    const compact = unstarted || terminal && (!worker.run_id || !!worker.exit || !!worker.withdrawal) && !turnNeedsDetail && !attention && !historical;
    const urgent = attention && (!!startup || approval || recovery || answerDelivery || userReview || worker.status === 'needs_attention' || ['reconcile', 'abandoned', 'failed', 'interrupted'].includes(worker.turn_state ?? '') || worker.exit === 'failed');
    let state = originalState;
    let waitingFor: 'user' | 'coordinator' | 'delivery' | 'lab' | null = null;
    let resultLabel: string | null = resultCurrent ? '结果已提交' : null;
    if (resultCurrent && receipt?.recipient === project.coordinator?.instance_id) {
      if (returnedToCoordinator) resultLabel = '结果已送达主控';
      else if (receipt && ['queued', 'writing'].includes(receipt.delivery)) resultLabel = '结果待送达主控';
      else if (receipt && ['reconcile', 'failed'].includes(receipt.delivery)) resultLabel = '结果回传待核对';
    }
    if (!terminal && worker.control === 'active' && !worker.withdrawal) {
      if (worker.stop_state) state = originalState;
      else if (staged && worker.stage) { state = staged; waitingFor = worker.stage.waiting_on === 'user' ? 'user' : worker.stage.waiting_on === 'coordinator' ? 'coordinator' : worker.stage.waiting_on === 'lab' ? 'lab' : null; }
      else if (approval) { state = { label: '执行请求待处理', tone: 'amber' }; waitingFor = 'user'; }
      else if (recovery) { state = { label: '运行需要恢复', tone: 'amber' }; waitingFor = 'user'; }
      else if (answerDelivery) { state = { label: '答复投递待处理', tone: 'amber' }; waitingFor = 'user'; }
      else if (question) { const coordinatorAnswers = !!project.coordinator && !userQuestion; waitingFor = coordinatorAnswers ? 'coordinator' : 'user'; state = { label: coordinatorAnswers ? '等待主控答复' : '等待你的答复', tone: coordinatorAnswers ? 'neutral' : 'amber' }; }
      else if (awaitingReview) {
        waitingFor = userReview ? 'user' : returnedToCoordinator ? 'coordinator' : receipt?.recipient ? 'delivery' : null;
        state = { label: userReview ? '等待你验收' : returnedToCoordinator ? '等待主控判断' : resultLabel ?? '结果待验收', tone: userReview ? 'amber' : 'neutral' };
      } else if (['cost_reservation', 'startup_queue'].includes(worker.queue_reason ?? '') || ['cost_reservation', 'startup_queue'].includes(worker.auto_retry?.held ?? '')) { state = originalState; waitingFor = 'lab'; }
      else if (worker.status === 'awaiting_authorization') state = { label: '待安排', tone: 'neutral' };
      else if (worker.status === 'pending_execution' && !worker.queue_reason) state = { label: historical ? '新要求待开始' : '待开始', tone: 'neutral' };
      else if (worker.status !== 'needs_attention') {
        if (worker.turn_state === 'planned' || worker.turn_state === 'writing') state = { label: '正在交给执行者', tone: 'neutral' };
        else if (worker.turn_state === 'accepted' || worker.delivered && !worker.started && !worker.exit) state = { label: '等待执行者开始', tone: 'neutral' };
      }
    }
    if (awaitingReview && returnedToCoordinator && receipt?.follow_up) {
      const follow = receipt.follow_up;
      resultLabel = follow.state === 'unhandled' ? '主控尚未处理结果' : `已提醒主控 ${follow.count} 次`;
      state = { ...state, detail: follow.state === 'unhandled' ? '结果已送达主控，等待其继续处理。' : `结果已送达，Lab 已提醒主控 ${follow.count} 次。` };
    }
    // Startup failure and the stage's waiting owner are independent facts; neither replaces the other's receipt.
    if (startup) state = { ...state, label: state.label.includes('启动失败') ? state.label : `启动失败 · ${state.label}`, detail: startupFailureSummary(startup) };
    const priority = urgent ? 0 : running ? 1 : awaitingReview ? 2 : attention && !unstarted ? 3 : current ? 4 : 5;
    const search = [worker.task_id, worker.current_goal, worker.goal, worker.label, worker.summary, worker.pending_question, state.label, instance?.label, instance?.model, instance && instanceRuntimeLabel(instance)].filter(Boolean).join(' ').toLocaleLowerCase();
    return { worker, state, run, instance, historical, compact, attention, current, running, priority, search, index, waitingFor, userReview, resultCurrent, resultLabel, returnedToCoordinator };
  });
}

const ATTENTION_STAGES = new Set<TaskStageName>(['needs_user', 'needs_reconciliation', 'executor_question', 'needs_review', 'failed', 'idle']);
const STAGE_USER: Record<string, string> = { approval: '执行请求待处理', declined: '执行请求已拒绝 · 待处理', recovery: '运行需要恢复', user_review: '等待你验收', user_question: '等待你的答复' };
const STAGE_QUEUED: Record<string, WorkerState> = {
  member_assignment: { label: '等待你确认点名成员', tone: 'amber' },
  member_source_pending: { label: '等待派工来源恢复', tone: 'neutral' },
  startup_queue: { label: '等待原生启动', tone: 'neutral' },
  parallel_limit: { label: '排队中 · 同时工作的执行者已满', tone: 'neutral' },
  sessions: { label: '排队中 · 会话已满', tone: 'neutral' },
  paused: { label: '排队中 · 对话已暂停', tone: 'amber' },
  budget: { label: '排队中 · 预算已用完', tone: 'amber' },
  cost_reservation: { label: '等待在途费用结算', tone: 'neutral' },
  starting: { label: '正在启动', tone: 'neutral' },
  input_parallel_limit: { label: '新消息待送达 · 等空位', tone: 'neutral' },
  global_process_limit: { label: '排队中 · 全服务进程已满', tone: 'neutral' },
  instance_parallel_limit: { label: '排队中 · 此实例并行已满', tone: 'neutral' },
  runtime_parallel_limit: { label: '排队中 · 此 Agent 并行已满', tone: 'neutral' },
  sessions_unconfirmed: { label: '排队中 · 会话待核对', tone: 'amber' },
};

/** Lab 推导阶段对应的卡片状态；返回 null 时沿用页面自身的推导（待验收的回执细分）。 */
function stageState(worker: WorkerCard, stage: TaskStageView, original: WorkerState, coordinator: boolean): WorkerState | null {
  const explained = (label: string): WorkerState => ({ label, tone: 'amber', detail: original.detail });
  const tried = `已尝试 ${stage.attempts} 次`;
  switch (stage.stage) {
    case 'stopping': return { label: '停止中', tone: 'amber', detail: original.detail };
    case 'needs_user': return { label: STAGE_USER[stage.reason ?? ''] ?? '等待你处理', tone: 'amber' };
    case 'needs_reconciliation': return explained('失败后待核对影响');
    case 'executor_question': return coordinator ? { label: '等待主控答复 · 你也可以先答复', tone: 'neutral' } : { label: '等待你的答复', tone: 'amber' };
    case 'failed':
      if (stage.reason === 'retries_exhausted') return explained('运行失败 · 自动重试已用完');
      if (stage.reason === 'interrupted') return explained(`已中断 · ${tried}`);
      if (stage.reason === 'no_submission') return explained(`已结束未提交 · ${tried}`);
      return explained(`运行失败 · ${tried}`);
    case 'idle':
      if (stage.reason === 'rework') return { label: '已要求返工 · 待重新开始', tone: 'neutral' };
      return stage.reason === 'no_submission' ? { label: '本轮结束未提交', tone: 'amber' } : { label: '本轮已结束', tone: 'neutral' };
    case 'ready': return { label: stage.reason === 'dependencies_accepted' ? '前置已完成 · 待安排' : stage.reason === 'after_rework' ? '新要求待开始' : '待开始', tone: 'neutral' };
    case 'waiting_dependency': return { label: '等待前置任务', tone: 'neutral' };
    case 'queued': {
      if (stage.reason === 'lab_retry') return worker.auto_retry ? original : { label: '自动继续中', tone: 'neutral' };
      const queued = STAGE_QUEUED[stage.reason ?? ''];
      return queued ? { ...queued, detail: original.detail } : { label: '排队中', tone: 'neutral' };
    }
    case 'working':
      if (worker.turn_state === 'planned' || worker.turn_state === 'writing') return { label: '正在交给执行者', tone: 'neutral' };
      if (worker.turn_state === 'accepted' || worker.delivered && !worker.started && !worker.exit) return { label: '等待执行者开始', tone: 'neutral' };
      return original;
    case 'paused': return { label: '已暂停', tone: 'amber' };
    default: return null;
  }
}

export type CollaborationTask = ReturnType<typeof collaborationTasks>[number];

export function visibleCollaborationTasks(items: ReturnType<typeof collaborationTasks>, filter: CollaborationFilter, query: string) {
  const words = query.trim().toLocaleLowerCase().split(/\s+/).filter(Boolean);
  return items.filter(item => (filter === 'all' || (filter === 'current' ? item.current : filter === 'completed' ? item.worker.status === 'completed' : item.attention))
    && words.every(word => item.search.includes(word)))
    .sort((a, b) => a.priority - b.priority || a.index - b.index);
}

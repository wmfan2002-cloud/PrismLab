import { compareDecimal } from './feed/feedStore';
import type { TurnView } from './feed/types';
import { isTerminalTurn, turnLabel } from './transcript/presentation';
import { runtimeWaitReason } from './runtimeActivity';
import { reportedBudgetLabel } from './ReportedBudget';
import { pendingMessageDelivery } from './messageDelivery';
import type { Message, ProjectSnapshot, WorkerCard } from './types';
import { startupFailureSummary, startupFailureTitle, workerStartupFailure } from '../execution/startupFailure';

export type WorkerTone = 'neutral' | 'teal' | 'amber' | 'green' | 'muted';

export type WorkerState = { label: string; tone: WorkerTone; detail?: string };

/**
 * How the card's Run ended, from its latest turn and process exit. A failed or stopped turn is not "待核对": only an
 * unknown input or process result (`reconcile`/`abandoned`) asks the user to check side effects, and `detail` says why.
 */
function runOutcome(worker: WorkerCard): WorkerState | null {
  switch (worker.turn_state) {
    case 'reconcile': return { label: '待核对', tone: 'amber', detail: '该轮输入或进程的结束结果未确认；请先核对已有修改与命令，再决定是否重试。' };
    case 'abandoned': return { label: '待核对', tone: 'amber', detail: '旧进程已确认停止，但该轮结果未知；请核对已有修改与命令。' };
    case 'failed': return { label: '该轮失败', tone: 'amber', detail: '执行者本轮失败，未提交结果；原因见运行记录。' };
    case 'interrupted': return { label: '已中断', tone: 'amber', detail: '本轮按停止请求结束，未提交结果。' };
    default: break;
  }
  if (worker.exit === 'succeeded') return { label: '已退出未提交', tone: 'amber' };
  if (worker.exit === 'interrupted') return { label: '已中断 · 未提交', tone: 'amber' };
  if (worker.exit === 'failed') return { label: '异常退出 · 未提交', tone: 'amber', detail: '进程异常退出，未提交结果；请核对已有修改。' };
  return null;
}

/** Why a dispatched Run has not started, or why new input for its open session waits, as the service reports it. */
const QUEUED: Record<string, WorkerState> = {
  member_assignment: { label: '等待你确认点名成员', tone: 'amber', detail: '本次执行成员不在原消息的点名范围内，启动和新输入已阻断；请处理待答问题，并沿原派工或恢复入口确认成员。' },
  member_source_pending: { label: '等待派工来源恢复', tone: 'neutral', detail: 'Lab 正在核对已保存的计划或修订回执，来源恢复后继续；原运行和输入队列保留。' },
  independent_review_source_changed: { label: '审查目标已变化', tone: 'amber', detail: '源要求或提交已变化；原审查和意见保留，请在源任务中为当前提交重新安排审查。' },
  independent_review_source_paused: { label: '审查等待源任务恢复', tone: 'amber', detail: '源任务已暂停；审查与输入保留，恢复源任务后继续。' },
  independent_review_not_independent: { label: '审查者身份需调整', tone: 'amber', detail: '此实例参与了这次实现或与固定审查者不同；请在源任务中选择未参与实现的实例。' },
  independent_review_materials_changed: { label: '审查材料版本需核对', tone: 'amber', detail: '输入与已冻结材料版本不一致；请恢复准确输入版本后继续。' },
  revision_authorization: { label: '新要求待授权送达', tone: 'amber', detail: '当前运行还在旧修订；请沿此任务的修订授权与送达入口继续，保留原运行和输入。' },
  startup_queue: { label: '等待原生启动', tone: 'neutral', detail: 'Lab 按顺序启动原生会话；本次输入仍在队列，开始状态沿原生回执确认。' },
  parallel_limit: { label: '排队中 · 等空位', tone: 'neutral', detail: '同时工作的 Agent 已达上限（可在团队面板调整），前面的结束本轮后自动开始。' },
  sessions: { label: '排队中 · 会话已满', tone: 'neutral', detail: '这个对话打开的会话太多，有会话关闭后自动开始。' },
  paused: { label: '排队中 · 对话已暂停', tone: 'amber', detail: '恢复对话后自动开始。' },
  budget: { label: '排队中 · 预算限制', tone: 'amber', detail: '当前任务受到用量限制；请在用量设置中核对或调整。' },
  cost_reservation: { label: '等待在途费用结算', tone: 'neutral', detail: 'Lab 按费用回执核对在途预留，出现预算余量后继续。' },
  input_parallel_limit: { label: '新消息待送达 · 等空位', tone: 'neutral', detail: '发给这个执行者的新消息（答复或补充）已保存；同时工作的 Agent 已达上限，有 Agent 结束本轮后自动送达。你自己发的消息可多占一个位置。' },
  global_process_limit: { label: '排队中 · 全服务进程已满', tone: 'neutral', detail: '其他工作区与对话共用本机进程上限，出现空位后自动继续。可在用量设置调整全服务并行。' },
  instance_parallel_limit: { label: '排队中 · 此实例并行已满', tone: 'neutral', detail: '同一工作区内，此实例在多个对话共用并行上限；已有工作继续运行，出现空位后自动继续。' },
  runtime_parallel_limit: { label: '排队中 · 此 Agent 并行已满', tone: 'neutral', detail: '这个运行时在全服务已达并行上限，出现空位后自动继续。' },
  sessions_unconfirmed: { label: '排队中 · 会话待核对', tone: 'amber', detail: '已有会话的停止结果尚未确认；核对恢复状态后再安排新工作。' },
  coordinator_retry_backoff: { label: '故障后自动继续 · 退避等待', tone: 'neutral', detail: '主控遇到上游瞬时故障，退避结束后在原会话中自动继续。' },
  coordinator_retry_exhausted: { label: '自动继续已用完 3 次', tone: 'amber', detail: '主控仍然失败。核对原失败原因后，发送新的明确指令或按现有恢复入口继续。' },
  coordinator_failure: { label: '主控非瞬时失败', tone: 'amber', detail: '原因见失败轮次。处理登录、额度或配置等具体问题后，发送新的明确指令或按现有恢复入口继续。' },
};

/** An exhausted or non-transient failure remains a user continuation boundary until the service clears it. */
export function coordinatorFaultState(project: ProjectSnapshot): WorkerState | null {
  const retry = project.coordinator_retry;
  if (retry?.phase === 'exhausted') return { label: `自动继续已用完 ${retry.max} 次`, tone: 'amber', detail: `主控仍因“${retry.reason}”失败。核对失败原因后，发送新的明确指令或按现有恢复入口继续。` };
  if (retry?.phase === 'blocked') return { label: `主控非瞬时失败 · ${retry.reason}`, tone: 'amber', detail: '处理失败原因后，发送新的明确指令或按现有恢复入口继续。' };
  const reason = project.coordinator_queue_reason;
  return reason === 'coordinator_retry_exhausted' || reason === 'coordinator_failure' ? QUEUED[reason] : null;
}

/** Why the Lab's same-session continuation waits, as the service reports it. */
const RETRY_HELD: Record<string, [string, string]> = {
  member_assignment: ['等待你确认点名成员', '成员范围不符合原消息，原恢复请求和输入队列保留；请先处理准确的成员决定。'],
  member_source_pending: ['等待派工来源恢复', 'Lab 正在核对原计划或修订回执；来源恢复前不投递新的任务输入。'],
  independent_review_source_changed: ['审查目标已变化', '源要求或提交已变化；原恢复请求保留，请为当前提交重新安排审查。'],
  independent_review_source_paused: ['等待源任务恢复', '源任务已暂停；恢复源任务后继续原审查会话。'],
  independent_review_not_independent: ['审查者身份需调整', '审查者参与了这次实现或与固定身份不同；请选择未参与实现的实例。'],
  independent_review_materials_changed: ['审查材料版本需核对', '请恢复审查目标已冻结的材料版本，原输入与会话保持。'],
  revision_authorization: ['新要求待授权送达', '当前运行还在旧修订；请沿原任务的修订授权与送达入口继续。'],
  startup_queue: ['等待原生启动', 'Lab 按顺序恢复原生会话；原登记会话与待发送输入保留。'],
  paused: ['对话已暂停', '恢复对话后自动继续。'],
  budget: ['预算限制', '在用量设置中核对或调整后自动继续。'],
  cost_reservation: ['等待在途费用结算', 'Lab 按费用回执核对在途预留，出现预算余量后继续原会话。'],
  parallel_limit: ['等空位', '同时工作的助手已达上限，有助手结束本轮后自动继续。'],
  dependencies: ['等待前置任务', '前置任务通过验收后继续原会话。'],
  global_process_limit: ['全服务进程已满', '全服务原生进程出现空位后继续原会话。'],
  instance_parallel_limit: ['此实例并行已满', '此助手在同项目的实例并行出现空位后继续原会话。'],
  runtime_parallel_limit: ['此 Agent 并行已满', '此运行时在全服务出现空位后继续原会话。'],
};

/** A Run the Lab continues in the same session after a passing upstream failure; not counted as a task retry. */
function autoRetryState(retry: NonNullable<WorkerCard['auto_retry']>): WorkerState {
  if (retry.sent) return { label: `执行中 · 自动继续 ${retry.attempt}/${retry.max}`, tone: 'teal', detail: '上一轮遇到上游暂时故障，Lab 已在同一会话中让助手接着做。' };
  if (retry.held) {
    const [why, detail] = RETRY_HELD[retry.held] ?? ['等待继续', 'Lab 已保存原继续请求，等待服务恢复投递条件。'];
    return { label: `自动重试 ${retry.attempt}/${retry.max} · ${why}`, tone: retry.held === 'cost_reservation' ? 'neutral' : 'amber', detail };
  }
  const reason = retry.category === 'rate_limited' ? '请求过于频繁' : '上游暂时不可用';
  return { label: `自动重试 ${retry.attempt}/${retry.max} · 等待中`, tone: 'amber', detail: `上游暂时故障（${reason}），Lab 稍后在同一会话中自动继续，不计入任务的重试次数。${retry.tools_ran ? '这一轮已有工具调用，继续时由助手先核对。' : ''}` };
}

function nativeRetryState(retry: NonNullable<WorkerCard['native_retry']>): WorkerState {
  const count = retry.attempt === null ? '' : retry.max_attempts === null ? ` · 第 ${retry.attempt} 次` : ` · ${retry.attempt}/${retry.max_attempts}`;
  const wait = retry.wait_ms === null ? '' : `，原生报告等待 ${Math.ceil(retry.wait_ms / 1000)} 秒`;
  return { label: `${retry.phase === 'waiting' ? 'Agent 等待重试' : 'Agent 正在重试'}${count}`, tone: 'neutral', detail: `原生 Agent 正在处理${retry.reason === 'rate_limited' ? '限流' : retry.reason === 'upstream_transient' ? '上游瞬时故障' : '本轮故障'}${wait}。` };
}

/** Authoritative card state of one executor task/run, from snapshot facts only (never from chat text). */
export function workerState(worker: WorkerCard): WorkerState {
  if (worker.stop_state) return worker.stop_state.state === 'stopping' ? { label: '停止中', tone: 'amber', detail: '停止请求已发出，正在等待原生退出确认。' } : { label: '停止结果待核对', tone: 'amber', detail: '原生退出结果尚未确认，先核对已有副作用。' };
  if (worker.control === 'cancelled' || worker.status === 'cancelled') return { label: '已取消', tone: 'muted' };
  if (worker.withdrawal || worker.status === 'withdrawn') return { label: '派发已撤回 · 未开工', tone: 'muted' };
  if (worker.control === 'paused' || worker.status === 'paused') return { label: '后续推进已暂停', tone: 'amber' };
  if (worker.status === 'completed') return { label: '已完成', tone: 'green' };
  const startup = workerStartupFailure(worker);
  if (startup) return { label: startupFailureTitle(startup), tone: 'amber', detail: startupFailureSummary(startup) };
  if (worker.status === 'awaiting_authorization') return { label: '当前要求待批准', tone: 'amber' };
  // The session exists and holds the requirements, but nothing has come back yet: not the same as work that has not been handed over.
  if (worker.status === 'pending_execution' && (worker.turn_state === 'writing' || worker.turn_state === 'accepted')) return { label: '已发出 · 等待响应', tone: 'neutral', detail: '任务要求已交给这个执行者，还没有收到它的任何输出。' };
  if (worker.status === 'pending_execution' && worker.queue_reason) return QUEUED[worker.queue_reason] ?? { label: '排队中', tone: 'neutral' };
  if (worker.status === 'pending_execution') return { label: '当前要求待执行', tone: 'neutral' };
  if (worker.status === 'awaiting_review' && worker.submission_outcome === 'blocked') return { label: '受阻 · 待处理', tone: 'amber', detail: '执行者报告无法继续，需要别人决定或补充；主控会处理或转给你，原因见提交的未完成项。' };
  if (worker.status === 'awaiting_review' && worker.submission_outcome === 'no_change') return { label: '无需改动 · 待验收', tone: 'neutral' };
  if (worker.status === 'awaiting_review') return { label: '待验收', tone: 'neutral' };
  if (worker.auto_retry) return autoRetryState(worker.auto_retry);
  if (worker.native_retry) return nativeRetryState(worker.native_retry);
  const outcome = runOutcome(worker);
  if (worker.status === 'needs_attention') return outcome ?? { label: '待核对', tone: 'amber', detail: '运行已结束但未提交结果；请核对已有修改。' };
  if (worker.queue_reason && QUEUED[worker.queue_reason]) return QUEUED[worker.queue_reason];
  if (worker.pending_question) return { label: '等待答复', tone: 'amber' };
  if (outcome) return outcome;
  if (worker.turn_state === 'completed') return worker.submitted ? { label: '本轮已结束', tone: 'neutral' } : { label: '本轮已结束 · 未提交', tone: 'amber' };
  if (worker.turn_state === 'planned') return { label: '等待投递', tone: 'neutral' };
  if (worker.turn_state === 'writing') return { label: '正在投递原生输入', tone: 'neutral' };
  if (worker.turn_state === 'accepted') return { label: '已送达待开始', tone: 'neutral' };
  if (worker.turn_state === 'running' || worker.started) return { label: '执行中', tone: 'teal' };
  if (worker.delivered) return { label: '已送达待开始', tone: 'neutral' };
  return { label: '待执行', tone: 'neutral' };
}

/** Positive work facts only: direct main-chat input or a role-bound turn; queued feedback is not a new instruction. */
function hasPendingCoordinatorInput(project: ProjectSnapshot, messages: Message[], turn: TurnView | null) {
  const coordinator = project.coordinator;
  if (!coordinator) return false;
  if (turn?.role === 'coordinator' && turn.instance_id === coordinator.instance_id
    && (turn.session_id === undefined || turn.session_id === coordinator.session_id)
    && ['planned', 'writing', 'accepted'].includes(turn.state)) return true;
  return messages.some(message => message.author === 'user' && message.task_id === null && message.run_id === null
    && message.target_run == null && message.recipient === coordinator.instance_id && pendingMessageDelivery(message));
}

/** Header restrictions keep actual control/retry facts; only pending input establishes a budget-held queue. */
export function coordinatorStatus(project: ProjectSnapshot, messages: Message[], turn: TurnView | null = null): string {
  if (project.handoff_pending) return '主控交接待恢复';
  if (!project.coordinator) return '';
  if (project.coordinator_process?.state === 'stopping') return '停止中 · 等待原生确认';
  if (project.recovery || project.recovery_items.length) return '运行待核对';
  if (project.status === 'paused') return project.conversation_id ? '此对话已暂停' : '项目已暂停';
  const wait = runtimeWaitReason(project, { instance_id: project.coordinator.instance_id, task_id: null });
  if (wait === 'question') return '等待问题答复';
  if (wait === 'approval') return '等待执行审批';
  const fault = coordinatorFaultState(project);
  if (fault) return fault.label;
  if (project.coordinator_retry) {
    const retry = project.coordinator_retry; const count = `${retry.attempt}/${retry.max}`;
    if (retry.phase === 'ending') return `故障后自动继续 ${count} · 正在结束连接`;
    if (retry.phase === 'running') return `故障后自动继续 ${count} · 执行中`;
    if (retry.phase === 'queued' && project.coordinator_queue_reason !== 'coordinator_retry_backoff') {
      const reason = project.coordinator_queue_reason;
      const label = reason === 'budget' ? reportedBudgetLabel(project.reported_budget) ?? '预算限制' : QUEUED[reason ?? '']?.label ?? '排队中';
      return `故障后自动继续 ${count} · ${label}`;
    }
    return `故障后自动继续 ${count} · ${retry.waiting_ms === null ? '退避等待' : `退避 ${Math.ceil(retry.waiting_ms / 1000)} 秒后继续`}`;
  }
  if (project.coordinator_native_retry) return nativeRetryState(project.coordinator_native_retry).label;
  if (project.coordinator_queue_reason === 'budget') {
    const running = project.coordinator_process ? project.coordinator_process.state === 'running' : turn?.state === 'running';
    if (running) return '执行中';
    const label = reportedBudgetLabel(project.reported_budget) ?? '预算限制';
    return hasPendingCoordinatorInput(project, messages, turn) ? `排队中 · ${label}` : label;
  }
  if (project.coordinator_queue_reason) return QUEUED[project.coordinator_queue_reason]?.label ?? '输入已保存 · 排队中';
  if (project.status === 'needs_attention') return '运行待核对';
  const input = [...messages].reverse().find(message => message.author === 'user' && message.task_id === null && message.run_id === null && message.target_run == null);
  if (input?.delivery === 'failed') return '输入投递失败';
  if (input?.delivery === 'reconcile') return '输入投递待核对';
  if (input?.delivery === 'queued') return '输入已保存 · 等待原生确认';
  if (input?.delivery === 'writing') return '正在投递原生输入';
  if (turn && (!input || turn.id === input.turn_id || compareDecimal(turn.order, input.sequence) > 0)) { const state = turnLabel(turn.state).label; return isTerminalTurn(turn.state) ? `该轮${state}` : state; }
  if (input?.turn_id && messages.some(message => message.author === 'coordinator' && message.kind === 'text' && message.turn_id === input.turn_id)) return '已收到原生输出';
  if (input?.delivery === 'accepted') return '原生已确认输入 · 等待回复';
  if (input?.delivery === 'processed') return '该轮已结束';
  return project.coordinator.session_id ? '原生会话已登记' : '已选定 · 尚未启动';
}

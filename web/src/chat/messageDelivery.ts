import type { Message } from './types';

export const DELIVERY = { queued: '已保存 · 待投递', writing: '正在投递', accepted: '原生输入已确认', processed: '对应轮次已结束', reconcile: '投递待核对', failed: '投递失败' };

/** A retirement belongs to the exact destination Run, independently of the message's source Task/Run. */
export function messageRetirement(message: Message) {
  const retirement = message.retirement;
  if (!retirement || !message.delivery_applicable || message.delivery !== 'queued' || message.effective_pending !== false
    || message.recipient === null || message.target_run == null
    || retirement.target_run !== message.target_run) return null;
  return retirement;
}

export function messageDeliveryLabel(message: Message): string | undefined {
  if (message.current_delivery && message.current_delivery.state !== 'next_turn') {
    const current = message.current_delivery;
    if (current.state === 'uncertain' && current.native_receipt === 'accepted') return '当前轮已确认接收 · 原轮执行待核对';
    return ({ prepared: '当前轮消息已保存 · 尚未写入', attempting: '当前轮消息写入中', awaiting_write: '当前轮消息已入写队列', written: '当前轮管道已写入 · 等待原生接受', accepted: '当前轮已确认接收', processed: '当前轮已确认接收并结束', not_written: '当前轮未写入 · 消息保留', rejected: '当前轮拒绝 · 消息保留', uncertain: '当前轮接受待核对 · 消息保留', next_turn: '已改送下轮' } as const)[current.state];
  }
  const retirement = messageRetirement(message);
  if (retirement) return retirement.reason === 'run_withdrawn' ? '原运行已撤回 · 未投递' : '原运行已结束 · 未投递';
  return message.delivery_applicable ? DELIVERY[message.delivery] : undefined;
}

/** Only queued is governed by effective_pending; writing/accepted remain their own unsettled delivery facts. */
export function pendingMessageDelivery(message: Message) {
  return message.delivery_applicable && (message.delivery === 'queued' ? message.effective_pending !== false
    : message.delivery === 'writing' || message.delivery === 'accepted');
}

const CURRENT_DELIVERY_ALERTS: ReadonlySet<string> = new Set(['not_written', 'rejected', 'uncertain']);

export type RoutineLabLifecycleStage = 'delivery' | 'started' | 'adoption' | 'submitted' | 'exited_ok';

export type RoutineLabLifecycleFact = {
  stage: RoutineLabLifecycleStage;
  shortLabel: string;
  fullText: string;
  revision: number;
  runId: string;
  instanceId: string;
};

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === 'object' && !Array.isArray(value);
}

/**
 * Matches backend `projects.rs` RecordFact projection guards while restricting to routine
 * success/progress milestones (`Delivery`, `Started`, `Adoption`, `Submitted`, `Exited: Succeeded`).
 * Failures, interrupts, observations, and unknown future kinds return `null`.
 */
function parseRoutineRecordFact(message: Message): RoutineLabLifecycleFact | null {
  if (message.author !== 'lab' || message.kind !== 'status') return null;
  const trimmed = message.text.trim();
  if (!trimmed.startsWith('{')) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    return null;
  }
  if (!isPlainRecord(parsed)) return null;
  const topKeys = Object.keys(parsed);
  if (topKeys.length !== 1 || !Object.hasOwn(parsed, 'RecordFact')) return null;
  const fact = parsed.RecordFact;
  if (!isPlainRecord(fact)) return null;

  const runId = fact.run_id;
  const instanceId = fact.instance_id;
  const revision = fact.revision;
  if (
    typeof runId !== 'string' || !runId
    || typeof instanceId !== 'string' || !instanceId
    || typeof revision !== 'number' || !Number.isSafeInteger(revision) || revision < 0
  ) {
    return null;
  }
  if (message.run_id !== null && message.run_id !== runId) return null;
  if (message.instance_id !== null && message.instance_id !== instanceId) return null;

  const display = message.display_text?.trim() || '';
  const kind = fact.kind;
  if (kind === 'Delivery') {
    return {
      stage: 'delivery',
      shortLabel: '已送达',
      fullText: display || '执行者已确认收到任务输入',
      revision,
      runId,
      instanceId,
    };
  }
  if (kind === 'Started') {
    return {
      stage: 'started',
      shortLabel: '已开始',
      fullText: display || `执行者已开始运行（修订 ${revision}）`,
      revision,
      runId,
      instanceId,
    };
  }
  if (!isPlainRecord(kind)) return null;
  const kindKeys = Object.keys(kind);
  if (kindKeys.length !== 1) return null;
  if (Object.hasOwn(kind, 'Adoption')) {
    return {
      stage: 'adoption',
      shortLabel: `采用 r${revision}`,
      fullText: display || `执行者已声明采用修订 ${revision}`,
      revision,
      runId,
      instanceId,
    };
  }
  if (Object.hasOwn(kind, 'Submitted')) {
    const sub = isPlainRecord(kind.Submitted) ? kind.Submitted : null;
    const summary = typeof sub?.summary === 'string' ? sub.summary.trim() : '';
    const outcomeTag = sub?.outcome === 'blocked' || sub?.outcome === 'Blocked'
      ? '（受阻）'
      : sub?.outcome === 'no_change' || sub?.outcome === 'NoChange'
        ? '（无需改动）'
        : '';
    const fallback = summary ? `执行者已正式提交${outcomeTag}：${summary}` : `执行者已正式提交${outcomeTag}`;
    return {
      stage: 'submitted',
      shortLabel: '已提交',
      fullText: display || fallback,
      revision,
      runId,
      instanceId,
    };
  }
  if (Object.hasOwn(kind, 'Exited') && kind.Exited === 'Succeeded') {
    return {
      stage: 'exited_ok',
      shortLabel: '正常退出',
      fullText: display || '原生进程已退出：成功',
      revision,
      runId,
      instanceId,
    };
  }
  return null;
}

/**
 * True only when delivery actually requires user attention (`failed`, `reconcile`,
 * a retired non-routine message, or a failing/uncertain current-turn delivery receipt).
 */
export function isDeliveryAlert(message: Message): boolean {
  if (message.current_delivery && message.current_delivery.state !== 'next_turn') {
    return CURRENT_DELIVERY_ALERTS.has(message.current_delivery.state);
  }
  if (!message.delivery_applicable) return false;
  if (message.delivery === 'failed' || message.delivery === 'reconcile') return true;
  if (messageRetirement(message) !== null && parseRoutineRecordFact(message) === null) return true;
  return false;
}

/**
 * Parses routine Lab lifecycle `RecordFact` milestones eligible to fold into `LabLifecycleRow`.
 * Never folds failures, interrupts, observations, unrecognized JSON, or delivery alerts.
 */
export function parseRoutineLabLifecycle(message: Message): RoutineLabLifecycleFact | null {
  if (message.delivery === 'failed' || message.delivery === 'reconcile' || isDeliveryAlert(message)) {
    return null;
  }
  return parseRoutineRecordFact(message);
}

/** Settled ordinary delivery is quiet; a retired input keeps its explicit undelivered outcome visible. */
export function unsettledDelivery(message: Message) {
  return message.delivery !== 'accepted' && message.delivery !== 'processed' ? messageDeliveryLabel(message) : undefined;
}

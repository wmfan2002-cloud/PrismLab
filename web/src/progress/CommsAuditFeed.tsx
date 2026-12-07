import { useMemo, useState, type ReactNode } from 'react';
import { ArrowRight, ArrowUpRight, ChevronDown, ChevronRight, MessageSquareText, Search, X } from 'lucide-react';
import AgentAvatar from '../chat/AgentAvatar';
import { assignmentMessage } from '../chat/AssignmentMessage';
import { instanceName } from '../chat/labels';
import { messageDeliveryLabel, messageRetirement } from '../chat/messageDelivery';
import { questionMessage, questionMessageIndex, type QuestionMessage } from '../chat/questionMessages';
import { submissionMessage } from '../chat/SubmissionMessage';
import { taskName } from '../chat/taskPresentation';
import type { AgentInstance, Message, QuestionRecord, WorkerCard } from '../chat/types';
import { Button, EmptyState } from '../ui';

export type CommsAuditKindFilter = 'all' | 'dispatch_report' | 'question_answer' | 'status';

export type CommsAuditFeedProps = {
  messages: readonly Message[];
  instances: readonly AgentInstance[];
  coordinatorId?: string | null;
  tasks?: readonly Pick<WorkerCard, 'task_id' | 'current_goal' | 'goal' | 'label'>[];
  taskTitles?: Readonly<Record<string, string>>;
  questionHistory?: readonly QuestionRecord[];
  defaultMemberFilter?: string;
  defaultKindFilter?: CommsAuditKindFilter;
  title?: string;
  /** Next step offered when there is no traffic yet (for example the caller's "安排任务" button). */
  emptyAction?: ReactNode;
  onOpenTask?: (taskId: string, runId?: string | null) => void;
};

export type CommsAuditEntry = {
  message: Message;
  kindCategory: Exclude<CommsAuditKindFilter, 'all'>;
  kindBadge: string;
  senderLabel: string;
  senderRuntime?: string;
  senderActorKeys: string[];
  recipientLabel: string;
  recipientRuntime?: string;
  recipientActorKeys: string[];
  deliveryPill: string;
  deliveryTone: 'success' | 'neutral' | 'warning' | 'danger';
  deliveryTitle: string;
  taskTitle: string | null;
  previewText: string;
  collapsible: boolean;
  searchText: string;
};

const COORDINATOR_PILL_KEY = '__coordinator__';
const LAB_PILL_KEY = '__lab__';
const USER_PILL_KEY = '__user__';
const COLLAPSE_CHAR_THRESHOLD = 160;
const COLLAPSE_LINE_THRESHOLD = 3;

function safeExtractPreview(message: Message): string {
  if (message.display_text && message.display_text.trim().length > 0) {
    return message.display_text;
  }
  if (message.author === 'lab' && message.kind === 'status' && message.text === 'native_stderr_output') {
    return '原生运行时产生诊断输出';
  }
  const assignment = assignmentMessage(message);
  if (assignment) {
    return `派发（修订 r${assignment.revision}）：${assignment.requirements.goal}`;
  }
  const submission = submissionMessage(message);
  if (submission) {
    return `提交结果（修订 r${submission.revision}）：${submission.summary}`;
  }
  if (message.kind === 'question') {
    try {
      const parsed = JSON.parse(message.text) as Record<string, unknown>;
      if (parsed && typeof parsed === 'object' && typeof parsed.question === 'string' && parsed.question.trim()) {
        return parsed.question;
      }
    } catch {
      /* Preserve plain text question when non-JSON. */
    }
  }
  return message.text;
}

function resolveInstanceLabel(instances: readonly AgentInstance[], id: string, fallback = '协作助手'): string {
  return instanceName(instances as AgentInstance[], id, fallback);
}

function classifyCommsKind(
  message: Message,
  questionIndex: ReadonlyMap<string, QuestionMessage>,
): { category: Exclude<CommsAuditKindFilter, 'all'>; badge: string } {
  if (message.kind === 'status') {
    return { category: 'status', badge: '状态事件' };
  }
  if (message.kind === 'tool') {
    return { category: 'status', badge: '工具事件' };
  }
  if (message.kind === 'question') {
    return { category: 'question_answer', badge: '提问' };
  }
  if (questionMessage(message, questionIndex)) {
    return { category: 'question_answer', badge: '答复' };
  }
  if (message.kind === 'submission') {
    return { category: 'dispatch_report', badge: '汇报结果' };
  }
  if (assignmentMessage(message)) {
    return { category: 'dispatch_report', badge: '派发任务' };
  }
  if (message.author === 'coordinator') {
    return { category: 'dispatch_report', badge: message.recipient || message.task_id ? '派发指令' : '主控消息' };
  }
  if (message.author === 'executor') {
    return { category: 'dispatch_report', badge: '执行反馈' };
  }
  return { category: 'dispatch_report', badge: '对话投递' };
}

function resolveDeliveryBadge(message: Message): {
  pill: string;
  tone: CommsAuditEntry['deliveryTone'];
  title: string;
} {
  const detail = messageDeliveryLabel(message);
  const retirement = messageRetirement(message);

  if (retirement || message.current_delivery?.state === 'not_written' || message.current_delivery?.state === 'rejected') {
    return {
      pill: '失败',
      tone: 'danger',
      title: detail ?? '未投递至目标轮次',
    };
  }
  if (message.delivery === 'failed') {
    return {
      pill: '失败',
      tone: 'danger',
      title: detail ?? '投递失败',
    };
  }
  if (message.delivery === 'reconcile' || message.current_delivery?.state === 'uncertain') {
    return {
      pill: '待核对',
      tone: 'warning',
      title: detail ?? '投递状态待核对',
    };
  }
  if (message.delivery === 'queued' || message.delivery === 'writing') {
    return {
      pill: '排队中',
      tone: 'neutral',
      title: detail ?? '已保存 · 排队投递中',
    };
  }
  return {
    pill: '已送达',
    tone: 'success',
    title: detail ?? '已确认送达',
  };
}

function resolveParticipants(
  message: Message,
  instances: readonly AgentInstance[],
  coordinatorId: string | null | undefined,
) {
  const instanceById = new Map(instances.map(item => [item.instance_id, item]));
  const coordInst = coordinatorId ? instanceById.get(coordinatorId) : undefined;
  const senderInst = message.instance_id ? instanceById.get(message.instance_id) : undefined;
  const recipientInst = message.recipient ? instanceById.get(message.recipient) : undefined;

  let senderLabel: string;
  let senderRuntime: string | undefined;
  const senderActorKeys: string[] = [];

  if (message.author === 'user') {
    senderLabel = '你';
    senderActorKeys.push(USER_PILL_KEY);
  } else if (message.author === 'lab') {
    senderLabel = senderInst ? `Lab · ${senderInst.label}` : 'Lab';
    senderRuntime = senderInst?.runtime;
    senderActorKeys.push(LAB_PILL_KEY);
    if (message.instance_id) senderActorKeys.push(message.instance_id);
  } else if (message.author === 'coordinator') {
    senderLabel = senderInst ? senderInst.label : '主控';
    senderRuntime = senderInst?.runtime;
    senderActorKeys.push(COORDINATOR_PILL_KEY);
    if (message.instance_id) senderActorKeys.push(message.instance_id);
  } else {
    senderLabel = senderInst ? senderInst.label : message.instance_id ? resolveInstanceLabel(instances, message.instance_id) : '协作助手';
    senderRuntime = senderInst?.runtime;
    if (message.instance_id) senderActorKeys.push(message.instance_id);
  }

  let recipientLabel: string;
  let recipientRuntime: string | undefined;
  const recipientActorKeys: string[] = [];

  if (message.recipient === 'main') {
    recipientLabel = coordInst ? `${coordInst.label}（主控）` : '主控';
    recipientRuntime = coordInst?.runtime;
    recipientActorKeys.push(COORDINATOR_PILL_KEY);
    if (coordinatorId) recipientActorKeys.push(coordinatorId);
  } else if (message.recipient) {
    recipientLabel = recipientInst ? recipientInst.label : resolveInstanceLabel(instances, message.recipient, '协作助手');
    recipientRuntime = recipientInst?.runtime;
    recipientActorKeys.push(message.recipient);
    if (coordinatorId && message.recipient === coordinatorId) {
      recipientActorKeys.push(COORDINATOR_PILL_KEY);
    }
  } else if (message.author === 'executor') {
    recipientLabel = coordInst ? coordInst.label : '主控';
    recipientRuntime = coordInst?.runtime;
    recipientActorKeys.push(COORDINATOR_PILL_KEY);
    if (coordinatorId) recipientActorKeys.push(coordinatorId);
  } else if (message.author === 'user') {
    recipientLabel = coordInst ? coordInst.label : '主控';
    recipientRuntime = coordInst?.runtime;
    recipientActorKeys.push(COORDINATOR_PILL_KEY);
    if (coordinatorId) recipientActorKeys.push(coordinatorId);
  } else if (message.author === 'lab') {
    if (message.task_id) {
      recipientLabel = '任务记录';
    } else {
      recipientLabel = coordInst ? coordInst.label : '主控';
      recipientRuntime = coordInst?.runtime;
      recipientActorKeys.push(COORDINATOR_PILL_KEY);
      if (coordinatorId) recipientActorKeys.push(coordinatorId);
    }
  } else {
    recipientLabel = '当前对话';
  }

  return {
    senderLabel,
    senderRuntime,
    senderActorKeys,
    recipientLabel,
    recipientRuntime,
    recipientActorKeys,
  };
}

function compareSequenceOrder(left: string, right: string, leftIndex: number, rightIndex: number): number {
  if (/^\d+$/u.test(left) && /^\d+$/u.test(right)) {
    const a = BigInt(left);
    const b = BigInt(right);
    if (a < b) return -1;
    if (a > b) return 1;
  }
  return leftIndex - rightIndex;
}

const KIND_OPTIONS: readonly { key: CommsAuditKindFilter; label: string }[] = [
  { key: 'all', label: '全部' },
  { key: 'dispatch_report', label: '派发与汇报' },
  { key: 'question_answer', label: '提问与答复' },
  { key: 'status', label: '状态事件' },
];

/**
 * Read-only Cross-Agent Communication Audit Stream (`Comms`, inspired by `omp-studio 41`).
 * Displays `<Sender> → <Recipient>` flow, delivery status, task jump links, member & kind filters, and search.
 */
export function CommsAuditFeed({
  messages,
  instances,
  coordinatorId = null,
  tasks = [],
  taskTitles,
  questionHistory = [],
  defaultMemberFilter = 'all',
  defaultKindFilter = 'all',
  title = '跨 Agent 通讯审计流',
  emptyAction,
  onOpenTask,
}: CommsAuditFeedProps) {
  const [memberFilter, setMemberFilter] = useState<string>(defaultMemberFilter);
  const [kindFilter, setKindFilter] = useState<CommsAuditKindFilter>(defaultKindFilter);
  const [query, setQuery] = useState('');
  const [expandedIds, setExpandedIds] = useState<Record<string, boolean>>({});

  const questionIndex = useMemo(
    () => questionMessageIndex(questionHistory),
    [questionHistory],
  );

  const taskMap = useMemo(() => {
    const map = new Map<string, Pick<WorkerCard, 'task_id' | 'current_goal' | 'goal' | 'label'>>();
    for (const task of tasks) map.set(task.task_id, task);
    return map;
  }, [tasks]);

  const entries = useMemo<CommsAuditEntry[]>(() => {
    return messages
      .map((message, index) => ({ message, index }))
      .sort((a, b) => compareSequenceOrder(a.message.sequence, b.message.sequence, a.index, b.index))
      .map(({ message }) => {
        const { category, badge } = classifyCommsKind(message, questionIndex);
        const participants = resolveParticipants(message, instances, coordinatorId);
        const delivery = resolveDeliveryBadge(message);
        const previewText = safeExtractPreview(message);
        const explicitTaskTitle = message.task_id
          ? (taskTitles?.[message.task_id]
            ?? (taskMap.has(message.task_id) ? taskName(taskMap.get(message.task_id) as WorkerCard) : null))
          : null;
        const lineCount = previewText.split('\n').length;
        const collapsible = previewText.length > COLLAPSE_CHAR_THRESHOLD || lineCount > COLLAPSE_LINE_THRESHOLD;
        const searchText = [
          participants.senderLabel,
          participants.recipientLabel,
          badge,
          delivery.pill,
          explicitTaskTitle,
          previewText,
        ]
          .filter(Boolean)
          .join(' ')
          .toLocaleLowerCase();

        return {
          message,
          kindCategory: category,
          kindBadge: badge,
          ...participants,
          deliveryPill: delivery.pill,
          deliveryTone: delivery.tone,
          deliveryTitle: delivery.title,
          taskTitle: explicitTaskTitle,
          previewText,
          collapsible,
          searchText,
        };
      });
  }, [messages, questionIndex, instances, coordinatorId, taskTitles, taskMap]);

  const memberPills = useMemo(() => {
    const pills: { key: string; label: string; runtime?: string }[] = [
      { key: 'all', label: '全部成员' },
    ];
    const seen = new Set<string>(['all']);

    const participatingInstanceIds = new Set<string>();
    let hasCoordinator = Boolean(coordinatorId);
    let hasLab = false;

    for (const entry of entries) {
      for (const k of entry.senderActorKeys) {
        if (k === COORDINATOR_PILL_KEY) hasCoordinator = true;
        else if (k === LAB_PILL_KEY) hasLab = true;
        else if (k !== USER_PILL_KEY) participatingInstanceIds.add(k);
      }
      for (const k of entry.recipientActorKeys) {
        if (k === COORDINATOR_PILL_KEY) hasCoordinator = true;
        else if (k === LAB_PILL_KEY) hasLab = true;
        else if (k !== USER_PILL_KEY) participatingInstanceIds.add(k);
      }
    }

    for (const inst of instances) {
      if (!participatingInstanceIds.has(inst.instance_id) || seen.has(inst.instance_id)) continue;
      seen.add(inst.instance_id);
      pills.push({ key: inst.instance_id, label: inst.label, runtime: inst.runtime });
    }
    for (const id of participatingInstanceIds) {
      if (seen.has(id)) continue;
      seen.add(id);
      pills.push({ key: id, label: resolveInstanceLabel(instances, id) });
    }
    if (hasCoordinator && !seen.has(COORDINATOR_PILL_KEY)) {
      seen.add(COORDINATOR_PILL_KEY);
      pills.push({ key: COORDINATOR_PILL_KEY, label: '主控' });
    }
    if (hasLab && !seen.has(LAB_PILL_KEY)) {
      seen.add(LAB_PILL_KEY);
      pills.push({ key: LAB_PILL_KEY, label: 'Lab' });
    }

    return pills;
  }, [entries, instances, coordinatorId]);

  const activeMemberFilter = memberPills.some(pill => pill.key === memberFilter) ? memberFilter : 'all';

  const filteredEntries = useMemo(() => {
    const terms = query.trim().toLocaleLowerCase().split(/\s+/).filter(Boolean);
    return entries.filter(entry => {
      if (activeMemberFilter !== 'all') {
        const matchesMember = entry.senderActorKeys.includes(activeMemberFilter)
          || entry.recipientActorKeys.includes(activeMemberFilter);
        if (!matchesMember) return false;
      }
      if (kindFilter !== 'all' && entry.kindCategory !== kindFilter) return false;
      if (terms.length > 0 && !terms.every(term => entry.searchText.includes(term))) return false;
      return true;
    });
  }, [entries, activeMemberFilter, kindFilter, query]);

  const toggleExpand = (id: string) => {
    setExpandedIds(prev => ({ ...prev, [id]: !prev[id] }));
  };

  const resetFilters = () => {
    setMemberFilter('all');
    setKindFilter('all');
    setQuery('');
  };

  return (
    <section className="comms-audit" aria-label={title}>
      <header className="comms-audit-header">
        <div className="comms-audit-title-row">
          <MessageSquareText size={16} aria-hidden="true" />
          <h3>{title}</h3>
          {entries.length > 0 && <span className="comms-audit-count">{filteredEntries.length}</span>}
        </div>

        {entries.length > 0 && (
          <label className="comms-audit-search search-field">
            <Search size={14} aria-hidden="true" />
            <input
              type="search"
              value={query}
              onChange={event => setQuery(event.target.value)}
              placeholder="搜索发送方、接收方或内容"
              aria-label="搜索通讯记录"
            />
            {query && (
              <button
                type="button"
                className="comms-audit-search-clear"
                aria-label="清空搜索"
                onClick={() => setQuery('')}
              >
                <X size={14} aria-hidden="true" />
              </button>
            )}
          </label>
        )}
      </header>

      {entries.length > 0 && (
        <div className="comms-audit-filters">
          <div className="comms-filter-group" role="group" aria-label="按成员筛选">
            {memberPills.map(pill => (
              <button
                key={pill.key}
                type="button"
                className="comms-filter-pill"
                aria-pressed={activeMemberFilter === pill.key}
                onClick={() => setMemberFilter(pill.key)}
              >
                {pill.runtime && <AgentAvatar runtime={pill.runtime} className="comms-pill-avatar" />}
                <span>{pill.label}</span>
              </button>
            ))}
          </div>

          <div className="comms-filter-group" role="group" aria-label="按消息类型筛选">
            {KIND_OPTIONS.map(option => (
              <button
                key={option.key}
                type="button"
                className="comms-filter-pill"
                aria-pressed={kindFilter === option.key}
                onClick={() => setKindFilter(option.key)}
              >
                {option.label}
              </button>
            ))}
          </div>
        </div>
      )}

      {entries.length === 0 ? (
        <EmptyState compact icon={<MessageSquareText aria-hidden="true" />} title="暂无跨 Agent 通讯记录" action={emptyAction}/>
      ) : filteredEntries.length === 0 ? (
        <EmptyState
          compact
          title="没有匹配的通讯记录"
          action={<Button size="sm" variant="secondary" onClick={resetFilters}>重置筛选</Button>}
        />
      ) : (
        <ol className="comms-audit-list" aria-label="通讯审计列表">
          {filteredEntries.map(entry => {
            const expanded = Boolean(expandedIds[entry.message.id]);
            return (
              <li
                key={entry.message.id}
                className="comms-audit-item"
                data-kind={entry.kindCategory}
                data-delivery-tone={entry.deliveryTone}
              >
                <div className="comms-audit-row-top">
                  <div className="comms-audit-route">
                    <span className="comms-actor">
                      {entry.senderRuntime && <AgentAvatar runtime={entry.senderRuntime} className="comms-pill-avatar" />}
                      <strong>{entry.senderLabel}</strong>
                    </span>
                    <ArrowRight size={14} className="comms-route-arrow" aria-hidden="true" />
                    <span className="comms-actor">
                      {entry.recipientRuntime && <AgentAvatar runtime={entry.recipientRuntime} className="comms-pill-avatar" />}
                      <strong>{entry.recipientLabel}</strong>
                    </span>
                  </div>

                  <div className="comms-audit-badges">
                    <span className="comms-kind-badge">{entry.kindBadge}</span>
                    <span
                      className="comms-delivery-pill"
                      data-tone={entry.deliveryTone}
                      title={entry.deliveryTitle}
                    >
                      {entry.deliveryPill}
                    </span>
                  </div>
                </div>

                <p className={`comms-audit-preview ${entry.collapsible && !expanded ? 'is-clamped' : 'is-expanded'}`}>
                  {entry.previewText}
                </p>

                {(entry.collapsible || entry.message.task_id) && (
                  <div className="comms-audit-row-foot">
                    {entry.collapsible && (
                      <button
                        type="button"
                        className="comms-expand-btn"
                        aria-expanded={expanded}
                        onClick={() => toggleExpand(entry.message.id)}
                      >
                        {expanded ? <ChevronDown size={12} aria-hidden="true" /> : <ChevronRight size={12} aria-hidden="true" />}
                        <span>{expanded ? '收起正文' : '展开全文'}</span>
                      </button>
                    )}

                    {entry.message.task_id && (
                      <button
                        type="button"
                        className="comms-task-link"
                        disabled={!onOpenTask}
                        aria-label={entry.taskTitle ? `查看任务：${entry.taskTitle}` : '查看任务'}
                        title={entry.taskTitle ?? undefined}
                        onClick={() => onOpenTask?.(entry.message.task_id!, entry.message.run_id)}
                      >
                        <span>{entry.taskTitle ?? '查看任务'}</span>
                        <ArrowUpRight size={12} aria-hidden="true" />
                      </button>
                    )}
                  </div>
                )}
              </li>
            );
          })}
        </ol>
      )}
    </section>
  );
}

export default CommsAuditFeed;

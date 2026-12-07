import { useMemo, useState, type ReactNode } from 'react';
import {
  AlertTriangle,
  ArrowUpRight,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Clock,
  HelpCircle,
  Layers,
  PauseCircle,
  PlayCircle,
  ShieldAlert,
  Users,
} from 'lucide-react';
import AgentAvatar from '../chat/AgentAvatar';
import CoordinatorBadge from '../chat/CoordinatorBadge';
import {
  evaluateWorkerAttention,
  sortWorkersNeedingYouFirst,
  type AttentionContext,
  type AttentionQuestionRef,
  type WorkerAttention,
} from '../chat/attentionContract';
import { approvalKindLabel, approvalTitle, distinctRuntimeLabel, instanceName, instanceRuntimeLabel } from '../chat/labels';
import { taskName } from '../chat/taskPresentation';
import type {
  AgentInstance,
  Approval,
  ProjectSnapshot,
  WorkerCard,
  WriteScopeOverlapKind,
  WriteScopeWarning,
} from '../chat/types';
import { workerState } from '../chat/workerState';
import { workerStartupFailure } from '../execution/startupFailure';
import { EmptyState, Tag } from '../ui';

export type DelegationTopologyViewMode = 'status' | 'executor';
export type DelegationTopologyStatusLane = 'needs_you' | 'working' | 'blocked' | 'done';

export type DelegationTopologyTask = WorkerCard & {
  /** Optional plan-level dependencies if attached directly onto a task summary/card. */
  depends_on?: readonly string[];
};

export type DelegationTopologyQuestion = AttentionQuestionRef & {
  id: string;
  question: string;
};

export type DelegationTopologyPanelProps = {
  tasks: readonly DelegationTopologyTask[];
  instances: readonly AgentInstance[];
  coordinatorId?: string | null;
  pendingApprovals?: readonly Approval[];
  pendingQuestions?: readonly DelegationTopologyQuestion[];
  writeScopeWarnings?: readonly WriteScopeWarning[];
  /** Pass `project.recovery` (or boolean) so coordinator active evaluation mirrors `ChatContextRail`. */
  projectRecovery?: ProjectSnapshot['recovery'] | boolean | null;
  defaultViewMode?: DelegationTopologyViewMode;
  viewMode?: DelegationTopologyViewMode;
  onViewModeChange?: (mode: DelegationTopologyViewMode) => void;
  title?: string;
  /** Next step offered by the empty state (for example the caller's "安排任务" button). */
  emptyAction?: ReactNode;
  onOpenWorker?: (taskId: string) => void;
  onOpenApproval?: (approvalId: string) => void;
  onOpenQuestion?: (questionId: string) => void;
};

export type TopologyBlocker = {
  id: string;
  label: string;
};

export type ClassifiedTopologyTask = {
  task: DelegationTopologyTask;
  title: string;
  actorLabel: string;
  runtime?: string;
  isCoordinatorInstance: boolean;
  lane: DelegationTopologyStatusLane;
  attention: WorkerAttention;
  statusLabel: string;
  statusDetail?: string;
  openBlockers: TopologyBlocker[];
  matchedApproval?: Approval;
  matchedQuestion?: DelegationTopologyQuestion;
  awaitingCoordinatorQuestion?: DelegationTopologyQuestion;
};

export type TopologySummary = {
  needsYouCount: number;
  workingCount: number;
  blockedCount: number;
  doneCount: number;
};

const EMPTY_APPROVALS: readonly Approval[] = [];
const EMPTY_QUESTIONS: readonly DelegationTopologyQuestion[] = [];
const EMPTY_WARNINGS: readonly WriteScopeWarning[] = [];
const UNASSIGNED_EXECUTOR_KEY = '__unassigned__';
const LARGE_DONE_THRESHOLD = 4;

function resolveInstanceLabel(instances: readonly AgentInstance[], id: string): string {
  return instanceName(instances as AgentInstance[], id);
}

function resolveOpenBlockers(
  worker: DelegationTopologyTask,
  tasksById: ReadonlyMap<string, DelegationTopologyTask>,
): TopologyBlocker[] {
  const blockers: TopologyBlocker[] = [];
  const seen = new Set<string>();

  const pushBlocker = (rawId: string, onlyIfIncomplete: boolean) => {
    const trimmed = rawId.trim();
    if (!trimmed || seen.has(trimmed)) return;
    const depTask = tasksById.get(trimmed);
    if (onlyIfIncomplete && depTask && (depTask.status === 'completed' || depTask.stage?.stage === 'done')) {
      return;
    }
    seen.add(trimmed);
    blockers.push({
      id: trimmed,
      label: depTask ? taskName(depTask) : trimmed,
    });
  };

  for (const dep of worker.stage?.open_dependencies ?? []) {
    pushBlocker(dep, false);
  }
  for (const dep of worker.depends_on ?? []) {
    pushBlocker(dep, true);
  }
  return blockers;
}

function isFailedTask(worker: DelegationTopologyTask, attention: WorkerAttention): boolean {
  if (worker.status === 'completed' || worker.stage?.stage === 'done') return false;
  return attention.reason === 'failure'
    || worker.stage?.stage === 'failed'
    || worker.status === 'failed'
    || Boolean(workerStartupFailure(worker))
    || (!worker.auto_retry && !worker.native_retry && (worker.turn_state === 'failed' || worker.exit === 'failed'));
}

function isStoppedOrPausedTask(worker: DelegationTopologyTask): boolean {
  return worker.control === 'cancelled'
    || worker.control === 'paused'
    || worker.status === 'cancelled'
    || worker.status === 'withdrawn'
    || worker.status === 'paused'
    || worker.stage?.stage === 'paused'
    || worker.stage?.stage === 'stopping'
    || Boolean(worker.withdrawal)
    || Boolean(worker.stop_state)
    || Boolean(worker.session_parked)
    || (!worker.auto_retry && !worker.native_retry && (worker.turn_state === 'interrupted' || worker.exit === 'interrupted'));
}

function isDependencyBlockedTask(worker: DelegationTopologyTask, openBlockers: readonly TopologyBlocker[]): boolean {
  return openBlockers.length > 0
    || worker.stage?.stage === 'waiting_dependency'
    || worker.queue_reason === 'dependencies'
    || worker.auto_retry?.held === 'dependencies'
    || worker.submission_outcome === 'blocked';
}

function needsYouFallbackLabel(attention: WorkerAttention, worker: DelegationTopologyTask): string {
  switch (attention.reason) {
    case 'approval':
      return '待审批';
    case 'question':
      return '待答复';
    case 'reconciliation':
      return '待核对';
    case 'review':
    case 'user_owned':
      return '待验收';
    case 'user_action':
      return workerState(worker).label;
    default:
      return workerState(worker).label;
  }
}

export function classifyDelegationTask(
  worker: DelegationTopologyTask,
  tasksById: ReadonlyMap<string, DelegationTopologyTask>,
  instances: readonly AgentInstance[],
  coordinatorId: string | null | undefined,
  attentionCtx: AttentionContext,
  approvalsByTask: ReadonlyMap<string, Approval>,
  openQuestionsByTask: ReadonlyMap<string, DelegationTopologyQuestion>,
): ClassifiedTopologyTask {
  const attention = evaluateWorkerAttention(worker, attentionCtx);
  const instance = worker.instance_id
    ? instances.find(item => item.instance_id === worker.instance_id)
    : undefined;
  const actorLabel = worker.instance_id
    ? (instance?.label || worker.label || resolveInstanceLabel(instances, worker.instance_id))
    : (worker.label || '未分配执行者');
  const openBlockers = resolveOpenBlockers(worker, tasksById);
  const matchedApproval = approvalsByTask.get(worker.task_id);
  const openQuestion = openQuestionsByTask.get(worker.task_id);
  const computedState = workerState(worker);
  const completed = worker.status === 'completed' || worker.stage?.stage === 'done';

  let lane: DelegationTopologyStatusLane;
  let statusLabel = computedState.label;

  if (completed) {
    lane = 'done';
    statusLabel = '已完成';
  } else if (attention.lane === 'needs_user' && attention.reason !== 'failure') {
    lane = 'needs_you';
    statusLabel = needsYouFallbackLabel(attention, worker);
  } else if (
    isFailedTask(worker, attention)
    || isStoppedOrPausedTask(worker)
    || isDependencyBlockedTask(worker, openBlockers)
    || worker.queue_reason === 'budget'
  ) {
    lane = 'blocked';
    if (openBlockers.length > 0 && !isFailedTask(worker, attention) && !isStoppedOrPausedTask(worker)) {
      statusLabel = '等待前置任务';
    }
  } else {
    lane = 'working';
    if (attention.lane === 'coordinator_only') {
      if (openQuestion || worker.pending_question || worker.stage?.stage === 'executor_question') {
        statusLabel = '等主控答复';
      } else if (worker.status === 'awaiting_review' || worker.stage?.stage === 'needs_review') {
        statusLabel = '等主控验收';
      }
    }
  }

  const matchedQuestion = lane === 'needs_you' && attention.reason === 'question' ? openQuestion : undefined;
  const awaitingCoordinatorQuestion = lane !== 'needs_you' && openQuestion ? openQuestion : undefined;

  return {
    task: worker,
    title: taskName(worker),
    actorLabel,
    runtime: instance?.runtime,
    isCoordinatorInstance: Boolean(coordinatorId && worker.instance_id === coordinatorId),
    lane,
    attention,
    statusLabel,
    statusDetail: computedState.detail,
    openBlockers,
    matchedApproval,
    matchedQuestion,
    awaitingCoordinatorQuestion,
  };
}

function overlapKindLabel(kind: WriteScopeOverlapKind): string {
  switch (kind) {
    case 'ExactFile':
      return '同路径';
    case 'ParentDirectory':
      return '同目录';
    case 'WorkspaceWide':
      return '工作区范围';
    default:
      return '范围重叠';
  }
}

function laneStatusTone(lane: DelegationTopologyStatusLane, statusLabel: string): 'warning' | 'live' | 'danger' | 'success' | 'neutral' {
  if (lane === 'needs_you') return 'warning';
  if (lane === 'done') return 'success';
  if (lane === 'blocked') {
    if (statusLabel.includes('失败') || statusLabel.includes('中断') || statusLabel.includes('异常')) return 'danger';
    return 'warning';
  }
  return statusLabel.includes('等主控') || statusLabel.includes('排队') ? 'neutral' : 'live';
}

function LaneIcon({ lane }: { lane: DelegationTopologyStatusLane }) {
  switch (lane) {
    case 'needs_you':
      return <HelpCircle size={14} aria-hidden="true" />;
    case 'working':
      return <PlayCircle size={14} aria-hidden="true" />;
    case 'blocked':
      return <PauseCircle size={14} aria-hidden="true" />;
    case 'done':
      return <CheckCircle2 size={14} aria-hidden="true" />;
  }
}

/**
 * Observational delegation board & executor topology (F5).
 * Consumes authoritative `WorkerCard`, `Approval`, `PendingQuestion`, and `WriteScopeWarning` facts
 * and preserves exact `attentionContract` parity with `ChatContextRail` (never mutates permissions or budgets).
 */
export function DelegationTopologyPanel({
  tasks,
  instances,
  coordinatorId = null,
  pendingApprovals = EMPTY_APPROVALS,
  pendingQuestions = EMPTY_QUESTIONS,
  writeScopeWarnings = EMPTY_WARNINGS,
  projectRecovery = null,
  defaultViewMode = 'status',
  viewMode: controlledViewMode,
  onViewModeChange,
  title = '协作总览',
  emptyAction,
  onOpenWorker,
  onOpenApproval,
  onOpenQuestion,
}: DelegationTopologyPanelProps) {
  const [internalViewMode, setInternalViewMode] = useState<DelegationTopologyViewMode>(defaultViewMode);
  const viewMode = controlledViewMode ?? internalViewMode;

  const setViewMode = (next: DelegationTopologyViewMode) => {
    if (controlledViewMode === undefined) setInternalViewMode(next);
    onViewModeChange?.(next);
  };

  const attentionCtx = useMemo<AttentionContext>(
    () => ({
      coordinatorActive: Boolean(coordinatorId) && !projectRecovery,
      pendingApprovals,
      pendingQuestions,
    }),
    [coordinatorId, projectRecovery, pendingApprovals, pendingQuestions],
  );

  const tasksById = useMemo(() => {
    const map = new Map<string, DelegationTopologyTask>();
    for (const task of tasks) map.set(task.task_id, task);
    return map;
  }, [tasks]);

  const approvalsByTask = useMemo(() => {
    const map = new Map<string, Approval>();
    for (const item of pendingApprovals) {
      if (item.task_id && !map.has(item.task_id)) map.set(item.task_id, item);
    }
    return map;
  }, [pendingApprovals]);

  const openQuestionsByTask = useMemo(() => {
    const map = new Map<string, DelegationTopologyQuestion>();
    for (const item of pendingQuestions) {
      if (item.task_id && !item.answer && !item.closed_reason && !map.has(item.task_id)) {
        map.set(item.task_id, item);
      }
    }
    return map;
  }, [pendingQuestions]);

  const unassignedApprovals = useMemo(
    () => pendingApprovals.filter(item => !item.task_id || !tasksById.has(item.task_id)),
    [pendingApprovals, tasksById],
  );
  const unassignedQuestions = useMemo(
    () => pendingQuestions.filter(item => (!item.task_id || !tasksById.has(item.task_id)) && !item.answer && !item.closed_reason),
    [pendingQuestions, tasksById],
  );

  const classifiedTasks = useMemo(() => {
    const ordered = sortWorkersNeedingYouFirst(tasks, attentionCtx);
    return ordered.map(task =>
      classifyDelegationTask(
        task,
        tasksById,
        instances,
        coordinatorId,
        attentionCtx,
        approvalsByTask,
        openQuestionsByTask,
      ),
    );
  }, [tasks, attentionCtx, tasksById, instances, coordinatorId, approvalsByTask, openQuestionsByTask]);

  const lanes = useMemo(() => {
    const grouped: Record<DelegationTopologyStatusLane, ClassifiedTopologyTask[]> = {
      needs_you: [],
      working: [],
      blocked: [],
      done: [],
    };
    for (const item of classifiedTasks) grouped[item.lane].push(item);
    return grouped;
  }, [classifiedTasks]);

  const summary = useMemo<TopologySummary>(
    () => ({
      needsYouCount: lanes.needs_you.length + unassignedApprovals.length + unassignedQuestions.length,
      workingCount: lanes.working.length,
      blockedCount: lanes.blocked.length,
      doneCount: lanes.done.length,
    }),
    [lanes, unassignedApprovals.length, unassignedQuestions.length],
  );

  // Completed lane is collapsed by default when empty or large (`>= 4`), and stays collapsible in all states.
  const [doneOverride, setDoneOverride] = useState<boolean | null>(null);
  const defaultDoneExpanded = summary.doneCount > 0 && summary.doneCount < LARGE_DONE_THRESHOLD;
  const doneExpanded = doneOverride ?? defaultDoneExpanded;

  const executorGroups = useMemo(() => {
    const groups = new Map<string, {
      key: string;
      label: string;
      runtime?: string;
      runtimeTag?: string;
      isCoordinator: boolean;
      items: ClassifiedTopologyTask[];
    }>();

    for (const item of classifiedTasks) {
      const key = item.task.instance_id ?? UNASSIGNED_EXECUTOR_KEY;
      let group = groups.get(key);
      if (!group) {
        const instance = item.task.instance_id
          ? instances.find(entry => entry.instance_id === item.task.instance_id)
          : undefined;
        group = {
          key,
          label: key === UNASSIGNED_EXECUTOR_KEY ? '未分配' : item.actorLabel,
          runtime: instance?.runtime ?? item.runtime,
          runtimeTag: instance ? (distinctRuntimeLabel(instance) ?? instanceRuntimeLabel(instance)) : undefined,
          isCoordinator: Boolean(coordinatorId && key === coordinatorId),
          items: [],
        };
        groups.set(key, group);
      }
      group.items.push(item);
    }

    const rankOfGroup = (items: ClassifiedTopologyTask[]) => {
      if (items.some(item => item.lane === 'needs_you')) return 0;
      if (items.some(item => item.lane === 'blocked')) return 1;
      if (items.some(item => item.lane === 'working')) return 2;
      return 3;
    };

    return Array.from(groups.values()).sort((a, b) => {
      if (a.key === UNASSIGNED_EXECUTOR_KEY && b.key !== UNASSIGNED_EXECUTOR_KEY) return 1;
      if (b.key === UNASSIGNED_EXECUTOR_KEY && a.key !== UNASSIGNED_EXECUTOR_KEY) return -1;
      const rankDelta = rankOfGroup(a.items) - rankOfGroup(b.items);
      if (rankDelta !== 0) return rankDelta;
      return a.label.localeCompare(b.label);
    });
  }, [classifiedTasks, instances, coordinatorId]);

  const idleInstances = useMemo(() => {
    const assignedIds = new Set(classifiedTasks.map(item => item.task.instance_id).filter(Boolean));
    return instances.filter(inst => !assignedIds.has(inst.instance_id));
  }, [instances, classifiedTasks]);

  const renderTaskCard = (item: ClassifiedTopologyTask) => {
    const { task } = item;
    const tone = laneStatusTone(item.lane, item.statusLabel);
    const clickableWorker = Boolean(onOpenWorker);

    return (
      <article
        key={task.task_id}
        className="topology-card"
        data-lane={item.lane}
        data-tone={tone}
        data-task-id={task.task_id}
      >
        <div className="topology-card-main">
          <button
            type="button"
            className="topology-card-trigger"
            disabled={!clickableWorker}
            onClick={() => onOpenWorker?.(task.task_id)}
          >
            <div className="topology-card-top">
              <span className="topology-status-pill" data-tone={tone}>
                {item.statusLabel}
              </span>
              <span className="topology-revision">r{task.current_revision}</span>
            </div>
            <strong className="topology-card-title">{item.title}</strong>
            <div className="topology-card-actor">
              {task.instance_id && <AgentAvatar runtime={item.runtime} className="topology-avatar" />}
              <span>{item.actorLabel}</span>
              {item.isCoordinatorInstance && (
                <CoordinatorBadge label={item.actorLabel} size="xs" />
              )}
              {task.submitted && (
                <span className="topology-submission-tag">
                  已提交 r{task.submission_revision ?? task.revision}
                </span>
              )}
            </div>
          </button>

          {item.openBlockers.length > 0 && (
            <div className="topology-blocker-chips" aria-label="前置阻塞依赖">
              {item.openBlockers.map(blocker => {
                const blockerExists = tasksById.has(blocker.id) && Boolean(onOpenWorker);
                return blockerExists ? (
                  <button
                    key={blocker.id}
                    type="button"
                    className="topology-blocker-chip"
                    onClick={() => onOpenWorker?.(blocker.id)}
                    title={`查看前置任务：${blocker.label}`}
                  >
                    <Clock size={12} aria-hidden="true" />
                    <span>阻塞于 {blocker.label}</span>
                  </button>
                ) : (
                  <span key={blocker.id} className="topology-blocker-chip" data-static="true">
                    <Clock size={12} aria-hidden="true" />
                    <span>阻塞于 {blocker.label}</span>
                  </span>
                );
              })}
            </div>
          )}

          {item.statusDetail && (
            <p className="topology-card-detail">{item.statusDetail}</p>
          )}
        </div>

        {(item.matchedApproval || item.matchedQuestion || item.awaitingCoordinatorQuestion) && (
          <div className="topology-card-actions">
            {item.matchedApproval && (
              <button
                type="button"
                className="topology-action-btn"
                data-tone="warning"
                disabled={!onOpenApproval}
                onClick={() => onOpenApproval?.(item.matchedApproval!.id)}
              >
                <span>处理{approvalKindLabel(item.matchedApproval.kind)}</span>
                <ArrowUpRight size={14} aria-hidden="true" />
              </button>
            )}
            {item.matchedQuestion && (
              <button
                type="button"
                className="topology-action-btn"
                data-tone="warning"
                disabled={!onOpenQuestion}
                onClick={() => onOpenQuestion?.(item.matchedQuestion!.id)}
              >
                <span>回答提问</span>
                <ArrowUpRight size={14} aria-hidden="true" />
              </button>
            )}
            {item.awaitingCoordinatorQuestion && (
              <button
                type="button"
                className="topology-action-btn"
                disabled={!onOpenQuestion}
                onClick={() => onOpenQuestion?.(item.awaitingCoordinatorQuestion!.id)}
              >
                <span>查看/代答提问</span>
                <ArrowUpRight size={14} aria-hidden="true" />
              </button>
            )}
          </div>
        )}
      </article>
    );
  };

  const primaryLanes: { key: Exclude<DelegationTopologyStatusLane, 'done'>; title: string; emptyHint: string }[] = [
    { key: 'needs_you', title: '等待我处理', emptyHint: '没有需要你处理的任务。' },
    { key: 'working', title: '进行中', emptyHint: '没有正在执行的任务。' },
    { key: 'blocked', title: '阻塞 / 异常', emptyHint: '没有阻塞或异常的任务。' },
  ];

  const hasAnyContent = tasks.length > 0 || unassignedApprovals.length > 0 || unassignedQuestions.length > 0;

  return (
    <section className="delegation-topology" aria-label={title}>
      <header className="delegation-topology-header">
        <div className="delegation-topology-heading">
          <div className="delegation-topology-title-row">
            <Layers size={16} aria-hidden="true" />
            <h3>{title}</h3>
          </div>
          {hasAnyContent && (
            <p className="delegation-summary-strip" role="status" aria-live="polite">
              <span data-attention={summary.needsYouCount > 0 ? 'true' : undefined}>
                {summary.needsYouCount} 项待你处理
              </span>
              <span aria-hidden="true"> · </span>
              <span>{summary.workingCount} 项进行中</span>
              <span aria-hidden="true"> · </span>
              <span data-blocked={summary.blockedCount > 0 ? 'true' : undefined}>
                {summary.blockedCount} 项阻塞
              </span>
            </p>
          )}
        </div>

        {hasAnyContent && (
          <div className="delegation-view-switch" role="group" aria-label="视图切换">
            <button
              type="button"
              className="delegation-view-btn"
              aria-pressed={viewMode === 'status'}
              onClick={() => setViewMode('status')}
            >
              按状态泳道
            </button>
            <button
              type="button"
              className="delegation-view-btn"
              aria-pressed={viewMode === 'executor'}
              onClick={() => setViewMode('executor')}
            >
              按执行者分组
            </button>
          </div>
        )}
      </header>

      {writeScopeWarnings.length > 0 && (
        <div
          className="topology-scope-warnings"
          role="status"
          aria-label="共享工作区写入范围重叠提醒"
        >
          <div className="topology-scope-warnings-head">
            <ShieldAlert size={14} aria-hidden="true" />
            <strong>写入范围重叠</strong>
            <span>仅提示，不阻止执行。</span>
          </div>
          <ul className="topology-scope-warning-list">
            {writeScopeWarnings.map((warning, idx) => (
              <li key={`${warning.overlap_kind}:${warning.normalized_scope}:${idx}`} className="topology-scope-warning-row">
                <div className="topology-scope-warning-meta">
                  <code className="topology-scope-path">{warning.normalized_scope}</code>
                  <Tag>{overlapKindLabel(warning.overlap_kind)}</Tag>
                  <span className="topology-scope-summary">{warning.summary}</span>
                </div>
                {warning.participants.length > 0 && (
                  <div className="topology-scope-participants">
                    {warning.participants.map(participant => {
                      const label = participant.label?.trim()
                        || (participant.instance_id ? resolveInstanceLabel(instances, participant.instance_id) : '')
                        || taskName(tasksById.get(participant.task_id));
                      return (
                        <button
                          key={`${participant.task_id}:${participant.run_id ?? 'pending'}`}
                          type="button"
                          className="topology-scope-participant"
                          disabled={!onOpenWorker}
                          onClick={() => onOpenWorker?.(participant.task_id)}
                        >
                          {label}
                        </button>
                      );
                    })}
                  </div>
                )}
              </li>
            ))}
          </ul>
        </div>
      )}

      {!hasAnyContent ? (
        <EmptyState compact icon={<Layers aria-hidden="true" />} title="暂无委派任务" action={emptyAction}/>
      ) : viewMode === 'status' ? (
        <div className="topology-status-lanes">
          <div className="topology-lanes-grid">
            {primaryLanes.map(laneMeta => {
              const items = lanes[laneMeta.key];
              const laneCount = laneMeta.key === 'needs_you'
                ? items.length + unassignedApprovals.length + unassignedQuestions.length
                : items.length;

              return (
                <section
                  key={laneMeta.key}
                  className="topology-lane"
                  data-lane={laneMeta.key}
                  aria-label={laneMeta.title}
                >
                  <header className="topology-lane-header">
                    <div className="topology-lane-title">
                      <LaneIcon lane={laneMeta.key} />
                      <h4>{laneMeta.title}</h4>
                    </div>
                    <span className="topology-lane-count">{laneCount}</span>
                  </header>

                  <div className="topology-lane-body">
                    {laneMeta.key === 'needs_you' && unassignedApprovals.map(approval => (
                      <article key={`approval-${approval.id}`} className="topology-card" data-lane="needs_you" data-tone="warning">
                        <div className="topology-card-main">
                          <div className="topology-card-top">
                            <span className="topology-status-pill" data-tone="warning">
                              {approvalKindLabel(approval.kind)}
                            </span>
                          </div>
                          <strong className="topology-card-title">{approvalTitle(approval)}</strong>
                        </div>
                        <div className="topology-card-actions">
                          <button
                            type="button"
                            className="topology-action-btn"
                            data-tone="warning"
                            disabled={!onOpenApproval}
                            onClick={() => onOpenApproval?.(approval.id)}
                          >
                            <span>处理审批</span>
                            <ArrowUpRight size={14} aria-hidden="true" />
                          </button>
                        </div>
                      </article>
                    ))}

                    {laneMeta.key === 'needs_you' && unassignedQuestions.map(question => (
                      <article key={`question-${question.id}`} className="topology-card" data-lane="needs_you" data-tone="warning">
                        <div className="topology-card-main">
                          <div className="topology-card-top">
                            <span className="topology-status-pill" data-tone="warning">待答复问题</span>
                          </div>
                          <strong className="topology-card-title">{question.question}</strong>
                        </div>
                        <div className="topology-card-actions">
                          <button
                            type="button"
                            className="topology-action-btn"
                            data-tone="warning"
                            disabled={!onOpenQuestion}
                            onClick={() => onOpenQuestion?.(question.id)}
                          >
                            <span>回答提问</span>
                            <ArrowUpRight size={14} aria-hidden="true" />
                          </button>
                        </div>
                      </article>
                    ))}

                    {laneCount === 0 ? (
                      <p className="topology-lane-empty">{laneMeta.emptyHint}</p>
                    ) : (
                      items.map(renderTaskCard)
                    )}
                  </div>
                </section>
              );
            })}
          </div>

          <section className="topology-lane topology-done-lane" data-lane="done" aria-label="已完成">
            <button
              type="button"
              className="topology-done-toggle"
              aria-expanded={doneExpanded}
              onClick={() => setDoneOverride(prev => !(prev ?? defaultDoneExpanded))}
            >
              <span className="topology-lane-title">
                {doneExpanded ? <ChevronDown size={14} aria-hidden="true" /> : <ChevronRight size={14} aria-hidden="true" />}
                <LaneIcon lane="done" />
                <span>已完成</span>
              </span>
              <span className="topology-lane-count">{summary.doneCount}</span>
            </button>

            {doneExpanded && (
              <div className="topology-done-grid">
                {lanes.done.length === 0 ? (
                  <p className="topology-lane-empty">暂无已验收完成的任务。</p>
                ) : (
                  lanes.done.map(renderTaskCard)
                )}
              </div>
            )}
          </section>
        </div>
      ) : (
        <div className="topology-executor-view" aria-label="按执行者分组列表">
          <div className="topology-executor-grid">
            {executorGroups.map(group => {
              const groupNeedsYou = group.items.filter(item => item.lane === 'needs_you').length;
              const groupBlocked = group.items.filter(item => item.lane === 'blocked').length;
              const groupWorking = group.items.filter(item => item.lane === 'working').length;

              return (
                <section
                  key={group.key}
                  className="topology-executor-group"
                  data-executor-id={group.key}
                  aria-label={group.label}
                >
                  <header className="topology-executor-header">
                    <div className="topology-executor-identity">
                      {group.key !== UNASSIGNED_EXECUTOR_KEY ? (
                        <AgentAvatar runtime={group.runtime} className="topology-avatar" />
                      ) : (
                        <AlertTriangle size={14} className="topology-unassigned-icon" aria-hidden="true" />
                      )}
                      <div className="topology-executor-name-wrap">
                        <div className="topology-executor-title-line">
                          <h4>{group.label}</h4>
                          {group.isCoordinator && (
                            <CoordinatorBadge label={group.label} size="xs" />
                          )}
                        </div>
                        {group.runtimeTag && (
                          <span className="topology-executor-runtime">{group.runtimeTag}</span>
                        )}
                      </div>
                    </div>
                    <div className="topology-executor-counts">
                      {groupNeedsYou > 0 && (
                        <span className="topology-mini-count" data-tone="warning">{groupNeedsYou} 待处理</span>
                      )}
                      {groupBlocked > 0 && (
                        <span className="topology-mini-count" data-tone="danger">{groupBlocked} 阻塞</span>
                      )}
                      {groupWorking > 0 && (
                        <span className="topology-mini-count" data-tone="live">{groupWorking} 进行中</span>
                      )}
                      <span className="topology-lane-count">{group.items.length}</span>
                    </div>
                  </header>

                  <div className="topology-lane-body">
                    {group.items.map(renderTaskCard)}
                  </div>
                </section>
              );
            })}
          </div>

          {idleInstances.length > 0 && (
            <div className="topology-idle-members" aria-label="暂未分派任务的团队成员">
              <Users size={12} aria-hidden="true" />
              <span>暂未分派任务：</span>
              <span className="topology-idle-member-list">
                {idleInstances.map(member => (
                  <span key={member.instance_id} className="topology-idle-member-pill">
                    <AgentAvatar runtime={member.runtime} className="topology-avatar" />
                    <span>{member.label}</span>
                    {coordinatorId === member.instance_id && <CoordinatorBadge label={member.label} size="xs" />}
                  </span>
                ))}
              </span>
            </div>
          )}
        </div>
      )}
    </section>
  );
}

export default DelegationTopologyPanel;

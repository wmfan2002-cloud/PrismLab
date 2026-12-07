import { useEffect, useState } from 'react';
import { ArrowUpRight, CheckCheck, ChevronRight, CircleHelp, Users } from 'lucide-react';
import { actionableRecoveryItems, projectQuestions, unlistedCoordinatorRecovery, waitsForCoordinator } from '../progress/presentation';
import AgentAvatar from './AgentAvatar';
import {
  attentionContextFromSnapshot,
  evaluateWorkerAttention,
  sortWorkersNeedingYouFirst,
  type WorkerAttention,
} from './attentionContract';
import type { FeedState } from './feed/feedStore';
import type { AgentInstance, ProjectSnapshot, WorkerCard } from './types';
import { collaborationTasks, visibleCollaborationTasks, type CollaborationTask } from './collaborationTasks';
import { formatDuration } from './transcript/presentation';

type AttentiveCollaborationTask = CollaborationTask & {
  workerAttention: WorkerAttention;
};

function selectFormation(pool: readonly CollaborationTask[], limit = 3): {
  items: CollaborationTask[];
  overflow: number;
} {
  if (pool.length === 0) return { items: [], overflow: 0 };
  const picked: CollaborationTask[] = [];
  const seenInstances = new Set<string>();
  const seenTasks = new Set<string>();
  for (const item of pool) {
    if (picked.length >= limit) break;
    const instanceKey = item.worker.instance_id ?? `task:${item.worker.task_id}`;
    if (!seenInstances.has(instanceKey) && !seenTasks.has(item.worker.task_id)) {
      seenInstances.add(instanceKey);
      seenTasks.add(item.worker.task_id);
      picked.push(item);
    }
  }
  for (const item of pool) {
    if (picked.length >= limit) break;
    if (!seenTasks.has(item.worker.task_id)) {
      seenTasks.add(item.worker.task_id);
      picked.push(item);
    }
  }
  return { items: picked, overflow: Math.max(0, pool.length - picked.length) };
}

/** 主聊天只保留一句可操作的近况，完整任务仍由协作栏承载。 */
export default function CollaborationSummary({ project, workers, runs, instances, connected, initializing = false, disabled = false, onWork, onAttention, compact = false }: {
  project: ProjectSnapshot; workers: WorkerCard[]; runs: FeedState['runs']; instances: AgentInstance[];
  connected: boolean; initializing?: boolean; disabled?: boolean;
  onWork: (worker?: WorkerCard) => void; onAttention: () => void;
  compact?: boolean;
}) {
  const attentionCtx = attentionContextFromSnapshot(project);
  const orderedWorkers = sortWorkersNeedingYouFirst(workers, attentionCtx);
  const tasks: AttentiveCollaborationTask[] = collaborationTasks(project, orderedWorkers, runs, instances).map(item => ({
    ...item,
    workerAttention: evaluateWorkerAttention(item.worker, attentionCtx),
  }));
  const workerByTaskId = new Map(tasks.map(item => [item.worker.task_id, item]));
  const needsUserTasks = tasks.filter(item => item.workerAttention.needsUser);
  const working = tasks.filter(item => item.running);
  const waiting = tasks.filter(
    item =>
      (item.workerAttention.lane === 'coordinator_only'
        && item.worker.status !== 'completed'
        && item.worker.stage?.stage !== 'done')
      || (attentionCtx.coordinatorActive && item.waitingFor === 'coordinator'),
  );
  const results = tasks.filter(item => item.resultCurrent);
  const activeResults = results.filter(item => {
    if (attentionCtx.coordinatorActive && item.workerAttention.lane === 'coordinator_only') {
      return false;
    }
    return item.workerAttention.needsUser || item.worker.status === 'awaiting_review' || item.current;
  });
  const visibleResults = compact ? activeResults : (activeResults.length > 0 ? activeResults : results);

  const { unanswered } = projectQuestions(project);
  const userUnansweredQuestions = unanswered.filter(item => {
    const stage = item.task_id ? workerByTaskId.get(item.task_id)?.worker.stage : undefined;
    return !waitsForCoordinator(project, { ...item, stage }, workers);
  });
  const waitingForCoordinatorQuestions = unanswered.length - userUnansweredQuestions.length;
  const waitingCount = waitingForCoordinatorQuestions + waiting.filter(
    item => item.worker.status === 'awaiting_review' || item.worker.stage?.stage === 'needs_review',
  ).length;

  const actionableRecoveries = actionableRecoveryItems(project);
  const actionableHandoff = Boolean(project.handoff_pending && project.handoff_recovery != null);
  const approvalTaskIds = new Set(project.pending_approvals.map(item => item.task_id).filter(Boolean));
  const userQuestionTaskIds = new Set(
    userUnansweredQuestions.map(item => item.task_id).filter(Boolean),
  );
  const recoveryTaskIds = new Set(actionableRecoveries.map(item => item.task_id).filter(Boolean));
  const resultPillTaskIds = new Set(visibleResults.map(item => item.worker.task_id));

  let extraWorkerNeedsUser = 0;
  for (const item of needsUserTasks) {
    const { reason } = item.workerAttention;
    const taskId = item.worker.task_id;
    if (reason === 'approval' && approvalTaskIds.has(taskId)) continue;
    if (reason === 'question' && userQuestionTaskIds.has(taskId)) continue;
    if (reason === 'reconciliation' && recoveryTaskIds.has(taskId)) continue;
    if ((reason === 'review' || reason === 'user_owned') && resultPillTaskIds.has(taskId)) continue;
    extraWorkerNeedsUser += 1;
  }
  const userAttentionCount =
    userUnansweredQuestions.length
    + project.pending_approvals.length
    + actionableRecoveries.length
    + (unlistedCoordinatorRecovery(project) ? 1 : 0)
    + (actionableHandoff ? 1 : 0)
    + extraWorkerNeedsUser;

  const current = visibleCollaborationTasks(tasks, 'current', '') as AttentiveCollaborationTask[];
  const lead = needsUserTasks[0] ?? current.find(item => item.userReview) ?? working[0] ?? waiting[0] ?? activeResults[0] ?? current[0];
  const paused = project.status === 'paused';
  const isRunning = connected && !paused && working.length > 0;

  const earliestActiveMs = isRunning
    ? working.reduce<number | null>((min, item) => {
        const since = item.run?.active_since_ms;
        if (typeof since !== 'number' || !Number.isFinite(since) || since <= 0) return min;
        return min === null ? since : Math.min(min, since);
      }, null)
    : null;
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (earliestActiveMs === null) return;
    let timer: number | undefined;
    const clear = () => {
      if (timer !== undefined) {
        window.clearInterval(timer);
        timer = undefined;
      }
    };
    const start = () => {
      clear();
      if (document.visibilityState === 'hidden' || document.hidden) return;
      setNow(Date.now());
      timer = window.setInterval(() => {
        if (document.visibilityState !== 'hidden' && !document.hidden) {
          setNow(Date.now());
        }
      }, 1000);
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === 'hidden' || document.hidden) clear();
      else start();
    };
    start();
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      clear();
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [earliestActiveMs]);

  if (
    workers.length === 0
    && !waitingForCoordinatorQuestions
    && !results.length
    && !userAttentionCount
    && (compact || !initializing)
  ) {
    return null;
  }
  if (
    compact
    && !initializing
    && connected
    && !paused
    && project.status !== 'needs_attention'
    && !project.recovery
    && !actionableRecoveries.length
    && !actionableHandoff
    && needsUserTasks.length === 0
    && working.length === 0
    && waiting.length === 0
    && activeResults.length === 0
    && current.length === 0
    && userAttentionCount === 0
    && waitingForCoordinatorQuestions === 0
  ) {
    return null;
  }

  const formationPool = !initializing
    ? (() => {
        const prioritized: AttentiveCollaborationTask[] = [];
        const seen = new Set<string>();
        const append = (items: readonly AttentiveCollaborationTask[]) => {
          for (const item of items) {
            if (seen.has(item.worker.task_id)) continue;
            seen.add(item.worker.task_id);
            prioritized.push(item);
          }
        };
        if (needsUserTasks.length > 0 || working.length > 0) {
          append(needsUserTasks);
          append(working);
          return prioritized;
        }
        if (waiting.length > 0) return waiting;
        if (activeResults.length > 0) return activeResults;
        if (current.length > 0) return current;
        if (userAttentionCount > 0) return tasks.filter(item => item.workerAttention.needsUser || item.attention);
        if (!compact && results.length > 0) return results;
        return [];
      })()
    : [];
  const formation = selectFormation(formationPool, 3);
  const actor = lead?.instance?.label ?? lead?.worker.label ?? '执行者';
  const elapsedLabel = earliestActiveMs !== null ? formatDuration(Math.max(0, now - earliestActiveMs)) : null;

  const leadNeedsUserHeading = lead?.workerAttention.needsUser
    ? (lead.workerAttention.reason === 'review' || lead.userReview
      ? '待验收'
      : lead.state.label)
    : null;

  const heading = initializing
    ? '读取进展…'
    : !connected
      ? '连接中断'
      : paused
        ? '协作已暂停'
        : leadNeedsUserHeading
          ? leadNeedsUserHeading
          : working.length > 1
            ? `${working.length} 个执行者运行中`
            : working.length === 1
              ? `${actor} 执行中`
              : waiting.length > 0
                ? `${lead?.state.label ?? '等待主控'}${waiting.length > 1 ? ` · ${waiting.length} 项` : ''}`
                : lead
                  ? lead.state.label
                  : waitingForCoordinatorQuestions > 0
                    ? '等主控答复'
                    : visibleResults.length > 0
                      ? '结果已提交'
                      : '协作进展';
  const fullDetail = lead?.workerAttention.needsUser
    ? `${actor} · ${lead.worker.current_goal}`
    : working.length > 1
      ? working.map(item => `${item.instance?.label ?? item.worker.label} · ${item.worker.current_goal}`).join('；')
      : lead?.worker.current_goal ?? (workers.length ? `${workers.filter(item => item.status === 'completed').length} / ${workers.length} 项已完成` : '');
  const compactDetail = lead?.workerAttention.needsUser
    ? lead.worker.current_goal
    : working.length > 1
      ? working.map(item => item.instance?.label ?? item.worker.label).join('、')
      : lead?.worker.current_goal ?? '';
  const detail = compact ? compactDetail : fullDetail;
  const primaryWorker = lead?.worker;
  const resultTarget = visibleResults.find(item => item.worker.status === 'awaiting_review')?.worker ?? visibleResults[0]?.worker;
  const hasUserAttention = userAttentionCount > 0 || needsUserTasks.length > 0;
  const summaryState = paused
    ? 'paused'
    : hasUserAttention
      ? 'attention'
      : isRunning
        ? 'running'
        : waiting.length > 0 || waitingForCoordinatorQuestions > 0
          ? 'waiting'
          : 'idle';

  return (
    <section
      className="collaboration-summary"
      aria-label="协作进展"
      data-compact={compact || undefined}
      data-running={isRunning || undefined}
      data-paused={paused || undefined}
      data-attention={hasUserAttention || undefined}
      data-state={summaryState}
    >
      <button
        type="button"
        className="collaboration-summary-main"
        disabled={disabled || initializing}
        onClick={() => onWork(primaryWorker)}
        title={fullDetail || heading}
        aria-label={fullDetail ? `${heading}：${fullDetail}，${primaryWorker ? '打开协作会话' : '查看当前工作'}` : `${heading}，${primaryWorker ? '打开协作会话' : '查看当前工作'}`}
      >
        {formation.items.length > 0 ? (
          <span className="collaboration-summary-formation" aria-hidden="true">
            {isRunning && <span className="pulse-live-dot"/>}
            <span className="summary-formation-stack" data-count={formation.items.length}>
              {formation.items.map((item, index) => (
                <AgentAvatar
                  key={`${item.worker.task_id}:${item.worker.run_id ?? 'pending'}:${index}`}
                  runtime={item.instance?.runtime}
                  className="summary-formation-avatar"
                />
              ))}
              {formation.overflow > 0 && (
                <span className="summary-formation-overflow">+{formation.overflow}</span>
              )}
            </span>
          </span>
        ) : (
          <Users size={14} strokeWidth={1.75} className="collaboration-summary-lead-icon" aria-hidden/>
        )}
        <span className="collaboration-summary-copy">
          <strong>{heading}</strong>
          {detail && <span className="collaboration-summary-detail">{detail}</span>}
        </span>
        {elapsedLabel && (
          <>
            <span className="collaboration-summary-sep" aria-hidden="true" />
            <span className="collaboration-summary-elapsed">{elapsedLabel}</span>
          </>
        )}
        <ChevronRight size={13} strokeWidth={1.75} className="collaboration-summary-chevron" aria-hidden/>
      </button>
      {visibleResults.length > 0 && resultTarget && (
        <button
          type="button"
          className="collaboration-summary-pill collaboration-summary-result"
          disabled={disabled}
          onClick={() => onWork(resultTarget)}
          title={visibleResults.map(item => `${item.worker.current_goal}：${item.resultLabel ?? '结果已提交'}`).join('\n')}
          aria-label={`查看 ${visibleResults.length} 项结果`}
        >
          <CheckCheck size={12} strokeWidth={1.75} aria-hidden/>
          <span className="collaboration-summary-pill-text">
            <span className="collaboration-summary-pill-count">{visibleResults.length}</span>
            <span className="collaboration-summary-pill-unit">{compact ? ' 项结果' : ' 项结果已提交'}</span>
          </span>
        </button>
      )}
      {!compact && working.length > 0 && waitingCount > 0 && (
        <button
          type="button"
          className="collaboration-summary-pill collaboration-summary-waiting"
          disabled={disabled}
          onClick={() => waiting[0] ? onWork(waiting[0].worker) : onWork()}
        >
          <span>等主控 · {waitingCount} 项</span>
        </button>
      )}
      {userAttentionCount > 0 && (
        <button
          type="button"
          className="collaboration-summary-pill collaboration-summary-attention"
          disabled={disabled}
          onClick={onAttention}
          title={`${userAttentionCount} 项待处理`}
          aria-label={`处理 ${userAttentionCount} 项协作待办`}
        >
          <CircleHelp size={12} strokeWidth={1.75} aria-hidden/>
          <span className="collaboration-summary-pill-text">
            <span className="collaboration-summary-pill-count">{userAttentionCount}</span>
            <span className="collaboration-summary-pill-unit"> 项待处理</span>
          </span>
          {!compact && <ArrowUpRight size={12} strokeWidth={1.75} aria-hidden/>}
        </button>
      )}
    </section>
  );
}

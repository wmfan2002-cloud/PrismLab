import { ChevronRight, CircleHelp, UserRound } from 'lucide-react';
import type { TaskSummary } from './api';
import { StatusBadge } from './ui';
import { instanceName } from './chat/labels';
import { workerState } from './chat/workerState';
import type { AgentInstance, WorkerCard } from './chat/types';
import { startupFailureTitle, workerStartupFailure } from './execution/startupFailure';

const NEXT_STEP = {
  awaiting_authorization: '批准执行', pending_execution: '派发任务',
  running: '查看运行', awaiting_review: '验收提交',
  completed: '查看结果', needs_attention: '核对运行',
  paused: '恢复任务', cancelled: '查看记录',
} as const;

type TaskRowTone = 'running' | 'info' | 'warning' | 'success' | 'danger' | 'neutral';

function taskRowTone(task: TaskSummary, current: WorkerCard | undefined, hasStartupFailure: boolean, hasQuestion: boolean): TaskRowTone {
  if (hasStartupFailure) return 'danger';
  if (current && (current.turn_state === 'failed' || current.exit === 'failed')) return 'danger';
  if (hasQuestion || task.status === 'needs_attention' || task.status === 'awaiting_authorization' || (task.status === 'awaiting_review' && current?.submission_outcome === 'blocked')) return 'warning';
  if (task.status === 'awaiting_review') return 'info';
  if (task.status === 'running') return 'running';
  if (task.status === 'completed') return 'success';
  return 'neutral';
}

/** The task badge and the latest Run are separate facts. A stale Run never supplies current execution state. */
export default function TaskRow({ task, worker, instances, selected, onSelect }: {
  task: TaskSummary; worker?: WorkerCard; instances: AgentInstance[]; selected: boolean; onSelect: () => void;
}) {
  const current = worker?.task_id === task.id && worker.task_version === task.version ? worker : undefined;
  const state = current ? workerState(current) : null;
  const startup = workerStartupFailure(current);
  const owner = current?.instance_id ? `执行者 · ${instanceName(instances, current.instance_id)}` : task.coordinator_id ? `主控 · ${instanceName(instances, task.coordinator_id)}` : task.run_count ? '执行者信息未载入' : '尚未派发';
  const question = current?.pending_question;
  const tone = taskRowTone(task, current, Boolean(startup), Boolean(question));
  return <button type="button" className={`task-row${selected ? ' selected' : ''}${question ? ' has-question' : ''}`} data-task-id={task.id} data-tone={tone} onClick={onSelect} aria-expanded={selected} aria-controls={selected ? 'task-detail' : undefined}>
    <span className="task-status-dot" aria-hidden="true"/>
    <span className="task-row-main"><strong>{task.current_revision.requirements.goal}</strong><span className="task-scope">{task.current_revision.requirements.work_scope}</span><span className="task-row-meta tabular-nums"><span>修订 r{task.current_revision.number}</span><span>{task.run_count ? `${task.run_count} 次运行` : '尚无运行'}</span>{task.submission_count > 0 && <span>{task.submission_count} 份提交</span>}</span></span>
    <span className="task-row-context"><span className="task-row-owner"><UserRound size={12} aria-hidden="true"/>{owner}</span>{startup && <span className="task-row-next danger">最近运行 · {startupFailureTitle(startup)}</span>}{question ? <span className="task-row-next attention"><CircleHelp size={12} aria-hidden="true"/><span>待答 · {question}</span></span> : !startup && <span className="task-row-next">{state && task.status === 'running' ? `最近运行 · ${state.label}` : `下一步 · ${NEXT_STEP[task.status]}`}</span>}{current?.summary && <span className="task-row-result">提交 · {current.summary}</span>}</span>
    <span className="task-row-end"><StatusBadge status={task.status}/><ChevronRight size={16} aria-hidden="true"/></span>
  </button>;
}

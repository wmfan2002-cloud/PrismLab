import type { Run, TaskDetail, TaskSummary } from '../api';
import type { AgentInstance, WorkerCard } from './types';
import { instanceName } from './labels';

export function taskName(task?: TaskSummary | WorkerCard | null, revision?: number | null): string {
  if (!task) return '任务名称未记录';
  if ('task_id' in task) {
    if (revision == null || revision === task.current_revision) return task.current_goal || '任务名称未记录';
    return revision === task.revision ? task.goal || '任务名称未记录' : `要求 r${revision} 的名称未载入`;
  }
  if (revision == null || revision === task.current_revision.number) return task.current_revision.requirements.goal || '任务名称未记录';
  const historical = 'revisions' in task ? (task as TaskDetail).revisions.find(item => item.number === revision) : undefined;
  return historical ? historical.requirements.goal || '任务名称未记录' : `要求 r${revision} 的名称未载入`;
}

/** TaskDetail.runs is the complete, persisted dispatch history, oldest first. Never use a paged list index. */
export function runName(runs: readonly Run[], id: string | null | undefined, instances: AgentInstance[] = [], revision?: number | null): string {
  const index = runs.findIndex(run => run.id === id);
  if (index < 0) return `运行记录未载入${revision != null ? ` · 要求 r${revision}` : ''}`;
  const run = runs[index];
  return `第 ${index + 1} 次尝试 · ${instanceName(instances, run.instance_id, '执行者')} · 派发 r${run.dispatched_revision}`;
}

import type { TaskDetail } from '../api';

/** Initial dispatch records the visible default; another attempt still needs the user's retry rationale. */
export function initialDispatchReason(task: Pick<TaskDetail, 'runs'>) {
  return task.runs.length ? '' : '按当前任务要求派发';
}

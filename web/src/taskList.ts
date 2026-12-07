import type { TaskStatus, TaskSummary } from './api';
import { tasksNeedingAction } from './progress/presentation';

export type TaskListFilter = 'all' | 'attention' | 'unfinished' | 'completed';
export type TaskListOrder = 'attention' | 'name';
const PRIORITY: Record<TaskStatus, number> = { needs_attention: 0, awaiting_review: 1, awaiting_authorization: 2, running: 3, pending_execution: 4, paused: 5, completed: 6, cancelled: 7 };
const names = new Intl.Collator('zh-CN', { numeric: true });

/** Counts describe only the supplied pages. Task state is not a claim that a native turn is currently running. */
export function taskListView(tasks: TaskSummary[], query: { search: string; status: TaskStatus | ''; filter: TaskListFilter; order: TaskListOrder }) {
  const attention = new Set(tasksNeedingAction(tasks).map(task => task.id));
  const unfinished = (task: TaskSummary) => task.status !== 'completed' && task.status !== 'cancelled';
  const counts = { all: tasks.length, attention: attention.size, unfinished: tasks.filter(unfinished).length, completed: tasks.filter(task => task.status === 'completed').length };
  const needle = query.search.trim().toLocaleLowerCase();
  const items = tasks.filter(task => (!query.status || task.status === query.status)
    && (query.filter === 'all' || (query.filter === 'attention' ? attention.has(task.id) : query.filter === 'unfinished' ? unfinished(task) : task.status === 'completed'))
    && `${task.current_revision.requirements.goal}\n${task.current_revision.requirements.work_scope}\n${task.id}`.toLocaleLowerCase().includes(needle));
  items.sort((a, b) => (query.order === 'attention' ? PRIORITY[a.status] - PRIORITY[b.status] : 0)
    || names.compare(a.current_revision.requirements.goal, b.current_revision.requirements.goal) || a.id.localeCompare(b.id));
  return { items, counts };
}

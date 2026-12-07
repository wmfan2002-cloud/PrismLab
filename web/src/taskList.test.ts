import { describe, expect, it } from 'vitest';
import type { TaskStatus } from './api';
import { taskListView } from './taskList';
import { requirements, task } from './test/fixtures';

const query = { search: '', status: '' as const, filter: 'all' as const, order: 'attention' as const };
const statuses: TaskStatus[] = ['completed', 'running', 'awaiting_authorization', 'needs_attention', 'paused', 'pending_execution', 'awaiting_review', 'cancelled'];
const records = statuses.map(status => task({ id: status, status, current_revision: { number: 1, reason: null, requirements: { ...requirements, goal: status } } }));

describe('loaded task list presentation', () => {
  it('prioritizes explicit action states without changing the supplied inventory', () => {
    const before = [...records]; const result = taskListView(records, query);
    expect(result.items.map(item => item.status)).toEqual(['needs_attention', 'awaiting_review', 'awaiting_authorization', 'running', 'pending_execution', 'paused', 'completed', 'cancelled']);
    expect(records).toEqual(before); expect(result.counts).toEqual({ all: 8, attention: 3, unfinished: 6, completed: 1 });
  });
  it('keeps review and paused work unfinished, while completion does not include cancellation', () => {
    expect(taskListView(records, { ...query, filter: 'attention' }).items.map(item => item.status)).toEqual(['needs_attention', 'awaiting_review', 'awaiting_authorization']);
    expect(taskListView(records, { ...query, filter: 'unfinished' }).items.map(item => item.status)).toContain('paused');
    expect(taskListView(records, { ...query, filter: 'completed' }).items.map(item => item.status)).toEqual(['completed']);
  });
  it('filters names, scope and exact opaque IDs without changing summary counts', () => {
    expect(taskListView(records, { ...query, search: ' AWAITING_', status: 'awaiting_review' }).items.map(item => item.id)).toEqual(['awaiting_review']);
    expect(taskListView(records, { ...query, search: '不执行实验' }).items).toHaveLength(8);
    const special = task({ id: 'opaque/id?one', status: 'completed' });
    expect(taskListView([special], { ...query, search: '/id?' }).items).toEqual([special]);
    expect(taskListView(records, { ...query, search: '无此记录' }).counts.all).toBe(8);
  });
  it('uses natural name ordering with a stable ID tie-break and handles empty input', () => {
    const make = (id: string, goal: string) => task({ id, current_revision: { number: 1, reason: null, requirements: { ...requirements, goal } } });
    expect(taskListView([make('b', '实验 10'), make('a', '实验 2'), make('c', '实验 2')], { ...query, order: 'name' }).items.map(item => item.id)).toEqual(['a', 'c', 'b']);
    expect(taskListView([], query)).toEqual({ items: [], counts: { all: 0, attention: 0, unfinished: 0, completed: 0 } });
  });
});

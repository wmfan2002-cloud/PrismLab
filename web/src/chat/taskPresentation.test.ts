import { describe, expect, it } from 'vitest';
import type { Run } from '../api';
import { task } from '../test/fixtures';
import { instances, worker } from '../test/chatFixtures';
import { runName, taskName } from './taskPresentation';

const run = (id: string, revision = 1): Run => ({ id, instance_id: 'codex-one', dispatched_revision: revision, adopted_revisions: [], delivered: false, started: false, exit: null, review_closed: false });
describe('readable task and run names', () => {
  it('uses the exact revision, including an old name, instead of substituting current requirements', () => {
    const original = task(); const current = { ...original.current_revision, number: 3, requirements: { ...original.current_revision.requirements, goal: '新目标' } };
    const value = task({ current_revision: current, revisions: [...original.revisions, current] });
    expect(taskName(value)).toBe('新目标'); expect(taskName(value, 1)).toBe(original.current_revision.requirements.goal);
    expect(taskName(value, 2)).toBe('要求 r2 的名称未载入');
  });
  it('uses worker names only for the revisions actually represented by that worker', () => {
    const value = { ...worker, goal: '原目标', revision: 1, current_goal: '新目标', current_revision: 2 };
    expect(taskName(value)).toBe('新目标'); expect(taskName(value, 1)).toBe('原目标'); expect(taskName(value, 2)).toBe('新目标'); expect(taskName(value, 3)).toBe('要求 r3 的名称未载入');
  });
  it('keeps missing metadata explicit and preserves user-authored names verbatim', () => {
    expect(taskName()).toBe('任务名称未记录'); expect(taskName(null)).toBe('任务名称未记录');
    const original = task(); expect(taskName(task({ current_revision: { ...original.current_revision, requirements: { ...original.current_revision.requirements, goal: '' } } }))).toBe('任务名称未记录');
    expect(taskName({ ...worker, current_goal: '主控与执行者的 task-123 原文' })).toBe('主控与执行者的 task-123 原文');
  });
  it('does not assign list-order task numbers or merge equal names', () => {
    const first = task({ id: 'opaque-a' }); const second = task({ id: 'opaque-b' });
    expect(taskName(first)).toBe(taskName(second)); expect(first.id).not.toBe(second.id);
  });
  it('numbers attempts only from complete persisted history and names the exact Agent', () => {
    const runs = [run('opaque-first'), run('opaque-second', 3)];
    expect(runName(runs, 'opaque-second', instances)).toBe('第 2 次尝试 · 分析实例 · 派发 r3');
    expect(runName(runs, 'opaque-first', instances)).toBe('第 1 次尝试 · 分析实例 · 派发 r1');
    expect(runName(runs, 'missing', instances, 3)).toBe('运行记录未载入 · 要求 r3'); expect(runName([], null)).toBe('运行记录未载入');
    expect(runName([run('opaque')], 'opaque')).toBe('第 1 次尝试 · 助手名称未记录 · 派发 r1');
  });
});

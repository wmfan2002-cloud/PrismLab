import { describe, expect, it } from 'vitest';
import { worker } from '../test/chatFixtures';
import { workerState } from './workerState';

describe('finished executor turns', () => {
  const ended = { ...worker, turn_state: 'completed' as const, exit: null };
  it('does not keep a finished native turn running while its process remains reusable', () => {
    expect(workerState(ended)).toEqual({ label: '本轮已结束 · 未提交', tone: 'amber' });
  });
  it('preserves a real wait for an answer instead of treating it as a missing submission', () => {
    expect(workerState({ ...ended, pending_question: '等同伴补充实验参数' })).toEqual({ label: '等待答复', tone: 'amber' });
  });
  it('does not infer process exit or task completion from a completed turn', () => {
    expect(workerState({ ...ended, exit: 'succeeded' }).label).toBe('已退出未提交');
    expect(workerState({ ...ended, status: 'completed' }).label).toBe('已完成');
    expect(workerState({ ...ended, status: 'awaiting_review', submitted: true }).label).toBe('待验收');
    expect(workerState({ ...ended, submitted: true }).label).toBe('本轮已结束');
  });
  it('keeps project/task controls and the current revision ahead of old turn facts', () => {
    expect(workerState({ ...ended, control: 'paused' }).label).toBe('后续推进已暂停');
    expect(workerState({ ...ended, control: 'cancelled' }).label).toBe('已取消');
    expect(workerState({ ...ended, status: 'pending_execution', current_revision: 2 }).label).toBe('当前要求待执行');
    expect(workerState({ ...ended, status: 'awaiting_authorization', current_revision: 2 }).label).toBe('当前要求待批准');
  });
  it.each([
    ['planned', '等待投递'], ['writing', '正在投递原生输入'], ['accepted', '已送达待开始'],
  ] as const)('uses the new turn’s %s state rather than the Run’s historical started flag', (turn_state, label) => {
    expect(workerState({ ...worker, started: true, turn_state })).toEqual({ label, tone: 'neutral' });
  });
  it('uses an observed running turn even while the older Run snapshot still awaits its start fact', () => {
    expect(workerState({ ...worker, started: false, turn_state: 'running' })).toEqual({ label: '执行中', tone: 'teal' });
  });
});

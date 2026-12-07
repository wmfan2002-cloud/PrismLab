import { describe, expect, it } from 'vitest';
import {
  DEFAULT_PLAN_CONTEXT_ACTION,
  PLAN_CONTEXT_OPTIONS,
  UNSUPPORTED_PLAN_COMPACTION_REASON,
  formatPlanContextSummary,
  isPlanContextAction,
  normalizePlanContextAction,
  resolvePlanContextAction,
} from './planContextAction';

describe('plan context action', () => {
  it('offers exactly the two approval options in order, with their product copy', () => {
    expect(PLAN_CONTEXT_OPTIONS.map(option => option.value)).toEqual(['keep_context', 'compact_context']);
    expect(PLAN_CONTEXT_OPTIONS[0]).toMatchObject({
      label: '保留当前上下文',
      description: '保留完整讨论背景继续按计划推进（适合依赖前文细节的任务）',
    });
    expect(PLAN_CONTEXT_OPTIONS[1]).toMatchObject({
      label: '压缩上下文再推进',
      description: '将规划前讨论收束为精简摘要，为后续执行释放上下文空间',
      experimental: true,
    });
    expect(UNSUPPORTED_PLAN_COMPACTION_REASON).toContain('主动上下文压缩');
  });

  it('defaults to keeping the context', () => {
    expect(DEFAULT_PLAN_CONTEXT_ACTION).toBe('keep_context');
    expect(PLAN_CONTEXT_OPTIONS.some(option => option.value === DEFAULT_PLAN_CONTEXT_ACTION)).toBe(true);
  });

  it('accepts only the two contract values', () => {
    expect(isPlanContextAction('keep_context')).toBe(true);
    expect(isPlanContextAction('compact_context')).toBe(true);
    expect(isPlanContextAction('compact')).toBe(false);
    expect(isPlanContextAction('')).toBe(false);
    expect(isPlanContextAction(null)).toBe(false);
    expect(isPlanContextAction(undefined)).toBe(false);
    expect(isPlanContextAction(0)).toBe(false);
  });

  it('normalises stored or form values and falls back to the default', () => {
    expect(normalizePlanContextAction('compact_context')).toBe('compact_context');
    expect(normalizePlanContextAction('  Compact-Context  ')).toBe('compact_context');
    expect(normalizePlanContextAction('keep context')).toBe('keep_context');
    expect(normalizePlanContextAction('KEEP_CONTEXT')).toBe('keep_context');
    expect(normalizePlanContextAction('compact')).toBe('keep_context');
    expect(normalizePlanContextAction('')).toBe('keep_context');
    expect(normalizePlanContextAction(null)).toBe('keep_context');
    expect(normalizePlanContextAction(undefined)).toBe('keep_context');
    expect(normalizePlanContextAction(42)).toBe('keep_context');
  });

  it('gates compact_context behind backend compaction support', () => {
    expect(resolvePlanContextAction('compact_context', true)).toBe('compact_context');
    expect(resolvePlanContextAction('compact_context', false)).toBe('keep_context');
    expect(resolvePlanContextAction('keep_context', true)).toBe('keep_context');
    expect(resolvePlanContextAction('keep_context', false)).toBe('keep_context');
    expect(resolvePlanContextAction('unknown', true)).toBe('keep_context');
  });

  it('summarises each action with its own label and keeps them distinguishable', () => {
    const keep = formatPlanContextSummary('keep_context');
    const compact = formatPlanContextSummary('compact_context');

    expect(keep).toContain('保留当前上下文');
    expect(compact).toContain('压缩上下文再推进');
    expect(keep).not.toBe(compact);
    expect(formatPlanContextSummary('nonsense')).toBe(formatPlanContextSummary(DEFAULT_PLAN_CONTEXT_ACTION));
    expect(formatPlanContextSummary(undefined)).toBe(keep);
  });
});

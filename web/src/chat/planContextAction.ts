/**
 * Plan approval's explicit context action.
 *
 * The approval dialog offers two honest choices instead of one implicit default: keep the full discussion the plan
 * was derived from, or compact that discussion into a short summary before execution starts. The chosen value is
 * sent verbatim with the approval decision; nothing here guesses what the runtime will do with it.
 */
export type PlanContextAction = 'keep_context' | 'compact_context';

export type PlanContextOption = {
  value: PlanContextAction;
  label: string;
  description: string;
  /** Compact one-line form for receipts, task cards and the composer footer. */
  summary: string;
  /** True when the runtime capability is experimental and gated by backend support. */
  experimental?: boolean;
};

export const UNSUPPORTED_PLAN_COMPACTION_REASON = '当前主控运行时或模式暂不支持主动上下文压缩。';

export const PLAN_CONTEXT_OPTIONS: readonly PlanContextOption[] = [
  {
    value: 'keep_context',
    label: '保留当前上下文',
    description: '保留完整讨论背景继续按计划推进（适合依赖前文细节的任务）',
    summary: '保留当前上下文 · 完整讨论背景随计划继续',
  },
  {
    value: 'compact_context',
    label: '压缩上下文再推进',
    description: '将规划前讨论收束为精简摘要，为后续执行释放上下文空间',
    summary: '压缩上下文再推进 · 规划前讨论收束为精简摘要',
    experimental: true,
  },
];

export const DEFAULT_PLAN_CONTEXT_ACTION: PlanContextAction = 'keep_context';

export function isPlanContextAction(value: unknown): value is PlanContextAction {
  return value === 'keep_context' || value === 'compact_context';
}

/**
 * Accepts what a form control or a stored record may hand back (case, surrounding spaces, hyphen or space
 * separators). Anything unrecognised falls back to the default so approval never sends an undefined action.
 */
export function normalizePlanContextAction(value: unknown): PlanContextAction {
  if (isPlanContextAction(value)) return value;
  if (typeof value === 'string') {
    const candidate = value.trim().toLowerCase().replace(/[\s-]+/g, '_');
    if (isPlanContextAction(candidate)) return candidate;
  }
  return DEFAULT_PLAN_CONTEXT_ACTION;
}

/** Never yields `compact_context` when the coordinator runtime/mode cannot compact. */
export function resolvePlanContextAction(value: unknown, compactionSupported: boolean): PlanContextAction {
  const normalized = normalizePlanContextAction(value);
  if (normalized === 'compact_context' && !compactionSupported) {
    return DEFAULT_PLAN_CONTEXT_ACTION;
  }
  return normalized;
}

export function planContextOption(action: PlanContextAction): PlanContextOption {
  return PLAN_CONTEXT_OPTIONS.find(option => option.value === action) ?? PLAN_CONTEXT_OPTIONS[0];
}

export function formatPlanContextSummary(action: PlanContextAction | unknown): string {
  return planContextOption(normalizePlanContextAction(action)).summary;
}

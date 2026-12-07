const REASONS: Record<string, string> = {
  paused_or_cancelled: '任务或对话已暂停或取消，请先核对推进状态。',
  review_required: '任务已有提交或已完成，请先验收或重新打开。',
  run_in_progress: '任务还有未结束的运行，请先查看运行状态。',
  authorization_pending: '任务有未派发的执行授权，请先核对原授权。',
  dependency_unsatisfied: '前置任务尚未满足条件，请先查看。',
};
const ACCESS = new Set(['paused_or_cancelled', 'authorization_required', 'budget_exhausted', 'reported_budget_exhausted', 'budget_usage_unknown']);

/** Keep unrecognized server diagnostics intact; only clarify well-defined shared blockers. */
export function dispatchBlockerMessage(blocker: { code: string; message: string }) { return Object.prototype.hasOwnProperty.call(REASONS, blocker.code) ? REASONS[blocker.code] : blocker.message; }
export function hasDispatchAccessBlocker(blockers: { code: string }[]) { return blockers.some(blocker => ACCESS.has(blocker.code)); }

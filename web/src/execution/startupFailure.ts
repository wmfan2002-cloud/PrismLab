import type { TurnError } from '../chat/feed/types';
import { turnErrorCategory, turnErrorSummary } from '../chat/transcript/presentation';
import type { RunToolEvidence } from './toolEvidenceTypes';

/** A native launch failure belongs to one attempt, independently of any input or turn. */
export type SessionStartupFailure = { attempt_id: string; code: string; error?: TurnError | null };

export function matchingStartupFailure(failure: SessionStartupFailure | null | undefined, attemptId: string | null | undefined): SessionStartupFailure | null {
  return failure && attemptId && failure.attempt_id === attemptId ? failure : null;
}

/** The latest launch of this exact Run is the only attempt allowed to supply its startup error. */
export function runStartupFailure(run: { startup_failure?: SessionStartupFailure | null; tool_evidence?: RunToolEvidence | null } | null | undefined): SessionStartupFailure | null {
  return matchingStartupFailure(run?.startup_failure, run?.tool_evidence?.attempts.at(-1)?.attempt_id);
}

/** The worker route has already matched its latest Run and attempt; callers must keep this record on that Run. */
export function workerStartupFailure(worker: { run_id: string | null; startup_failure?: SessionStartupFailure | null } | null | undefined): SessionStartupFailure | null {
  return worker?.run_id ? worker.startup_failure ?? null : null;
}

export function startupFailureTitle(failure: SessionStartupFailure) {
  return `启动失败${failure.error ? ` · ${turnErrorCategory(failure.error.category)}` : ''}`;
}

export function startupFailureSummary(failure: SessionStartupFailure) {
  return failure.error ? turnErrorSummary(failure.error, 160) : `启动错误码 ${failure.code}`;
}

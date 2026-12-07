import type { ProcessResourceScope } from './types';

export type NativeBackgroundStatus = 'running' | 'completed' | 'failed' | 'stopped' | 'unknown';
export type NativeBackgroundTask = {
  native_task_id: string; status: NativeBackgroundStatus; task_type: string | null; tool_use_id: string | null;
  started_at_ms: number | null; observed_at_ms: number | null; ended_at_ms: number | null;
};
export type NativeBackgroundEvidence = { incomplete: boolean; tasks: NativeBackgroundTask[] };
export type NativeBackgroundAttempt = {
  attempt_id: string; session_id: string; instance_id: string;
  observation_current: boolean; evidence: NativeBackgroundEvidence | null;
};
export type NativeBackgroundView = {
  project_id: string; conversation_id: string; scope: ProcessResourceScope;
  source: 'claude_task_lifecycle' | null; coverage: 'reported_only'; attempts: NativeBackgroundAttempt[];
};

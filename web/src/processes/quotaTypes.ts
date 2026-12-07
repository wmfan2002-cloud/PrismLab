import type { ProcessResourceScope } from './types';

export type NativeQuotaSource = 'codex_rate_limits' | 'claude_rate_limit_event';
export type NativeQuotaStatus = 'allowed' | 'allowed_warning' | 'rejected';
export type NativeQuotaWindow = {
  utilization: { value: string; scale: 'percent' | 'fraction' } | null;
  duration_minutes: number | null; reset_at_ms: number | null; status: NativeQuotaStatus | null;
  observed_at_ms: number | null;
  reset_notice?: { message_id: string; notified_at_ms: number } | null;
  reset_retired_at_ms?: number | null;
};
export type NativeQuotaBucket = {
  bucket_key: string;
  bucket_id: string | null; limit_name: string | null; model_alias: string | null; plan_type: string | null;
  primary: NativeQuotaWindow | null; secondary: NativeQuotaWindow | null;
  credits: { has_credits: boolean | null; unlimited: boolean | null; balance: string | null } | null;
  spend_control_reached: boolean | null; reached_type: string | null;
  overage: { window: NativeQuotaWindow; in_use: boolean | null; disabled_reason: string | null } | null;
  surpassed_threshold: string | null; observed_at_ms: number | null;
};
export type NativeQuotaEvidence = { source: NativeQuotaSource; incomplete: boolean; buckets: NativeQuotaBucket[] };
export type NativeQuotaAttempt = {
  attempt_id: string; session_id: string; instance_id: string;
  observation_current: boolean; evidence: NativeQuotaEvidence | null;
};
export type NativeQuotaView = {
  project_id: string; conversation_id: string; scope: ProcessResourceScope;
  coverage: 'reported_only'; attempts: NativeQuotaAttempt[];
};

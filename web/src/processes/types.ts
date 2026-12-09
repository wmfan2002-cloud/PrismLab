export type ProcessResourceScope = { kind: 'coordinator' } | { kind: 'run'; task_id: string; run_id: string };
export type ProcessResourceBindingState = 'observing' | 'starting' | 'stopping' | 'needs_reconciliation'
  | 'not_selected' | 'not_started' | 'not_observed' | 'not_running' | 'ended' | 'withdrawn' | 'identity_unavailable' | 'unavailable';
export type ProcessResourceRow = {
  pid: number; parent_pid: number | null; root: boolean;
  cpu_percent: number | null; cpu_interval_ms: number | null; memory_bytes: number | null;
};
export type ProcessResourceReading = {
  source: 'windows_job_dotnet' | 'macos_process_group_ps' | 'unavailable';
  state: 'observed' | 'partial' | 'ended' | 'not_observed' | 'identity_unavailable' | 'unavailable';
  observed_at_ms: number | null; cpu_percent: number | null; memory_bytes: number | null;
  sample_interval_ms: number | null; process_count: number; uncertain_process_count: number;
  list_truncated: boolean; processes: ProcessResourceRow[];
};
/** This observation's exact actor/attempt binding, never a PID selected by the client. */
export type ProcessResourceView = {
  project_id: string; conversation_id: string; scope: ProcessResourceScope;
  state: ProcessResourceBindingState; instance_id: string | null; session_id: string | null; attempt_id: string | null;
  observation_current: boolean; reading: ProcessResourceReading | null;
};

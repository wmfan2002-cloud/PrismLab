export type ServiceProject = {
  project_id: string; name: string; workspace: string; control: 'active' | 'paused';
  conversation_id?: string; conversation_name?: string;
  active_turns: number;
  /** Effective pending inputs; retired physical queued history is counted separately. */
  pending_inputs: number; retired_inputs?: number; pending_tasks: number;
  pending_questions: number; pending_approvals: number; recovery_required: boolean;
  readiness_active?: number; readiness_closing?: number;
};
export type ShutdownRecord = {
  service_id: string; command_id: string; requested_at_ms: number; completed_at_ms: number | null;
  attempts: number; acknowledge_unconfirmed: boolean;
  native_helpers_closed?: boolean;
  projects: { project_id: string; conversation_id?: string; conversation_name?: string; paused: boolean; closure: 'pending' | 'confirmed' | 'unconfirmed'; readiness_closed?: boolean; error_code: string | null; result_reconciliation_required: boolean }[];
};
export type ServiceSnapshot = {
  service_id: string; version: string;
  phase: 'running' | 'stopping' | 'ready_to_exit' | 'needs_attention' | 'exiting';
  native_capture_active?: number; native_closure_pending?: number; service_checks_active?: number;
  projects: ServiceProject[]; shutdown: ShutdownRecord | null; last_shutdown: ShutdownRecord | null;
};
export type ShutdownWrite = { command_id: string; service_id: string; expected_version: string; project_ids: string[] };
export type ShutdownFinish = { service_id: string; acknowledge_unconfirmed: boolean };
export type ShutdownRetry = { service_id: string };

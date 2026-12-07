// DTOs of /api/v1/automations. Aligned with crates/prismlab-web/src/automations.rs.

export type AutomationSchedule = 'manual' | 'once' | 'interval' | 'hourly' | 'daily' | 'weekdays' | 'weekly' | 'cron';
export type AutomationSessionMode = 'new_conversation' | 'reuse_conversation';
export type AutomationControlMode = 'automatic' | 'fine';
export type AutomationRunStatus =
  | 'queued'
  | 'started'
  | 'running'
  | 'succeeded'
  | 'completed'
  | 'failed'
  | 'cancelled'
  | 'skipped'
  | 'missed'
  | 'awaiting_approval';

export type AutomationScheduleWire =
  | { kind: 'manual' }
  | { kind: 'once'; run_at_ms: number }
  | { kind: 'interval'; every_minutes: number }
  | { kind: 'hourly'; every_hours: number }
  | { kind: 'daily'; time: string }
  | { kind: 'weekdays'; time: string }
  | { kind: 'weekly'; days: number[]; time: string }
  | { kind: 'cron'; expression: string };

export type AutomationTask = {
  id: string;
  name: string;
  title?: string;
  description?: string | null;
  schedule: AutomationSchedule;
  /** Encoded schedule details for the UI builder (e.g. "09:00", "1,3@09:00", "2h", "30m", ISO date, or 5-field cron). */
  schedule_expression?: string | null;
  timezone?: string | null;
  session_mode: AutomationSessionMode;
  control_mode: AutomationControlMode;
  enabled: boolean;
  prompt: string;
  project_id?: string | null;
  conversation_id?: string | null;
  reuse_conversation_id?: string | null;
  team_preset_id?: string | null;
  coordinator_runtime?: string | null;
  coordinator_model?: string | null;
  unread: boolean;
  last_run_at: string | null;
  next_run_at?: string | null;
  last_outcome?: string | null;
  created_at: string;
  updated_at: string;
};

export type AutomationRunRecord = {
  id: string;
  run_id?: string;
  automation_id: string;
  trigger?: 'schedule' | 'manual';
  status: AutomationRunStatus;
  skip_reason?: string | null;
  project_id?: string | null;
  started_at: string | null;
  finished_at: string | null;
  error: string | null;
  conversation_id?: string | null;
  task_id?: string | null;
  created_at?: string;
};

export type AutomationInput = {
  name: string;
  description?: string | null;
  schedule: AutomationSchedule;
  schedule_expression?: string | null;
  timezone?: string | null;
  session_mode: AutomationSessionMode;
  control_mode: AutomationControlMode;
  enabled?: boolean;
  prompt: string;
  project_id?: string | null;
  conversation_id?: string | null;
  reuse_conversation_id?: string | null;
  team_preset_id?: string | null;
  coordinator_runtime?: string | null;
  coordinator_model?: string | null;
};

export type AutomationsResponse = { items: AutomationTask[]; runs: AutomationRunRecord[] };

export type AutomationDeleteReceipt = { id: string; removed: boolean; deleted?: boolean };

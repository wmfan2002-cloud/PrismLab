import type { Requirements, TaskStatus } from '../api';
import type { MaterialRef } from '../materials/types';

export type IndependentReviewActor =
  | { role: 'user' }
  | { role: 'coordinator' | 'executor'; instance_id: string };

export type IndependentReviewSetting = {
  version: string;
  enabled: boolean;
  reviewer_instance_id: string | null;
  changed_by: IndependentReviewActor | null;
  changed_at_ms: string | null;
  change_note: string;
};

export type IndependentReviewSource = {
  task_id: string;
  task_version: string;
  revision: number;
  submission_id: string;
  run_id: string;
  instance_id: string;
  coordinator_id: string | null;
  requirements: Requirements;
  summary: string;
  artifacts: string[];
  checks: string[];
  remaining_work: string[];
  outcome: 'completed' | 'blocked' | 'no_change';
  materials: MaterialRef[];
  material_details: { material: MaterialRef; title: string; kind: string; use_as: 'source_input' | 'source_output' }[];
  implementation_instances: string[];
};

export type IndependentReviewRequest = {
  id: string;
  command_id: string;
  source: IndependentReviewSource;
  reviewer_instance_id: string;
  setting_version: string;
  review_task_id: string;
  requested_by: IndependentReviewActor;
  requested_at_ms: string;
  receiver_coordinator_id: string | null;
  creation_command: string;
  rule_ref: { rule_id: string; version: string } | null;
  rule_exception: boolean;
  creation_result: { state?: string; approval_id?: string; task_id?: string } | null;
};

export type IndependentReviewRecommendation = 'accept' | 'needs_evidence' | 'rework';
export type IndependentReviewFinding = {
  severity: 'critical' | 'major' | 'minor' | 'info';
  issue: string;
  evidence: string[];
  suggestion: string;
};

export type IndependentReviewReport = {
  command_id: string;
  review_id: string;
  reviewer_instance_id: string;
  review_run_id: string;
  review_revision: number;
  reported_at_ms: string;
  source_turn_id: string;
  recommendation: IndependentReviewRecommendation;
  summary: string;
  findings: IndependentReviewFinding[];
  submission_id: string | null;
  submission_result: { state?: string; applied?: boolean; notification?: string } | null;
};

export type IndependentReviewItem = {
  request: IndependentReviewRequest;
  target_current: boolean;
  reviewer_independent: boolean;
  review_task_version: string | null;
  review_task_status: TaskStatus | null;
  creation_state: 'saved' | 'awaiting_rule_exception' | 'rule_exception_approved' | 'rule_exception_denied' | 'creation_stopped' | 'save_incomplete';
  hold_reason: string | null;
  report: IndependentReviewReport | null;
  report_applied: boolean;
  reports: IndependentReviewReport[];
  applied_report_commands: string[];
};

export type IndependentReviews = {
  task_id: string;
  task_version: string;
  control: 'active' | 'paused' | 'cancelled';
  revision: number;
  current_submission_id: string | null;
  setting: IndependentReviewSetting;
  candidates: { instance_id: string; label: string; runtime: string; eligible: boolean; available: boolean; reason: string | null }[];
  items: IndependentReviewItem[];
  total: number;
  next_after: string | null;
  is_review_task: boolean;
  source_review_id: string | null;
};

export type IndependentReviewSettingWrite = {
  command_id: string;
  expected_task_version: string;
  expected_setting_version: string;
  enabled: boolean;
  reviewer_instance_id: string | null;
  change_note: string;
};

export type IndependentReviewRequestWrite = {
  command_id: string;
  expected_task_version: string;
  expected_setting_version: string;
  revision: number;
  submission_id: string;
  rule_ref?: { rule_id: string; version: string } | null;
  rule_exception?: boolean;
};

export type IndependentReviewSettingResult = { command_id: string; setting: IndependentReviewSetting; reviews: IndependentReviews };
export type IndependentReviewRequestResult = { command_id: string; item: IndependentReviewItem; reviews: IndependentReviews };

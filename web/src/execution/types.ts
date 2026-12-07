import type { ConfiguredModel, ConfiguredTools, ExecutionPreview } from '../customization/types';
import type { AgentInstance } from '../chat/types';

/** The dispatch form retains its choice and owns the refresh after source configuration. */
export type DispatchSourceRequest = {
  instance: AgentInstance;
  onReturn: (saved?: AgentInstance) => void;
  onRefresh: () => Promise<void>;
};

export type ResourceRoutingMode = 'automatic' | 'manual' | 'none';
export type ResourceSelectionMethod = 'local_match' | 'explicit' | 'none';
export type ResourceDeliveryState =
  | 'queued'
  | 'writing'
  | 'accepted'
  | 'processed'
  | 'failed'
  | 'reconcile';
export type RoutedResourceStatus = 'injected' | 'deferred' | 'failed' | 'selected';
export type ResourceUsageStatus =
  | 'running'
  | 'succeeded'
  | 'failed'
  | 'awaiting_approval'
  | 'denied';

export interface RunRoutedResourceView {
  id: string;
  kind: 'skill' | 'mcp';
  name: string;
  version: string | null;
  source: 'builtin' | 'saved' | null;
  reason: string;
  status: RoutedResourceStatus;
  detail: string | null;
}

export interface RunResourceUsageView {
  resource_id: string;
  kind: 'skill' | 'mcp';
  tool_name: string;
  status: ResourceUsageStatus;
  calls: number;
  detail: string | null;
  selected_initially: boolean;
}

export interface RunResourceRoutingView {
  mode: ResourceRoutingMode;
  selection_method: ResourceSelectionMethod | null;
  selected_at_ms: number | null;
  revision: number;
  delivery: ResourceDeliveryState | null;
  notice: string | null;
  resources: RunRoutedResourceView[];
  usage: RunResourceUsageView[];
}

export interface WorkerResourceSummary {
  mode: ResourceRoutingMode;
  skill_count: number;
  injected_count: number;
  deferred_count: number;
  failed_count: number;
  mcp_count: number;
  mcp_used_count: number;
  skill_read_count: number;
  has_notice: boolean;
}

export type DispatchResourceMode = ResourceRoutingMode;
export type DispatchResourceWrite = {
  resource_selection?: DispatchResourceMode;
  resources?: string[];
  resource_reasons?: Record<string, string>;
};
export type DispatchResourceDraft = {
  mode: DispatchResourceMode;
  resources: string[];
  reasons: Record<string, string>;
};

export type DispatchRule = {
  rule_id: string; version: string;
  definition: { name: string; primary_instance_id: string; fallback_instance_ids: string[]; allow_pre_start_fallback: boolean };
};
export type DispatchRuleWrite = { command_id: string; expected_version: string; definition: DispatchRule['definition'] };
export type TaskExecutionPolicy = {
  version: string; rule_ref: { rule_id: string; version: string } | null;
  authorized_retry_limit: number; per_run_max_turns: number | null;
  tools?: import('../customization/types').ToolSelection | null;
};
export type ExecutionPolicyState = { policy: TaskExecutionPolicy | null; used_retries: number; remaining_retries: number };
export type ExecutionPolicyWrite = { command_id: string; expected_version: string; expected_policy_version: string; policy: Omit<TaskExecutionPolicy, 'version'> };
export type DispatchSelection = {
  policy_version: string; rule_ref: TaskExecutionPolicy['rule_ref'];
  instance: { instance_id: string; version: string; label: string; runtime: string };
  mode: 'automatic' | 'fine'; model: ConfiguredModel; tools: ConfiguredTools;
  per_run_max_turns: number | null; project_max_turns_at_dispatch: number; native_configuration_source: string;
  skipped_candidates: { instance_id: string; kind: 'confirmed_unavailable' | 'incompatible'; reason: string }[];
};
export type DispatchRulePreview = {
  status: 'selected' | 'common_blocked' | 'needs_check' | 'no_candidate';
  blockers: ExecutionPreview['blockers'];
  candidates: { instance_id: string; status: 'selected' | 'confirmed_unavailable' | 'incompatible' | 'needs_check'; reason: string }[];
  selection: DispatchSelection | null; expected_version: string; policy: TaskExecutionPolicy | null;
};
export type GovernedDispatchWrite = DispatchResourceWrite & {
  command_id: string; expected_version: string; revision: number; reason: string;
  expected_selection: DispatchSelection; side_effect_check_id?: string;
};
export type RunReason = { kind: 'initial' } | { kind: 'retry'; after: string; reason: string };
export type RunSideEffectCheck = {
  check_id: string; task_id: string; run_id: string;
  observed_state: {
    terminal: 'succeeded' | 'failed' | 'interrupted' | 'withdrawn';
    dispatched_revision: number; adopted_revisions: number[]; delivered: boolean; started: boolean;
    unconfirmed_inputs: { message_id: number; attempt: number; state: string }[];
  };
  conclusion: 'safe_to_retry' | 'needs_reconciliation'; evidence: string[];
  checker: {
    project: string; subject: string;
    role: 'User' | 'Dispatcher'
      | { Coordinator: { instance: string } }
      | { Instance: { instance: string } }
      | { Runtime: { task: string; run: string; instance: string } }
      | { SessionRuntime: { session: string; attempt: string; instance: string } };
  };
};
export type SideEffectCheckWrite = {
  command_id: string; expected_version: string; check_id: string;
  observed_terminal_state: RunSideEffectCheck['observed_state']['terminal'];
  conclusion: RunSideEffectCheck['conclusion']; evidence: string[];
};
export type GovernedAuthorization = {
  authorization_id: string; revision: number; consumed_by: string | null;
  revoked: { command_id: string; reason: string } | null; selection: DispatchSelection;
};
export type AuthorizationRevokeWrite = { command_id: string; expected_version: string; reason: string };

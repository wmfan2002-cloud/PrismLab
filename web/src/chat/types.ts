import type { GranularApprovalDomains, Requirements, TaskStatus } from '../api';
import type { ConfigurationExpectation, ExecutionPreview, PlanView } from '../customization/types';
import type { DispatchRulePreview, DispatchSelection, WorkerResourceSummary } from '../execution/types';
import type { PlanContextAction } from './planContextAction';

export type { PlanContextAction, WorkerResourceSummary };

/** Advisory write-scope overlap kind reported by the workspace collaboration engine (shared workspace, never a hard lock). */
export type WriteScopeOverlapKind = 'ExactFile' | 'ParentDirectory' | 'WorkspaceWide';
export type WriteScopeParticipant = {
  task_id: string;
  run_id: string | null;
  instance_id: string | null;
  label: string | null;
};
export type WriteScopeWarning = {
  normalized_scope: string;
  overlap_kind: WriteScopeOverlapKind;
  participants: WriteScopeParticipant[];
  summary: string;
};

export type Approval = {
  proposed_plan?: PlanView | null; plan_blocker?: string | null; plan_tasks_created?: boolean;
  id: string; task_id: string | null; instance_id: string; kind: string; summary: string; allow_available?: boolean; deny_available?: boolean;
  recorded_decision?: 'allow' | 'deny' | null;
  deny_reason?: string | null; deny_reason_command?: string | null;
  execution_preview?: ExecutionPreview | null; requirements?: Requirements | null; proposed_configuration?: ConfigurationExpectation | null;
  execution_state?: 'awaiting_confirmation' | 'authorization_committed' | null;
  dispatch_preview?: DispatchRulePreview | null; proposed_selection?: DispatchSelection | null;
  /** Advisory facts found when this task was dispatched; they never change whether it can be approved. */
  dispatch_overlaps?: { task_id: string; title: string; executor_id?: string | null; paths: string[]; pending_approval?: boolean }[];
  dispatch_scope_paths?: string[];
  /** Per-task five-domain approval choices (Fine + TaskApproved dispatch/revision approvals only). */
  fine_domains?: GranularApprovalDomains | null;
  /** True when the executor runtime can enforce Lab fine-mode preapproval (Claude). */
  fine_preapproval?: boolean;
  /** True when the service classifies this approval as high-risk (remains approvable when executable). */
  high_risk?: boolean;
  /** Clear user-facing explanations of why this request is high-risk and what potential harm it may cause. */
  risk_warnings?: string[];
};
export type ApprovalWrite = { command_id: string; decision: 'allow' | 'deny'; reason?: string | null; expected_configuration?: ConfigurationExpectation; expected_selection?: DispatchSelection; fine_domains?: GranularApprovalDomains; context_action?: PlanContextAction };
export type NativeSlashCommand = {
  name: string;
  description: string;
  argument_hint?: string | null;
  kind?: 'command' | 'skill' | string;
};
export type CoordinatorContextView = { compaction: boolean; compaction_reason: string | null };
export type SideQuestionAvailability = { available: boolean; supported?: boolean; reason: string | null };
export type SideQuestionExchangeView = {
  id: string;
  command_id: string;
  question: string;
  answer: string | null;
  status: 'asking' | 'answered' | 'error';
  error: string | null;
  asked_at_ms: number | null;
  answered_at_ms: number | null;
};
export type SideQuestionWrite = { command_id: string; question: string };
export type Project = {
  project_id: string; name: string; workspace: string; open: boolean;
  status: 'closed' | 'idle' | 'running' | 'paused' | 'needs_attention';
  is_scratch?: boolean;
  default_conversation_id?: string; conversation_count?: number;
  /** Selected coordinator runtime & display label on the open snapshot, when configured. */
  coordinator_runtime?: string | null;
  coordinator_label?: string | null;
  conversations?: ConversationSummary[];
};
export type ConversationSummary = Pick<Project, 'project_id' | 'name' | 'workspace' | 'open' | 'status'> & { conversation_id: string;
  /** Kept at the top of this machine's list, and out of the way: list preferences, not properties of the conversation. */
  pinned?: boolean; archived?: boolean;
  /** Selected coordinator runtime & display label for this conversation, when configured. */
  coordinator_runtime?: string | null;
  coordinator_label?: string | null;
  /** Last observed conversation activity timestamp (epoch ms), when supplied by the service. */
  updated_at_ms?: number | null;
  /** Conversation lineage metadata for independent forked Lab conversations. */
  parent_conversation_id?: string | null;
  fork_source_message_id?: string | null;
  fork_source_label?: string | null };
export type ResolvedConversationExcerptItem = {
  author: 'user' | 'coordinator' | string;
  text: string;
};
export type ResolvedConversationRef = {
  found: boolean;
  conversation_id: string;
  project_id?: string;
  project_name?: string;
  workspace?: string;
  is_scratch?: boolean;
  name?: string;
  open?: boolean;
  status?: Project['status'];
  pinned?: boolean;
  archived?: boolean;
  coordinator_runtime?: string | null;
  coordinator_label?: string | null;
  updated_at_ms?: number | null;
  message_count?: number;
  excerpt?: ResolvedConversationExcerptItem[];
};
export type ScratchProjectResult = {
  project: Project;
  conversation?: ConversationSummary | null;
};
export type ConversationTeamPreferencesView = {
  scope: 'global' | 'custom';
  effective: import('../settings/types').TeamPreferences;
  global: import('../settings/types').TeamPreferences;
  override_preferences: import('../settings/types').TeamPreferences | null;
};
export type ProjectDirectoryInput = { parent: string; directory_name: string; name: string };
export type ProjectCreateWrite = ProjectDirectoryInput & { command_id: string };
export type ProjectCreateResult = { command_id: string; workspace: string } & ({ status: 'registered'; project: Project } | { status: 'needs_confirmation'; project: null });
export type CoordinatorSelection = { instance_id: string | null; executor_ids: string[]; mode: 'automatic' | 'fine' };
export type CoordinatorPreview = {
  project_id: string; version: string; from: { instance_id: string; label: string; version: string } | null; to: { instance_id: string; label: string; version: string } | null;
  executor_ids: string[]; mode: 'automatic' | 'fine'; requires_handoff: boolean;
  blockers: { code: 'active_turn' | 'pending_input' | 'pending_approval' | 'pending_question' | 'pending_material_comment' | 'task_in_progress' | 'unresolved_execution' | 'handoff_recovery'; task_id: string | null; run_id: string | null; detail: string }[];
  tasks: { task_id: string; title: string; version: string; revision: number; status: TaskStatus; transfer: boolean; from_instance_id: string | null; to_instance_id: string | null; actions: { kind: 'revoke_authorization' | 'withdraw_dispatch' | 'rebind'; run_id: string | null; authorization_id: string | null }[] }[];
  summary: string;
};
export type HandoffRecord = { command_id: string; from_instance_id: string | null; to_instance_id: string | null; task_ids: string[]; summary: string; note: string; status: 'pending' | 'delivered' | 'processed' | 'superseded'; turn_id: string | null };
export type RunWithdrawal = { command_id: string; reason: string };
/**
 * `runtime` is `codex`, `claude`, or a catalog Agent id (built-in ACP/pi-rpc entry or agents.d custom entry); the service
 * supplies `runtime_label` from the loaded catalog. An id the catalog no longer lists stays, marked unavailable.
 */
export type AgentInstance = {
  instance_id: string; version: string; label: string; runtime: string; runtime_label?: string; model: string | null;
  /** Concrete model resolved from local/channel configuration or active session when `model` is null. */
  configured_model?: string | null;
  /** Requested instance override; null/absent inherits native configuration. */
  reasoning_effort?: string | null;
  /** Optional Codex speed tier override ("default" | "priority" | "ultrafast" | "fast" | "flex" | null). */
  service_tier?: string | null;
  /** Optional Claude Code fast mode override. */
  fast_mode?: boolean | null;
  /** Optional Claude Code Ultracode workflow override. */
  ultracode?: boolean | null;
  instructions?: string | null;
  roles: ('coordinator' | 'executor')[];
  availability: 'available' | 'requires_authorization' | 'missing' | 'unsupported' | 'needs_check'; detail: string | null;
};
/** One executor the coordinator can delegate to. `coordinates`: also the coordinator's instance, in separate sessions. */
/** `recent_failure`: why its latest executor turn here failed, when recent and about the member itself (quota, login, upstream). */
/** What an Agent's own CLI status command reported, without a model request; never whose login it is. */
export type LoginStatus = { state: 'logged_in' | 'logged_out' | 'unknown' | 'not_offered'; method?: 'account' | 'key' | 'cloud' };
export type NativeAuthMethod = { id: string; name: string; description: string | null; kind: 'agent' | 'terminal' | 'env_var' | 'unknown'; terminal_args: string[]; env_vars: { name: string; label: string | null; secret: boolean; optional: boolean }[]; credential_link: string | null };
export type NativeRuntimeLogin = { runtime: string; login: LoginStatus; auth_methods?: string[]; auth_method_details?: NativeAuthMethod[]; supports_logout?: boolean };
export type TeamMember = { instance_id: string; label: string; runtime: string; model?: string; configured_model?: string | null; available: boolean; active_runs: number; coordinates: boolean; recent_failure?: string; check_notice?: string; verified?: boolean; checking?: boolean; response_seconds?: number; login?: LoginStatus; login_checking?: boolean; model_choice?: ModelChoice };
/** Models of a member the project assistant may choose from per task (with a thinking level); absent: off, every task uses the member's own. */
export type ModelChoice = { all_configured?: boolean; models?: string[] };
/** `automatic`: no explicit selection, so the roster follows the assistants that can run now. */
/** `return_gather_seconds`: how long a coordinator turn of executor returns waits for more while others work; 0 is off. */
export type Team = { automatic: boolean; members: TeamMember[]; parallel_limit: number; return_gather_seconds: number };
export type TeamEnabledState = { enabled: boolean };
export type ProjectSnapshot = Project & {
  /** Absent on older services; their existing Project route is the original team. */
  conversation_id?: string; conversation_name?: string;
  version: string; coordinator: { instance_id: string; session_id: string | null; native_session_id?: string | null; resume_command?: string | null } | null;
  /** Empty: the team is automatic (see `Team`). */
  executor_ids: string[]; team_automatic?: boolean; mode: 'automatic' | 'fine';
  /** How automatic executor/system returns wake the coordinator (`auto` by default, or `confirm` to ask before waking). */
  coordinator_wakeup_mode?: CoordinatorWakeupMode;
  /** Queued automatic returns currently paused awaiting explicit user confirmation before waking the coordinator. */
  pending_coordinator_wakeup?: PendingCoordinatorWakeup | null;
  require_dispatch_rule?: boolean;
  current_turn_target?: CurrentTurnBinding | null;
  authorization: { native_config: boolean; model_calls: boolean; max_turns: number; used_turns: number; reported_budget?: ReportedBudgetLimits };
  reported_budget?: ReportedBudgetStatus;
  /** `edit_executors`: the executor roster may change while coordinator and mode stay (`roster_lock_reason` is null). */
  available_actions: ('select_coordinator' | 'edit_executors' | 'authorize' | 'send' | 'pause' | 'resume' | 'stop' | 'recover')[];
  recovery: { session_id: string; reason: string; available: boolean } | null;
  coordinator_lock_reason: string | null;
  /** Why the executor roster cannot change now: only input the coordinator has not finished with, or a pending handoff. */
  roster_lock_reason?: string | null;
  pending_questions: { id: string; task_id: string | null; run_id?: string | null; question: string; answer: string | null; options?: QuestionOption[]; allow_custom?: boolean; native?: NativeQuestion | null; closed_reason?: string | null }[];
  pending_approvals: Approval[];
  /** Unresolved material discussions keep their handling coordinator until explicitly resolved. */
  open_material_comments?: number;
  stoppable_scopes: ControlScope[];
  recovery_items: RecoveryItem[];
  question_history: QuestionRecord[];
  summary_reports?: SummaryReport[];
  handoffs?: HandoffRecord[];
  handoff_pending?: boolean; handoff_recovery?: CoordinatorWrite | null;
  coordinator_process?: CoordinatorProcess | null;
  coordinator_queue_reason?: string | null;
  coordinator_native_retry?: WorkerCard['native_retry'];
  coordinator_retry?: { attempt: number; max: number; reason: string; failed_turn: string; waiting_ms: number | null; phase: 'waiting' | 'queued' | 'ending' | 'running' | 'exhausted' | 'blocked' } | null;
  instance_restarts?: InstanceRestart[];
  /** Advisory overlap notices for concurrent active runs declaring overlapping write scopes in this shared workspace. */
  write_scope_warnings?: WriteScopeWarning[];
  /** Coordinator native context compaction capability reported by the service. */
  coordinator_context?: CoordinatorContextView | null;
  /** Native slash commands advertised by the active coordinator runtime (e.g. `/compact`, `/review`). */
  coordinator_commands?: NativeSlashCommand[];
  /** Whether `/btw` read-only forked side questions are currently available for this conversation. */
  side_question?: SideQuestionAvailability | null;
  /** Recent `/btw` read-only side questions, isolated from the main conversation transcript. */
  side_questions?: SideQuestionExchangeView[];
};
/** Process state of the selected coordinator; opening a Project starts it without sending input. */
export type CoordinatorProcess = {
  state: 'starting' | 'ready' | 'running' | 'restarting' | 'stopping' | 'needs_attention' | 'not_started';
  reason: string | null; session_id: string | null; native_confirmed: boolean;
  native_session_id?: string | null; resume_command?: string | null;
};
export type RestartWhen = 'now' | 'after_turn' | 'later';
export type RestartState = 'scheduled' | 'restarting' | 'resumed' | 'deferred' | 'blocked' | 'failed' | 'reconciliation_required';
export type RestartRequestView = {
  command_id: string; when: RestartWhen; state: RestartState; reason: string | null; target_revision: string;
  session_id: string | null; old_attempt_id: string | null; new_attempt_id: string | null;
  /** The session had no conversation: a fresh process started in the same Lab session. */
  fresh_process: boolean; native_confirmed: boolean;
};
export type PendingRestart = {
  revision: string; instance_version: string; categories: string[]; reason: string; native_config: boolean;
  hot_reload: 'requires_restart' | 'unknown' | 'unsupported'; restartable: boolean; turn_active: boolean;
  /** Why now/after-turn cannot start a process (authorization, exit, handoff); later stays available. */
  launch_blocked: string | null; fresh_process: boolean;
  /** False for an Agent without exact session restoration: a restart needs a new session the user confirms. */
  exact_resume?: boolean;
  executor_runs: { task_id: string; run_id: string }[]; terminal_hint: string | null;
};
export type InstanceRestart = { instance_id: string; pending: PendingRestart | null; request: RestartRequestView | null };
export type RestartWrite = { command_id: string; expected_instance_version: string; target_revision: string; when: RestartWhen };
export type RecoveryItem = { session_id: string; instance_id: string; role: 'coordinator' | 'executor'; task_id: string | null; run_id: string | null; revision: number | null; can_resume: boolean; can_end: boolean; can_start_new: boolean; reason: string };
export type NativeFormInput = { kind: 'form'; questions: {
  id: string; header: string; question: string;
  options: { label: string; description: string }[] | null; allow_other: boolean;
}[] };
export type NativeQuestion = {
  input: { kind: 'select'; options: string[] } | { kind: 'input'; placeholder: string | null } | NativeFormInput;
  response_delivery: 'pending' | 'saved' | 'not_queued' | 'queued' | 'written' | 'reconcile' | 'resolved';
  cancelled: boolean;
};
export type QuestionOption = { label: string; description?: string };
export type QuestionRecord = { id: string; task_id: string | null; run_id: string | null; instance_id: string; revision: number | null; dependent_work: string | null; question: string; answer: string | null; answered_by: string | null; options?: QuestionOption[]; allow_custom?: boolean; native?: NativeQuestion | null; closed_reason?: string | null; answers: { command_id: string; text: string; answered_by: string; answered_at_ms: number; effective: boolean }[] };
export type SummaryDecision = {
  id: string; kind: 'answer' | 'review'; question_id: string | null; task_id: string | null;
  submission_id: string | null; revision: number | null; outcome: 'accepted' | 'needs_evidence' | 'rework' | null;
  state: 'pending' | 'applied' | 'superseded' | 'stale' | 'rejected' | 'unanswered'; detail: string;
};
export type SummaryReport = {
  turn_id: string; sequence: string; coordinator_id: string;
  status: 'awaiting_result' | 'pending' | 'applied' | 'partial' | 'invalid' | 'failed' | 'incomplete';
  summary: string; detail: string | null; decisions: SummaryDecision[];
};
export type SessionRecoveryWrite = { command_id: string; expected_version: string; session_id: string; action: 'resume_original' | 'confirm_ended' | 'new_coordinator_session'; process_stopped?: boolean; effects_checked?: boolean; reason?: string; notify_coordinator?: boolean };
export type CoordinatorWakeupMode = 'auto' | 'confirm';
export type PendingCoordinatorWakeupItem = {
  message_id: string;
  sequence: number;
  instance_id: string | null;
  task_id: string | null;
  run_id: string | null;
  kind: string;
  summary: string;
};
export type PendingCoordinatorWakeup = {
  max_sequence: number;
  count: number;
  items: PendingCoordinatorWakeupItem[];
};
export type CoordinatorWakeupWrite =
  | { action: 'set_mode'; command_id: string; mode: CoordinatorWakeupMode }
  | { action: 'send'; command_id: string; up_to_sequence: number }
  | { action: 'dismiss'; command_id: string; up_to_sequence: number };
export type MessageRetirement = {
  /** Task owning target_run; the message's Task/Run metadata records its source context. */
  task_id: string; target_run: string; reason: 'run_ended' | 'run_withdrawn';
  at_ms: number | null; time_source: 'outbox_retirement' | 'exit_feedback_observed' | null;
};
export type Message = {
  id: string; sequence: string; author: 'user' | 'coordinator' | 'executor' | 'lab';
  instance_id: string | null; task_id: string | null; run_id: string | null;
  kind: 'text' | 'question' | 'submission' | 'status' | 'tool'; text: string; display_text?: string | null;
  delivery: 'queued' | 'writing' | 'accepted' | 'processed' | 'reconcile' | 'failed'; turn_id: string | null;
  delivery_applicable: boolean; recipient: string | null;
  /** Exact destination Run; null addresses the coordinator. Absent on older services. */
  target_run?: string | null;
  /** View of physical queued input only; not a work/admission/authorization fact. Raw delivery stays unchanged. */
  effective_pending?: boolean; retirement?: MessageRetirement | null; delivery_view_rev?: string;
  current_delivery?: CurrentInputView;
  evidence_refs?: import('../evidence/types').MaterialEvidenceRef[];
  resource_refs?: import('../resources/types').ResourceReference[];
  /** Team members the user named for this message, with the label they had when picked. */
  member_refs?: MemberMention[];
  file_refs?: import('../files/types').WorkspaceFileReference[];
};
/** A team member named with @ in the composer: a per-message assignment for the coordinator, checked against the team on send. */
export type MemberMention = { instance_id: string; label: string };
export type WorkerCard = {
  current_turn_target?: CurrentTurnBinding | null;
  task_id: string; run_id: string | null; instance_id: string | null; label: string; goal: string; revision: number; status: string;
  delivered: boolean; started: boolean; exit: 'succeeded' | 'failed' | 'interrupted' | null;
  /** State of the latest turn of this Run (`null` before its first turn); a turn fact, not a delivery or Task fact. */
  turn_state?: import('./feed/types').TurnState | null;
  submitted: boolean; summary: string | null; artifacts: string[]; checks: string[]; pending_question: string | null;
  /** Registered material versions in this Run; separate from the formal submission's string references. */
  material_count?: number;
  current_revision: number; current_goal: string; task_version: string; control: 'active' | 'paused' | 'cancelled';
  submission_id: string | null; submission_revision: number | null; remaining_work: string[];
  /** How the executor said the work ended; absent from older services. */
  submission_outcome?: 'completed' | 'blocked' | 'no_change' | null;
  coordinator_id?: string | null; withdrawal?: RunWithdrawal | null;
  /** Why the Run or new input waits, including `member_assignment` (user decision) and `member_source_pending` (receipt recovery); null once it can proceed. */
  queue_reason?: string | null;
  /** Lab 同会话自动继续（上游暂时故障）；旧服务不报告。 */
  auto_retry?: { attempt: number; max: number; category: string; due_ms: number | null; sent: boolean; tools_ran: boolean; held: string | null } | null;
  native_retry?: { attempt: number | null; max_attempts: number | null; phase: 'waiting' | 'retrying'; reason: 'auth_required' | 'model_unavailable' | 'quota_exceeded' | 'rate_limited' | 'upstream_transient' | 'other'; wait_ms: number | null } | null;
  /** Startup error of this worker's latest Run and latest native attempt, already matched by the service. */
  startup_failure?: import('../execution/startupFailure').SessionStartupFailure | null;
  stop_state?: { state: 'stopping' | 'reconcile'; session_id: string; attempt_id: string; turn_id: string | null } | null;
  session_parked?: boolean;
  /** 当前任务的验收约定；旧服务未报告时不推断为人工审核点。 */
  review_policy?: 'coordinator_or_user' | 'user_required';
  /** 对应提交的真实反馈回执；展示用 submission 消息不产生该字段。 */
  result_return?: { run_id: string; submission_id: string; revision: number; recipient: string | null; delivery: Message['delivery']; message_id: string; turn_id: string | null; follow_up?: { state: 'reminded'; count: number } | { state: 'unhandled' } } | null;
  /** Lab 由已记录事实推导的任务阶段，与主控任务板相同；旧服务不报告时沿用页面自身推导。 */
  stage?: TaskStageView | null;
  /** Compact on-demand resource routing and actual usage summary for this Run. */
  resource_routing?: WorkerResourceSummary | null;
};
/** 闭集阶段，按谁需先行动排序（与 Rust `TaskStage` 一致）。 */
export type TaskStageName = 'needs_user' | 'needs_reconciliation' | 'executor_question' | 'needs_review' | 'failed' | 'idle'
  | 'ready' | 'queued' | 'working' | 'waiting_dependency' | 'paused' | 'stopping' | 'done';
export type TaskStageView = {
  stage: TaskStageName; reason?: string; waiting_on: 'user' | 'coordinator' | 'executor' | 'lab' | 'dependency' | 'nobody';
  attempts: number; retries_left?: number; open_dependencies?: string[]; question?: string; last_activity_ms?: number;
};
/** Omission preserves the same-runtime effort and controls; explicit null clears the override. */
export type InstanceWrite = {
  command_id: string;
  expected_version: string;
  label: string;
  runtime: string;
  model: string | null;
  reasoning_effort?: string | null;
  service_tier?: string | null;
  fast_mode?: boolean | null;
  ultracode?: boolean | null;
  instructions?: string | null;
};
export type CoordinatorWrite = CoordinatorSelection & { command_id: string; expected_version: string; handoff?: { expected_preview: CoordinatorPreview; note: string } };
export type ReportedBudgetLimits = { tokens: string | null; cost_usd: string | null; allow_unpriced?: boolean; count_estimates?: boolean };
export type BudgetBlocker = 'tokens_reached' | 'cost_reached' | 'token_usage_unknown' | 'cost_usage_unknown';
export type TokenCoverage = 'native_turn' | 'main_loop' | 'assistant_messages' | 'last_request' | 'last_message' | 'unknown';
export type ReportedBudgetStatus = {
  limits: ReportedBudgetLimits; reported_tokens: string; reported_cost_usd: string;
  in_flight_turns: number; unknown_token_turns: number; unknown_cost_turns: number; unrecorded_turns: number;
  token_coverage: { scope: TokenCoverage; turns: number }[]; blockers: BudgetBlocker[];
  /** Absent on older services. Estimates are a subset of unknown_cost_turns, never native reported costs. */
  native_cost_turns?: number; estimated_cost_usd?: string; estimated_cost_turns?: number;
  counted_cost_usd?: string; counted_estimated_cost_usd?: string; reserved_cost_usd?: string;
  held_reservations?: number; settled_reservations?: number; released_reservations?: number;
  unpriced_sources?: { runtime: string | null; turn_ids: string[]; estimated_turns: number; unknown_turns: number }[];
};
/** Null removes a metric; omitted/null choices preserve the existing authorization. */
export type AuthorizationWrite = { command_id: string; expected_version: string; allow_native_config: boolean; allow_model_calls: boolean; max_turns: number; reported_budget?: Partial<Omit<ReportedBudgetLimits, 'allow_unpriced' | 'count_estimates'>> & { allow_unpriced?: boolean | null; count_estimates?: boolean | null } };
export type CurrentTurnBinding = { session_id: string; attempt_id: string; turn_id: string; instance_id: string; native_session_id: string; native_turn_id: string; task_id: string | null; run_id: string | null };
export type MessageTiming = 'next' | 'current';
export type CurrentInputView = { target: CurrentTurnBinding; state: 'prepared' | 'attempting' | 'awaiting_write' | 'written' | 'accepted' | 'processed' | 'not_written' | 'rejected' | 'uncertain' | 'next_turn'; write_id: number | null; write_receipt: 'written' | 'not_written' | 'uncertain' | null; native_receipt: 'accepted' | 'rejected' | null; rejection_code: number | null; reason: string | null; created_at_ms: number | null; observed_at_ms: number | null; can_send_next: boolean; coordinator_mirror?: { message_id: string; delivery: Message['delivery'] | null; failure: string | null; observed_at_ms: number | null } };
export type MessageWrite = { command_id: string; expected_version: string; text: string; timing?: MessageTiming; current_turn?: CurrentTurnBinding; evidence_refs?: import('../evidence/types').MaterialEvidenceRef[]; resource_refs?: import('../resources/types').ResourceReference[]; member_refs?: MemberMention[]; file_refs?: import('../files/types').WorkspaceFileReference[] };
export type ControlScope = { kind: 'project' | 'coordinator' } | { kind: 'run'; task_id: string; run_id: string };
export type ControlWrite = { command_id: string; expected_version: string; action: 'pause' | 'resume' | 'stop'; scope?: ControlScope; notify_coordinator?: boolean };
export type RecoveryWrite = { command_id: string; expected_version: string; session_id: string; confirm_process_stopped?: boolean; acknowledge_uncertain_effects?: boolean };
export type NativeCapabilities = { automatic: boolean; fine: boolean; summary_only: boolean; reason: string | null };
export type NativeProfileSelection = {
  runtime: 'codex' | 'claude';
  source:
    | { kind: 'copy_local'; source_root: string; global_config_file?: string | null; include_tools: boolean; copy_file_credentials: boolean }
    | { kind: 'private_login' }
    | { kind: 'environment_only' }
    /** The user's ordinary configuration root, read in place (Automatic only). */
    | { kind: 'direct_local' };
};
export type NativeConsent = { copy_configuration: boolean; copy_file_credentials: boolean };
export type NativeProfileState = {
  configured: boolean; selection: NativeProfileSelection | null; consent: NativeConsent;
  suggested_source: { source_root: string; global_config_file: string | null } | null;
  capabilities: NativeCapabilities;
  /** File-only native entry discovery, independent of profile, login and mode readiness; absent on older services. */
  executable?: { availability: Exclude<AgentInstance['availability'], 'requires_authorization'>; detail: string | null; package_version?: string | null };
  /** Exact versions in the catalog's real-Agent run evidence; absent on older services. */
  tested_versions?: string[] | null;
  /** `catalog`: a catalog Agent; `configured` then means a current executable confirmation. */
  kind?: 'native' | 'catalog';
};
export type CapabilityStatus = import('../capabilities').CapabilityStatus;
/** Computed from the catalog recipe: `dedicated` (Claude/Codex), `launchable` (ACP or pi-rpc driver) or `blocked` with a stable code. */
export type LaunchSupport = { state: 'dedicated' | 'launchable' | 'blocked'; verified: boolean; code: string | null; reason: string };
/** One catalog Agent for instance creation: file-only detection, launch state, modes, roles and recorded capabilities. */
export type RuntimeOption = {
  runtime: string; display_name: string; custom: boolean; driver: string | null; integration_status: string;
  launch: LaunchSupport;
  detection: { status: 'found' | 'missing' | 'unusable'; count: number; version: string | null; version_source: 'package_metadata' | null; code: string | null; reason: string | null };
  modes: NativeCapabilities; roles: ('coordinator' | 'executor')[]; model_arguments: boolean; exact_resume: boolean;
  /** Requested-model route. session_config still requires the Agent's per-session confirmation. */
  model_selection?: 'arguments' | 'session_config' | 'none';
  model_resume?: 'preserve' | null;
  /** Values this adapter can request. Native model compatibility is still checked by the runtime. */
  reasoning_efforts?: string[];
  reasoning_selection?: 'native' | 'pi_rpc' | 'session_config' | 'not_integrated';
  /** How Automatic mode avoids per-call prompts (2026-10-25 decision); optional for older services. */
  automatic_approval?: AutomaticApproval;
  capabilities: { key: string; label: string; status: CapabilityStatus; verified: boolean; versions: string[]; version_verified: boolean | null }[];
  notices: { code: string; message: string }[];
};
export type AutomaticApproval = { state: 'native_bypass' | 'lab_approves_requests' | 'no_approval_requests' | 'unavailable'; label: string };
export type RuntimeCatalog = { items: RuntimeOption[]; diagnostics: { file_name: string; code: string }[] };
/** What a catalog instance would start; nothing runs until a message needs it. */
export type CatalogLaunchView = {
  runtime: string; display_name: string; custom: boolean; launch: LaunchSupport;
  executables: { executable: string; node_executable: string | null; discovered_path: string; package_version: string | null; authorized: boolean }[];
  detection: { code: string; reason: string } | null;
  authorization: { executable: string; node_executable: string | null; current: boolean } | null;
  command: string[]; model_args: string[]; model: string | null;
  model_selection?: RuntimeOption['model_selection'];
  model_resume?: RuntimeOption['model_resume'];
  /** Automatic-mode bypass from the catalog: arguments after `args_at` command elements (default: all), process variables. */
  auto_bypass?: { args: string[]; args_at: number | null; env: { name: string; value: string }[]; adapter?: 'dsh_permission' | 'amp_session' | null };
  automatic_approval?: AutomaticApproval;
  resume: 'acp_load' | 'session_id_arg' | 'none' | string | null; lab_tools: 'acp_session_mcp' | 'pi_extension' | 'none' | string | null; exact_resume: boolean;
  capabilities: NativeCapabilities; availability: AgentInstance['availability']; detail: string | null; notes: string[];
  /** Exact versions in the catalog's real-Agent run evidence; null when the catalog entry is unavailable. */
  tested_versions?: string[] | null;
};
export type CatalogLaunchWrite = { command_id: string; expected_version: string; executable: string };
export type NativeProfilePreview = {
  runtime: 'codex' | 'claude'; source_root: string; private_native_root: string;
  files: { source_path: string; relative_path: string; category: string }[]; notes: string[]; capabilities: NativeCapabilities;
};
